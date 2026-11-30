//! The parsed document (xx.hocon `docs/resolution-model.md` §1, §2, §7.1,
//! §8.3): every assignment of every key, kept on the key's stack.
//!
//! This tree is plain owned data: a [`crate::Config`] keeps it between parse
//! and resolve, and may be sent to another thread. Resolving loads it into
//! the resolver's own values ([`super::load`]), where identity matters; here
//! a value is simply where it is written.
//!
//! - [`write`] is §2.2 at parse time: `stack(k) := fallback(top, stack(k))`,
//!   applied in place (§10.2 item 8). A stack is kept bottom first, so a new
//!   assignment is pushed at the end.
//! - [`merge_trees`] is the API merge of §8.3 (`with_fallback`): the
//!   receiver's keys first at every level it merges.
//! - [`relativize`] mounts an included file at a path (§7.1).
//! - [`ChainGuard`] is the one place that bounds how deep a key may build on
//!   its own previous value (rs#220); see its docs.

use indexmap::IndexMap;

use crate::depth::MAX_SELF_REF_CHAIN_DEPTH;
use crate::error::ResolveError;
use crate::value::{ScalarType, ScalarValue};

use super::key::path_key;

/// One written value (§1.1).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DVal {
    /// A string, number, boolean or null; `quoted` is false for an unquoted
    /// string (only an unquoted whitespace string after a list or an object
    /// is dropped by a concatenation, §1.3 rule 3).
    Scalar {
        value: ScalarValue,
        quoted: bool,
    },
    List(Vec<DVal>),
    Obj(DObj),
    Subst(DSubst),
    Concat(DConcat),
}

/// An object: key → slot, in insertion order. `flag` is ignoresFallbacks
/// (§1.2), set only by F6 (§2.1).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct DObj {
    pub fields: IndexMap<String, DSlot>,
    pub flag: bool,
}

/// A key's stack, **bottom first** (the latest assignment last). `chain` is
/// [`ChainGuard`]'s count for this stack.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DSlot {
    pub stack: Vec<DVal>,
    pub chain: usize,
}

/// One `${…}` / `${?…}` (§1.1). `path` is the full path, `prefix_len` the
/// number of segments an include mounted it under (§7.1).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DSubst {
    pub path: Vec<String>,
    pub optional: bool,
    pub prefix_len: usize,
    pub list_suffix: bool,
    pub line: usize,
    pub col: usize,
}

/// A concatenation that still holds a substitution after §1.4. `fpath` is
/// the path of the field it is written in (§5.2).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DConcat {
    pub pieces: Vec<DVal>,
    pub fpath: Vec<String>,
    pub line: usize,
    pub col: usize,
}

impl DVal {
    pub(crate) fn scalar(value: ScalarValue, quoted: bool) -> DVal {
        DVal::Scalar { value, quoted }
    }

    /// The type name a concatenation error names.
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            DVal::Obj(_) => "object",
            DVal::List(_) => "array",
            DVal::Scalar { value, .. } => match value.value_type {
                ScalarType::Null => "null",
                ScalarType::Boolean => "boolean",
                ScalarType::Number => "number",
                ScalarType::String => "string",
            },
            _ => "placeholder",
        }
    }

    fn is_pending(&self) -> bool {
        matches!(self, DVal::Subst(_) | DVal::Concat(_))
    }

    /// §1.2: no substitution anywhere inside (a document object holds one
    /// entry per key once resolved, so a stack with several entries is not
    /// resolved either).
    pub(crate) fn is_resolved(&self) -> bool {
        match self {
            DVal::Scalar { .. } => true,
            DVal::List(items) => items.iter().all(DVal::is_resolved),
            DVal::Obj(o) => o.is_resolved(),
            DVal::Subst(_) | DVal::Concat(_) => false,
        }
    }

    /// §1.2 ignoresFallbacks.
    pub(crate) fn ignores_fallbacks(&self) -> bool {
        match self {
            DVal::Scalar { .. } => true,
            DVal::List(_) => self.is_resolved(),
            DVal::Obj(o) => o.flag,
            DVal::Subst(_) | DVal::Concat(_) => false,
        }
    }

    /// An unquoted string of whitespace only (§1.3 rule 3).
    pub(crate) fn is_whitespace_string(&self) -> bool {
        matches!(self, DVal::Scalar { value, quoted: false }
            if value.value_type == ScalarType::String
                && value.raw.chars().all(crate::lexer::is_hocon_whitespace))
    }
}

impl DObj {
    /// §1.2. Asked anew each time: the parser still writes into its objects
    /// (§10.2 item 8, rv162), so no answer is kept.
    pub(crate) fn is_resolved(&self) -> bool {
        self.fields
            .values()
            .all(|s| s.stack.len() == 1 && s.stack[0].is_resolved())
    }
}

impl DSlot {
    pub(crate) fn one(v: DVal, chain: usize) -> DSlot {
        DSlot {
            stack: vec![v],
            chain,
        }
    }

    fn top(&self) -> &DVal {
        self.stack.last().expect("a stack is never empty")
    }

    /// §1.2: a stack ignores fallbacks when its last (bottom) entry does.
    fn ignores_fallbacks(&self) -> bool {
        self.stack[0].ignores_fallbacks()
    }
}

// ------------------------------------------------------------- rs#220 guard

/// How deep a key may build on its own previous value (rs#220, #228).
///
/// A value that refers to its own key anywhere but at its start (`a = [x]
/// ${?a}`, `o = { prev = ${?o} }`) nests the key's previous value one level
/// deeper each time it is written, and the resolved value is that deep. The
/// count of such writes on top of each other is a stack's `chain`; a write
/// that takes it past [`MAX_SELF_REF_CHAIN_DEPTH`] fails the parse with a
/// typed error at that write. A write that refers to its key first (`a +=
/// x`, `a = ${a} [x]`) adds nothing: the resolver walks those stacks on a
/// heap-allocated stack of its own, at any length.
///
/// This bound is deliberately conservative and is not the resolution model's:
/// §10.3 (rs-C) replaces it. It lives here alone, so that change is one spot.
pub(crate) struct ChainGuard;

impl ChainGuard {
    /// 1 when `v`, written at `path`, nests the previous value of `path`:
    /// a reference to `path` itself anywhere but first, or to a path below
    /// it outside an object, but first.
    pub(crate) fn nests(v: &DVal, path: &[String]) -> usize {
        fn refers(s: &DSubst, path: &[String], in_object: bool) -> bool {
            s.path.len() >= path.len()
                && s.path[..path.len()] == *path
                && (s.path.len() == path.len() || !in_object)
        }
        // (value, inside an object, the leading piece of the written value)
        let mut todo: Vec<(&DVal, bool, bool)> = vec![(v, false, true)];
        while let Some((x, in_object, leading)) = todo.pop() {
            match x {
                DVal::Subst(s) => {
                    if !leading && refers(s, path, in_object) {
                        return 1;
                    }
                }
                DVal::Concat(c) => {
                    for (i, p) in c.pieces.iter().enumerate() {
                        todo.push((p, in_object, leading && i == 0));
                    }
                }
                DVal::List(items) => todo.extend(items.iter().map(|i| (i, in_object, false))),
                DVal::Obj(o) => {
                    for s in o.fields.values() {
                        todo.extend(s.stack.iter().map(|e| (e, true, false)));
                    }
                }
                DVal::Scalar { .. } => {}
            }
        }
        0
    }

    fn check(chain: usize, path: &[String], at: (usize, usize)) -> Result<usize, ResolveError> {
        if chain > MAX_SELF_REF_CHAIN_DEPTH {
            let key = path_key(path);
            return Err(ResolveError {
                message: format!(
                    "self-referential value too deep to resolve: {key} builds on its previous value more than {MAX_SELF_REF_CHAIN_DEPTH} levels deep"
                ),
                path: key,
                line: at.0,
                col: at.1,
            });
        }
        Ok(chain)
    }
}

// ------------------------------------------------------------- §2.2 writes

/// §2.2 at parse time: `stack(k) := fallback(top, stack(k))` in `obj` (the
/// object at `path`), in place (§10.2 item 8). `top` is a stack, bottom first
/// (one value for an assignment; an included file's whole stack for an
/// include). `at` is the position of the assignment or include, for the
/// [`ChainGuard`] error.
pub(crate) fn write(
    obj: &mut DObj,
    k: &str,
    top: DSlot,
    path: &[String],
    at: (usize, usize),
) -> Result<(), ResolveError> {
    let Some(ex) = obj.fields.get_mut(k) else {
        obj.fields.insert(k.to_string(), top);
        return Ok(());
    };
    let kpath = || {
        let mut p = path.to_vec();
        p.push(k.to_string());
        p
    };
    if top.ignores_fallbacks() {
        // F2: everything below is dropped, never evaluated.
        *ex = top;
        return Ok(());
    }
    let chain = ChainGuard::check(ex.chain + top.chain, &kpath(), at)?;
    let pending = top.stack.len() > 1 || ex.stack.len() > 1 || ex.top().is_pending();
    if !pending {
        if let (DVal::Obj(_), DVal::Obj(_)) = (top.top(), ex.top()) {
            // F5: the new object merges into the existing one, key by key.
            let Some(DVal::Obj(t)) = top.stack.into_iter().next() else {
                unreachable!("F5 on an object");
            };
            let kp = kpath();
            let Some(DVal::Obj(e)) = ex.stack.last_mut() else {
                unreachable!("F5 into an object");
            };
            for (kk, tf) in t.fields {
                write(e, &kk, tf, &kp, at)?;
            }
            ex.chain = chain;
            return Ok(());
        }
        if let DVal::Obj(t) = top.top() {
            if t.is_resolved() {
                // F6: a resolved object over a scalar or a list.
                let Some(DVal::Obj(mut t)) = top.stack.into_iter().next() else {
                    unreachable!("F6 on an object");
                };
                t.flag = true;
                *ex = DSlot::one(DVal::Obj(t), top.chain);
                return Ok(());
            }
        }
    }
    // F3 / F4, F6 with an unresolved object, F7: on top, in place.
    ex.stack.extend(top.stack);
    ex.chain = chain;
    Ok(())
}

// ------------------------------------------------------------- §8.3 merge

/// §8.3 `withFallback`: `fallback(receiver's root, fallback's root)` with the
/// receiver's keys first at every level this call merges (§11 J4).
pub(crate) fn merge_trees(receiver: &DObj, fallback: &DObj) -> DObj {
    merge_obj(receiver.clone(), fallback.clone())
}

fn merge_obj(t: DObj, mut e: DObj) -> DObj {
    let mut out: IndexMap<String, DSlot> = IndexMap::with_capacity(t.fields.len());
    for (k, ts) in t.fields {
        match e.fields.shift_remove(&k) {
            None => {
                out.insert(k, ts);
            }
            Some(es) => {
                out.insert(k, merge_stack(ts, es));
            }
        }
    }
    out.extend(e.fields);
    DObj {
        fields: out,
        flag: e.flag,
    }
}

/// `fallback(top, existing)` on two stacks (§2.1), receiver first (§8.3).
fn merge_stack(top: DSlot, mut ex: DSlot) -> DSlot {
    if top.ignores_fallbacks() {
        return top; // F2
    }
    let chain = top.chain + ex.chain;
    let pending = top.stack.len() > 1 || ex.stack.len() > 1 || ex.top().is_pending();
    if !pending {
        match (top.stack.last(), ex.stack.last()) {
            (Some(DVal::Obj(_)), Some(DVal::Obj(_))) => {
                // F5
                let Some(DVal::Obj(t)) = top.stack.into_iter().next() else {
                    unreachable!("F5 on an object");
                };
                let Some(DVal::Obj(e)) = ex.stack.pop() else {
                    unreachable!("F5 on an object");
                };
                return DSlot::one(DVal::Obj(merge_obj(t, e)), chain);
            }
            (Some(DVal::Obj(t)), _) if t.is_resolved() => {
                // F6
                let Some(DVal::Obj(mut t)) = top.stack.into_iter().next() else {
                    unreachable!("F6 on an object");
                };
                t.flag = true;
                return DSlot::one(DVal::Obj(t), top.chain);
            }
            _ => {}
        }
    }
    ex.stack.extend(top.stack);
    ex.chain = chain;
    ex
}

// ------------------------------------------------------------- §7.1 include

/// §7.1: an included file mounted at `prefix` (non-empty): every substitution
/// path gets the prefix, and remembers its length for the original-path
/// lookup of §7.2; a concatenation's field path moves under it.
pub(crate) fn relativize(o: &mut DObj, prefix: &[String]) {
    let mut todo: Vec<&mut DVal> = Vec::new();
    for s in o.fields.values_mut() {
        todo.extend(s.stack.iter_mut());
    }
    while let Some(v) = todo.pop() {
        match v {
            DVal::Subst(s) => {
                let mut p = prefix.to_vec();
                p.append(&mut s.path);
                s.path = p;
                s.prefix_len += prefix.len();
            }
            DVal::Concat(c) => {
                let mut p = prefix.to_vec();
                p.append(&mut c.fpath);
                c.fpath = p;
                todo.extend(c.pieces.iter_mut());
            }
            DVal::List(items) => todo.extend(items.iter_mut()),
            DVal::Obj(o) => {
                for s in o.fields.values_mut() {
                    todo.extend(s.stack.iter_mut());
                }
            }
            DVal::Scalar { .. } => {}
        }
    }
}

// ------------------------------------------------------------- public values

/// A resolved public object as a document tree (a resolved `Config` handed
/// to `with_fallback` / `resolve_with`, a `.properties` include). A string
/// counts as quoted, as in Lightbend's `fromAnyRef`.
pub(crate) fn from_hocon_map(m: &IndexMap<String, crate::value::HoconValue>) -> DObj {
    DObj {
        fields: m
            .iter()
            .map(|(k, v)| (k.clone(), DSlot::one(from_hocon(v), 0)))
            .collect(),
        flag: false,
    }
}

fn from_hocon(v: &crate::value::HoconValue) -> DVal {
    use crate::value::HoconValue;
    match v {
        HoconValue::Object(m) => DVal::Obj(from_hocon_map(m)),
        HoconValue::Array(items) => DVal::List(items.iter().map(from_hocon).collect()),
        HoconValue::Scalar(s) => DVal::scalar(s.clone(), true),
        // A placeholder of a Config that keeps its own tree is never read
        // here (that tree is merged instead); one made by hand stands for
        // its substitution.
        HoconValue::Placeholder(p) => DVal::Subst(DSubst {
            path: p.path.split('.').map(str::to_string).collect(),
            optional: p.optional,
            prefix_len: 0,
            list_suffix: false,
            line: 0,
            col: 0,
        }),
    }
}
