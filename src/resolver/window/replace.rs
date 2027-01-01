//! `resolve_with` (xx.hocon `docs/resolution-model.md` §8.4): the
//! substitutions of a document replaced by the values of a source.
//!
//! [`replace`] copies a document with the source's value (or the
//! environment's) in the place of each substitution. What comes out is a
//! document of its own, which [`super::resolve`] resolves as any other; the
//! source is no part of it, so none of its keys can reach the result.
//!
//! One kind of substitution is not replaced: a look-back (`a = [1]`, then
//! `a = ${a} [2]` or `a += 2`) reads the document's own earlier assignments
//! of the field. A substitution is one when it is assigned to a field, alone
//! or in a concatenation; its path is that field or inside it; and something
//! assigned earlier may define the field (`x = ${o}`, then `x.a += 2`, too).
//! Inside an object or a list (`a = [1]`, then `a = [${a}]`) it is not:
//! Lightbend reads the source there.

use std::collections::HashMap;

use super::build::consolidate;
use super::doc::{write, DConcat, DObj, DSlot, DSubst, DVal};
use super::env::{self, EnvValue};
use crate::value::ScalarValue;

/// What the document is made for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum For {
    /// To be resolved now. A required substitution that nothing defines is
    /// marked so, for the resolve not to look it up in the document.
    Resolving,
    /// To be kept as what this resolve left (`allow_unresolved`), for a later
    /// one. Such a substitution stays as written, and the values are written
    /// and joined as a parse writes and joins them.
    Keeping,
}

/// `document` with its substitutions replaced from `source` (a resolved
/// tree), then from `env` (None: no environment lookup). An optional
/// substitution that neither defines is left out, as §1.3 and §3 leave out
/// what is missing.
pub(crate) fn replace(
    document: &DObj,
    mut source: DObj,
    env: Option<&HashMap<String, String>>,
    made_for: For,
) -> DObj {
    clear_flags(&mut source);
    let mut r = Replace {
        source: &source,
        env,
        made_for,
        path: Vec::new(),
    };
    r.object(document, false)
}

struct Replace<'a> {
    source: &'a DObj,
    env: Option<&'a HashMap<String, String>>,
    made_for: For,
    /// The field the walk is in.
    path: Vec<String>,
}

/// What is assigned to a field before the assignment the walk is in.
#[derive(Clone, Copy, Default)]
struct Earlier {
    any: bool,
    /// Something that is an object, or may become one.
    object: bool,
}

fn may_be_an_object(v: &DVal) -> bool {
    !matches!(v, DVal::Scalar { .. } | DVal::List(_))
}

impl Replace<'_> {
    /// `open`: something assigned earlier may define keys of this object.
    fn object(&mut self, o: &DObj, open: bool) -> DObj {
        let mut out = DObj {
            flag: o.flag,
            ..DObj::default()
        };
        for (k, s) in &o.fields {
            self.path.push(k.clone());
            for v in &s.stack {
                // An assignment left out is none to look back to.
                let earlier = match out.fields.get(k) {
                    None => Earlier {
                        any: open,
                        object: open,
                    },
                    Some(s) => Earlier {
                        any: true,
                        object: s.stack.iter().any(may_be_an_object),
                    },
                };
                let Some(v) = self.value(v, earlier) else {
                    continue;
                };
                let objects =
                    |s: &DSlot| matches!((&s.stack[..], &v), ([DVal::Obj(_)], DVal::Obj(_)));
                match out.fields.get_mut(k) {
                    Some(s) if self.made_for == For::Resolving && !objects(s) => s.stack.push(v),
                    _ => write(&mut out, k, DSlot::one(v)), // §2.2
                }
            }
            self.path.pop();
        }
        out
    }

    /// `v`, assigned to the field at `path` alone or as a piece, replaced; or
    /// None when it is left out.
    fn value(&mut self, v: &DVal, earlier: Earlier) -> Option<DVal> {
        Some(match v {
            DVal::Scalar { .. } => v.clone(),
            DVal::List(items) => DVal::List(
                items
                    .iter()
                    .filter_map(|i| self.value(i, Earlier::default()))
                    .collect(),
            ),
            DVal::Obj(o) => DVal::Obj(self.object(o, earlier.object)),
            DVal::Concat(c) => {
                let pieces = c.pieces.iter();
                let pieces: Vec<DVal> = pieces.filter_map(|p| self.value(p, earlier)).collect();
                if pieces.is_empty() {
                    return None;
                }
                if self.made_for == For::Keeping {
                    if let Some(v) = joined(&pieces, (c.line, c.col)) {
                        return Some(v);
                    }
                }
                DVal::Concat(DConcat {
                    pieces,
                    fpath: c.fpath.clone(),
                    line: c.line,
                    col: c.col,
                })
            }
            DVal::Subst(s) if earlier.any && s.path.starts_with(&self.path) => v.clone(),
            DVal::Subst(s) => return self.subst(s),
        })
    }

    fn subst(&self, s: &DSubst) -> Option<DVal> {
        // §7.2: the full path, the path as written in an included file, the
        // environment.
        let mut found = find(self.source, &s.path);
        if found.is_none() && s.prefix_len > 0 {
            found = find(self.source, &s.path[s.prefix_len..]);
        }
        if let Some(v) = found {
            return Some(v.clone());
        }
        if let Some(v) = self
            .env
            .and_then(|e| env::lookup(e, &s.path, s.prefix_len, s.list_suffix))
        {
            let string = |s| DVal::scalar(ScalarValue::string(s), true);
            return Some(match v {
                EnvValue::String(s) => string(s),
                EnvValue::List(items) => DVal::List(items.into_iter().map(string).collect()),
            });
        }
        if s.optional {
            return None;
        }
        Some(DVal::Subst(DSubst {
            undefined: self.made_for == For::Resolving,
            ..s.clone()
        }))
    }
}

/// The value `pieces` join to (§1.4), or None: a piece is still a
/// substitution, or the pieces do not join, an error for the resolve to raise
/// if it gets there.
fn joined(pieces: &[DVal], at: (usize, usize)) -> Option<DVal> {
    if pieces.iter().any(|p| matches!(p, DVal::Subst(_))) {
        return None;
    }
    let mut joined = consolidate(pieces.to_vec(), at).ok()?;
    joined.pop().filter(|_| joined.is_empty())
}

/// §5.5: a value reached through a substitution ignores no fallbacks, nor do
/// the objects inside it.
fn clear_flags(o: &mut DObj) {
    o.flag = false;
    for s in o.fields.values_mut() {
        if let [DVal::Obj(inner)] = s.stack.as_mut_slice() {
            clear_flags(inner);
        }
    }
}

/// The value at `path` in a resolved document (one assignment per key).
fn find<'a>(o: &'a DObj, path: &[String]) -> Option<&'a DVal> {
    let (last, parents) = path.split_last()?;
    let mut o = o;
    for k in parents {
        match o.fields.get(k)?.stack.as_slice() {
            [DVal::Obj(inner)] => o = inner,
            _ => return None,
        }
    }
    o.fields.get(last)?.stack.last()
}
