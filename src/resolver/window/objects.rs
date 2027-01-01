//! Objects and the two ways values combine while resolving
//! (xx.hocon `docs/resolution-model.md` §1.3, §2.1, §5.5, §10.2).
//!
//! An object is read through [`Obj::get_field`] / [`Obj::field_keys`] /
//! [`Obj::fields`]. Objects built while resolving are lazy (§10.2): the merge
//! overlay, the restricted patch, and the §5.5 substituted object. They
//! compute a field only when it is asked for, and the full field map only
//! when the object is iterated.
//!
//! - [`fallback`] (§2.1) puts one stack on top of another; an object merge is
//!   the lazy overlay of §10.2 item 1, whose merged keys are synthesized
//!   slots (§3.5).
//! - [`join`] / [`consolidate`] (§1.3) join the pieces of a concatenation
//!   when it resolves.
//!
//! Nothing here mutates an input, except an overlay that the walk or the
//! concatenation that made it still owns (§10.2 item 1).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use indexmap::IndexMap;

use super::error::Error;
use crate::value::{ScalarType, ScalarValue};

use super::values::{
    addr, carries_stack, field_resolved, is_inert, max_depth, stack_ignores_fallbacks, Lst, Path,
    Slot, Subst, Unresolved, Val,
};

/// The keys of an overlay that an outer one walked first: the outer list and
/// the prefix length (§10.2 item 6).
type KeyPrefix = (Rc<RefCell<Vec<String>>>, usize);

/// An overlay's index from keys to layers.
#[derive(Default)]
enum Index {
    /// Not asked for yet.
    #[default]
    Unknown,
    /// Not indexed: the layers are scanned.
    Scan,
    /// Key → the layers that hold it, top first.
    Built(HashMap<String, Rc<[Rc<Obj>]>>),
}

/// An object's field map, key order kept.
pub(crate) type Fields = Rc<IndexMap<String, Rc<Slot>>>;

/// An object (§1.1), with the answers §10.2 computes once per object.
pub(crate) struct Obj {
    kind: Kind,
    res: Cell<Option<bool>>,
    car: Cell<Option<bool>>,
    inert: Cell<Option<bool>>,
    unres: RefCell<Option<Rc<Vec<String>>>>,
    carl: RefCell<Option<Rc<Vec<String>>>>,
    flagc: Cell<Option<bool>>,
    /// [`Val::depth`], kept while an overlay is still extended.
    depth: Cell<usize>,
}

enum Kind {
    /// A parsed object, or one a resolve built: `flag` is ignoresFallbacks.
    Plain { fields: Fields, flag: bool },
    /// §3.4 restricted object: `base` with one key replaced (`field`) or
    /// removed (`field` is None), without copying the other keys.
    Patch {
        base: Rc<Obj>,
        key: String,
        field: Option<Rc<Slot>>,
        fields: RefCell<Option<Fields>>,
        keys: RefCell<Option<Rc<Vec<String>>>>,
    },
    /// §10.2 item 1: object layers, top first, merged on demand.
    Overlay(Overlay),
    /// §5.5: `base` as the substitution `subst` returns it, at `path`.
    Substituted(Substituted),
}

struct Overlay {
    layers: RefCell<VecDeque<Rc<Obj>>>,
    set_flag: Option<bool>,
    /// True for the overlay one concatenation's object joins build (§1.3
    /// rule 1, [`consolidate`]): its fields are folded join by join.
    chain: Cell<bool>,
    cache: RefCell<HashMap<String, Option<Rc<Slot>>>>,
    fields: RefCell<Option<Fields>>,
    keys: RefCell<Option<Rc<Vec<String>>>>,
    /// §10.2 item 6: the keys of an overlay that an outer one walked first,
    /// as a prefix of the outer list.
    kref: RefCell<Option<KeyPrefix>>,
    /// §10.2 item 1: each key's layers (top first), decided once
    /// ([`Overlay::index_layers`]).
    index: RefCell<Index>,
}

struct Substituted {
    base: Rc<Obj>,
    subst: Rc<Subst>,
    path: Path,
    cache: RefCell<HashMap<String, Option<Rc<Slot>>>>,
    fields: RefCell<Option<Fields>>,
}

impl Obj {
    fn make(kind: Kind) -> Rc<Obj> {
        let held = |s: &Rc<Slot>| 1 + max_depth(&s.stack);
        let depth = match &kind {
            Kind::Plain { fields, .. } => fields.values().map(held).max().unwrap_or(1),
            Kind::Patch { base, field, .. } => base.depth().max(field.as_ref().map_or(1, held)),
            Kind::Overlay(o) => o
                .layers
                .borrow()
                .iter()
                .map(|l| l.depth())
                .max()
                .unwrap_or(1),
            Kind::Substituted(s) => s.base.depth(),
        };
        Rc::new(Obj {
            depth: Cell::new(depth),
            kind,
            res: Cell::new(None),
            car: Cell::new(None),
            inert: Cell::new(None),
            unres: RefCell::new(None),
            carl: RefCell::new(None),
            flagc: Cell::new(None),
        })
    }

    pub(crate) fn plain(fields: IndexMap<String, Rc<Slot>>, flag: bool) -> Rc<Obj> {
        Obj::make(Kind::Plain {
            fields: Rc::new(fields),
            flag,
        })
    }

    pub(crate) fn plain_shared(fields: Fields, flag: bool) -> Rc<Obj> {
        Obj::make(Kind::Plain { fields, flag })
    }

    pub(crate) fn patch(base: &Rc<Obj>, key: &str, field: Option<Rc<Slot>>) -> Rc<Obj> {
        Obj::make(Kind::Patch {
            base: base.clone(),
            key: key.to_string(),
            field,
            fields: RefCell::new(None),
            keys: RefCell::new(None),
        })
    }

    pub(crate) fn overlay(layers: Vec<Rc<Obj>>, flag: Option<bool>) -> Rc<Obj> {
        Obj::make(Kind::Overlay(Overlay {
            layers: RefCell::new(layers.into()),
            set_flag: flag,
            chain: Cell::new(false),
            cache: RefCell::new(HashMap::new()),
            fields: RefCell::new(None),
            keys: RefCell::new(None),
            kref: RefCell::new(None),
            index: RefCell::default(),
        }))
    }

    pub(crate) fn substituted(base: &Rc<Obj>, subst: &Rc<Subst>, path: Path) -> Rc<Obj> {
        Obj::make(Kind::Substituted(Substituted {
            base: base.clone(),
            subst: subst.clone(),
            path,
            cache: RefCell::new(HashMap::new()),
            fields: RefCell::new(None),
        }))
    }

    /// See [`Val::depth`].
    pub(crate) fn depth(&self) -> usize {
        self.depth.get()
    }

    pub(crate) fn is_overlay(&self) -> bool {
        matches!(self.kind, Kind::Overlay(_))
    }

    pub(crate) fn is_substituted(&self) -> bool {
        matches!(self.kind, Kind::Substituted(_))
    }

    /// A §5.5 wrapper's base (`None` for any other object).
    pub(crate) fn substituted_base(&self) -> Option<&Rc<Obj>> {
        match &self.kind {
            Kind::Substituted(s) => Some(&s.base),
            _ => None,
        }
    }

    /// §1.2 ignoresFallbacks, computed from this object's own parts.
    fn flag_now(&self) -> bool {
        match &self.kind {
            Kind::Plain { flag, .. } => *flag,
            Kind::Patch { base, .. } => base.flag(),
            Kind::Overlay(o) => match o.set_flag {
                Some(f) => f,
                None => o.layers.borrow().back().is_some_and(|l| l.flag()),
            },
            Kind::Substituted(_) => false,
        }
    }

    /// Key `k`'s field from what is already known: `Err` names a wrapped
    /// object whose field of `k` is needed first. `fold` is where an earlier
    /// call for the same key stopped.
    fn try_field(&self, k: &str, fold: &mut Fold) -> Field {
        match &self.kind {
            Kind::Plain { fields, .. } => Ok(fields.get(k).cloned()),
            Kind::Patch {
                base, key, field, ..
            } => {
                if k == key {
                    return Ok(field.clone());
                }
                known_field(base, k)
            }
            Kind::Overlay(o) => o.fold_field(k, fold),
            Kind::Substituted(s) => s.field(k),
        }
    }

    fn field_keys_now(self: &Rc<Self>) -> Rc<Vec<String>> {
        match &self.kind {
            Kind::Plain { fields, .. } => Rc::new(fields.keys().cloned().collect()),
            Kind::Patch {
                base,
                key,
                field,
                keys,
                ..
            } => {
                if let Some(k) = keys.borrow().as_ref() {
                    return k.clone();
                }
                // §10.2 item 6: the base's keys, the removed one left out.
                let out = if field.is_none() {
                    Rc::new(
                        base.field_keys()
                            .iter()
                            .filter(|x| *x != key)
                            .cloned()
                            .collect(),
                    )
                } else {
                    base.field_keys()
                };
                *keys.borrow_mut() = Some(out.clone());
                out
            }
            Kind::Overlay(_) => overlay_keys(self),
            Kind::Substituted(s) => s.base.field_keys(),
        }
    }

    fn fields_now(self: &Rc<Self>) -> Fields {
        match &self.kind {
            Kind::Plain { fields, .. } => fields.clone(),
            Kind::Patch {
                base,
                key,
                field,
                fields,
                ..
            } => {
                if let Some(f) = fields.borrow().as_ref() {
                    return f.clone();
                }
                let mut out: IndexMap<String, Rc<Slot>> = (*base.fields()).clone();
                match field {
                    None => {
                        out.shift_remove(key);
                    }
                    Some(f) => {
                        out.insert(key.clone(), f.clone());
                    }
                }
                let out = Rc::new(out);
                *fields.borrow_mut() = Some(out.clone());
                out
            }
            Kind::Overlay(o) => {
                if let Some(f) = o.fields.borrow().as_ref() {
                    return f.clone();
                }
                // Each key's field is the one get_field folds (§10.2 item 1:
                // the same entries, the same item 9 skip, the same F2 stop),
                // through an index from keys to layers, so no key is asked of
                // a layer that does not hold it.
                self.index_for_iteration();
                let keys = self.field_keys();
                let mut out = IndexMap::with_capacity(keys.len());
                for k in keys.iter() {
                    if let Some(s) = self.get_field(k) {
                        out.insert(k.clone(), s);
                    }
                }
                let out = Rc::new(out);
                *o.fields.borrow_mut() = Some(out.clone());
                out
            }
            Kind::Substituted(s) => {
                if let Some(f) = s.fields.borrow().as_ref() {
                    return f.clone();
                }
                self.index_for_iteration();
                let keys = s.base.field_keys();
                let mut out = IndexMap::with_capacity(keys.len());
                for k in keys.iter() {
                    if let Some(f) = self.get_field(k) {
                        out.insert(k.clone(), f);
                    }
                }
                let out = Rc::new(out);
                *s.fields.borrow_mut() = Some(out.clone());
                out
            }
        }
    }

    /// §1.2: every field holds one resolved entry.
    fn is_resolved_now(&self) -> bool {
        if let Some(r) = self.res.get() {
            return r;
        }
        let r = match &self.kind {
            Kind::Plain { fields, .. } => fields.values().all(|s| field_resolved(s)),
            Kind::Patch { .. } | Kind::Overlay(_) => {
                if let Kind::Overlay(o) = &self.kind {
                    if o.layers.borrow().iter().all(|l| l.is_resolved()) {
                        self.res.set(Some(true));
                        return true;
                    }
                }
                self.unresolved_keys().is_empty()
            }
            Kind::Substituted(s) => s.base.is_resolved(),
        };
        self.res.set(Some(r));
        r
    }

    /// The keys whose field is not a single resolved value (§10.2 item 5),
    /// without building a lazy object's field map.
    fn unresolved_keys_now(&self) -> Rc<Vec<String>> {
        if let Some(u) = self.unres.borrow().as_ref() {
            return u.clone();
        }
        let out: Vec<String> = match &self.kind {
            Kind::Plain { fields, .. } => fields
                .iter()
                .filter(|(_, s)| !field_resolved(s))
                .map(|(k, _)| k.clone())
                .collect(),
            Kind::Patch {
                base, key, field, ..
            } => {
                let mut out: Vec<String> = base
                    .unresolved_keys()
                    .iter()
                    .filter(|k| *k != key)
                    .cloned()
                    .collect();
                if field.as_ref().is_some_and(|f| !field_resolved(f)) {
                    out.push(key.clone());
                }
                out
            }
            Kind::Overlay(o) => {
                // A key resolved in every layer that has it is resolved in
                // the merge (F2 / F5 / F6 keep it so); a resolved layer, or a
                // layer met twice, is not looked at again.
                let mut seen: HashSet<String> = HashSet::new();
                let mut met: HashSet<usize> = HashSet::new();
                let mut out = Vec::new();
                let layers: Vec<Rc<Obj>> = o.layers.borrow().iter().cloned().collect();
                for layer in &layers {
                    if met.contains(&addr(layer)) || layer.is_resolved() {
                        continue;
                    }
                    met.insert(addr(layer));
                    for k in layer.unresolved_keys().iter() {
                        if !seen.insert(k.clone()) {
                            continue;
                        }
                        if let Some(s) = self.get_field(k) {
                            if !field_resolved(&s) {
                                out.push(k.clone());
                            }
                        }
                    }
                }
                out
            }
            Kind::Substituted(s) => (*s.base.unresolved_keys()).clone(),
        };
        let out = Rc::new(out);
        *self.unres.borrow_mut() = Some(out.clone());
        out
    }

    // ---- accessors
    //
    // The objects a resolve builds nest: a chain of concatenations onto the
    // field itself (`o = ${?o} {k = 1}` written N times) is an overlay over a
    // §5.5 wrapper over an overlay, N deep. Each accessor below answers from
    // its wrapped objects' answers, which it would ask for recursively, one
    // native frame per level. Instead, [`warm`] first computes the answer of
    // every wrapped object that has none yet, deepest first, with an explicit
    // work list; each of them then finds its own wrapped objects' answers
    // cached, and no call nests more than a constant number of frames.
    // Patches are walked in a loop. Every answer is computed exactly as
    // before, only in another order, so no value changes (theoretically: the
    // answers are functions of the objects, which do not change once built,
    // and an overlay a walk still extends drops its answers on each change).

    /// §1.2 ignoresFallbacks.
    pub(crate) fn flag(&self) -> bool {
        if let Kind::Patch { base, .. } = &self.kind {
            let mut b = base.clone();
            loop {
                let next = match &b.kind {
                    Kind::Patch { base, .. } => base.clone(),
                    _ => return b.flag_overlay(),
                };
                b = next;
            }
        }
        self.flag_overlay()
    }

    fn flag_overlay(&self) -> bool {
        if let Some(f) = self.flagc.get() {
            return f;
        }
        warm(self, Ask::Flag);
        let f = self.flag_now();
        if matches!(self.kind, Kind::Overlay(_)) {
            self.flagc.set(Some(f));
        }
        f
    }

    /// Key `k`'s field. The fields of the objects it depends on are
    /// computed first, from a work list, in the order a recursive fold would
    /// ask for them and no others: the work is that fold's (theoretically,
    /// per field, the objects the fold reaches, each once, since each keeps
    /// its answer), and the native stack does not grow with the nesting.
    pub(crate) fn get_field(&self, k: &str) -> Option<Rc<Slot>> {
        let mut fold = Fold::default();
        loop {
            let first = match self.try_field(k, &mut fold) {
                Ok(f) => return f,
                Err(first) => first,
            };
            let mut todo = vec![(first, Fold::default())];
            while let Some((o, fold)) = todo.last_mut() {
                match o.try_field(k, fold) {
                    Ok(_) => {
                        todo.pop();
                    }
                    Err(next) => todo.push((next, Fold::default())),
                }
            }
        }
    }

    /// Before every key of this object is asked for: index the overlay it
    /// is, or that it wraps (§10.2 item 1).
    fn index_for_iteration(&self) {
        let mut below: Rc<Obj> = match &self.kind {
            Kind::Plain { .. } => return,
            Kind::Overlay(o) => return o.index_layers(),
            Kind::Patch { base, .. } => base.clone(),
            Kind::Substituted(s) => s.base.clone(),
        };
        loop {
            let next = match &below.kind {
                Kind::Plain { .. } => return,
                Kind::Overlay(o) => return o.index_layers(),
                Kind::Patch { base, .. } => base.clone(),
                Kind::Substituted(s) => s.base.clone(),
            };
            below = next;
        }
    }

    /// The keys in order.
    pub(crate) fn field_keys(self: &Rc<Self>) -> Rc<Vec<String>> {
        warm(self, Ask::Keys);
        self.field_keys_now()
    }

    /// The number of keys, without listing them (§10.2 item 7).
    pub(crate) fn nkeys(self: &Rc<Self>) -> usize {
        let mut o = self.clone();
        let mut removed = 0;
        loop {
            let next = match &o.kind {
                Kind::Plain { fields, .. } => return fields.len() - removed,
                Kind::Overlay(_) => return o.field_keys().len() - removed,
                Kind::Patch {
                    base, key, field, ..
                } => {
                    if field.is_none() && base.get_field(key).is_some() {
                        removed += 1;
                    }
                    base.clone()
                }
                Kind::Substituted(s) => s.base.clone(),
            };
            o = next;
        }
    }

    /// The full field map. A lazy object builds it on first use.
    pub(crate) fn fields(self: &Rc<Self>) -> Fields {
        warm(self, Ask::Fields);
        self.fields_now()
    }

    /// §1.2: every field holds one resolved entry.
    pub(crate) fn is_resolved(&self) -> bool {
        if let Some(r) = self.res.get() {
            return r;
        }
        warm(self, Ask::Resolved);
        self.is_resolved_now()
    }

    /// The keys whose field is not a single resolved value (§10.2 item 5),
    /// without building a lazy object's field map.
    pub(crate) fn unresolved_keys(&self) -> Rc<Vec<String>> {
        if let Some(u) = self.unres.borrow().as_ref() {
            return u.clone();
        }
        warm(self, Ask::Resolved);
        self.unresolved_keys_now()
    }

    /// The keys whose stack carries ignored fallbacks (§5.5), without a
    /// field map for a lazy object (§10.2 item 7).
    pub(crate) fn carrying(self: &Rc<Self>) -> Rc<Vec<String>> {
        if let Some(c) = self.carl.borrow().as_ref() {
            return c.clone();
        }
        warm(self, Ask::Carrying);
        self.carrying_now()
    }

    /// The objects whose answer to `ask` this one's answer asks for: a
    /// patch's or a §5.5 wrapper's base, an overlay's layers (for its flag,
    /// only its bottom layer). An overlay lists its keys, and builds its
    /// field map, by walks of its own (item 6) that ask its layers key by
    /// key, so for those it names none.
    fn wrapped(&self, ask: Ask) -> Vec<Rc<Obj>> {
        match (&self.kind, ask) {
            (Kind::Plain { .. }, _) => Vec::new(),
            (Kind::Patch { base, .. }, _) => vec![base.clone()],
            (Kind::Overlay(o), Ask::Flag) => match o.set_flag {
                Some(_) => Vec::new(),
                None => o.layers.borrow().back().cloned().into_iter().collect(),
            },
            (Kind::Overlay(_), Ask::Keys | Ask::Fields) => Vec::new(),
            (Kind::Overlay(o), _) => o.layers.borrow().iter().cloned().collect(),
            (Kind::Substituted(_), Ask::Flag | Ask::Fields) => Vec::new(),
            (Kind::Substituted(s), _) => vec![s.base.clone()],
        }
    }

    /// Whether `ask` is answered without asking a wrapped object.
    fn answered(&self, ask: Ask) -> bool {
        match (&self.kind, ask) {
            (Kind::Plain { .. }, _) => true,
            (_, Ask::Resolved) => self.res.get().is_some() && self.unres.borrow().is_some(),
            (_, Ask::Carrying) => self.carl.borrow().is_some(),
            (Kind::Overlay(o), Ask::Flag) => o.set_flag.is_some() || self.flagc.get().is_some(),
            (Kind::Substituted(_), Ask::Flag) => true,
            (Kind::Overlay(o), Ask::Keys) => o.keys.borrow().is_some(),
            (Kind::Patch { keys, .. }, Ask::Keys) => keys.borrow().is_some(),
            (Kind::Overlay(o), Ask::Fields) => o.fields.borrow().is_some(),
            (Kind::Patch { fields, .. }, Ask::Fields) => fields.borrow().is_some(),
            (Kind::Substituted(s), Ask::Fields) => s.fields.borrow().is_some(),
            _ => false,
        }
    }

    fn answer(self: &Rc<Self>, ask: Ask) {
        match ask {
            Ask::Flag => {
                self.flag();
            }
            Ask::Keys => {
                self.field_keys();
            }
            Ask::Fields => {
                self.fields();
            }
            Ask::Resolved => {
                self.is_resolved();
                self.unresolved_keys();
            }
            Ask::Carrying => {
                self.carrying();
            }
        }
    }

    /// §5.5: flagged, or a child stack carries ignored fallbacks.
    pub(crate) fn carries(self: &Rc<Self>) -> bool {
        if let Some(c) = self.car.get() {
            return c;
        }
        let c = match &self.kind {
            Kind::Substituted(_) => false,
            _ => self.flag() || !self.carrying().is_empty(),
        };
        self.car.set(Some(c));
        c
    }

    /// The keys whose stack carries ignored fallbacks (§5.5), without a
    /// field map for a lazy object (§10.2 item 7).
    fn carrying_now(self: &Rc<Self>) -> Rc<Vec<String>> {
        if let Some(c) = self.carl.borrow().as_ref() {
            return c.clone();
        }
        let out: Vec<String> = match &self.kind {
            Kind::Plain { fields, .. } => fields
                .iter()
                .filter(|(_, s)| carries_stack(&s.stack))
                .map(|(k, _)| k.clone())
                .collect(),
            Kind::Patch {
                base, key, field, ..
            } => {
                let mut out: Vec<String> = base
                    .carrying()
                    .iter()
                    .filter(|k| *k != key)
                    .cloned()
                    .collect();
                if field.as_ref().is_some_and(|f| carries_stack(&f.stack)) {
                    out.push(key.clone());
                }
                out
            }
            Kind::Overlay(o) => {
                // A key that only the widest layer holds keeps that layer's
                // slot, so it carries exactly when it carries there; the
                // candidates are that layer's carrying keys and every key of
                // the other layers.
                let layers: Vec<Rc<Obj>> = o.layers.borrow().iter().cloned().collect();
                let mut widest = &layers[0];
                let mut best = widest.nkeys();
                for l in &layers[1..] {
                    let n = l.nkeys();
                    if n > best {
                        best = n;
                        widest = l;
                    }
                }
                let mut cand: Vec<String> = Vec::new();
                let mut seen: HashSet<String> = HashSet::new();
                for layer in &layers {
                    let keys = if Rc::ptr_eq(layer, widest) {
                        layer.carrying()
                    } else {
                        layer.field_keys()
                    };
                    for k in keys.iter() {
                        if seen.insert(k.clone()) {
                            cand.push(k.clone());
                        }
                    }
                }
                cand.into_iter()
                    .filter(|k| self.get_field(k).is_some_and(|s| carries_stack(&s.stack)))
                    .collect()
            }
            Kind::Substituted(_) => Vec::new(),
        };
        let out = Rc::new(out);
        *self.carl.borrow_mut() = Some(out.clone());
        out
    }

    /// §10.2 item 9: every entry of every field is inert.
    pub(crate) fn inert(self: &Rc<Self>) -> bool {
        if let Some(i) = self.inert.get() {
            return i;
        }
        self.index_for_iteration();
        let keys = self.field_keys();
        let mut ok = true;
        'keys: for k in keys.iter() {
            if let Some(s) = self.get_field(k) {
                for e in s.stack.iter() {
                    if !is_inert(e) {
                        ok = false;
                        break 'keys;
                    }
                }
            }
        }
        self.inert.set(Some(ok));
        ok
    }

    fn changed(&self) {
        self.flagc.set(None);
        self.res.set(None);
        self.car.set(None);
        self.inert.set(None);
        *self.unres.borrow_mut() = None;
        *self.carl.borrow_mut() = None;
        if let Kind::Overlay(o) = &self.kind {
            o.cache.borrow_mut().clear();
            *o.fields.borrow_mut() = None;
            *o.keys.borrow_mut() = None;
            *o.kref.borrow_mut() = None;
            *o.index.borrow_mut() = Index::Unknown;
        }
    }

    /// Add a bottom layer to an overlay, while the walk that made it still
    /// owns it (§3.2 W5: one overlay per walk).
    pub(crate) fn overlay_append(&self, layer: Rc<Obj>) {
        if let Kind::Overlay(o) = &self.kind {
            self.depth.set(self.depth().max(layer.depth()));
            o.layers.borrow_mut().push_back(layer);
            self.changed();
        }
    }

    /// Add a top layer to an overlay, while the concatenation that made it
    /// still owns it ([`consolidate`]).
    fn overlay_push_top(&self, layer: Rc<Obj>) {
        if let Kind::Overlay(o) = &self.kind {
            self.depth.set(self.depth().max(layer.depth()));
            o.layers.borrow_mut().push_front(layer);
            self.changed();
        }
    }

    fn set_chain(&self) {
        if let Kind::Overlay(o) = &self.kind {
            o.chain.set(true);
        }
    }
}

/// Lazy objects wrap each other as deep as a chain of concatenations is long
/// (see the accessors above), so the objects an object wraps are let go from
/// a work list too, not one native frame per level.
impl Drop for Obj {
    fn drop(&mut self) {
        let mut todo: Vec<Rc<Obj>> = Vec::new();
        self.take_wrapped(&mut todo);
        while let Some(o) = todo.pop() {
            if let Some(mut o) = Rc::into_inner(o) {
                o.take_wrapped(&mut todo);
            }
        }
    }
}

impl Obj {
    /// Move the wrapped objects that would be dropped with this one to `out`.
    fn take_wrapped(&mut self, out: &mut Vec<Rc<Obj>>) {
        match &mut self.kind {
            Kind::Plain { .. } => return,
            Kind::Overlay(o) => {
                *o.index.get_mut() = Index::Unknown; // it shares the layers
                out.extend(o.layers.get_mut().drain(..));
                return;
            }
            Kind::Patch { base, .. } | Kind::Substituted(Substituted { base, .. }) => {
                if Rc::strong_count(base) > 1 {
                    return;
                }
            }
        }
        let empty = Kind::Plain {
            fields: Rc::default(),
            flag: false,
        };
        if let Kind::Patch { base, .. } | Kind::Substituted(Substituted { base, .. }) =
            std::mem::replace(&mut self.kind, empty)
        {
            out.push(base);
        }
    }
}

/// An overlay of at most this many layers is scanned key by key instead of
/// indexed (§10.2 item 1).
const INDEX_ABOVE: usize = 8;

/// An overlay, or a §5.5 wrapper or a patch over one.
fn wraps_overlay(o: &Rc<Obj>) -> bool {
    let mut o = o.clone();
    loop {
        let next = match &o.kind {
            Kind::Overlay(_) => return true,
            Kind::Plain { .. } => return false,
            Kind::Patch { base, .. } => base.clone(),
            Kind::Substituted(s) => s.base.clone(),
        };
        o = next;
    }
}

/// A wrapped object's field of the key asked, or the object that must
/// compute it first ([`known_field`]).
type Field = Result<Option<Rc<Slot>>, Rc<Obj>>;

/// How far [`Overlay::fold_field`] got with one key, so that a fold that had
/// to wait for a layer's field goes on from that layer.
#[derive(Default)]
struct Fold {
    /// The indexed layers that hold the key; None: scan the overlay's own.
    layers: Option<Rc<[Rc<Obj>]>>,
    started: bool,
    /// The next layer to ask, from the top.
    next: usize,
    /// A concatenation's overlay: the fields met, top first.
    found: Vec<Rc<Slot>>,
    /// A walk's overlay: the first field met, and the fold so far when more
    /// than that field is in it.
    first: Option<Rc<Slot>>,
    st: Option<Vec<Val>>,
    /// §10.2 item 9: every entry folded so far, by identity, and whether a
    /// value kept unresolved was met.
    seen: HashSet<usize>,
    kept: bool,
}

/// `o`'s field of `k` if it is known without computing anything, else the
/// object (`o`, or the first below its patches) that must compute it.
fn known_field(o: &Rc<Obj>, k: &str) -> Field {
    let mut o = o.clone();
    loop {
        let next = match &o.kind {
            Kind::Plain { fields, .. } => return Ok(fields.get(k).cloned()),
            Kind::Patch {
                base, key, field, ..
            } => {
                if k == key {
                    return Ok(field.clone());
                }
                base.clone()
            }
            Kind::Overlay(ov) => {
                if let Some(f) = ov.fields.borrow().as_ref() {
                    return Ok(f.get(k).cloned());
                }
                if let Some(hit) = ov.cache.borrow().get(k) {
                    return Ok(hit.clone());
                }
                return Err(o.clone());
            }
            Kind::Substituted(sb) => {
                if let Some(f) = sb.fields.borrow().as_ref() {
                    return Ok(f.get(k).cloned());
                }
                if let Some(hit) = sb.cache.borrow().get(k) {
                    return Ok(hit.clone());
                }
                return Err(o.clone());
            }
        };
        o = next;
    }
}

/// What an accessor asks of an object (see [`warm`]).
#[derive(Clone, Copy)]
enum Ask {
    Flag,
    Keys,
    Fields,
    Resolved,
    Carrying,
}

/// Answer `ask` for every object `this` wraps, at any depth, that has no
/// answer yet, deepest first, without recursion: afterwards `this`'s own
/// answer asks only for answers already kept.
fn warm(this: &Obj, ask: Ask) {
    if this.answered(ask) {
        return;
    }
    let mut order: Vec<Rc<Obj>> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    let mut todo: Vec<(Rc<Obj>, bool)> =
        this.wrapped(ask).into_iter().map(|o| (o, false)).collect();
    while let Some((o, done)) = todo.pop() {
        if done {
            order.push(o);
            continue;
        }
        if o.answered(ask) || !seen.insert(addr(&o)) {
            continue;
        }
        let below = o.wrapped(ask);
        todo.push((o, true));
        todo.extend(below.into_iter().map(|b| (b, false)));
    }
    for o in &order {
        o.answer(ask);
    }
}

impl Overlay {
    /// §10.2 item 1: build the key index, once, when this overlay has more
    /// than eight layers (fewer are scanned: a constant per key) and none of
    /// them is an overlay, also under a §5.5 wrapper or a patch (listing
    /// nested overlays one by one walks what they share again). A layer holds
    /// a key exactly when the key is in its key list. Theoretically the index
    /// costs the sum of the layers' key counts, and so does the field map
    /// built through it.
    fn index_layers(&self) {
        if !matches!(*self.index.borrow(), Index::Unknown) {
            return;
        }
        let layers = self.layers.borrow();
        if layers.len() <= INDEX_ABOVE || layers.iter().any(wraps_overlay) {
            *self.index.borrow_mut() = Index::Scan;
            return;
        }
        let mut idx: HashMap<String, Vec<Rc<Obj>>> = HashMap::new();
        for layer in layers.iter() {
            for k in layer.field_keys().iter() {
                idx.entry(k.clone()).or_default().push(layer.clone());
            }
        }
        *self.index.borrow_mut() =
            Index::Built(idx.into_iter().map(|(k, ls)| (k, ls.into())).collect());
    }

    /// The layers to ask for key `k`, top first: those that hold it when the
    /// index is built; None: all of them.
    fn layers_for(&self, k: &str) -> Option<Rc<[Rc<Obj>]>> {
        match &*self.index.borrow() {
            Index::Built(idx) => Some(idx.get(k).cloned().unwrap_or_else(|| Rc::new([]))),
            Index::Unknown | Index::Scan => None,
        }
    }

    /// Key `k`'s field, kept once computed; `Err` names the layer whose field
    /// is not known yet, and the next call with the same `fold` goes on there.
    fn fold_field(&self, k: &str, fold: &mut Fold) -> Field {
        if let Some(f) = self.fields.borrow().as_ref() {
            return Ok(f.get(k).cloned());
        }
        if let Some(hit) = self.cache.borrow().get(k) {
            return Ok(hit.clone());
        }
        let chain = self.chain.get();
        if !fold.started {
            fold.started = true;
            if chain {
                // A concatenation's overlay is complete when it is first
                // read; a walk's may still grow, so only an iteration of it
                // builds the index.
                self.index_layers();
            }
            fold.layers = self.layers_for(k);
        }
        loop {
            // One layer at a time: the fold mostly stops early (F2), so the
            // layers below are not even listed.
            let layer = match &fold.layers {
                Some(ls) => ls.get(fold.next).cloned(),
                None => self.layers.borrow().get(fold.next).cloned(),
            };
            let Some(layer) = layer else { break };
            let f = known_field(&layer, k)?;
            fold.next += 1;
            let Some(f) = f else { continue };
            // §1.3 rule 1, §10.2 item 1: a concatenation's layers are the
            // objects it joined, top first, and each join folds the new
            // object over the result so far, so the slots down to the first
            // whose own stack ignores fallbacks (F2) are collected here and
            // folded bottom up. A walk's are folded in turn, top first, until
            // the fold ignores fallbacks.
            let stop = if chain {
                let stop = stack_ignores_fallbacks(&f.stack);
                fold.found.push(f);
                stop
            } else {
                fold.add(f)
            };
            if stop {
                break;
            }
        }
        let r = if chain {
            chain_fold(std::mem::take(&mut fold.found))
        } else {
            let st = fold.st.take();
            fold.first.take().map(|f| match st {
                Some(st) => Slot::new(Rc::new(st), f.path.clone(), true),
                None => f,
            })
        };
        self.cache.borrow_mut().insert(k.to_string(), r.clone());
        Ok(r)
    }
}

impl Fold {
    /// Fold the next layer's field `f` under a walk's overlay's result so
    /// far; true when the result then ignores fallbacks (F2).
    fn add(&mut self, f: Rc<Slot>) -> bool {
        let stop = match &self.first {
            None => stack_ignores_fallbacks(&f.stack),
            Some(first) => {
                if !self.kept && folded_already(&f.stack, &self.seen) {
                    // A layer whose stack holds only inert entries already in
                    // the fold adds nothing.
                    return false;
                }
                let st = self.st.take().unwrap_or_else(|| (*first.stack).clone());
                let st = fold_into(st, &f.stack);
                let stop = stack_ignores_fallbacks(&st);
                self.st = Some(st);
                stop
            }
        };
        if !stop {
            self.seen.extend(f.stack.iter().map(Val::id));
            self.kept = self.kept || f.stack.iter().any(Val::is_unresolved);
        }
        if self.first.is_none() {
            self.first = Some(f);
        }
        stop
    }
}

/// A concatenation's overlay's fold of one key from its slots, top first,
/// down to the first whose stack ignores fallbacks: the joins bottom up,
/// item 9's skip judged against the joining object's entries only.
fn chain_fold(found: Vec<Rc<Slot>>) -> Option<Rc<Slot>> {
    let mut got: Option<Rc<Slot>> = None;
    for f in found.into_iter().rev() {
        let Some(g) = got.clone() else {
            got = Some(f);
            continue;
        };
        let fs = &f.stack;
        if !fs.iter().any(Val::is_unresolved) {
            let mine: HashSet<usize> = fs.iter().map(Val::id).collect();
            if g.stack
                .iter()
                .all(|x| mine.contains(&x.id()) && is_inert(x))
            {
                got = Some(f); // §10.2 item 9: an inert value folded under itself
                continue;
            }
        }
        got = Some(Slot::new(
            Rc::new(fold_into((**fs).clone(), &g.stack)),
            f.path.clone(),
            true,
        ));
    }
    got
}

/// Every entry of `st` is inert and already in the fold, the same instance
/// (§10.2 item 9).
fn folded_already(st: &[Val], seen: &HashSet<usize>) -> bool {
    st.iter().all(|x| seen.contains(&x.id()) && is_inert(x))
}

/// An overlay's keys, bottom layer first, so existing keys keep their
/// position (F5). §10.2 item 6: one walk through the layers, kept; a §5.5
/// wrapper is walked through to its base; a layer met twice is walked once;
/// a nested overlay whose keys are known is not walked again.
fn overlay_keys(this: &Rc<Obj>) -> Rc<Vec<String>> {
    let Kind::Overlay(o) = &this.kind else {
        unreachable!("overlay_keys of a non-overlay");
    };
    if let Some(k) = o.keys.borrow().as_ref() {
        return k.clone();
    }
    if let Some((outer, n)) = o.kref.borrow().as_ref() {
        let keys = Rc::new(outer.borrow()[..*n].to_vec());
        *o.keys.borrow_mut() = Some(keys.clone());
        return keys;
    }
    let out: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut seen: HashSet<String> = HashSet::new();
    let mut done: HashSet<usize> = HashSet::new();
    // An explicit stack instead of recursion: (object, whether its layers
    // were pushed, whether it was entered with nothing listed yet).
    let mut todo: Vec<(Rc<Obj>, bool, bool)> = vec![(this.clone(), false, false)];
    while let Some((mut ob, expanded, first)) = todo.pop() {
        if expanded {
            // Every layer of `ob` was walked: an overlay entered first keeps
            // its keys as a prefix of this list.
            if first && !Rc::ptr_eq(&ob, this) {
                if let Kind::Overlay(inner) = &ob.kind {
                    *inner.kref.borrow_mut() = Some((out.clone(), out.borrow().len()));
                }
            }
            continue;
        }
        while let Some(b) = ob.substituted_base() {
            ob = b.clone();
        }
        if !done.insert(addr(&ob)) {
            continue;
        }
        let Kind::Overlay(inner) = &ob.kind else {
            let keys = ob.field_keys();
            let mut out = out.borrow_mut();
            for k in keys.iter() {
                if seen.insert(k.clone()) {
                    out.push(k.clone());
                }
            }
            continue;
        };
        if !Rc::ptr_eq(&ob, this)
            && (inner.keys.borrow().is_some() || inner.kref.borrow().is_some())
        {
            let keys = ob.field_keys();
            let mut out = out.borrow_mut();
            for k in keys.iter() {
                if seen.insert(k.clone()) {
                    out.push(k.clone());
                }
            }
            continue;
        }
        let first = out.borrow().is_empty();
        todo.push((ob.clone(), true, first));
        // Bottom layer first: pushed last, so it is walked first.
        let layers: Vec<Rc<Obj>> = inner.layers.borrow().iter().cloned().collect();
        for layer in layers.into_iter() {
            todo.push((layer, false, false));
        }
    }
    let keys = Rc::new(out.borrow().clone());
    *o.keys.borrow_mut() = Some(keys.clone());
    keys
}

impl Substituted {
    /// Key `k`'s field, kept once computed; `Err` names the base when its
    /// field is not known yet.
    fn field(&self, k: &str) -> Field {
        if let Some(f) = self.fields.borrow().as_ref() {
            return Ok(f.get(k).cloned());
        }
        if let Some(hit) = self.cache.borrow().get(k) {
            return Ok(hit.clone());
        }
        let Some(mut f) = known_field(&self.base, k)? else {
            self.cache.borrow_mut().insert(k.to_string(), None);
            return Ok(None);
        };
        let top = &f.stack[0];
        if f.stack.len() == 1 && top.is_obj() {
            let top = top.as_obj().expect("an object").clone();
            // A child object goes through the same rule (flags cleared, or
            // deferred below it), unless it is unresolved and clean; one
            // already rewritten has nothing left to clear or defer.
            if !top.is_substituted() && (top.is_resolved() || carries_stack(&f.stack)) {
                let mut p: Vec<String> = self.path.to_vec();
                p.push(k.to_string());
                let inner = Obj::substituted(&top, &self.subst, p.into());
                f = Slot::derived(Rc::new(vec![Val::Obj(inner)]), f.path.clone(), f.synth, &f);
            }
        } else if carries_stack(&f.stack) {
            // Any other child that carries ignored fallbacks is replaced by a
            // reference to the same path, resolved later like any other. Its
            // marker is the document reference at the root of the creation
            // chain with its path (§6.1, J8).
            let s = &self.subst;
            let root = s.root.clone().unwrap_or_else(|| s.clone());
            let mut p: Vec<String> = self.path.to_vec();
            p.push(k.to_string());
            let r = Rc::new(Subst {
                path: p.into(),
                optional: s.optional,
                prefix_len: s.prefix_len,
                list_suffix: false,
                undefined: false,
                line: s.line,
                col: s.col,
                root: Some(root),
            });
            f = Slot::new(Rc::new(vec![Val::Subst(r)]), f.path.clone(), true);
        }
        self.cache
            .borrow_mut()
            .insert(k.to_string(), Some(f.clone()));
        Ok(Some(f))
    }
}

// ------------------------------------------------------------- §2.1 fallback

/// §2.1 `fallback(top, existing)` while resolving: the first rule that
/// matches. An object merge is an overlay (§10.2), whose merged keys are
/// synthesized slots (§3.5).
pub(crate) fn fallback(top: &[Val], existing: &[Val]) -> Vec<Val> {
    if stack_ignores_fallbacks(top) {
        // F2: everything below is dropped, never evaluated.
        return top.to_vec();
    }
    if top.len() > 1 {
        // F3
        let mut out = top.to_vec();
        out.extend(existing.iter().cloned());
        return out;
    }
    let t = &top[0];
    if existing.len() > 1 || existing[0].is_pending() {
        // F4
        let mut out = vec![t.clone()];
        out.extend(existing.iter().cloned());
        return out;
    }
    let e = &existing[0];
    match (t, e) {
        // F5
        (Val::Obj(t), Val::Obj(e)) => {
            vec![Val::Obj(Obj::overlay(vec![t.clone(), e.clone()], None))]
        }
        // F6 (t is not flagged here: F2 caught that)
        (Val::Obj(to), _) if to.is_resolved() => vec![Val::Obj(flagged(to))],
        // F6 with an unresolved object, F7
        _ => vec![t.clone(), e.clone()],
    }
}

/// `t` with the flag set (F6).
fn flagged(t: &Rc<Obj>) -> Rc<Obj> {
    if let Kind::Overlay(o) = &t.kind {
        let layers: Vec<Rc<Obj>> = o.layers.borrow().iter().cloned().collect();
        let copy = Obj::overlay(layers, Some(true));
        if o.chain.get() {
            copy.set_chain(); // the same fields, the per-join merges (F6)
        }
        return copy;
    }
    Obj::plain_shared(t.fields(), true)
}

/// `fallback(st, nxt)` for a private list `st` (§10.2): F3 / F4 extend it in
/// place.
pub(crate) fn fold_into(mut st: Vec<Val>, nxt: &[Val]) -> Vec<Val> {
    if stack_ignores_fallbacks(&st) {
        return st;
    }
    if st.len() > 1 || nxt.len() > 1 || nxt[0].is_pending() || st[0].is_pending() {
        st.extend(nxt.iter().cloned());
        return st;
    }
    fallback(&st, nxt)
}

/// The left fold `m := [e0]; m := fallback(m, [e])` over `entries` (§4.2
/// substitute), extending `m` in place (§10.2).
pub(crate) fn fold_entries(entries: &[Val]) -> Vec<Val> {
    let mut m: Vec<Val> = vec![entries[0].clone()];
    for v in &entries[1..] {
        if stack_ignores_fallbacks(&m) {
            break; // F2: nothing below is kept
        }
        if m.len() > 1 || m[0].is_pending() {
            m.push(v.clone()); // F3 / F4
        } else {
            m = fallback(&m, std::slice::from_ref(v));
        }
    }
    m
}

// ---------------------------------------------------------------- §1.3 join

/// An unquoted string of whitespace only: what §1.3 rule 3 drops after a
/// list or an object.
pub(crate) fn is_whitespace_string(v: &Val) -> bool {
    match v {
        Val::Scalar(s) => {
            s.is_unquoted_string() && s.value.raw.chars().all(crate::lexer::is_hocon_whitespace)
        }
        _ => false,
    }
}

/// S15.3–S15.5 numeric-key conversion of an object resolved as far as it
/// goes: the values of the index keys, in key order. None when no key is
/// eligible. A field that kept several entries becomes one unresolved item
/// holding them.
fn numeric_obj_to_list(o: &Rc<Obj>) -> Option<Val> {
    let mut eligible: Vec<(i32, Val)> = Vec::new();
    for (k, s) in o.fields().iter() {
        if let Some(n) = crate::numeric_array::parse_eligible_key(k) {
            let item = if s.stack.len() == 1 {
                s.stack[0].clone()
            } else {
                Unresolved::merge_of(Rc::new((*s.stack).clone()))
            };
            eligible.push((n, item));
        }
    }
    if eligible.is_empty() {
        return None;
    }
    eligible.sort_by_key(|(n, _)| *n);
    Some(Val::lst(
        eligible.into_iter().map(|(_, v)| v).collect(),
        true,
    ))
}

/// The type name a concatenation error names.
pub(crate) fn type_name(v: &Val) -> &'static str {
    match v {
        Val::Obj(_) => "object",
        Val::Lst(_) => "array",
        Val::Scalar(s) => match s.value.value_type {
            ScalarType::Null => "null",
            ScalarType::Boolean => "boolean",
            ScalarType::Number => "number",
            ScalarType::String => "string",
        },
        _ => "placeholder",
    }
}

fn mismatch(left: &Val, right: &Val, line: usize, col: usize) -> Error {
    Error::ConcatType {
        left: type_name(left),
        right: type_name(right),
        at: (line, col),
    }
}

/// §1.3: join the last built piece with `right`, in place. Only a value kept
/// unresolved (§8.2) is left apart: an object or a list that merely holds
/// one is joined as any other (rule 0 first).
pub(crate) fn join(
    builder: &mut Vec<Val>,
    right: Val,
    line: usize,
    col: usize,
) -> Result<(), Error> {
    let mut left = builder.last().expect("a built piece").clone();
    let mut right = right;
    if left.is_pending() || right.is_pending() {
        builder.push(right); // not joinable yet: kept as its own piece
        return Ok(());
    }
    // Rule 0: an object next to a list is first converted to a list.
    match (&left, &right) {
        (Val::Obj(o), Val::Lst(_)) => {
            left = numeric_obj_to_list(o).ok_or_else(|| mismatch(&left, &right, line, col))?;
        }
        (Val::Lst(_), Val::Obj(o)) => {
            right = numeric_obj_to_list(o).ok_or_else(|| mismatch(&left, &right, line, col))?;
        }
        _ => {}
    }
    let last = builder.len() - 1;
    match (&left, &right) {
        (Val::Obj(_), Val::Obj(_)) => {
            // Rule 1: the right piece on top.
            let st = fallback(std::slice::from_ref(&right), std::slice::from_ref(&left));
            builder[last] = st[0].clone();
            Ok(())
        }
        (Val::Lst(l), Val::Lst(r)) => {
            // Rule 2.
            let mut items = l.items.clone();
            items.extend(r.items.iter().cloned());
            builder[last] = Val::Lst(Rc::new(Lst::new(items, true)));
            Ok(())
        }
        // Rule 3: only unquoted whitespace after a list or an object is
        // dropped; any other text there falls through to rule 4.
        (Val::Lst(_) | Val::Obj(_), _) if is_whitespace_string(&right) => Ok(()),
        (Val::Scalar(l), Val::Scalar(r)) => {
            // Rule 4: both rendered to strings and joined.
            let mut raw = l.value.raw.clone();
            raw.push_str(&r.value.raw);
            builder[last] = Val::scalar(ScalarValue::string(raw), true);
            Ok(())
        }
        _ => Err(mismatch(&left, &right, line, col)),
    }
}

/// §1.3: join `pieces` left to right. One value remains unless a piece is
/// kept unresolved. A concatenation's object joins extend one overlay
/// (§10.2 item 1), folded join by join.
pub(crate) fn consolidate(pieces: Vec<Val>, line: usize, col: usize) -> Result<Vec<Val>, Error> {
    let mut out: Vec<Val> = Vec::new();
    let mut own: Option<Rc<Obj>> = None; // an overlay this call made
    for q in pieces {
        if out.is_empty() {
            out.push(q);
            continue;
        }
        if let (Some(o), Some(Val::Obj(last)), Val::Obj(qo)) = (&own, out.last(), &q) {
            if Rc::ptr_eq(o, last) && !qo.flag() {
                // Rule 1 again on an overlay this call built: the right piece
                // goes on top of the same overlay.
                o.overlay_push_top(qo.clone());
                continue;
            }
        }
        let left = out.last().expect("a built piece").clone();
        join(&mut out, q.clone(), line, col)?;
        let made = out.last().expect("a built piece").clone();
        if !made.same(&left) {
            let fresh = !made.same(&q);
            own = match &made {
                Val::Obj(m) if fresh && m.is_overlay() => Some(m.clone()),
                _ => None,
            };
            if let Some(o) = &own {
                o.set_chain();
            }
        }
    }
    Ok(out)
}
