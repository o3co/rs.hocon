//! AST → document tree, every assignment kept on its key's stack
//! (xx.hocon `docs/resolution-model.md` §1.4, §2.2, §2.3, §7.1).
//!
//! Nothing here resolves a substitution. The only joins are the parse-time
//! consolidation of §1.4: adjacent pieces that are neither a substitution
//! nor a concatenation.

use crate::parser::{AstField, AstNode};
use crate::resolver::include_loader::{self, Source};
use crate::resolver::types::InternalResolveOptions;

use super::convert::from_hocon_map;
use super::doc::{relativize, write, ChainGuard, DConcat, DObj, DSlot, DSubst, DVal};
use super::error::Error;

/// Builds one document's tree. An included file is built on its own, from
/// its own root, with its own options.
pub(crate) struct Builder<'a> {
    opts: &'a InternalResolveOptions,
}

impl<'a> Builder<'a> {
    pub(crate) fn new(opts: &'a InternalResolveOptions) -> Self {
        Builder { opts }
    }

    /// The root object of a document.
    pub(crate) fn build(&self, ast: AstNode) -> Result<DObj, Error> {
        match ast {
            AstNode::Object { fields, .. } => self.body(fields, &[], 0),
            _ => Err(Error::RootNotObject),
        }
    }

    /// `depth` counts the lists the parser is inside; the value of a `+=`
    /// counts as one (§2.3, Lightbend ConfigParser.java:275 `arrayCount`).
    fn body(&self, fields: Vec<AstField>, path: &[String], depth: usize) -> Result<DObj, Error> {
        let mut obj = DObj::default();
        for field in fields {
            self.apply_field(&mut obj, field, path, depth)?;
        }
        Ok(obj)
    }

    fn apply_field(
        &self,
        obj: &mut DObj,
        field: AstField,
        path: &[String],
        depth: usize,
    ) -> Result<(), Error> {
        if field.key.is_empty() {
            return self.include(obj, field.value, path, depth);
        }
        let at = (field.pos.line, field.pos.col);
        let mut full = path.to_vec();
        full.extend(field.key.iter().cloned());
        let v = if field.append {
            if depth > 0 {
                // §2.3 [LB ConfigParser.java:262-276]
                return Err(Error::AppendInList { at });
            }
            // §2.2: `k += v` is `k = ${?k} [v]`, with k's full path in this file.
            let item = self.value(field.value, &full, depth + 1)?;
            DVal::Concat(DConcat {
                pieces: vec![
                    DVal::Subst(DSubst {
                        path: full.clone(),
                        optional: true,
                        prefix_len: 0,
                        list_suffix: false,
                        line: at.0,
                        col: at.1,
                    }),
                    DVal::List(vec![item]),
                ],
                fpath: full.clone(),
                line: at.0,
                col: at.1,
            })
        } else {
            self.value(field.value, &full, depth)?
        };
        // §2.2: `a.b.c = v` is `a = {b: {c: v}}`, written with `fallback`.
        let keys = &field.key;
        let mut v = v;
        let mut chain = ChainGuard::nests(&v, &full);
        for j in (1..keys.len()).rev() {
            let mut o = DObj::default();
            o.fields.insert(keys[j].clone(), DSlot::one(v, chain));
            v = DVal::Obj(o);
            chain = ChainGuard::nests(&v, &full[..path.len() + j]);
        }
        write(obj, &keys[0], DSlot::one(v, chain), path, at)?;
        Ok(())
    }

    fn include(
        &self,
        obj: &mut DObj,
        node: AstNode,
        path: &[String],
        depth: usize,
    ) -> Result<(), Error> {
        let (sources, pos) = match node {
            AstNode::Include {
                path: include_path,
                required,
                is_file,
                pos,
            } => (
                include_loader::load_include_sources(
                    &include_path,
                    required,
                    is_file,
                    pos.line,
                    pos.col,
                    self.opts,
                )?,
                pos,
            ),
            #[cfg(feature = "include-package")]
            AstNode::PackageInclude {
                identifier,
                file,
                required,
                pos,
                ..
            } => (
                vec![include_loader::load_package_source(
                    &identifier,
                    &file,
                    required,
                    pos.line,
                    pos.col,
                    self.opts,
                )?],
                pos,
            ),
            _ => return Ok(()),
        };
        let at = (pos.line, pos.col);
        // The sources of one include merge in order, a later one on top.
        let mut included = DObj::default();
        for src in sources {
            let tree = match src {
                Source::Ast(ast, child_opts) => Builder::new(&child_opts).build(ast)?,
                Source::Properties(fields) => from_hocon_map(&fields),
            };
            for (k, s) in tree.fields {
                write(&mut included, &k, s, &[], at)?;
            }
        }
        if depth > 0 && !included.is_resolved() {
            // §2.3 [LB ConfigParser.java:211-214]
            return Err(Error::IncludeInList { at });
        }
        if !path.is_empty() {
            relativize(&mut included, path);
        }
        // §2.2 include: each key of the included root, in its order, on top
        // of the including object's stack for that key.
        for (k, s) in included.fields {
            write(obj, &k, s, path, at)?;
        }
        Ok(())
    }

    fn value(&self, ast: AstNode, path: &[String], depth: usize) -> Result<DVal, Error> {
        Ok(match ast {
            // A parser-inserted separator is unquoted whitespace (§1.3 rule 3).
            AstNode::Scalar {
                value, separator, ..
            } => DVal::scalar(value, !separator),
            AstNode::Array { items, .. } => DVal::List(
                items
                    .into_iter()
                    .map(|i| self.value(i, path, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            AstNode::Object { fields, .. } => DVal::Obj(self.body(fields, path, depth)?),
            AstNode::Substitution {
                segments,
                optional,
                list_suffix,
                pos,
                ..
            } => DVal::Subst(DSubst {
                path: segments.into_iter().map(|s| s.text).collect(),
                optional,
                prefix_len: 0,
                list_suffix,
                line: pos.line,
                col: pos.col,
            }),
            AstNode::Concat { nodes, pos } => {
                return self.concat(nodes, path, depth, (pos.line, pos.col))
            }
            AstNode::Include { pos, .. } => {
                return Err(Error::IncludeAsValue {
                    at: (pos.line, pos.col),
                })
            }
            #[cfg(feature = "include-package")]
            AstNode::PackageInclude { pos, .. } => {
                return Err(Error::IncludeAsValue {
                    at: (pos.line, pos.col),
                })
            }
        })
    }

    /// §1.4: whitespace between two pieces is kept only when neither
    /// neighbour is an object or a list; adjacent pieces that are neither a
    /// substitution nor a concatenation are joined now.
    fn concat(
        &self,
        nodes: Vec<AstNode>,
        path: &[String],
        depth: usize,
        at: (usize, usize),
    ) -> Result<DVal, Error> {
        let mut pieces: Vec<DVal> = Vec::with_capacity(nodes.len());
        let mut nodes = nodes.into_iter().peekable();
        while let Some(node) = nodes.next() {
            if let AstNode::Scalar {
                separator: true, ..
            } = node
            {
                let after_container = matches!(pieces.last(), Some(DVal::Obj(_) | DVal::List(_)));
                let before_container = matches!(
                    nodes.peek(),
                    Some(AstNode::Object { .. } | AstNode::Array { .. })
                );
                if after_container || before_container {
                    continue;
                }
            }
            pieces.push(self.value(node, path, depth)?);
        }
        if pieces.len() == 1 {
            return Ok(pieces.pop().expect("one piece"));
        }
        let mut joined = consolidate(pieces, path, at)?;
        if joined.len() == 1 {
            return Ok(joined.pop().expect("one piece"));
        }
        Ok(DVal::Concat(DConcat {
            pieces: joined,
            fpath: path.to_vec(),
            line: at.0,
            col: at.1,
        }))
    }
}

/// §1.3 at parse time (§1.4): join left to right; a substitution, or an object
/// that cannot be converted to a list yet (`index_key_undecided`), stays a
/// piece of its own.
fn consolidate(pieces: Vec<DVal>, path: &[String], at: (usize, usize)) -> Result<Vec<DVal>, Error> {
    let mut out: Vec<DVal> = Vec::with_capacity(pieces.len());
    for p in pieces {
        let flat = match p {
            DVal::Concat(c) => c.pieces,
            other => vec![other],
        };
        for q in flat {
            if out.is_empty() {
                out.push(q);
            } else {
                join(&mut out, q, path, at)?;
            }
        }
    }
    Ok(out)
}

fn join(
    out: &mut Vec<DVal>,
    right: DVal,
    path: &[String],
    at: (usize, usize),
) -> Result<(), Error> {
    let mismatch = |l: &DVal, r: &DVal| Error::ConcatType {
        left: l.type_name(),
        right: r.type_name(),
        at,
    };
    let left_kind = Kind::of(out.last().expect("a built piece"));
    let right_kind = Kind::of(&right);
    if left_kind == Kind::Pending || right_kind == Kind::Pending {
        out.push(right);
        return Ok(());
    }
    // Rule 0: an object next to a list is first converted to a list, a
    // substitution in it becoming an item: each join converts on its own, so
    // the next object does not merge into this one. The object after one that
    // has to wait (`index_key_undecided`) is kept apart as well.
    let mut right = right;
    match (left_kind, right_kind) {
        (Kind::Obj, Kind::List) => {
            let left = out.last_mut().expect("a built piece");
            let DVal::Obj(o) = &*left else { unreachable!() };
            if index_key_undecided(o) {
                out.push(right);
                return Ok(());
            }
            *left = numeric_obj_to_list(o).ok_or_else(|| mismatch(left, &right))?;
        }
        (Kind::List, Kind::Obj) => {
            let DVal::Obj(o) = &right else { unreachable!() };
            if index_key_undecided(o) {
                out.push(right);
                return Ok(());
            }
            let left = out.last().expect("a built piece");
            right = numeric_obj_to_list(o).ok_or_else(|| mismatch(left, &right))?;
        }
        (Kind::Obj, Kind::Obj) if out.len() > 1 => {
            let below = &out[out.len() - 2];
            if matches!(below, DVal::List(_) | DVal::Obj(_)) {
                // `left` waits to be converted: `right` will meet a list too.
                let DVal::Obj(o) = &right else { unreachable!() };
                if !index_key_undecided(o) {
                    right = numeric_obj_to_list(o).ok_or_else(|| mismatch(below, &right))?;
                }
                out.push(right);
                return Ok(());
            }
        }
        _ => {}
    }
    let left = out.last_mut().expect("a built piece");
    match (left, right) {
        (DVal::Obj(l), DVal::Obj(r)) => {
            // Rule 1: the right piece on top (§2.1 at parse time).
            if r.flag {
                *l = r;
            } else {
                for (k, s) in r.fields {
                    write(l, &k, s, path, at)?;
                }
            }
            Ok(())
        }
        (DVal::List(l), DVal::List(r)) => {
            l.extend(r);
            Ok(())
        }
        (DVal::List(_) | DVal::Obj(_), r) if r.is_whitespace_string() => Ok(()),
        (DVal::Scalar { value: l, quoted }, DVal::Scalar { value: r, .. }) => {
            // Rule 4: both rendered to strings and joined.
            let mut raw = std::mem::take(&mut l.raw);
            raw.push_str(&r.raw);
            *l = crate::value::ScalarValue::string(raw);
            *quoted = true;
            Ok(())
        }
        (l, r) => Err(mismatch(l, &r)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pending,
    Obj,
    List,
    Scalar,
}

impl Kind {
    fn of(v: &DVal) -> Kind {
        match v {
            DVal::Subst(_) | DVal::Concat(_) => Kind::Pending,
            DVal::Obj(_) => Kind::Obj,
            DVal::List(_) => Kind::List,
            DVal::Scalar { .. } => Kind::Scalar,
        }
    }
}

/// True for an object that cannot become a list while parsing: an index key was
/// assigned more than once and what is below still counts
/// (`{0 = 1, 0 = ${?x}}`). A list item holds one value, so the join waits until
/// the key is resolved.
fn index_key_undecided(o: &DObj) -> bool {
    o.fields
        .iter()
        .any(|(k, s)| s.stack.len() > 1 && crate::numeric_array::parse_eligible_key(k).is_some())
}

/// S15.3–S15.5 for an object at parse time whose index keys hold one value each.
fn numeric_obj_to_list(o: &DObj) -> Option<DVal> {
    let mut eligible: Vec<(i32, DVal)> = o
        .fields
        .iter()
        .filter_map(|(k, s)| {
            crate::numeric_array::parse_eligible_key(k).map(|n| (n, s.stack[0].clone()))
        })
        .collect();
    if eligible.is_empty() {
        return None;
    }
    eligible.sort_by_key(|(n, _)| *n);
    Some(DVal::List(eligible.into_iter().map(|(_, v)| v).collect()))
}
