//! Look-back views (xx.hocon `docs/resolution-model.md` §4).
//!
//! A [`View`] maps slots to a **substitute**: the part of the slot's stack
//! below the entry being resolved, or EMPTY when there is nothing below. A
//! `${}` written in a stack entry is resolved in a view where its own slot
//! shows only what is below it; that is the whole of "look-back".
//!
//! A view maps a document slot by identity (through its origin, §3.4), and a
//! synthesized slot, a merged leaf, by its path and the entry instances it is
//! built from (§3.5). Only the document-slot mappings count for the cycle
//! markers ([`View::slot_key`], §6.1), which keeps resolution finite (§10.1).
//! [`Substitutes`] hands out one substitute per `(stack, index)` (§4.2),
//! folded only when a lookup reads it (§10.2 item 3).

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::objects::fold_entries;
use super::values::{addr, Path, Slot, Stack, Val};

/// What a view maps a slot to.
#[derive(Clone)]
pub(crate) enum Substitute {
    /// The entries below, as a stack.
    Stack(Stack),
    /// EMPTY: nothing below the entry the substitute stands under (§4.2).
    Empty,
}

/// `substitute(st, start)` (§4.2) as a reference: the entries `st[start..]`
/// as one substitute, folded only when a lookup first reads them (§10.2
/// item 3). Its identity is the substitute's identity.
pub(crate) struct Below {
    st: Stack,
    start: usize,
    value: OnceCell<Substitute>,
    owned: OnceCell<Rc<HashSet<usize>>>,
}

impl Below {
    /// EMPTY (nothing below the entry), without folding anything.
    pub(crate) fn is_empty(&self) -> bool {
        self.start >= self.st.len()
    }

    /// The `Subst` occurrences (by identity) written inside the entry this
    /// substitute stands under: the ones its look-back answers (§4.4 own
    /// path, §6.3 rule 0).
    pub(crate) fn owned(&self) -> Rc<HashSet<usize>> {
        self.owned
            .get_or_init(|| Rc::new(substs_in(&self.st[self.start - 1])))
            .clone()
    }

    /// EMPTY when there are no entries, the entry itself when there is one,
    /// else their fold (computed once).
    pub(crate) fn value(&self) -> Substitute {
        self.value
            .get_or_init(|| {
                let rest = &self.st[self.start..];
                match rest.len() {
                    0 => Substitute::Empty,
                    1 => Substitute::Stack(Rc::new(rest.to_vec())),
                    _ => Substitute::Stack(Rc::new(fold_entries(rest))),
                }
            })
            .clone()
    }
}

/// The `Subst` occurrences (by identity) inside a value.
fn substs_in(v: &Val) -> HashSet<usize> {
    let mut out = HashSet::new();
    let mut todo: Vec<Val> = vec![v.clone()];
    while let Some(x) = todo.pop() {
        match &x {
            Val::Subst(s) => {
                out.insert(addr(s));
            }
            Val::Concat(c) => todo.extend(c.pieces.iter().cloned()),
            Val::Lst(l) => todo.extend(l.items.iter().cloned()),
            Val::Obj(o) => {
                for s in o.fields().values() {
                    todo.extend(s.stack.iter().cloned());
                }
            }
            _ => {}
        }
    }
    out
}

/// How a view keys a slot: a document slot by its origin's identity, a
/// merged leaf by its path and entry instances (§3.5).
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum MapKey {
    Doc(usize),
    Synth(Path, Rc<[usize]>),
}

fn mapping_key(slot: &Rc<Slot>) -> MapKey {
    if slot.synth {
        MapKey::Synth(slot.path.clone(), Slot::content(slot))
    } else {
        MapKey::Doc(addr(&Slot::origin(slot)))
    }
}

/// A set of (mapping key, substitute identity) pairs: a view's identity for
/// memo keys and markers. Compared as a set (sorted), hashed once.
#[derive(Clone)]
pub(crate) struct ViewKey {
    items: Rc<[(MapKey, usize)]>,
    hash: u64,
}

impl ViewKey {
    fn of(mut items: Vec<(MapKey, usize)>) -> ViewKey {
        items.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        items.hash(&mut h);
        ViewKey {
            items: items.into(),
            hash: h.finish(),
        }
    }

    fn empty() -> ViewKey {
        ViewKey::of(Vec::new())
    }
}

impl PartialEq for ViewKey {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
            && (Rc::ptr_eq(&self.items, &other.items) || self.items == other.items)
    }
}

impl Eq for ViewKey {}

impl Hash for ViewKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.hash.hash(h)
    }
}

struct Mapping {
    key: MapKey,
    sub: Rc<Below>,
    path: Path,
    doc: bool,
    /// Keeps the mapped slot (and so the identities its key names) alive.
    _slot: Rc<Slot>,
}

/// A view's mappings to EMPTY, as (slot path, substitute).
pub(crate) type Empties = Rc<Vec<(Path, Rc<Below>)>>;

struct ViewData {
    m: Vec<Mapping>,
    key: ViewKey,
    slot_key: ViewKey,
    empties: OnceCell<Empties>,
}

/// An immutable map to substitutes (§4.1). Two views are equal when they map
/// the same slots and paths to the same substitute instances, which is what
/// [`View::key`] captures; [`View::slot_key`] is the document-slot part.
#[derive(Clone)]
pub(crate) struct View(Rc<ViewData>);

impl View {
    /// The root view: it maps nothing.
    pub(crate) fn root() -> View {
        View::from(Vec::new())
    }

    fn from(m: Vec<Mapping>) -> View {
        let key = ViewKey::of(m.iter().map(|x| (x.key.clone(), addr(&x.sub))).collect());
        let slot_key = ViewKey::of(
            m.iter()
                .filter(|x| x.doc)
                .map(|x| (x.key.clone(), addr(&x.sub)))
                .collect(),
        );
        View(Rc::new(ViewData {
            m,
            key,
            slot_key,
            empties: OnceCell::new(),
        }))
    }

    pub(crate) fn key(&self) -> &ViewKey {
        &self.0.key
    }

    pub(crate) fn slot_key(&self) -> &ViewKey {
        &self.0.slot_key
    }

    fn find(&self, slot: &Rc<Slot>) -> Option<&Mapping> {
        if self.0.m.is_empty() {
            return None;
        }
        let k = mapping_key(slot);
        self.0.m.iter().find(|x| x.key == k)
    }

    /// The slot's substitute, or None when the view does not map it.
    pub(crate) fn get(&self, slot: &Rc<Slot>) -> Option<Substitute> {
        self.find(slot).map(|x| x.sub.value())
    }

    /// The slot's substitute as a reference, without folding it.
    pub(crate) fn substitute_of(&self, slot: &Rc<Slot>) -> Option<Rc<Below>> {
        self.find(slot).map(|x| x.sub.clone())
    }

    /// Every mapping, as (slot path, substitute), without folding any.
    pub(crate) fn mappings(&self) -> impl Iterator<Item = (&Path, &Rc<Below>)> {
        self.0.m.iter().map(|x| (&x.path, &x.sub))
    }

    pub(crate) fn with(&self, slot: &Rc<Slot>, sub: Rc<Below>) -> View {
        let key = mapping_key(slot);
        let mut m: Vec<Mapping> = Vec::with_capacity(self.0.m.len() + 1);
        let mut replaced = false;
        for x in &self.0.m {
            if x.key == key {
                replaced = true;
                m.push(Mapping {
                    key: key.clone(),
                    sub: sub.clone(),
                    path: slot.path.clone(),
                    doc: !slot.synth,
                    _slot: slot.clone(),
                });
            } else {
                m.push(Mapping {
                    key: x.key.clone(),
                    sub: x.sub.clone(),
                    path: x.path.clone(),
                    doc: x.doc,
                    _slot: x._slot.clone(),
                });
            }
        }
        if !replaced {
            m.push(Mapping {
                key,
                sub,
                path: slot.path.clone(),
                doc: !slot.synth,
                _slot: slot.clone(),
            });
        }
        View::from(m)
    }

    /// The mappings to EMPTY, as (slot path, substitute), listed once per
    /// view (§4.3).
    pub(crate) fn empties(&self) -> Empties {
        self.0
            .empties
            .get_or_init(|| {
                Rc::new(
                    self.0
                        .m
                        .iter()
                        .filter(|x| x.sub.is_empty())
                        .map(|x| (x.path.clone(), x.sub.clone()))
                        .collect(),
                )
            })
            .clone()
    }

    /// The slot paths this view maps strictly below `path` (§3.4).
    pub(crate) fn paths_below(&self, path: &[String]) -> Vec<Path> {
        let n = path.len();
        self.0
            .m
            .iter()
            .filter(|x| x.path.len() > n && x.path[..n] == *path)
            .map(|x| x.path.clone())
            .collect()
    }

    /// The mappings of slots at (or, with `strict`, strictly) below `path`:
    /// the part of the view a memo entry depends on (§5.2, §5.3).
    pub(crate) fn below(&self, path: &[String], strict: bool) -> ViewKey {
        if self.0.m.is_empty() {
            return self.0.key.clone();
        }
        let n = path.len();
        let items: Vec<(MapKey, usize)> = self
            .0
            .m
            .iter()
            .filter(|x| x.path.len() >= n && x.path[..n] == *path && (x.path.len() > n || !strict))
            .map(|x| (x.key.clone(), addr(&x.sub)))
            .collect();
        if items.is_empty() {
            return ViewKey::empty();
        }
        ViewKey::of(items)
    }
}

/// One [`Below`] per `(st, start)` (§4.2: the same `(st, i)` always gives the
/// same substitute instance). It holds every stack it was asked for, so a
/// stack's identity stays unique for the resolve.
#[derive(Default)]
pub(crate) struct Substitutes {
    cache: HashMap<(usize, usize), (Stack, Rc<Below>)>,
}

impl Substitutes {
    pub(crate) fn get(&mut self, st: &Stack, start: usize) -> Rc<Below> {
        self.cache
            .entry((addr(st), start))
            .or_insert_with(|| {
                (
                    st.clone(),
                    Rc::new(Below {
                        st: st.clone(),
                        start,
                        value: OnceCell::new(),
                        owned: OnceCell::new(),
                    }),
                )
            })
            .1
            .clone()
    }
}
