//! The resolve memo (xx.hocon `docs/resolution-model.md` §5).
//!
//! Tables per resolve, none keyed by a value's path (§5.3 "never cache
//! values by path"):
//!
//! - `subst`: `Subst` occurrence → result of its unrestricted resolution
//!   (§5.1), with the view it was computed in;
//! - `concat`: (`Concat`, mappings strictly below its field) → result (§5.2);
//! - `stack`: (slot, stack in the view, mappings at or below the slot,
//!   restriction) → result of the stack walk (§5.3);
//! - `raw_stack` / `raw_subst`: the restricted results computed while `find`
//!   looks a path through a kept stack up again (§5.3, §11 J7); only that
//!   second descent reads them;
//! - `not_found`: (path, view, inside the second descent) of a lookup that
//!   Lightbend's peek gave up on (§3.4, §11 J1). It holds no value.
//!
//! Abandoned work (§5.4) is discarded by rolling back to a [`Memo::mark`]:
//! every first write of a key is journalled (§10.2 item 4), so a rollback
//! costs only the entries written since the mark.

use std::collections::HashMap;
use std::rc::Rc;

use super::values::{addr, ById, Path, Res, Rest, Slot, Stack, Subst, Val};
use super::views::{View, ViewKey};

/// (slot, stack in the view, view mappings at or below the slot, restriction).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct StackKey {
    pub slot: ById<Slot>,
    pub stack: usize,
    pub below: ViewKey,
    pub restrict: Option<Rest>,
}

/// (substitution, view mappings, restriction).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct RawSubstKey {
    pub subst: usize,
    pub view: ViewKey,
    pub restrict: Rest,
}

/// (concatenation, view mappings strictly below its field).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ConcatKey {
    pub concat: usize,
    pub below: ViewKey,
}

/// (path looked up, view mappings, inside J7's second descent).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct NotFoundKey {
    pub path: Path,
    pub view: ViewKey,
    pub raw: bool,
}

enum Entry {
    Subst(usize),
    Concat(ConcatKey),
    Stack(StackKey),
    RawStack(StackKey),
    RawSubst(RawSubstKey),
    NotFound(NotFoundKey),
}

#[derive(Default)]
pub(crate) struct Memo {
    subst: HashMap<usize, (Rc<Subst>, Res, View)>,
    concat: HashMap<ConcatKey, (Val, Val)>,
    stack: HashMap<StackKey, (Val, Stack)>,
    raw_stack: HashMap<StackKey, (Val, Stack)>,
    raw_subst: HashMap<RawSubstKey, (Rc<Subst>, Res)>,
    not_found: HashMap<NotFoundKey, ()>,
    journal: Vec<Entry>,
}

impl Memo {
    // ---- §5.4 rollback

    pub(crate) fn mark(&self) -> usize {
        self.journal.len()
    }

    /// Discard every entry written since `mark`.
    pub(crate) fn rollback(&mut self, mark: usize) {
        while self.journal.len() > mark {
            match self.journal.pop().expect("a journal entry") {
                Entry::Subst(k) => {
                    self.subst.remove(&k);
                }
                Entry::Concat(k) => {
                    self.concat.remove(&k);
                }
                Entry::Stack(k) => {
                    self.stack.remove(&k);
                }
                Entry::RawStack(k) => {
                    self.raw_stack.remove(&k);
                }
                Entry::RawSubst(k) => {
                    self.raw_subst.remove(&k);
                }
                Entry::NotFound(k) => {
                    self.not_found.remove(&k);
                }
            }
        }
    }

    // ---- §5.1 substitutions

    pub(crate) fn subst(&self, s: &Rc<Subst>) -> Option<(Res, View)> {
        self.subst
            .get(&addr(s))
            .map(|(_, r, v)| (r.clone(), v.clone()))
    }

    pub(crate) fn has_subst(&self, s: &Rc<Subst>) -> bool {
        self.subst.contains_key(&addr(s))
    }

    pub(crate) fn put_subst(&mut self, s: &Rc<Subst>, result: Res, view: View) {
        let k = addr(s);
        if self.subst.insert(k, (s.clone(), result, view)).is_none() {
            self.journal.push(Entry::Subst(k));
        }
    }

    // ---- §5.2 concatenations

    pub(crate) fn concat(&self, key: &ConcatKey) -> Option<Val> {
        self.concat.get(key).map(|(_, r)| r.clone())
    }

    pub(crate) fn put_concat(&mut self, key: ConcatKey, c: Val, result: Val) {
        if self.concat.insert(key.clone(), (c, result)).is_none() {
            self.journal.push(Entry::Concat(key));
        }
    }

    // ---- §5.3 stacks

    pub(crate) fn stack(&self, key: &StackKey) -> Option<Val> {
        self.stack.get(key).map(|(r, _)| r.clone())
    }

    pub(crate) fn put_stack(&mut self, key: StackKey, st: Stack, result: Val) {
        if self.stack.insert(key.clone(), (result, st)).is_none() {
            self.journal.push(Entry::Stack(key));
        }
    }

    // ---- §5.3 / J7: the second descent through a kept stack

    pub(crate) fn raw_stack(&self, key: &StackKey) -> Option<Val> {
        self.raw_stack.get(key).map(|(r, _)| r.clone())
    }

    pub(crate) fn put_raw_stack(&mut self, key: StackKey, st: Stack, result: Val) {
        if self.raw_stack.insert(key.clone(), (result, st)).is_none() {
            self.journal.push(Entry::RawStack(key));
        }
    }

    pub(crate) fn raw_subst(&self, key: &RawSubstKey) -> Option<Res> {
        self.raw_subst.get(key).map(|(_, r)| r.clone())
    }

    pub(crate) fn put_raw_subst(&mut self, key: RawSubstKey, s: &Rc<Subst>, result: Res) {
        if self
            .raw_subst
            .insert(key.clone(), (s.clone(), result))
            .is_none()
        {
            self.journal.push(Entry::RawSubst(key));
        }
    }

    // ---- §3.4 / J1: a path the peek gave up on stays not found, per view

    pub(crate) fn not_found(&self, key: &NotFoundKey) -> bool {
        self.not_found.contains_key(key)
    }

    pub(crate) fn put_not_found(&mut self, key: NotFoundKey) {
        if self.not_found.insert(key.clone(), ()).is_none() {
            self.journal.push(Entry::NotFound(key));
        }
    }
}
