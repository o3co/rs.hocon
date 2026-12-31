//! Translation at the module's boundary: public values into a document tree
//! ([`from_hocon_map`]), the document tree into the resolver's values
//! ([`load`]), and the resolver's values (or a tree not resolved yet) into the
//! public value types ([`to_hocon_fields`], [`pending_view`]). A value kept unresolved becomes a
//! [`HoconValue::Placeholder`] holding its kept form ([`Kept`]), which the
//! getters walk.

use std::rc::Rc;

use indexmap::IndexMap;

use crate::value::{HoconValue, Kept, PlaceholderValue};

use super::doc::{ChainGuard, DConcat, DObj, DSlot, DSubst, DVal};
use super::key::path_key;
use super::objects::Obj;
use super::values::{Concat, Path, Slot, Subst, Val};

// ------------------------------------------------------------- load

/// The document tree as the resolver's values: every written value a new
/// instance (its identity is where it is written), every slot a document
/// slot at its full path.
pub(crate) fn load(root: &DObj) -> Rc<Obj> {
    load_obj(root, &[])
}

fn load_obj(d: &DObj, path: &[String]) -> Rc<Obj> {
    let mut fields = IndexMap::with_capacity(d.fields.len());
    for (k, s) in &d.fields {
        let mut p = path.to_vec();
        p.push(k.clone());
        let p: Path = p.into();
        // The document keeps a stack bottom first; the resolver top first.
        let stack: Vec<Val> = s.stack.iter().rev().map(|v| load_val(v, &p)).collect();
        fields.insert(k.clone(), Slot::new(Rc::new(stack), p, false));
    }
    Obj::plain(fields, d.flag)
}

fn load_val(v: &DVal, path: &Path) -> Val {
    match v {
        DVal::Scalar { value, quoted } => Val::scalar(value.clone(), *quoted),
        DVal::List(items) => Val::lst(items.iter().map(|i| load_val(i, path)).collect(), false),
        DVal::Obj(o) => Val::Obj(load_obj(o, path)),
        DVal::Subst(s) => Val::Subst(Rc::new(Subst {
            path: s.path.clone().into(),
            optional: s.optional,
            prefix_len: s.prefix_len,
            list_suffix: s.list_suffix,
            line: s.line,
            col: s.col,
            root: None,
        })),
        DVal::Concat(c) => Val::Concat(Rc::new(Concat {
            pieces: c.pieces.iter().map(|p| load_val(p, path)).collect(),
            fpath: c.fpath.clone().into(),
            line: c.line,
            col: c.col,
        })),
    }
}

// ------------------------------------------------------------- public values in

/// A resolved public object as a document tree (a resolved `Config` handed
/// to `with_fallback` / `resolve_with`, a `.properties` include). A string
/// counts as quoted, as in Lightbend's `fromAnyRef`.
pub(crate) fn from_hocon_map(m: &IndexMap<String, HoconValue>) -> DObj {
    object_at(m, &[])
}

/// The object `m` whose own path is `path`.
fn object_at(m: &IndexMap<String, HoconValue>, path: &[String]) -> DObj {
    let fields = m
        .iter()
        .map(|(k, v)| {
            let path = child(path, k);
            let slot = match v {
                HoconValue::Placeholder(p) => kept_stack(&p.kept, &path),
                _ => None,
            };
            let slot = slot.unwrap_or_else(|| DSlot::one(from_hocon(v, &path), 0));
            (k.clone(), slot)
        })
        .collect();
    DObj {
        fields,
        flag: false,
    }
}

fn child(path: &[String], k: &str) -> Vec<String> {
    let mut p = path.to_vec();
    p.push(k.to_string());
    p
}

/// A kept stack (top first) of the field at `path` as the document's (bottom
/// first), or None when a document cannot hold it: a merge kept inside another
/// value, or more self-references on top of each other than [`ChainGuard`]
/// allows. They are counted again because `path` starts at another root than
/// the one the values were written under.
fn kept_stack(kept: &[Kept], path: &[String]) -> Option<DSlot> {
    let stack: Option<Vec<DVal>> = kept.iter().rev().map(|k| from_kept(k, path)).collect();
    let stack = stack.filter(|s| !s.is_empty())?;
    let chain = stack.iter().map(|v| ChainGuard::nests(v, path)).sum();
    ChainGuard::check(chain, path, (0, 0)).ok()?;
    Some(DSlot { stack, chain })
}

fn from_kept(k: &Kept, path: &[String]) -> Option<DVal> {
    let list = |ks: &[Kept]| {
        ks.iter()
            .map(|k| from_kept(k, path))
            .collect::<Option<Vec<_>>>()
    };
    Some(match k {
        Kept::Scalar { value, quoted } => DVal::scalar(value.clone(), *quoted),
        Kept::List(items) => DVal::List(list(items)?),
        Kept::Obj { fields, flag } => DVal::Obj(DObj {
            fields: fields
                .iter()
                .map(|(k, st)| Some((k.clone(), kept_stack(st, &child(path, k))?)))
                .collect::<Option<_>>()?,
            flag: *flag,
        }),
        Kept::Subst {
            path,
            optional,
            prefix_len,
            list_suffix,
            at,
        } => DVal::Subst(DSubst {
            path: path.clone(),
            optional: *optional,
            prefix_len: *prefix_len,
            list_suffix: *list_suffix,
            line: at.0,
            col: at.1,
        }),
        Kept::Concat { pieces, at } => DVal::Concat(DConcat {
            pieces: list(pieces)?,
            fpath: path.to_vec(),
            line: at.0,
            col: at.1,
        }),
        Kept::Merge(_) => return None,
    })
}

fn from_hocon(v: &HoconValue, path: &[String]) -> DVal {
    match v {
        HoconValue::Object(m) => DVal::Obj(object_at(m, path)),
        HoconValue::Array(items) => DVal::List(items.iter().map(|v| from_hocon(v, path)).collect()),
        HoconValue::Scalar(s) => DVal::scalar(s.clone(), true),
        // Not the placeholder of a Config that keeps its own tree (that tree
        // is merged instead), but of one built from values (`get_config`).
        HoconValue::Placeholder(p) => match p.kept.as_slice() {
            [one] => from_kept(one, path),
            _ => None,
        }
        .unwrap_or_else(|| {
            // Not writable in a document: never defined, so resolving says so.
            DVal::Subst(DSubst {
                path: vec![p.path.clone()],
                optional: false,
                prefix_len: 0,
                list_suffix: false,
                line: 0,
                col: 0,
            })
        }),
    }
}

// ------------------------------------------------------------- key shape

/// The keys a tree defines, for `resolve_with` (E12 decision 9), as py.hocon
/// and ts.hocon read them: a key whose top assignment is an object is walked
/// into; any other key (`None`) keeps its whole resolved value.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeyShape(pub(crate) IndexMap<String, Option<KeyShape>>);

pub(crate) fn key_shape(o: &DObj) -> KeyShape {
    KeyShape(
        o.fields
            .iter()
            .map(|(k, s)| {
                // The document keeps a stack bottom first.
                let shape = match s.stack.last() {
                    Some(DVal::Obj(top)) => Some(key_shape(top)),
                    _ => None,
                };
                (k.clone(), shape)
            })
            .collect(),
    )
}

// ------------------------------------------------------------- results

/// A placeholder for `kept` (a stack, top first).
fn placeholder(kept: Vec<Kept>) -> PlaceholderValue {
    let (path, optional) = match kept.as_slice() {
        [Kept::Subst { path, optional, .. }] => (path_key(path), *optional),
        [Kept::Concat { .. }] => ("<concat>".to_string(), false),
        _ => ("<merge>".to_string(), false),
    };
    PlaceholderValue {
        path,
        optional,
        kept,
    }
}

/// A resolved object's fields as public values. Under `allow_unresolved` a
/// field may keep several entries, or an unresolved value: a placeholder.
pub(crate) fn to_hocon_fields(o: &Rc<Obj>) -> IndexMap<String, HoconValue> {
    o.fields()
        .iter()
        .map(|(k, s)| {
            let v = if s.stack.len() == 1 {
                to_hocon(&s.stack[0])
            } else {
                HoconValue::Placeholder(placeholder(s.stack.iter().map(kept).collect()))
            };
            (k.clone(), v)
        })
        .collect()
}

fn to_hocon(v: &Val) -> HoconValue {
    match v {
        Val::Scalar(s) => HoconValue::Scalar(s.value.clone()),
        Val::Lst(l) => HoconValue::Array(l.items.iter().map(to_hocon).collect()),
        Val::Obj(o) => HoconValue::Object(to_hocon_fields(o)),
        _ => HoconValue::Placeholder(placeholder(vec![kept(v)])),
    }
}

/// A value's kept form, entry by entry (xx.hocon model corpora "keptForm").
fn kept(v: &Val) -> Kept {
    match v {
        Val::Scalar(s) => Kept::Scalar {
            value: s.value.clone(),
            quoted: s.quoted,
        },
        Val::Lst(l) => Kept::List(l.items.iter().map(kept).collect()),
        Val::Obj(o) => Kept::Obj {
            fields: o
                .fields()
                .iter()
                .map(|(k, s)| (k.clone(), s.stack.iter().map(kept).collect()))
                .collect(),
            flag: o.flag(),
        },
        Val::Subst(s) => Kept::Subst {
            path: s.path.to_vec(),
            optional: s.optional,
            prefix_len: s.prefix_len,
            list_suffix: s.list_suffix,
            at: (s.line, s.col),
        },
        Val::Concat(c) => Kept::Concat {
            pieces: c.pieces.iter().map(kept).collect(),
            at: (c.line, c.col),
        },
        Val::Partial(p) => Kept::Merge(p.stack.iter().map(kept).collect()),
        Val::Unresolved(u) => {
            if let Some(st) = &u.stack {
                Kept::Merge(st.iter().map(kept).collect())
            } else if let Some(ps) = &u.pieces {
                Kept::Concat {
                    pieces: ps.iter().map(kept).collect(),
                    at: match &u.value {
                        Some(Val::Concat(c)) => (c.line, c.col),
                        _ => (0, 0),
                    },
                }
            } else {
                kept(
                    u.value
                        .as_ref()
                        .expect("an unresolved value keeps something"),
                )
            }
        }
    }
}

// ------------------------------------------------------------- not resolved yet

/// A tree not resolved yet as public values: an object with a single
/// assignment is walked into, a resolved value is converted, and anything
/// else (a substitution, a concatenation, a field with several assignments,
/// a list holding a substitution) is a placeholder.
pub(crate) fn pending_view(o: &DObj) -> IndexMap<String, HoconValue> {
    o.fields
        .iter()
        .map(|(k, s)| {
            let v = match s.stack.as_slice() {
                [DVal::Obj(inner)] => HoconValue::Object(pending_view(inner)),
                // A single list keeps its structure: only its unresolved
                // items are placeholders.
                [one @ DVal::List(_)] => doc_to_hocon(one),
                [one] if one.is_resolved() => doc_to_hocon(one),
                st => HoconValue::Placeholder(placeholder(st.iter().rev().map(doc_kept).collect())),
            };
            (k.clone(), v)
        })
        .collect()
}

fn doc_to_hocon(v: &DVal) -> HoconValue {
    match v {
        DVal::Scalar { value, .. } => HoconValue::Scalar(value.clone()),
        DVal::List(items) => HoconValue::Array(items.iter().map(doc_to_hocon).collect()),
        DVal::Obj(o) => HoconValue::Object(pending_view(o)),
        _ => HoconValue::Placeholder(placeholder(vec![doc_kept(v)])),
    }
}

fn doc_kept(v: &DVal) -> Kept {
    match v {
        DVal::Scalar { value, quoted } => Kept::Scalar {
            value: value.clone(),
            quoted: *quoted,
        },
        DVal::List(items) => Kept::List(items.iter().map(doc_kept).collect()),
        DVal::Obj(o) => Kept::Obj {
            fields: o
                .fields
                .iter()
                .map(|(k, s)| (k.clone(), s.stack.iter().rev().map(doc_kept).collect()))
                .collect(),
            flag: o.flag,
        },
        DVal::Subst(s) => Kept::Subst {
            path: s.path.clone(),
            optional: s.optional,
            prefix_len: s.prefix_len,
            list_suffix: s.list_suffix,
            at: (s.line, s.col),
        },
        DVal::Concat(c) => Kept::Concat {
            pieces: c.pieces.iter().map(doc_kept).collect(),
            at: (c.line, c.col),
        },
    }
}

// ------------------------------------------------------------- test support

/// The kept form of a resolve result in the model corpora's encoding
/// (README "keptForm"): a field keeping several entries is `$stack`, a merge
/// stack kept as a value of its own `$merge`, a substitution kept unresolved
/// `$subst`, a kept concatenation `$concat`; a key starting with `$` gets one
/// more. JSON text, keys in order.
#[cfg(feature = "test-support")]
pub(crate) fn kept_form_json(v: &Val) -> String {
    let mut out = String::new();
    write_kept(v, &mut out);
    out
}

#[cfg(feature = "test-support")]
fn write_kept(v: &Val, out: &mut String) {
    use crate::value::ScalarType;
    let list = |vs: &[Val], out: &mut String| {
        out.push('[');
        for (i, x) in vs.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_kept(x, out);
        }
        out.push(']');
    };
    let tagged = |tag: &str, vs: &[Val], out: &mut String| {
        out.push_str(&format!("{{{}:", json_str(tag)));
        list(vs, out);
        out.push('}');
    };
    match v {
        Val::Scalar(s) => match s.value.value_type {
            ScalarType::String => out.push_str(&json_str(&s.value.raw)),
            ScalarType::Null => out.push_str("null"),
            _ => out.push_str(&s.value.raw),
        },
        Val::Lst(l) => list(&l.items, out),
        Val::Obj(o) => {
            out.push('{');
            for (i, (k, s)) in o.fields().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let key = if k.starts_with('$') {
                    format!("${k}")
                } else {
                    k.clone()
                };
                out.push_str(&json_str(&key));
                out.push(':');
                if s.stack.len() == 1 {
                    write_kept(&s.stack[0], out);
                } else {
                    tagged("$stack", &s.stack, out);
                }
            }
            out.push('}');
        }
        Val::Partial(p) => tagged("$merge", &p.stack, out),
        Val::Subst(s) => {
            let text = format!(
                "${{{}{}}}",
                if s.optional { "?" } else { "" },
                s.path.join(".")
            );
            out.push_str(&format!("{{\"$subst\":{}}}", json_str(&text)));
        }
        Val::Unresolved(u) => {
            if let Some(st) = &u.stack {
                tagged("$merge", st, out)
            } else if let Some(ps) = &u.pieces {
                tagged("$concat", ps, out)
            } else {
                write_kept(u.value.as_ref().expect("kept"), out)
            }
        }
        Val::Concat(c) => tagged("$concat", &c.pieces, out),
    }
}

#[cfg(feature = "test-support")]
fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The written-out weight of a resolve result (resolution-model §10.3, the
/// model's `_written_weight`): a scalar 1 + ⌊UTF-8 bytes / 16⌋, a list or an
/// object 1 + its parts (an object every entry of every field), a kept merge
/// 1 + its entries, a kept concatenation 1 + its pieces, anything else 1. A
/// §5.5 result weighs what its base weighs. A part met in several places
/// counts once per place.
#[cfg(feature = "test-support")]
pub(crate) fn written_weight(v: &Val) -> i64 {
    fn unwrap(v: &Val) -> Val {
        match v {
            Val::Obj(o) => {
                let mut o = o.clone();
                while let Some(b) = o.substituted_base() {
                    o = b.clone();
                }
                Val::Obj(o)
            }
            other => other.clone(),
        }
    }
    let mut total = 0i64;
    let mut todo = vec![unwrap(v)];
    while let Some(v) = todo.pop() {
        total += match &v {
            Val::Scalar(s) => 1 + (s.value.raw.len() / 16) as i64,
            _ => 1,
        };
        match &v {
            Val::Lst(l) => todo.extend(l.items.iter().map(unwrap)),
            Val::Obj(o) => {
                for s in o.fields().values() {
                    todo.extend(s.stack.iter().map(unwrap));
                }
            }
            Val::Unresolved(u) => {
                if let Some(st) = &u.stack {
                    todo.extend(st.iter().map(unwrap));
                } else if let Some(ps) = &u.pieces {
                    todo.extend(ps.iter().map(unwrap));
                }
            }
            _ => {}
        }
    }
    total
}
