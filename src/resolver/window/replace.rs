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
//! Inside an object it is not one for the field that holds the object, and
//! inside a list nothing is, however deep (`a = [1]`, then `a = [${a}]`, or
//! `a = [{ b = 1, b = ${a.b} }]`): Lightbend reads the source there.

use std::collections::HashMap;

use super::build::consolidate;
use super::doc::{write, DConcat, DObj, DSlot, DSubst, DVal};
use super::env::{self, EnvValue};
use super::error::Error;
use super::key::path_key;
use crate::depth::MAX_VALUE_DEPTH;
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
/// what is missing. A source value that nests more than [`MAX_VALUE_DEPTH`]
/// levels is refused, as the resolver refuses one that a lookup gives.
pub(crate) fn replace(
    document: &DObj,
    mut source: DObj,
    env: Option<&HashMap<String, String>>,
    made_for: For,
) -> Result<DObj, Error> {
    clear_flags(&mut source);
    let mut r = Replace {
        source: &source,
        env,
        made_for,
        path: Vec::new(),
    };
    r.object(document, Earlier::default())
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
    /// The last one is an object, or may become one: a scalar or a list hides
    /// what is assigned before it.
    object: bool,
    /// The field is inside a list: nothing there is looked back to.
    in_list: bool,
}

impl Earlier {
    /// For the fields of an object assigned here.
    fn inside(self) -> Earlier {
        Earlier {
            any: self.object,
            ..self
        }
    }

    /// For the items of a list assigned here.
    fn in_list() -> Earlier {
        Earlier {
            in_list: true,
            ..Earlier::default()
        }
    }

    /// For the next assignment, `v` being this one's value.
    fn then(self, v: &DVal) -> Earlier {
        Earlier {
            any: true,
            object: may_be_an_object(v),
            ..self
        }
    }
}

/// `v` is an object, or may become one.
fn may_be_an_object(v: &DVal) -> bool {
    match v {
        DVal::Scalar { .. } | DVal::List(_) => false,
        DVal::Obj(_) | DVal::Subst(_) => true,
        // Judged by what the pieces join to (§1.3): a list makes it a list.
        DVal::Concat(c) => {
            !c.pieces.iter().any(|p| matches!(p, DVal::List(_)))
                && c.pieces.iter().any(may_be_an_object)
        }
    }
}

impl Replace<'_> {
    /// `o`, assigned where `earlier` is what came before.
    fn object(&mut self, o: &DObj, earlier: Earlier) -> Result<DObj, Error> {
        let mut out = DObj {
            flag: o.flag,
            ..DObj::default()
        };
        for (k, s) in &o.fields {
            self.path.push(k.clone());
            let mut earlier = earlier.inside();
            for v in &s.stack {
                // An assignment left out is none to look back to.
                let Some(v) = self.value(v, earlier)? else {
                    continue;
                };
                earlier = earlier.then(&v);
                let objects =
                    |s: &DSlot| matches!((&s.stack[..], &v), ([DVal::Obj(_)], DVal::Obj(_)));
                match out.fields.get_mut(k) {
                    Some(s) if self.made_for == For::Resolving && !objects(s) => s.stack.push(v),
                    _ => write(&mut out, k, DSlot::one(v)), // §2.2
                }
            }
            self.path.pop();
        }
        Ok(out)
    }

    /// `v`, assigned to the field at `path` alone or as a piece, replaced; or
    /// None when it is left out.
    fn value(&mut self, v: &DVal, earlier: Earlier) -> Result<Option<DVal>, Error> {
        Ok(Some(match v {
            DVal::Scalar { .. } => v.clone(),
            DVal::List(items) => DVal::List(self.each(items, Earlier::in_list())?),
            DVal::Obj(o) => DVal::Obj(self.object(o, earlier)?),
            DVal::Concat(c) => {
                let pieces = self.each(&c.pieces, earlier)?;
                if pieces.is_empty() {
                    return Ok(None);
                }
                if self.made_for == For::Keeping {
                    if let Some(v) = joined(&pieces, (c.line, c.col)) {
                        return Ok(Some(v));
                    }
                }
                DVal::Concat(DConcat {
                    pieces,
                    fpath: c.fpath.clone(),
                    line: c.line,
                    col: c.col,
                })
            }
            DVal::Subst(s) if earlier.any && !earlier.in_list && s.path.starts_with(&self.path) => {
                v.clone()
            }
            DVal::Subst(s) => return self.subst(s),
        }))
    }

    fn each(&mut self, vs: &[DVal], earlier: Earlier) -> Result<Vec<DVal>, Error> {
        vs.iter()
            .filter_map(|v| self.value(v, earlier).transpose())
            .collect()
    }

    fn subst(&self, s: &DSubst) -> Result<Option<DVal>, Error> {
        // §7.2: the full path, the path as written in an included file, the
        // environment.
        let mut found = find(self.source, &s.path);
        if found.is_none() && s.prefix_len > 0 {
            found = find(self.source, &s.path[s.prefix_len..]);
        }
        if let Some(v) = found {
            // A document resolved against its own result again and again
            // (`a = [${a}]`) would grow without end.
            if !within(v, MAX_VALUE_DEPTH) {
                return Err(Error::ValueTooDeep {
                    key: path_key(&s.path),
                    at: (s.line, s.col),
                });
            }
            return Ok(Some(v.clone()));
        }
        if let Some(v) = self
            .env
            .and_then(|e| env::lookup(e, &s.path, s.prefix_len, s.list_suffix))
        {
            let string = |s| DVal::scalar(ScalarValue::string(s), true);
            return Ok(Some(match v {
                EnvValue::String(s) => string(s),
                EnvValue::List(items) => DVal::List(items.into_iter().map(string).collect()),
            }));
        }
        if s.optional {
            return Ok(None);
        }
        Ok(Some(DVal::Subst(DSubst {
            undefined: self.made_for == For::Resolving,
            ..s.clone()
        })))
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

/// `v` nests at most `levels` levels of objects and lists.
fn within(v: &DVal, levels: usize) -> bool {
    let inside = |v| levels > 0 && within(v, levels - 1);
    match v {
        DVal::List(items) => levels > 0 && items.iter().all(inside),
        DVal::Obj(o) => levels > 0 && o.fields.values().all(|s| s.stack.iter().all(inside)),
        _ => true,
    }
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
