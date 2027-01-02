//! What one resolve may build (xx.hocon `docs/resolution-model.md`): the
//! limits after a cycle break (§10.3, [o3co] §11 J6, E24) and the size of a
//! value (§10.4, [o3co] §11 J11, E25).
//!
//! A **cycle break**, a re-entry caught by an optional substitution's frame
//! (§6.3, E23 rule 1) other than a self re-entry, arms the limits. They stay
//! armed until the outermost active substitution frame finishes: that is the
//! break's region. While armed, a resolve may start at most [`LOOKUP_LIMIT`]
//! lookups and build at most [`WEIGHT_PER_VALUE`] × V weight units, V being
//! the number of values in the documents resolved together. Past either limit
//! the resolve fails with [`Error::Limit`], which no optional substitution
//! catches.
//!
//! The **size of a value** is limited with or without a cycle break.
//! Substitutions may add at most [`SIZE_ALLOWANCE`] weight units to what the
//! document itself weighs. That is checked on the result, whose shared parts
//! are written out once per place, and, with V² / 8 more, on the sum of what
//! concatenations and kept merge stacks build on the way. Past either the
//! resolve fails with [`Error::TooLarge`].
//!
//! The resolver tells [`Limits`] where it is (a frame starts or finishes, a
//! break is caught, pieces are joined or kept, a lookup finishes with a value,
//! the result is there); everything about counting and weighing is here.

use std::collections::HashMap;
use std::rc::Rc;

use super::doc::{DObj, DVal};
use super::error::Error;
use super::key::path_key;
use super::objects::{is_whitespace_string, Obj};
use super::values::{Concat, Path, Subst, Val};

/// L: lookups started while armed, per resolve.
pub(crate) const LOOKUP_LIMIT: u64 = 100_000;
/// B = `WEIGHT_PER_VALUE` × V weight units built while armed, per resolve (no
/// cap).
pub(crate) const WEIGHT_PER_VALUE: u64 = 10_000;
/// W: weight units substitutions may add to the document's own size (§10.4).
pub(crate) const SIZE_ALLOWANCE: u64 = 5_000_000;

/// What the caller wrote, counted before it is resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Written {
    /// V: the values of a document as §1.4 and §2 build it. A scalar, a
    /// substitution, a list and an object count 1 each; a list adds its items,
    /// an object every entry of every key's stack (keys count nothing); a
    /// concatenation counts only its pieces.
    pub values: u64,
    /// D: the same count, each value with its own weight and each key with its
    /// text (§10.4).
    pub size: u64,
}

impl Written {
    pub(crate) fn count(root: &DObj) -> Written {
        fn object<'a>(o: &'a DObj, w: &mut Written, todo: &mut Vec<&'a DVal>) {
            for (k, slot) in &o.fields {
                w.size += text_weight(k);
                todo.extend(&slot.stack);
            }
        }
        let mut w = Written { values: 1, size: 1 };
        let mut todo = Vec::new();
        object(root, &mut w, &mut todo);
        while let Some(v) = todo.pop() {
            match v {
                DVal::Concat(c) => {
                    todo.extend(&c.pieces);
                    continue;
                }
                DVal::List(items) => todo.extend(items),
                DVal::Obj(o) => object(o, &mut w, &mut todo),
                DVal::Scalar { value, .. } => w.size += text_weight(&value.raw),
                DVal::Subst(_) => {}
            }
            w.values += 1;
            w.size += 1;
        }
        w
    }

    /// For `resolve_with`: the receiver and the source, both written by the
    /// caller.
    pub(crate) fn and(self, other: Written) -> Written {
        Written {
            values: self.values + other.values,
            size: self.size + other.size,
        }
    }
}

/// 1 per 16 UTF-8 bytes.
fn text_weight(text: &str) -> u64 {
    (text.len() / 16) as u64
}

/// 1, plus 1 per 16 UTF-8 bytes of a scalar's text (a number, a boolean or
/// null as written in the source). A list or an object weighs 1; keys nothing.
fn own_weight(v: &Val) -> u64 {
    match v {
        Val::Scalar(s) => 1 + text_weight(&s.value.raw),
        _ => 1,
    }
}

/// What a join of `pieces` builds: a scalar's own weight, 1 plus the number of
/// items of a list, 1 for an object. Whitespace that §1.3 rule 3 drops (after
/// a list or an object) counts nothing.
fn join_weight(pieces: &[Val]) -> u64 {
    let mut w = 0;
    let mut after_container = false;
    for v in pieces {
        if after_container && is_whitespace_string(v) {
            continue;
        }
        w += match v {
            Val::Lst(l) => 1 + l.items.len() as u64,
            _ => own_weight(v),
        };
        after_container = v.is_lst() || v.is_obj();
    }
    w
}

/// Written-out weights, kept per value instance.
///
/// A list or an object weighs its own weight and that of everything it holds
/// (an object every entry of every field), a part met in several places once
/// per place; a value kept unresolved (§8.2) 1 and each piece or entry it
/// keeps; a §5.5 result met directly what its base weighs. A weight is not
/// counted past `cap`. With `keys`, each key adds its text: the size of §10.4.
pub(crate) struct Weigher {
    cap: u64,
    keys: bool,
    /// By instance, each held so that its address stays its own.
    known: HashMap<usize, (u64, Val)>,
}

/// A value being weighed: what it holds that is still to be added.
struct Open {
    v: Val,
    w: u64,
    parts: std::vec::IntoIter<Val>,
}

impl Weigher {
    pub(crate) fn new(cap: u64) -> Weigher {
        Weigher {
            cap,
            keys: false,
            known: HashMap::new(),
        }
    }

    pub(crate) fn of_size(cap: u64) -> Weigher {
        Weigher {
            keys: true,
            ..Weigher::new(cap)
        }
    }

    /// What `v` adds to the weight of its parts.
    fn own(&self, v: &Val) -> u64 {
        match v {
            Val::Obj(o) if self.keys => 1 + o.fields().keys().map(|k| text_weight(k)).sum::<u64>(),
            _ => own_weight(v),
        }
    }

    /// Without recursion: a value nests as deep as its document's chains.
    pub(crate) fn weigh(&mut self, v: &Val) -> u64 {
        let mut open: Vec<Open> = Vec::new();
        let mut next = Some(base_of(v));
        loop {
            // The weight of `next` if it is known at once, else open it.
            let mut done = None;
            if let Some(v) = next.take() {
                match &v {
                    Val::Scalar(_) => done = Some(own_weight(&v)),
                    _ => match self.known.get(&v.id()) {
                        Some((w, _)) => done = Some(*w),
                        None => open.push(Open {
                            w: self.own(&v),
                            parts: parts(&v).into_iter(),
                            v,
                        }),
                    },
                }
            }
            if let Some(w) = done {
                match open.last_mut() {
                    Some(o) => o.w += w,
                    None => return w,
                }
            }
            let o = open.last_mut().expect("a value being weighed");
            if o.w < self.cap {
                if let Some(p) = o.parts.next() {
                    next = Some(base_of(&p));
                    continue;
                }
            }
            let o = open.pop().expect("a value being weighed");
            let w = o.w.min(self.cap);
            self.known.insert(o.v.id(), (w, o.v));
            match open.last_mut() {
                Some(outer) => outer.w += w,
                None => return w,
            }
        }
    }
}

/// A §5.5 result weighs as its base wherever it is met directly.
fn base_of(v: &Val) -> Val {
    let Val::Obj(o) = v else { return v.clone() };
    let mut o = o;
    while let Some(b) = o.substituted_base() {
        o = b;
    }
    Val::Obj(o.clone())
}

fn parts(v: &Val) -> Vec<Val> {
    match v {
        Val::Lst(l) => l.items.clone(),
        Val::Obj(o) => {
            let fields = o.fields();
            fields
                .values()
                .flat_map(|s| s.stack.iter().cloned())
                .collect()
        }
        Val::Unresolved(u) => match (&u.stack, &u.pieces) {
            (Some(st), _) => (**st).clone(),
            (None, Some(ps)) => ps.clone(),
            (None, None) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The §10.3 and §10.4 state of one resolve.
pub(crate) struct Limits {
    budget: u64,
    armed: bool,
    lookups: u64,
    weight: u64,
    weigher: Weigher,
    /// D + W.
    size_limit: u64,
    /// D + W + V² / 8.
    build_limit: u64,
    /// What concatenations and kept stacks built.
    built: u64,
}

impl Limits {
    /// `values` is V: the values of the documents resolved together; `written`
    /// is what the caller wrote, for D and the V of §10.4.
    pub(crate) fn new(values: u64, written: Written) -> Limits {
        let budget = WEIGHT_PER_VALUE.saturating_mul(values);
        let size_limit = written.size.saturating_add(SIZE_ALLOWANCE);
        let appended = written.values.saturating_mul(written.values) / 8;
        Limits {
            budget,
            armed: false,
            lookups: 0,
            weight: 0,
            weigher: Weigher::new(budget.saturating_add(1)),
            size_limit,
            build_limit: size_limit.saturating_add(appended),
            built: 0,
        }
    }

    // ---- where the resolver is

    /// The lookup of `s` starts (§6.1 step 3: not a memo hit, not active).
    pub(crate) fn frame_started(&mut self, s: &Subst) -> Result<(), Error> {
        if self.armed {
            self.lookups += 1;
            if self.lookups > LOOKUP_LIMIT {
                return Err(at_subst(format!("more than {LOOKUP_LIMIT} lookups"), s));
            }
        }
        Ok(())
    }

    /// A frame returned or raised. The outermost one closes the region.
    pub(crate) fn frame_finished(&mut self, outermost: bool) {
        if outermost {
            self.armed = false;
        }
    }

    /// An optional frame caught a re-entry. A self re-entry (`x = ${?x}`: its
    /// own marker, no frame between) arms nothing; a break made further out
    /// arms.
    pub(crate) fn cycle_break(&mut self, self_reentry: bool) {
        if !self_reentry {
            self.armed = true;
        }
    }

    /// `pieces` (at least one) of the concatenation `c` are about to be joined.
    pub(crate) fn joined(&mut self, pieces: &[Val], c: &Concat) -> Result<(), Error> {
        let w = join_weight(pieces);
        if self.armed && !self.fits(w) {
            let key = path_key(&c.fpath);
            let detail = format!("{} (at the concatenation in {key})", self.too_heavy());
            return Err(limit(detail, key, (c.line, c.col)));
        }
        if pieces.len() < 2 {
            return Ok(());
        }
        self.build(w, &c.fpath, (c.line, c.col))
    }

    /// The concatenation `c` is about to be kept with `pieces` (§8.2).
    pub(crate) fn kept(&mut self, pieces: &[Val], c: &Concat) -> Result<(), Error> {
        self.build(1 + join_weight(pieces), &c.fpath, (c.line, c.col))
    }

    /// The walk of the field at `path` returns a merge stack it keeps (§8.2).
    pub(crate) fn kept_stack(&mut self, entries: usize, path: &Path) -> Result<(), Error> {
        self.build(1 + entries as u64, path, (0, 0))
    }

    /// The resolve is done, and `result` not written out yet.
    pub(crate) fn finished(&self, result: &Rc<Obj>) -> Result<(), Error> {
        let limit = self.size_limit;
        let size = Weigher::of_size(limit.saturating_add(1)).weigh(&Val::Obj(result.clone()));
        if size <= limit {
            return Ok(());
        }
        Err(Error::TooLarge {
            detail: format!("more than {limit} weight units"),
            key: String::new(),
            at: (0, 0),
        })
    }

    /// The unrestricted lookup of `s` finished with the value `v`.
    pub(crate) fn looked_up(&mut self, v: &Val, s: &Subst) -> Result<(), Error> {
        if self.armed {
            let w = self.weigher.weigh(v);
            if !self.fits(w) {
                return Err(at_subst(self.too_heavy(), s));
            }
        }
        Ok(())
    }

    // ---- counting

    fn build(&mut self, w: u64, path: &Path, at: (usize, usize)) -> Result<(), Error> {
        self.built = self.built.saturating_add(w);
        if self.built <= self.build_limit {
            return Ok(());
        }
        let key = path_key(path);
        Err(Error::TooLarge {
            detail: format!(
                "more than {} weight units built (at {key})",
                self.build_limit
            ),
            key,
            at,
        })
    }

    fn fits(&mut self, w: u64) -> bool {
        self.weight = self.weight.saturating_add(w);
        self.weight <= self.budget
    }

    fn too_heavy(&self) -> String {
        format!("more than {} weight units built", self.budget)
    }
}

fn at_subst(detail: String, s: &Subst) -> Error {
    let key = path_key(&s.path);
    limit(format!("{detail} (at ${{{key}}})"), key, (s.line, s.col))
}

fn limit(detail: String, key: String, at: (usize, usize)) -> Error {
    Error::Limit { detail, key, at }
}

#[cfg(test)]
mod tests {
    //! The counts of the reference model itself, on the shapes of xx.hocon's
    //! `generate/reference-model/limit_probes.py --quick` (at 9a3ef14): not
    //! only the outcome, but V, the lookups and the weight.

    use std::collections::HashMap;

    use super::super::{build, convert, resolve};
    use super::*;
    use crate::resolver::types::InternalResolveOptions;

    /// V, the lookups and the weight counted while armed, and whether the
    /// resolve ended in the limit.
    fn counts(src: &str, allow_unresolved: bool) -> (u64, u64, u64, bool) {
        let tokens = crate::lexer::tokenize(src).unwrap();
        let ast = crate::parser::parse_tokens(&tokens).unwrap();
        let tree = build(ast, &InternalResolveOptions::new(HashMap::new())).unwrap();
        let written = Written::count(&tree);
        let values = written.values;
        let r = resolve::Resolver::new(
            convert::load(&tree),
            Limits::new(values, written),
            resolve::Options {
                env: HashMap::new(),
                use_env: false,
                allow_unresolved,
            },
        );
        let limited = match r.resolve() {
            Ok(_) => false,
            Err(Error::Limit { .. }) => true,
            Err(e) => panic!("{src:?}: {e:?}"),
        };
        let l = r.limits.borrow();
        (values, l.lookups, l.weight, limited)
    }

    /// k keys, each reading all k, written twice.
    fn dense(k: usize) -> String {
        let refs: String = (0..k).map(|j| format!("${{?k{j}}}")).collect();
        let lines: String = (0..k).map(|i| format!("k{i} = {refs}\n")).collect();
        lines.repeat(2)
    }

    /// `a_i = body`, `%` standing for a_(i+1), written twice.
    fn ring(n: usize, body: &str) -> String {
        let line = |i: usize| {
            let next = format!("a{}", (i + 1) % n);
            format!("a{i} = {}\n", body.replace('%', &next))
        };
        (0..n).map(line).collect::<String>().repeat(2)
    }

    #[test]
    fn counts_as_the_reference_model_does() {
        let wide = format!("a = {}\nb = {}\n", "${?b}".repeat(8), "${?a}".repeat(8)).repeat(2);
        let long_key_ring = ring(16, "{ X = ${?%}, Y = ${?%} }")
            .replace('X', &"x".repeat(64))
            .replace('Y', &"y".repeat(64));
        let cases = [
            ("dense4", dense(4), (33, 6_472, 0, false)),
            ("dense5", dense(5), (51, 100_001, 0, true)),
            ("wide8", wide, (33, 133, 0, false)),
            (
                "ring_str16",
                ring(16, "${?%}${?%}x"),
                (97, 22, 1_048_606, true),
            ),
            (
                "ring_arr16",
                ring(16, "[${?%}, ${?%}]"),
                (97, 15, 98_271, false),
            ),
            (
                "ring_obj16",
                ring(16, "{ x = ${?%}, y = ${?%} }"),
                (81, 47, 851_902, true),
            ),
            ("ring_obj16_keys64", long_key_ring, (81, 47, 851_902, true)),
        ];
        for (name, src, want) in cases {
            assert_eq!(counts(&src, false), want, "{name}");
        }
    }

    #[test]
    fn counts_kept_values_as_the_reference_model_does() {
        let str_ring = |n| ring(n, "${?%}${?%}x${missing}");
        let arr_ring = |n| ring(n, "[${?%}, ${?%}, ${missing}]");
        let read = |rest: &str| format!("p = ${{?q}}\nq = ${{?p}}{rest}");
        let cases = [
            (
                "ring_str_unresolved8",
                str_ring(8),
                (65, 30, 201_300, false),
            ),
            (
                "ring_str_unresolved10",
                str_ring(10),
                (81, 35, 1_055_183, true),
            ),
            ("ring_arr_unresolved8", arr_ring(8), (65, 35, 63_679, false)),
            (
                "ring_arr_unresolved12",
                arr_ring(12),
                (97, 45, 1_019_403, true),
            ),
            (
                "kept_duplicate_object",
                read("${a}\nb = ${missing}\nb = {x=1}\na = ${b}\na = ${b}\n"),
                (9, 4, 24, false),
            ),
            (
                "j10_document_list_folded_once",
                read("${a}\na = ${c.y}\nc.y {x : [${m}]}\nc : ${?c}\n"),
                (10, 4, 11, false),
            ),
            (
                "kept_guard_after_kept_value",
                read("${d}\nd = 1${b.y.k}\nd : ${?b} {}\nd = ${d}\n"),
                (9, 4, 26, false),
            ),
            (
                "kept_guard_overlay_field",
                read(
                    "${b}\nc {x {x = {} {}, y : 1}}\nb = ${?c}\n\
                     b : {y {}, k {}, x = ${c.k.x}}\nb : {}${?b}\n",
                ),
                (15, 4, 37, false),
            ),
            (
                "kept_reference_carries",
                read("${a}\nb = [[]]\nb = ${missing}\nb = {x=1}\na = ${b}\n"),
                (10, 3, 5, false),
            ),
            (
                "kept_shadow_skip",
                read("${a}\nb = ${z}\nb = {x=1}\na.x = 2\na = ${b}\na = ${b}\n"),
                (11, 4, 24, false),
            ),
        ];
        for (name, src, want) in cases {
            assert_eq!(counts(&src, true), want, "{name}");
        }
    }

    #[test]
    fn dropped_whitespace_weighs_nothing() {
        // §1.3 rule 3: the whitespace after `${?q}`'s object is dropped by
        // the join, so widening it changes no count.
        let src = |ws: &str| {
            format!("p = ${{?q}}\nq = ${{?p}}\nq = ${{?p}}${{o}}{ws}${{?none}}{ws}${{o}}\no = {{x = 1}}\n")
        };
        let narrow = counts(&src(" "), false);
        assert!(narrow.2 > 0, "{narrow:?}");
        assert_eq!(counts(&src(&" ".repeat(64)), false), narrow);
    }
}
