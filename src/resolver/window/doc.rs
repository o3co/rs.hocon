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

use indexmap::IndexMap;

use crate::value::{ScalarType, ScalarValue};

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

/// A key's stack, **bottom first** (the latest assignment last).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DSlot {
    pub stack: Vec<DVal>,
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
    pub(crate) fn one(v: DVal) -> DSlot {
        DSlot { stack: vec![v] }
    }

    fn top(&self) -> &DVal {
        self.stack.last().expect("a stack is never empty")
    }

    /// §1.2: a stack ignores fallbacks when its last (bottom) entry does.
    pub(crate) fn ignores_fallbacks(&self) -> bool {
        self.stack[0].ignores_fallbacks()
    }
}

// ------------------------------------------------------------- §2.2 writes

/// §2.2 at parse time: `stack(k) := fallback(top, stack(k))` in `obj`, in
/// place (§10.2 item 8). `top` is a stack, bottom first (one value for an
/// assignment; an included file's whole stack for an include).
pub(crate) fn write(obj: &mut DObj, k: &str, top: DSlot) {
    let Some(ex) = obj.fields.get_mut(k) else {
        obj.fields.insert(k.to_string(), top);
        return;
    };
    if top.ignores_fallbacks() {
        // F2: everything below is dropped, never evaluated.
        *ex = top;
        return;
    }
    let pending = top.stack.len() > 1 || ex.stack.len() > 1 || ex.top().is_pending();
    if !pending {
        if let (DVal::Obj(_), DVal::Obj(_)) = (top.top(), ex.top()) {
            // F5: the new object merges into the existing one, key by key.
            let Some(DVal::Obj(t)) = top.stack.into_iter().next() else {
                unreachable!("F5 on an object");
            };
            let Some(DVal::Obj(e)) = ex.stack.last_mut() else {
                unreachable!("F5 into an object");
            };
            for (kk, tf) in t.fields {
                write(e, &kk, tf);
            }
            return;
        }
        if let DVal::Obj(t) = top.top() {
            if t.is_resolved() {
                // F6: a resolved object over a scalar or a list.
                let Some(DVal::Obj(mut t)) = top.stack.into_iter().next() else {
                    unreachable!("F6 on an object");
                };
                t.flag = true;
                *ex = DSlot::one(DVal::Obj(t));
                return;
            }
        }
    }
    // F3 / F4, F6 with an unresolved object, F7: on top, in place.
    ex.stack.extend(top.stack);
}

// ------------------------------------------------------------- §8.3 merge

/// §8.3 `withFallback`: `fallback(receiver's root, fallback's root)` with the
/// receiver's keys first at every level this call merges (§11 J4).
pub(crate) fn merge_trees(receiver: &DObj, fallback: &DObj) -> DObj {
    if receiver.flag {
        // F2: an object taken out of a Config (`get_config`) is a root that
        // may ignore fallbacks.
        return receiver.clone();
    }
    merge_obj(receiver.clone(), fallback.clone())
}

/// `resolve_with`: the receiver on top of the source it is resolved against.
/// As [`merge_trees`], but the source is there to be looked up, not to fall
/// back to: below an object of the receiver that ignores fallbacks, its keys
/// are still readable. There it only adds keys; it does not stand in for a
/// value the receiver writes.
pub(crate) fn merge_over_source(receiver: &DObj, source: &DObj) -> DObj {
    over_source(receiver.clone(), source.clone(), false)
}

fn over_source(t: DObj, e: DObj, ignores_fallbacks: bool) -> DObj {
    let ignores_fallbacks = ignores_fallbacks || t.flag;
    let mut out = t.fields;
    for (k, mut es) in e.fields {
        let Some(ts) = out.get_mut(&k) else {
            out.insert(k, es);
            continue;
        };
        match (ts.stack.as_mut_slice(), es.stack.as_mut_slice()) {
            ([DVal::Obj(t)], [DVal::Obj(e)]) => {
                *t = over_source(std::mem::take(t), std::mem::take(e), ignores_fallbacks);
            }
            _ if ignores_fallbacks => {}
            _ => {
                let top = std::mem::replace(ts, DSlot::one(DVal::List(Vec::new())));
                *ts = merge_stack(top, es);
            }
        }
    }
    DObj {
        fields: out,
        flag: t.flag,
    }
}

fn merge_obj(t: DObj, e: DObj) -> DObj {
    // The receiver's keys first, in its order; then the fallback's other keys,
    // in theirs. One pass over each side (no removal from the middle of a
    // map): linear in the keys.
    let mut out: IndexMap<String, DSlot> = t.fields;
    for (k, es) in e.fields {
        match out.get_mut(&k) {
            None => {
                out.insert(k, es);
            }
            Some(ts) => {
                let top = std::mem::replace(ts, DSlot::one(DVal::List(Vec::new())));
                *ts = merge_stack(top, es);
            }
        }
    }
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
                return DSlot::one(DVal::Obj(merge_obj(t, e)));
            }
            (Some(DVal::Obj(t)), _) if t.is_resolved() => {
                // F6
                let Some(DVal::Obj(mut t)) = top.stack.into_iter().next() else {
                    unreachable!("F6 on an object");
                };
                t.flag = true;
                return DSlot::one(DVal::Obj(t));
            }
            _ => {}
        }
    }
    ex.stack.extend(top.stack);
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
