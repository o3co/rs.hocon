//! Resolving the model tree, top down and lazily (xx.hocon
//! `docs/resolution-model.md` §3 walking stacks, lookup and restricted
//! resolution; §6 cycles with E23 rule 1 in §6.3; §7.2 lookup order and the
//! environment; §8.2 what `allow_unresolved` keeps).
//!
//! Views are in [`super::views`], the memo in [`super::memo`], and the merge
//! and join rules in [`super::objects`]; this module only decides *where*
//! each of them is consulted and *what* is done with the answer.
//!
//! A `${}` is resolved only when a value is taken out: the root object is
//! resolved field by field (§3.1), and a substitution resolves only the
//! ancestors on its path, each restricted to the next key (§3.3, §3.4).
//!
//! Every step that can nest (a stack walk, a lookup, an object, a
//! concatenation) is a future run by [`Exec`], which keeps the nesting on
//! the heap: a document's chains of look-backs nest as deep as they are
//! long, and none of that depth is the thread's stack (rs#220, rs#230).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use crate::depth::MAX_VALUE_DEPTH;
use crate::value::ScalarValue;

use super::error::Error;
use super::key::path_key;
use super::limits::Limits;
use super::memo::{ConcatKey, Memo, NotFoundKey, RawSubstKey, StackKey};
use super::objects::{consolidate, fallback, is_whitespace_string, Obj};
use super::task::Exec;
use super::values::{
    addr, has_path, is_inert, is_resolved, stack_carries, stack_ignores_fallbacks, stack_keeps,
    ById, Concat, Marker, Partial, Path, Res, Rest, Slot, Stack, Subst, Unresolved, Val,
};
use super::views::{Below, Substitute, Substitutes, View, ViewKey};

/// §6.2: a re-entry on its way out through the cycle's active substitution
/// frames (§6.3, E23 rule 1).
pub(crate) struct ReEntry {
    /// Case (a): the active `(Subst, View)` needed again.
    marker: Option<(Marker, ViewKey)>,
    /// Case (b): the EMPTY a lookup reached; its `owned` substitutions are
    /// the frames that end the cycle.
    empty: Option<Rc<Below>>,
    /// The innermost frame, the first to see it.
    closing: Option<Rc<Subst>>,
    /// The frames it has passed outward (none, at its own marker, is a
    /// self re-entry).
    hops: usize,
}

/// What stops a step: a re-entry on its way out, or an error that aborts
/// the resolve.
pub(crate) enum Sig {
    ReEntry(Box<ReEntry>),
    Error(Error),
}

impl From<Error> for Sig {
    fn from(e: Error) -> Sig {
        Sig::Error(e)
    }
}

type R<T> = Result<T, Sig>;
type Fut<T> = Pin<Box<dyn Future<Output = R<T>>>>;

/// Why [`child`] found no slot where it stopped (§3.4).
enum ChildStop {
    /// Lightbend's peek gave up (§11 J1): not found, and kept so per view.
    GaveUp,
    /// A value kept unresolved may hold or hide the key (§8.2, J7).
    KeptHides,
}

/// The options a resolve reads.
pub(crate) struct Options {
    pub env: HashMap<String, String>,
    pub use_env: bool,
    pub allow_unresolved: bool,
}

/// A §5.5 wrapper, with the base and the substitution it was made for
/// (held, so their addresses stay theirs).
type Wrapper = (Rc<Obj>, Rc<Obj>, Rc<Subst>);

#[derive(Default)]
struct State {
    memo: Memo,
    substitutes: Substitutes,
    /// §3.5: a merged leaf rebuilt by another lookup is the same stack,
    /// interned by its entry instances (this also keeps them alive).
    interned: HashMap<Vec<usize>, Stack>,
    /// §5.5: one wrapper per (value, substitution), holding both.
    substituted: HashMap<(usize, usize), Wrapper>,
    /// §6.1: the active (Subst, View) pairs.
    active: HashSet<(Marker, ViewKey)>,
    /// §5.3 / §11 J7: > 0 while find walks a kept stack again; no full
    /// result answers a restricted request then.
    raw: usize,
    /// The lists and objects entered on the way from the outermost lookup, or
    /// from the last [`Resolver::find`], to where the resolve is: the levels
    /// the value being built will have, unless a merge or a re-entry drops
    /// some of them.
    nesting: usize,
    /// Every slot a view was given: a view keys a slot by its identity, so
    /// the slot is kept for the whole resolve and its address never reused.
    keep: Vec<Rc<Slot>>,
}

pub(crate) struct Resolver {
    root: Rc<Obj>,
    opts: Options,
    exec: Exec,
    st: RefCell<State>,
    /// §10.3, told where the resolve is.
    pub(super) limits: RefCell<Limits>,
}

impl Resolver {
    /// `values` is §10.3's V: the values of the documents resolved together.
    pub(crate) fn new(root: Rc<Obj>, values: u64, opts: Options) -> Rc<Resolver> {
        Rc::new(Resolver {
            root,
            limits: RefCell::new(Limits::new(values)),
            opts,
            exec: Exec::default(),
            st: RefCell::new(State::default()),
        })
    }

    /// §3.1: the root object, resolved in the root view.
    pub(crate) fn resolve(self: &Rc<Self>) -> Result<Rc<Obj>, Error> {
        let root = self.root.clone();
        let fut = self.resolve_obj(root, View::root(), None);
        match self.exec.run(fut) {
            Ok(o) => Ok(o),
            Err(Sig::Error(e)) => Err(e),
            Err(Sig::ReEntry(e)) => {
                // Every frame catches or passes a re-entry; none is left
                // past the outermost one.
                let s = e.closing.expect("a re-entry has a closing frame");
                Err(cycle(&s))
            }
        }
    }

    // ------------------------------------------------------ §3.2 stacks

    /// §4.1: a slot's stack is its substitute when the view maps it.
    fn stack_of(&self, slot: &Rc<Slot>, view: &View) -> Substitute {
        match view.get(slot) {
            Some(sub) => sub,
            None => Substitute::Stack(slot.stack.clone()),
        }
    }

    fn value_of(self: &Rc<Self>, slot: Rc<Slot>, view: View, restrict: Option<Rest>) -> Fut<Res> {
        Box::pin(self.clone().value_of_(slot, view, restrict))
    }

    /// §3.2 `valueOf(slot, view, restrict)`, with the stack memo of §5.3.
    /// The caller has checked that the slot is not EMPTY in the view.
    async fn value_of_(
        self: Rc<Self>,
        slot: Rc<Slot>,
        view: View,
        restrict: Option<Rest>,
    ) -> R<Res> {
        let Substitute::Stack(mut st) = self.stack_of(&slot, &view) else {
            unreachable!("valueOf of an EMPTY slot");
        };
        let below = view.below(&slot.path, false);
        let raw_now = self.st.borrow().raw > 0;
        let full = self.st.borrow().memo.stack(&StackKey {
            slot: ById(slot.clone()),
            stack: addr(&st),
            below: below.clone(),
            restrict: None,
        });
        if let Some(full) = full {
            match &restrict {
                None => return Ok(Some(full)),
                // A full result answers a restricted request, except for
                // presence: a path the full result lacks (at any depth) is
                // decided by the restricted walk, on the raw value (J2); and
                // never while a kept stack is walked again (J7).
                Some(rest) if !raw_now && has_path(&full, rest) => return Ok(Some(full)),
                _ => {}
            }
        }
        let key = StackKey {
            slot: ById(slot.clone()),
            stack: addr(&st),
            below,
            restrict: restrict.clone(),
        };
        // A restricted request during the second descent (J7) reads that
        // descent's own memo only, and writes to it.
        let raw = raw_now && restrict.is_some();
        if restrict.is_some() {
            let hit = {
                let s = self.st.borrow();
                if raw {
                    s.memo.raw_stack(&key)
                } else {
                    s.memo.stack(&key)
                }
            };
            if let Some(hit) = hit {
                return Ok(Some(hit));
            }
        }
        if slot.synth && st.len() > 1 {
            let ids: Vec<usize> = st.iter().map(Val::id).collect();
            st = self
                .st
                .borrow_mut()
                .interned
                .entry(ids)
                .or_insert_with(|| st.clone())
                .clone();
        }
        // The walk (W1–W5): the entries top first, each folded under the
        // result so far, until the result ignores fallbacks.
        let mut merged: Option<Vec<Val>> = None;
        // §10.2 item 9: every entry folded so far, by identity (a map, so
        // each step stays O(1)), and whether a value kept unresolved was met.
        let mut seen: HashMap<usize, Val> = HashMap::new();
        let mut kept = false;
        let mut own: Option<Rc<Obj>> = None; // the walk's own merge overlay
        for (i, e) in st.iter().enumerate() {
            if merged.as_ref().is_some_and(|m| stack_ignores_fallbacks(m)) {
                break; // W1 cut
            }
            let r = match e {
                Val::Subst(_) | Val::Concat(_) => {
                    // W3 look-back: below this entry, the slot shows the rest
                    // of its stack (a merged leaf by its path and entries,
                    // §3.5). A single entry makes no view (E23 rule 0).
                    let inner = if st.len() > 1 {
                        let sub = self.st.borrow_mut().substitutes.get(&st, i + 1);
                        self.st.borrow_mut().keep.push(slot.clone());
                        view.with(&slot, sub)
                    } else {
                        view.clone()
                    };
                    match e {
                        Val::Subst(s) => {
                            self.exec
                                .call(self.resolve_subst(s.clone(), inner, restrict.clone()))
                                .await?
                        }
                        Val::Concat(c) => {
                            self.exec
                                .call(self.resolve_concat(c.clone(), inner))
                                .await?
                        }
                        _ => unreachable!(),
                    }
                }
                _ if merged.as_ref().is_some_and(|m| shadowed(m, e, kept)) => continue, // W2
                Val::Obj(o) => {
                    // W4 forward
                    let o = self
                        .exec
                        .call(self.resolve_obj(o.clone(), view.clone(), restrict.clone()))
                        .await?;
                    Some(Val::Obj(o))
                }
                _ => {
                    self.exec
                        .call(self.resolve_val(e.clone(), view.clone(), restrict.clone()))
                        .await?
                }
            };
            let Some(r) = r else {
                continue; // W5: a missing entry contributes nothing
            };
            let mut rs = entries(&r);
            if merged.is_some() && !kept {
                // §10.2 item 9 (normative): an inert entry already folded in
                // this walk, the same written occurrence under the same memo
                // key (the memo hands out the same instance, so identity
                // implements it), adds nothing. A value that is not inert is
                // folded again: a look-back below it sees that copy (rv159,
                // rv160). Once a value kept unresolved (§8.2) is met, nothing
                // after it is skipped.
                rs.retain(|x| !(seen.contains_key(&x.id()) && is_inert(x)));
                if rs.is_empty() {
                    continue;
                }
            }
            for x in &rs {
                seen.insert(x.id(), x.clone());
            }
            kept = kept || rs.iter().any(Val::is_unresolved);
            merged = Some(match merged.take() {
                None => rs,
                Some(mut m) => {
                    let objects = m.len() == 1
                        && rs.len() == 1
                        && matches!((&m[0], &rs[0]), (Val::Obj(a), Val::Obj(_)) if !a.flag());
                    if objects {
                        // F5 object over object: one overlay per walk,
                        // extended in place (§10.2 item 1).
                        let Val::Obj(top) = &m[0] else { unreachable!() };
                        let o = match &own {
                            Some(o) if Rc::ptr_eq(o, top) => o.clone(),
                            _ => {
                                let o = Obj::overlay(vec![top.clone()], None);
                                own = Some(o.clone());
                                o
                            }
                        };
                        let Val::Obj(next) = &rs[0] else {
                            unreachable!()
                        };
                        o.overlay_append(next.clone());
                        vec![Val::Obj(o)]
                    } else if m.len() > 1
                        || rs.len() > 1
                        || rs[0].is_unresolved()
                        || m[0].is_unresolved()
                    {
                        // F3 / F4 / F7 append (F2 cannot apply: W1 cut above).
                        m.extend(rs);
                        m
                    } else {
                        fallback(&m, &rs)
                    }
                }
            });
        }
        let Some(mut merged) = merged else {
            return Ok(None);
        };
        let result = if merged.len() == 1 {
            merged.pop().expect("one entry")
        } else if restrict.is_some() {
            Val::Partial(Rc::new(Partial::new(Rc::new(merged))))
        } else {
            // Unrestricted, entries stay apart only when one is unresolved
            // (allow_unresolved): the stack stays unresolved, with every
            // entry it kept.
            Unresolved::merge_of(Rc::new(merged))
        };
        {
            let mut s = self.st.borrow_mut();
            if raw {
                s.memo.put_raw_stack(key, st, result.clone());
            } else {
                s.memo.put_stack(key, st, result.clone());
            }
        }
        Ok(Some(result))
    }

    // ------------------------------------------------------ §3.4 / §3.6 values

    fn resolve_val(self: &Rc<Self>, v: Val, view: View, restrict: Option<Rest>) -> Fut<Res> {
        Box::pin(self.clone().resolve_val_(v, view, restrict))
    }

    async fn resolve_val_(self: Rc<Self>, v: Val, view: View, restrict: Option<Rest>) -> R<Res> {
        match &v {
            Val::Scalar(_) | Val::Unresolved(_) => Ok(Some(v)),
            Val::Lst(l) => {
                if restrict.is_some() {
                    return Ok(Some(v)); // §3.4: a list is returned unchanged
                }
                self.st.borrow_mut().nesting += 1;
                let mut items = Vec::with_capacity(l.items.len());
                for item in &l.items {
                    let r = self
                        .exec
                        .call(self.resolve_val(item.clone(), view.clone(), None))
                        .await?;
                    if let Some(r) = r {
                        items.push(r); // §7.3: a missing item is dropped
                    }
                }
                self.st.borrow_mut().nesting -= 1;
                Ok(Some(Val::lst(items, true)))
            }
            Val::Obj(o) => {
                let o = self
                    .exec
                    .call(self.resolve_obj(o.clone(), view, restrict))
                    .await?;
                Ok(Some(Val::Obj(o)))
            }
            Val::Subst(s) => {
                self.exec
                    .call(self.resolve_subst(s.clone(), view, restrict))
                    .await
            }
            Val::Concat(c) => self.exec.call(self.resolve_concat(c.clone(), view)).await,
            Val::Partial(_) => unreachable!("a partial stack is never an entry"),
        }
    }

    fn resolve_obj(
        self: &Rc<Self>,
        o: Rc<Obj>,
        view: View,
        restrict: Option<Rest>,
    ) -> Fut<Rc<Obj>> {
        Box::pin(self.clone().resolve_obj_(o, view, restrict))
    }

    async fn resolve_obj_(
        self: Rc<Self>,
        o: Rc<Obj>,
        view: View,
        restrict: Option<Rest>,
    ) -> R<Rc<Obj>> {
        let Some(rest) = restrict else {
            // §3.6: every key in order; an EMPTY slot is absent (§4.3), a
            // missing value is omitted.
            self.st.borrow_mut().nesting += 1;
            let fields = o.fields();
            let mut out = indexmap::IndexMap::with_capacity(fields.len());
            for (k, s) in fields.iter() {
                if matches!(self.stack_of(s, &view), Substitute::Empty) {
                    continue;
                }
                let r = self
                    .exec
                    .call(self.value_of(s.clone(), view.clone(), None))
                    .await?;
                if let Some(r) = r {
                    out.insert(
                        k.clone(),
                        Slot::new(Rc::new(entries(&r)), s.path.clone(), false),
                    );
                }
            }
            self.st.borrow_mut().nesting -= 1;
            return Ok(Obj::plain(out, o.flag()));
        };
        let k = rest.head().to_string();
        let res = self
            .resolve_obj_restricted(o, &view, &k, rest.tail())
            .await?;
        Ok(self.drop_empty(res, &view, &k))
    }

    /// §4.3: in a restricted result, a key other than the restriction's own
    /// that the view maps to EMPTY is absent, as in an unrestricted one.
    /// Only the view's EMPTY mappings are looked at, never the object's keys
    /// (§10.2): a key goes when the result's field for the mapping's last
    /// segment is the very slot the view maps.
    fn drop_empty(&self, mut res: Rc<Obj>, view: &View, k: &str) -> Rc<Obj> {
        for (p, sub) in view.empties().iter() {
            let key = p.last().expect("a slot path is never empty");
            if key == k {
                continue;
            }
            if let Some(f) = res.get_field(key) {
                if view.substitute_of(&f).is_some_and(|x| Rc::ptr_eq(&x, sub)) {
                    res = Obj::patch(&res, key, None);
                }
            }
        }
        res
    }

    async fn resolve_obj_restricted(
        self: &Rc<Self>,
        o: Rc<Obj>,
        view: &View,
        k: &str,
        rest: Rest,
    ) -> R<Rc<Obj>> {
        // §3.4: only key k changes, as a patch of the original (§10.2). An
        // EMPTY slot stays, so that find reaches it.
        let Some(child) = o.get_field(k) else {
            return Ok(o);
        };
        let Substitute::Stack(st) = self.stack_of(&child, view) else {
            return Ok(o);
        };
        if rest.is_empty() {
            // The leaf stays raw. If the view maps it, it carries the mapped
            // stack but is still the same slot (its origin; a merged leaf
            // stays a merged leaf, §10.1). Slots below it that the view maps
            // carry their mapped stacks too, as in Lightbend's replaced tree,
            // so the raw leaf resolves later as the look-back saw it (#158).
            let below = view.paths_below(&child.path);
            if !below.is_empty() {
                let bound = bind(&st, view, &below, child.path.len());
                if !Rc::ptr_eq(&bound, &st) {
                    let slot = Slot::derived(bound, child.path.clone(), child.synth, &child);
                    return Ok(Obj::patch(&o, k, Some(slot)));
                }
            }
            if Rc::ptr_eq(&st, &child.stack) {
                return Ok(o);
            }
            let slot = Slot::derived(st, child.path.clone(), child.synth, &child);
            return Ok(Obj::patch(&o, k, Some(slot)));
        }
        let r = self
            .exec
            .call(self.value_of(child.clone(), view.clone(), Some(rest.clone())))
            .await?;
        let Some(r) = r else {
            return Ok(Obj::patch(&o, k, None));
        };
        let slot = Slot::new(Rc::new(entries(&r)), child.path.clone(), true);
        // §10.2 item 10: this slot already holds the value restricted to
        // `rest`, and find (§3.3) descends into it and asks exactly that
        // next. Only a single-entry result is recorded: a multi-entry one is
        // walked again, because handing a second descent the entries a
        // merged leaf was built from changes which look-back view applies
        // (rv161, §3.5). Keyed on the slot's own stack, as valueOf reads it
        // when the view does not map the slot.
        let unmapped = view.get(&slot).is_none();
        if !matches!(r, Val::Partial(_)) && unmapped {
            let key = StackKey {
                slot: ById(slot.clone()),
                stack: addr(&slot.stack),
                below: view.below(&slot.path, false),
                restrict: Some(rest),
            };
            let mut s = self.st.borrow_mut();
            if s.raw > 0 {
                s.memo.put_raw_stack(key, slot.stack.clone(), r);
            } else {
                s.memo.put_stack(key, slot.stack.clone(), r);
            }
        }
        Ok(Obj::patch(&o, k, Some(slot)))
    }

    fn resolve_concat(self: &Rc<Self>, c: Rc<Concat>, view: View) -> Fut<Res> {
        Box::pin(self.clone().resolve_concat_(c, view))
    }

    /// §1.3 with the concatenation memo of §5.2. Pieces resolve
    /// unrestricted, even under a restriction (§3.4).
    async fn resolve_concat_(self: Rc<Self>, c: Rc<Concat>, view: View) -> R<Res> {
        let key = ConcatKey {
            concat: addr(&c),
            below: view.below(&c.fpath, true),
        };
        if let Some(hit) = self.st.borrow().memo.concat(&key) {
            return Ok(Some(hit));
        }
        let mut pieces: Vec<Val> = Vec::with_capacity(c.pieces.len());
        let mut kept = false;
        for p in &c.pieces {
            let r = match p {
                Val::Subst(s) => {
                    self.exec
                        .call(self.resolve_subst(s.clone(), view.clone(), None))
                        .await?
                }
                _ => {
                    self.exec
                        .call(self.resolve_val(p.clone(), view.clone(), None))
                        .await?
                }
            };
            let Some(r) = r else {
                continue; // §1.3: an omitted optional piece
            };
            if let Val::Unresolved(u) = &r {
                // allow_unresolved (§8.2): a piece kept unresolved keeps the
                // concatenation. A kept concatenation is flattened into this
                // one, as Lightbend flattens nested concatenations.
                kept = true;
                if let Some(ps) = &u.pieces {
                    pieces.extend(ps.iter().cloned());
                    continue;
                }
            }
            pieces.push(r);
        }
        let result = if pieces.is_empty() {
            None // every piece omitted
        } else if kept {
            // Kept, not joined; the joins Lightbend still makes are checked,
            // left to right.
            self.check_kept_joins(&pieces, &c)?;
            Some(Unresolved::concat(&c, pieces))
        } else {
            // No piece is kept unresolved, and at resolve time every pair of
            // resolved pieces joins or raises (§1.3), so one remains.
            self.limits.borrow_mut().joined(&pieces, &c)?;
            let mut out = consolidate(pieces, c.line, c.col)?;
            debug_assert_eq!(out.len(), 1);
            out.pop()
        };
        let mut s = self.st.borrow_mut();
        if let Some(hit) = s.memo.concat(&key) {
            return Ok(Some(hit)); // first completed result wins
        }
        if let Some(r) = &result {
            s.memo.put_concat(key, Val::Concat(c.clone()), r.clone());
        }
        Ok(result)
    }

    /// §8.2: the joins of a kept concatenation's pieces that Lightbend still
    /// makes, left to right as §1.3 joins them; the joined values are
    /// dropped.
    ///
    /// - Adjacent joinable pieces are joined: a type error among them is
    ///   raised (E12).
    /// - A kept stack with an object on top that does not carry ignored
    ///   fallbacks (Lightbend's ConfigDelayedMergeObject) joins like an
    ///   object that stays pending: an object after it merges into it, the
    ///   whitespace after it is dropped, and next to a list it is
    ///   NotResolved.
    fn check_kept_joins(&self, pieces: &[Val], c: &Rc<Concat>) -> R<()> {
        let mut run: Vec<Val> = Vec::new();
        let mut last: Option<Val> = None; // the last kept piece, while run is empty
        let mut pending = false; // it is such a pending merge
        for x in pieces {
            if let Val::Unresolved(u) = x {
                let prev = if run.is_empty() {
                    last.clone()
                } else {
                    consolidate(std::mem::take(&mut run), c.line, c.col)?.pop()
                };
                let xp = pending_object(u);
                if xp && prev.as_ref().is_some_and(Val::is_lst) {
                    return Err(pending_next_to_list(c));
                }
                run.clear();
                last = Some(x.clone());
                pending = xp;
                continue;
            }
            if pending {
                if x.is_lst() {
                    return Err(pending_next_to_list(c));
                }
                if x.is_obj() || is_whitespace_string(x) {
                    continue;
                }
            }
            run.push(x.clone());
            pending = false;
        }
        if !run.is_empty() {
            consolidate(run, c.line, c.col)?;
        }
        Ok(())
    }

    // ------------------------------------------------------ §3.3 lookup

    /// `find(path, view)`: the leaf slot, or None, and the EMPTY the walk
    /// reached when it counts as a re-entry (§4.4), or None.
    ///
    /// §11 J1: a path that Lightbend's peek gave up on stays not found in
    /// that view (Lightbend's MemoKey(root, path)): keyed by (path, view,
    /// inside J7's second descent or not), never a value, journalled with
    /// the other memos (§5.3, §5.4).
    async fn find(
        self: &Rc<Self>,
        path: Path,
        view: &View,
        s: &Rc<Subst>,
    ) -> R<(Option<Rc<Slot>>, Option<Rc<Below>>)> {
        let key = NotFoundKey {
            path: path.clone(),
            view: view.key().clone(),
            raw: self.st.borrow().raw > 0,
        };
        if self.st.borrow().memo.not_found(&key) {
            return Ok((None, None));
        }
        let (slot, empty, gave_up) = self
            .exec
            .call(self.descend(path, view.clone(), s.clone()))
            .await?;
        if slot.is_none() && gave_up {
            self.st.borrow_mut().memo.put_not_found(key);
        }
        Ok((slot, empty))
    }

    #[allow(clippy::type_complexity)]
    fn descend(
        self: &Rc<Self>,
        path: Path,
        view: View,
        s: Rc<Subst>,
    ) -> Fut<(Option<Rc<Slot>>, Option<Rc<Below>>, bool)> {
        Box::pin(self.clone().descend_(path, view, s))
    }

    /// The walk of `find`; the flag is true when the peek gave up (§11 J1).
    async fn descend_(
        self: Rc<Self>,
        path: Path,
        view: View,
        s: Rc<Subst>,
    ) -> R<(Option<Rc<Slot>>, Option<Rc<Below>>, bool)> {
        let Some(mut slot) = self.root.get_field(&path[0]) else {
            return Ok((None, None, false));
        };
        let mut rests = Rest::of(&path, 0); // each level's restriction, sharing the path
        for j in 0..path.len() {
            if let Substitute::Empty = self.stack_of(&slot, &view) {
                let sub = view.substitute_of(&slot).expect("an EMPTY slot is mapped");
                // §4.4 own-path exception: the slot's own reference, written
                // in the bottom entry, is simply not found.
                if s.path == slot.path && sub.owned().contains(&addr(&s)) {
                    return Ok((None, None, false));
                }
                // §4.4 / §8.2 (§11 J5): under allow_unresolved a lookup that
                // finds nothing here is the undefined case §8.2 keeps.
                if self.opts.allow_unresolved {
                    return Ok((None, None, false));
                }
                return Ok((None, Some(sub), false));
            }
            if j == path.len() - 1 {
                break;
            }
            // Only the ancestors are resolved, each restricted to the rest.
            rests = rests.tail();
            let v = self
                .exec
                .call(self.value_of(slot.clone(), view.clone(), Some(rests.clone())))
                .await?;
            if self.st.borrow().raw == 0 && kept_unresolved(&v) {
                // §5.3 / J7: a kept stack is judged on the stacks as the
                // restriction leaves them, so descend again from the root
                // with no full result answering at any level. It calls the
                // descent itself, not find: no not-found from outside the
                // second descent answers there (§5.3).
                self.st.borrow_mut().raw += 1;
                let r = self
                    .exec
                    .call(self.descend(path.clone(), view.clone(), s.clone()))
                    .await;
                self.st.borrow_mut().raw -= 1;
                return r;
            }
            let Some(v) = v else {
                return Ok((None, None, false));
            };
            match child(&v, &path[j + 1], &slot.path) {
                Ok(Some(next)) => slot = next,
                Ok(None) => return Ok((None, None, false)),
                Err(ChildStop::GaveUp) => return Ok((None, None, true)),
                Err(ChildStop::KeptHides) => {
                    return Err(Sig::Error(not_resolved(&path)));
                }
            }
        }
        Ok((Some(slot), None, false))
    }

    // ------------------------------------------------------ §6 substitutions

    fn resolve_subst(
        self: &Rc<Self>,
        s: Rc<Subst>,
        view: View,
        restrict: Option<Rest>,
    ) -> Fut<Res> {
        Box::pin(self.clone().resolve_subst_(s, view, restrict))
    }

    /// §6.1 (with the substitution memo of §5.1) around the lookup of §7.2.
    async fn resolve_subst_(
        self: Rc<Self>,
        s: Rc<Subst>,
        view: View,
        restrict: Option<Rest>,
    ) -> R<Res> {
        let mut view = view;
        let hit = self.st.borrow().memo.subst(&s);
        if let Some((result, computed_in)) = hit {
            let raw = self.st.borrow().raw > 0;
            let answers = match &restrict {
                None => true,
                Some(rest) => {
                    !((raw && keyed(&result))
                        || matches!(&result, Some(v @ Val::Obj(_)) if !has_path(v, rest)))
                }
            };
            if answers {
                return Ok(result);
            }
            // §5.3 presence: decided by a restricted resolution in the view
            // that produced the memoized result. While find descends again
            // through a kept stack, an object, a list or a kept stack never
            // answers (§11 J7); a scalar or a value kept unresolved does.
            view = computed_in;
        }
        let raw_key = match &restrict {
            Some(rest) if self.st.borrow().raw > 0 => {
                // J7: computed earlier in a second descent, in this view
                let k = RawSubstKey {
                    subst: addr(&s),
                    view: view.key().clone(),
                    restrict: rest.clone(),
                };
                if let Some(hit) = self.st.borrow().memo.raw_subst(&k) {
                    return Ok(hit);
                }
                Some(k)
            }
            _ => None,
        };
        // §6.1: only document-slot mappings make a marker fresh (§3.5); a
        // substitution §5.5 created is marked by its root and path (J8).
        let marker = (Subst::marker(&s), view.slot_key().clone());
        if self.st.borrow().active.contains(&marker) {
            return Err(Sig::ReEntry(Box::new(ReEntry {
                marker: Some(marker),
                empty: None,
                closing: None,
                hops: 0,
            }))); // §6.2 (a)
        }
        self.limits.borrow_mut().frame_started(&s)?;
        // A value that will be too deep is refused on the way down, before
        // the levels below are built and merged. (A re-entry could still
        // abandon some of these levels, or an object merged on top hide them:
        // a chain of lookups through more lists and objects than the limit is
        // refused too.)
        let around = {
            let mut st = self.st.borrow_mut();
            let around = st.nesting;
            if st.active.is_empty() {
                st.nesting = 0; // the document's own levels do not count
            }
            st.active.insert(marker.clone());
            around
        };
        if self.st.borrow().nesting > MAX_VALUE_DEPTH {
            return Err(too_deep(&s).into());
        }
        let mark = Cell::new(self.st.borrow().memo.mark());
        let body = self.lookup(&s, &view, &restrict, &mark).await;
        if let Ok(Some(r)) = &body {
            if r.depth() > MAX_VALUE_DEPTH {
                return Err(too_deep(&s).into());
            }
            if restrict.is_none() {
                self.limits.borrow_mut().looked_up(r, &s)?;
            }
        }
        let outermost = {
            let mut st = self.st.borrow_mut();
            st.active.remove(&marker);
            st.nesting = around; // a re-entry leaves levels open
            st.active.is_empty()
        };
        let mut cycle_break = false;
        let r = match body {
            Ok(r) => r,
            Err(Sig::ReEntry(mut e)) => {
                // Work done since the frame's mark is abandoned (§5.4),
                // whether this frame catches the re-entry or passes it on.
                self.st.borrow_mut().memo.rollback(mark.get());
                if e.closing.is_none() {
                    e.closing = Some(s.clone());
                }
                // §6.3, E23 rule 1: the re-entry goes out through the
                // cycle's frames, from the closing one, and the first
                // optional one that is not a self-reference answered by rule
                // 0 gives MISSING. A self re-entry (its own marker, no frame
                // between) is caught by its own optional frame, whether or
                // not rule 0 answered it.
                let own = e.marker.as_ref() == Some(&marker);
                let self_reentry = own && e.hops == 0;
                if !s.optional || (!self_reentry && rule0_answered(&s, &view)) {
                    // The cycle ends at the frame that left the re-entered
                    // field: case (a) the re-entered substitution's own
                    // frame, case (b) one written in the entry the EMPTY
                    // stands under, else the outermost frame. No member
                    // caught it: an error.
                    let ends = own
                        || e.empty
                            .as_ref()
                            .is_some_and(|b| b.owned().contains(&addr(&s)))
                        || outermost;
                    if ends {
                        let closing = e.closing.as_ref().expect("set above");
                        return Err(cycle(closing).into());
                    }
                    e.hops += 1;
                    return Err(Sig::ReEntry(e));
                }
                cycle_break = e.marker.is_some();
                self.limits.borrow_mut().cycle_break(self_reentry);
                None
            }
            Err(other) => return Err(other),
        };
        self.limits.borrow_mut().frame_finished(outermost);
        let mut st = self.st.borrow_mut();
        if let Some(k) = raw_key {
            if r.is_some() || cycle_break {
                st.memo.put_raw_subst(k, &s, r.clone());
            }
        }
        if restrict.is_none() || r.as_ref().is_none_or(is_resolved) {
            if st.memo.has_subst(&s) {
                // first completed result wins
                if restrict.is_none() {
                    return Ok(st.memo.subst(&s).expect("held").0);
                }
                return Ok(r);
            }
            // MISSING is remembered only when it broke a cycle (§5.1).
            if r.is_some() || cycle_break {
                st.memo.put_subst(&s, r.clone(), view);
            }
        }
        Ok(r)
    }

    /// §7.2 inside an active frame: find, then the original path, then the
    /// environment; the found leaf resolves under the caller's restriction.
    async fn lookup(
        self: &Rc<Self>,
        s: &Rc<Subst>,
        view: &View,
        restrict: &Option<Rest>,
        mark: &Cell<usize>,
    ) -> R<Res> {
        // §7.2 steps 1–2: the full path, then (only if not found) the path
        // as written in an included file. When both reach an EMPTY, the
        // full path's is the one §6.3 uses. What find resolves are values of
        // their own, not a part of the one being built.
        let nesting = std::mem::take(&mut self.st.borrow_mut().nesting);
        let (mut slot, mut empty) = self.find(s.path.clone(), view, s).await?;
        if slot.is_none() && s.prefix_len > 0 {
            let orig: Path = s.path[s.prefix_len..].to_vec().into();
            let (slot2, empty2) = self.find(orig, view, s).await?;
            slot = slot2;
            if empty.is_none() {
                empty = empty2;
            }
        }
        self.st.borrow_mut().nesting = nesting;
        // §5.4: what find memoized is kept if the leaf's resolution re-enters.
        mark.set(self.st.borrow().memo.mark());
        let Some(slot) = slot else {
            if let Some(env) = self.env_value(s) {
                return Ok(Some(env)); // step 3
            }
            if let Some(empty) = empty {
                return Err(Sig::ReEntry(Box::new(ReEntry {
                    marker: None,
                    empty: Some(empty),
                    closing: None,
                    hops: 0,
                }))); // §6.2 (b)
            }
            return self.undefined(s); // step 4
        };
        // The leaf resolves under the caller's restriction (§3.3). Found
        // means present: a found leaf that is MISSING never falls back to the
        // original path or the environment (#123).
        let mut r = self
            .exec
            .call(self.value_of(slot, view.clone(), restrict.clone()))
            .await?;
        if self.opts.allow_unresolved && kept_carrying(&r) {
            // §8.2 (Lightbend ConfigReference.java:113-118): a kept stack
            // that carries ignored fallbacks (§5.5) is not substituted: the
            // substitution stays itself.
            r = Some(Unresolved::subst(s));
        }
        if let Some(Val::Obj(o)) = &r {
            r = Some(Val::Obj(self.substituted(o, s)));
        }
        if r.is_none() && !s.optional {
            if !self.opts.allow_unresolved {
                return Err(undefined(s, "").into());
            }
            r = Some(Unresolved::subst(s));
        }
        Ok(r)
    }

    /// §5.5, once per (value, substitution): a rebuilt merged leaf then has
    /// the same entries (§3.5).
    fn substituted(&self, r: &Rc<Obj>, s: &Rc<Subst>) -> Rc<Obj> {
        if r.is_substituted() {
            return r.clone(); // already rewritten
        }
        let mut st = self.st.borrow_mut();
        st.substituted
            .entry((addr(r), addr(s)))
            .or_insert_with(|| (Obj::substituted(r, s, s.path.clone()), r.clone(), s.clone()))
            .0
            .clone()
    }

    /// §7.2 step 3 (E17): the full dotted path first, then the original.
    fn env_value(&self, s: &Subst) -> Option<Val> {
        if !self.opts.use_env {
            return None;
        }
        let mut names = vec![s.path.join(".")];
        if s.prefix_len > 0 {
            names.push(s.path[s.prefix_len..].join("."));
        }
        let env = &self.opts.env;
        if s.list_suffix {
            // S13c: NAME_0, NAME_1, … as a list; the first name whose _0 is
            // set wins entirely.
            for base in &names {
                if !env.contains_key(&format!("{base}_0")) {
                    continue;
                }
                let mut items = Vec::new();
                let mut i = 0;
                while let Some(v) = env.get(&format!("{base}_{i}")) {
                    items.push(Val::scalar(ScalarValue::string(v.clone()), true));
                    i += 1;
                }
                return Some(Val::lst(items, true));
            }
            return None;
        }
        names
            .iter()
            .find_map(|n| env.get(n))
            .map(|v| Val::scalar(ScalarValue::string(v.clone()), true))
    }

    /// §7.2 step 4: nothing found anywhere.
    fn undefined(&self, s: &Rc<Subst>) -> R<Res> {
        if s.optional {
            return Ok(None);
        }
        if s.list_suffix && self.opts.use_env {
            let base = s.path.join(".");
            return Err(undefined(
                s,
                &format!("(no environment variables {base}_0, {base}_1, … set)"),
            )
            .into());
        }
        if self.opts.allow_unresolved {
            return Ok(Some(Unresolved::subst(s)));
        }
        Err(undefined(s, "").into())
    }
}

// ---------------------------------------------------------------- helpers

/// §3.4: the stack of a raw restricted leaf with each slot below it that the
/// view maps (`paths`) replaced, inside a patch, by an alias of that slot
/// carrying the mapped stack. An EMPTY mapping is left as it is, for find
/// (§4.3). The same stack when nothing is mapped.
fn bind(st: &Stack, view: &View, paths: &[Path], depth: usize) -> Stack {
    let out: Vec<Val> = st
        .iter()
        .map(|e| match e {
            Val::Obj(o) => Val::Obj(bind_obj(o, view, paths, depth)),
            other => other.clone(),
        })
        .collect();
    if out.iter().zip(st.iter()).all(|(a, b)| a.same(b)) {
        st.clone()
    } else {
        Rc::new(out)
    }
}

fn bind_obj(o: &Rc<Obj>, view: &View, paths: &[Path], depth: usize) -> Rc<Obj> {
    let mut r = o.clone();
    let mut keys: Vec<&String> = Vec::new();
    for p in paths {
        if p.len() > depth && !keys.contains(&&p[depth]) {
            keys.push(&p[depth]);
        }
    }
    for key in keys {
        let Some(g) = o.get_field(key) else {
            continue;
        };
        let n = g.path.len();
        if !paths.iter().any(|p| p.len() >= n && p[..n] == *g.path) {
            continue;
        }
        let nst = match view.get(&g) {
            None => g.stack.clone(),
            Some(Substitute::Empty) => continue,
            Some(Substitute::Stack(s)) => s,
        };
        let nst = if paths.iter().any(|p| p.len() > n && p[..n] == *g.path) {
            bind(&nst, view, paths, n)
        } else {
            nst
        };
        if !Rc::ptr_eq(&nst, &g.stack) {
            r = Obj::patch(
                &r,
                key,
                Some(Slot::derived(nst, g.path.clone(), g.synth, &g)),
            );
        }
    }
    r
}

/// §3.4 `child(v, key)`: descend one key of an object, or of the object
/// layers on top of a partial stack (§11 J1).
///
/// Through a partial stack the key's stacks are folded top first, and the
/// walk stops once the fold ignores fallbacks (W1). Reaching a value kept
/// unresolved (§8.2) below an object first stops with
/// [`ChildStop::KeptHides`]: it may still hold or hide the key (§11 J7,
/// Lightbend's ConfigDelayedMergeObject peek). The fold is judged on the
/// stacks as the restriction left them, never on a memoized result (§5.3).
fn child(v: &Val, key: &str, parent: &Path) -> Result<Option<Rc<Slot>>, ChildStop> {
    match v {
        Val::Obj(o) => Ok(o.get_field(key)),
        Val::Partial(p) => {
            let mut st: Option<Vec<Val>> = None;
            for (i, layer) in p.stack.iter().enumerate() {
                let Val::Obj(layer) = layer else {
                    if layer.is_unresolved() && i > 0 {
                        return Err(ChildStop::KeptHides);
                    }
                    // J1: a resolved non-object ends the objects; when the
                    // key's stack collected so far holds a non-object entry
                    // and does not ignore fallbacks, Lightbend's peek gives
                    // up: not found.
                    if let Some(st) = &st {
                        if !stack_ignores_fallbacks(st) && !st.iter().all(Val::is_obj) {
                            return Err(ChildStop::GaveUp);
                        }
                    }
                    break;
                };
                let Some(s) = layer.get_field(key) else {
                    continue;
                };
                let next = match st.take() {
                    None => (*s.stack).clone(),
                    Some(prev) => fallback(&prev, &s.stack),
                };
                let stop = stack_ignores_fallbacks(&next);
                st = Some(next);
                if stop {
                    break;
                }
            }
            Ok(st.map(|st| Slot::new(Rc::new(st), child_path(parent, key), true)))
        }
        _ => Ok(None),
    }
}

fn child_path(parent: &Path, key: &str) -> Path {
    let mut p = parent.to_vec();
    p.push(key.to_string());
    p.into()
}

/// §6.3: `s` is a self-reference answered by rule 0, which E23 rule 1 never
/// drops: the view maps a field whose path is `s`'s own, an ancestor's or one
/// inside it, to the non-EMPTY substitute below the very entry `s` is written
/// in.
fn rule0_answered(s: &Rc<Subst>, view: &View) -> bool {
    let n = s.path.len();
    let id = addr(s);
    view.mappings().any(|(p, sub)| {
        let m = n.min(p.len());
        s.path[..m] == p[..m] && !sub.is_empty() && sub.owned().contains(&id)
    })
}

/// A walk's result as stack entries: a multi-entry result (a partial stack,
/// or an unresolved one) gives its entries.
fn entries(r: &Val) -> Vec<Val> {
    match r {
        Val::Partial(p) => (*p.stack).clone(),
        Val::Unresolved(u) => match &u.stack {
            Some(st) => (**st).clone(),
            None => vec![r.clone()],
        },
        _ => vec![r.clone()],
    }
}

/// A memoized result that must not answer the second descent (§5.3, J7): an
/// object, a multi-entry stack, or a list. A scalar or a value kept
/// unresolved still answers.
fn keyed(r: &Res) -> bool {
    match r {
        Some(Val::Obj(_) | Val::Partial(_) | Val::Lst(_)) => true,
        Some(Val::Unresolved(u)) => u.stack.is_some(),
        _ => false,
    }
}

/// §8.2: a partial stack with an object on top that keeps an unresolved
/// value below it (a kept stack).
fn kept_unresolved(v: &Res) -> bool {
    match v {
        Some(Val::Partial(p)) => p.stack[0].is_obj() && p.stack[1..].iter().any(Val::is_unresolved),
        _ => false,
    }
}

/// §8.2: a kept stack (a multi-entry result with an entry kept unresolved)
/// that carries ignored fallbacks (§5.5).
fn kept_carrying(r: &Res) -> bool {
    match r {
        Some(Val::Unresolved(u)) => stack_keeps(&**u) && stack_carries(&**u),
        Some(Val::Partial(p)) => stack_keeps(&**p) && stack_carries(&**p),
        _ => false,
    }
}

/// §8.2: a multi-entry value kept unresolved with an object on top that does
/// not carry ignored fallbacks (Lightbend's ConfigDelayedMergeObject that its
/// reference substitutes).
fn pending_object(x: &Unresolved) -> bool {
    x.stack
        .as_ref()
        .is_some_and(|st| st.len() > 1 && st[0].is_obj() && !stack_carries(x))
}

/// §3.2 W2: key `k` of the merged value `st` (top first) ignores fallbacks:
/// walking the entries from the top, an object entry has `k` with a stack
/// that ignores fallbacks before an entry that is not an object is reached.
fn peek_ignores(st: &[Val], k: &str) -> bool {
    for layer in st {
        let Val::Obj(o) = layer else {
            return false;
        };
        if o.get_field(k)
            .is_some_and(|f| stack_ignores_fallbacks(&f.stack))
        {
            return true;
        }
    }
    false
}

/// §3.2 W2: `e` is a non-empty object every key of which `merged` already
/// has with a stack that ignores fallbacks. `merged` is a single object, or
/// a kept stack (§8.2) with an object on top, whose keys are judged by the
/// peek. `kept` is the walk's own flag: an entry kept unresolved was folded.
fn shadowed(merged: &[Val], e: &Val, kept: bool) -> bool {
    let (Val::Obj(_), Val::Obj(e)) = (&merged[0], e) else {
        return false;
    };
    if merged.len() > 1 && !kept {
        return false;
    }
    let keys = e.field_keys();
    !keys.is_empty() && keys.iter().all(|k| peek_ignores(merged, k))
}

fn sub_key(s: &Subst) -> String {
    let mut key = path_key(&s.path);
    if s.list_suffix {
        key.push_str("[]");
    }
    key
}

/// §6.3: a re-entry no member caught; `s` closes the cycle.
fn cycle(s: &Subst) -> Error {
    Error::Cycle {
        key: sub_key(s),
        at: (s.line, s.col),
    }
}

/// What `s` stands for nests deeper than a value may (host depth, not one of
/// the model's limits).
fn too_deep(s: &Subst) -> Error {
    Error::ValueTooDeep {
        key: sub_key(s),
        at: (s.line, s.col),
    }
}

/// §7.2 step 4: nothing found for the required `s`.
fn undefined(s: &Subst, detail: &str) -> Error {
    Error::Undefined {
        key: sub_key(s),
        detail: detail.to_string(),
        at: (s.line, s.col),
    }
}

/// §8.2 / J7: a lookup met a value kept unresolved below an object before the
/// path was decided. The path is the requested one, as in Lightbend's
/// NotResolved.
fn not_resolved(requested: &Path) -> Error {
    Error::NotResolved {
        path: path_key(requested),
    }
}

/// §8.2: an unresolved merge with an object on top next to a list.
fn pending_next_to_list(c: &Concat) -> Sig {
    Sig::Error(Error::NotResolved {
        path: path_key(&c.fpath),
    })
}
