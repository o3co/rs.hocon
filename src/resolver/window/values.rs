//! The values the resolver walks (xx.hocon `docs/resolution-model.md` §1).
//!
//! - [`Scalar`], [`Lst`], [`Obj`], [`Subst`] and [`Concat`] are the five value
//!   kinds of §1.1.
//! - [`Slot`] is the pair (object, key) that holds a **stack**: every
//!   assignment of the key that was not dropped, top (latest) first. A stack
//!   never contains a stack.
//! - [`Partial`] is a multi-entry merged value; it exists only while
//!   resolving under a restriction (§3.4).
//! - [`Unresolved`] is what stays unresolved under `allow_unresolved` (§8.2).
//! - MISSING ("no value") is `None` in a [`Res`].
//!
//! Identity matters: a [`Subst`] occurrence, a [`Concat`], a stack and a
//! [`Slot`] are memoized by instance (§5), and a document `Subst` is marked
//! by instance (§6.1). Every value is behind an `Rc`, and its identity is the
//! address of that allocation. The resolver keeps every value whose address
//! appears in a key alive for the whole resolve (it holds the `Rc`), so an
//! address is never reused while a key holds it.
//!
//! The objects (plain, patch, overlay, substituted) and their accessors live
//! in [`super::objects`].

use std::cell::{Cell, OnceCell};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::value::{ScalarType, ScalarValue};

use super::objects::Obj;

/// A full key path from the document root.
pub(crate) type Path = Rc<[String]>;

/// A stack: top (latest assignment) first. Its identity is the allocation.
pub(crate) type Stack = Rc<Vec<Val>>;

/// What resolving a value gives: a value, or MISSING (`None`).
pub(crate) type Res = Option<Val>;

/// The address of an `Rc` allocation: an instance's identity.
pub(crate) fn addr<T: ?Sized>(r: &Rc<T>) -> usize {
    Rc::as_ptr(r) as *const () as usize
}

/// An `Rc` keyed by identity (and held, so its address stays unique).
pub(crate) struct ById<T: ?Sized>(pub Rc<T>);

impl<T: ?Sized> Clone for ById<T> {
    fn clone(&self) -> Self {
        ById(self.0.clone())
    }
}

impl<T: ?Sized> PartialEq for ById<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: ?Sized> Eq for ById<T> {}

impl<T: ?Sized> Hash for ById<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        addr(&self.0).hash(h)
    }
}

/// One value of the model.
#[derive(Clone)]
pub(crate) enum Val {
    Scalar(Rc<Scalar>),
    Lst(Rc<Lst>),
    Obj(Rc<Obj>),
    Subst(Rc<Subst>),
    Concat(Rc<Concat>),
    Partial(Rc<Partial>),
    Unresolved(Rc<Unresolved>),
}

impl Val {
    /// The instance's identity.
    pub(crate) fn id(&self) -> usize {
        match self {
            Val::Scalar(r) => addr(r),
            Val::Lst(r) => addr(r),
            Val::Obj(r) => addr(r),
            Val::Subst(r) => addr(r),
            Val::Concat(r) => addr(r),
            Val::Partial(r) => addr(r),
            Val::Unresolved(r) => addr(r),
        }
    }

    pub(crate) fn same(&self, other: &Val) -> bool {
        self.id() == other.id()
    }

    pub(crate) fn as_obj(&self) -> Option<&Rc<Obj>> {
        match self {
            Val::Obj(o) => Some(o),
            _ => None,
        }
    }

    pub(crate) fn is_obj(&self) -> bool {
        matches!(self, Val::Obj(_))
    }

    pub(crate) fn is_lst(&self) -> bool {
        matches!(self, Val::Lst(_))
    }

    pub(crate) fn is_unresolved(&self) -> bool {
        matches!(self, Val::Unresolved(_))
    }

    /// A substitution, a concatenation or a value kept unresolved: what the
    /// F4 rule of §2.1 puts on top of without merging.
    pub(crate) fn is_pending(&self) -> bool {
        matches!(self, Val::Subst(_) | Val::Concat(_) | Val::Unresolved(_))
    }

    /// How many values that hold others are nested here: a scalar none, a
    /// list or an object one more than what it holds. What a value kept
    /// unresolved holds counts as held (converting it walks it too). An
    /// object built while resolving counts every layer it is built from, also
    /// what an upper layer hides: that is what is nested in memory.
    pub(crate) fn depth(&self) -> usize {
        match self {
            Val::Scalar(_) | Val::Subst(_) | Val::Concat(_) => 0,
            Val::Lst(l) => l.depth,
            Val::Obj(o) => o.depth(),
            Val::Partial(p) => p.depth,
            Val::Unresolved(u) => u.depth,
        }
    }

    pub(crate) fn scalar(value: ScalarValue, quoted: bool) -> Val {
        Val::Scalar(Rc::new(Scalar { value, quoted }))
    }

    pub(crate) fn lst(items: Vec<Val>, built: bool) -> Val {
        Val::Lst(Rc::new(Lst::new(items, built)))
    }
}

/// The deepest [`Val::depth`] in `vs`.
pub(crate) fn max_depth(vs: &[Val]) -> usize {
    vs.iter().map(Val::depth).max().unwrap_or(0)
}

/// A string, number, boolean or null. `quoted` records whether a string was
/// written quoted: only an unquoted whitespace string after a list or an
/// object is dropped by a concatenation (§1.3 rule 3).
pub(crate) struct Scalar {
    pub value: ScalarValue,
    pub quoted: bool,
}

impl Scalar {
    pub(crate) fn is_unquoted_string(&self) -> bool {
        self.value.value_type == ScalarType::String && !self.quoted
    }
}

/// A list. Each item is one value. `built` is true for a list made while
/// resolving (§10.2 item 9: such a list is inert only when it is resolved).
pub(crate) struct Lst {
    pub items: Vec<Val>,
    pub built: bool,
    depth: usize,
    res: Cell<Option<bool>>,
}

impl Lst {
    pub(crate) fn new(items: Vec<Val>, built: bool) -> Lst {
        Lst {
            depth: 1 + max_depth(&items),
            items,
            built,
            res: Cell::new(None),
        }
    }

    pub(crate) fn is_resolved(&self) -> bool {
        if let Some(r) = self.res.get() {
            return r;
        }
        let r = self.items.iter().all(is_resolved);
        self.res.set(Some(r));
        r
    }
}

/// The pair (object, key) holding a stack (§1.1).
///
/// `synth` is true for a slot created while resolving (§3.5, a merged leaf):
/// a view maps it by its path and its entries ([`Slot::content`]), not by
/// identity. `origin` is the slot this slot stands for: itself (`None`), or
/// the slot whose view-mapped stack it carries through a restricted lookup
/// (§3.4), or that a §5.5 rewrite derives from. A derived slot keeps `synth`.
pub(crate) struct Slot {
    pub stack: Stack,
    pub path: Path,
    pub synth: bool,
    origin: Option<Rc<Slot>>,
    content: OnceCell<Rc<[usize]>>,
}

impl Slot {
    pub(crate) fn new(stack: Stack, path: Path, synth: bool) -> Rc<Slot> {
        Rc::new(Slot {
            stack,
            path,
            synth,
            origin: None,
            content: OnceCell::new(),
        })
    }

    /// A slot that stands for `of` (an alias of §3.4 or a §5.5 rewrite).
    pub(crate) fn derived(stack: Stack, path: Path, synth: bool, of: &Rc<Slot>) -> Rc<Slot> {
        Rc::new(Slot {
            stack,
            path,
            synth,
            origin: Some(Slot::origin(of)),
            content: OnceCell::new(),
        })
    }

    /// The slot this one stands for (itself when it is not derived).
    pub(crate) fn origin(this: &Rc<Slot>) -> Rc<Slot> {
        match &this.origin {
            Some(o) => o.clone(),
            None => this.clone(),
        }
    }

    /// A merged leaf's identity besides its path (§3.5): the entry instances
    /// it is built from (its origin's, for a derived slot).
    pub(crate) fn content(this: &Rc<Slot>) -> Rc<[usize]> {
        if let Some(o) = &this.origin {
            return Slot::content(o);
        }
        this.content
            .get_or_init(|| this.stack.iter().map(Val::id).collect())
            .clone()
    }
}

/// A cycle marker identity (§6.1): a document substitution is its own
/// instance; one that §5.5 creates is (its root, its path) (§11 J8).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Marker {
    Doc(usize),
    Created(usize, Path),
}

/// One `${…}` / `${?…}` occurrence.
///
/// `path` is the full path, relativized by an include (§7.1); `prefix_len`
/// is the number of segments the include added. `root` is `None` for a
/// substitution written in the document; for one that §5.5 creates, it is
/// the document substitution at the root of the chain of lookups that
/// produced the object it was created in.
pub(crate) struct Subst {
    pub path: Path,
    pub optional: bool,
    pub prefix_len: usize,
    pub list_suffix: bool,
    /// Nothing defines it: it is not looked up (`resolve_with`).
    pub undefined: bool,
    pub line: usize,
    pub col: usize,
    pub root: Option<Rc<Subst>>,
}

impl Subst {
    /// The cycle-marker identity (§6.1, J8).
    pub(crate) fn marker(this: &Rc<Subst>) -> Marker {
        match &this.root {
            None => Marker::Doc(addr(this)),
            Some(root) => Marker::Created(addr(root), this.path.clone()),
        }
    }
}

/// A value concatenation that still has a [`Subst`] among its pieces after
/// parse-time consolidation (§1.4). `fpath` is the path of the field it is
/// written in (§5.2).
pub(crate) struct Concat {
    pub pieces: Vec<Val>,
    pub fpath: Path,
    pub line: usize,
    pub col: usize,
}

/// A merged value with several entries, top first (§3.2, §3.4), produced
/// only by a stack walk under a restriction.
pub(crate) struct Partial {
    pub stack: Stack,
    depth: usize,
    carries: Cell<Option<bool>>,
    keeps: Cell<Option<bool>>,
}

impl Partial {
    pub(crate) fn new(stack: Stack) -> Partial {
        Partial {
            depth: 1 + max_depth(&stack),
            stack,
            carries: Cell::new(None),
            keeps: Cell::new(None),
        }
    }
}

/// What stays unresolved under `allow_unresolved` (§8.2): an undefined
/// required substitution (`value`), a concatenation holding one (`pieces`,
/// its pieces not joined, a kept concatenation among them flattened), or a
/// merge stack holding one (`stack`, every entry an unrestricted walk kept,
/// top first).
pub(crate) struct Unresolved {
    pub value: Option<Val>,
    pub pieces: Option<Vec<Val>>,
    pub stack: Option<Stack>,
    depth: usize,
    carries: Cell<Option<bool>>,
    keeps: Cell<Option<bool>>,
}

impl Unresolved {
    pub(crate) fn subst(s: &Rc<Subst>) -> Val {
        Val::Unresolved(Rc::new(Unresolved {
            value: Some(Val::Subst(s.clone())),
            pieces: None,
            stack: None,
            depth: 0,
            carries: Cell::new(None),
            keeps: Cell::new(None),
        }))
    }

    pub(crate) fn concat(c: &Rc<Concat>, pieces: Vec<Val>) -> Val {
        Val::Unresolved(Rc::new(Unresolved {
            value: Some(Val::Concat(c.clone())),
            depth: 1 + max_depth(&pieces),
            pieces: Some(pieces),
            stack: None,
            carries: Cell::new(None),
            keeps: Cell::new(None),
        }))
    }

    pub(crate) fn merge(value: Option<Val>, stack: Stack) -> Val {
        Val::Unresolved(Rc::new(Unresolved {
            value,
            pieces: None,
            depth: 1 + max_depth(&stack),
            stack: Some(stack),
            carries: Cell::new(None),
            keeps: Cell::new(None),
        }))
    }

    /// A merge stack kept unresolved: `value` is its first entry kept
    /// unresolved's own value (None when the unresolved part is nested).
    pub(crate) fn merge_of(stack: Stack) -> Val {
        let value = stack.iter().find_map(|x| match x {
            Val::Unresolved(u) => Some(u.value.clone()),
            _ => None,
        });
        Unresolved::merge(value.flatten(), stack)
    }
}

/// A multi-entry result (a partial stack, or a merge stack kept unresolved).
pub(crate) trait MultiEntry {
    fn entries(&self) -> Option<&Stack>;
    fn carries_cell(&self) -> &Cell<Option<bool>>;
    fn keeps_cell(&self) -> &Cell<Option<bool>>;
}

impl MultiEntry for Partial {
    fn entries(&self) -> Option<&Stack> {
        Some(&self.stack)
    }
    fn carries_cell(&self) -> &Cell<Option<bool>> {
        &self.carries
    }
    fn keeps_cell(&self) -> &Cell<Option<bool>> {
        &self.keeps
    }
}

impl MultiEntry for Unresolved {
    fn entries(&self) -> Option<&Stack> {
        self.stack.as_ref()
    }
    fn carries_cell(&self) -> &Cell<Option<bool>> {
        &self.carries
    }
    fn keeps_cell(&self) -> &Cell<Option<bool>> {
        &self.keeps
    }
}

/// A multi-entry result has an entry that is itself kept unresolved (§8.2:
/// a kept stack), computed once per result (§10.2).
pub(crate) fn stack_keeps(v: &dyn MultiEntry) -> bool {
    if let Some(k) = v.keeps_cell().get() {
        return k;
    }
    let k = v
        .entries()
        .is_some_and(|st| st.len() > 1 && st.iter().any(Val::is_unresolved));
    v.keeps_cell().set(Some(k));
    k
}

/// `carries_stack` of a multi-entry result's entries, computed once per
/// result (§10.2). Only called on a result that has entries.
pub(crate) fn stack_carries(v: &dyn MultiEntry) -> bool {
    if let Some(c) = v.carries_cell().get() {
        return c;
    }
    let c = v.entries().is_some_and(|st| carries_stack(st));
    v.carries_cell().set(Some(c));
    c
}

/// A field holds a single resolved value.
pub(crate) fn field_resolved(s: &Slot) -> bool {
    s.stack.len() == 1 && is_resolved(&s.stack[0])
}

/// §1.2: no `Subst` and no stack with more than one entry anywhere inside.
pub(crate) fn is_resolved(v: &Val) -> bool {
    match v {
        Val::Scalar(_) => true,
        Val::Lst(l) => l.is_resolved(),
        Val::Obj(o) => o.is_resolved(),
        _ => false,
    }
}

/// §10.2 item 9: a value that folding under itself cannot change, because no
/// substitution or concatenation in it can be reached by a look-back through
/// the stack that holds it.
pub(crate) fn is_inert(v: &Val) -> bool {
    match v {
        Val::Scalar(_) => true,
        Val::Lst(l) => !l.built || l.is_resolved(),
        Val::Obj(o) => o.inert(),
        _ => false,
    }
}

/// §1.2 ignoresFallbacks: a scalar always; a list when it is resolved; an
/// object by its flag; anything else never.
pub(crate) fn ignores_fallbacks(v: &Val) -> bool {
    match v {
        Val::Scalar(_) => true,
        Val::Lst(l) => l.is_resolved(),
        Val::Obj(o) => o.flag(),
        _ => false,
    }
}

/// §1.2: a stack ignores fallbacks exactly when its *last* entry does.
pub(crate) fn stack_ignores_fallbacks(st: &[Val]) -> bool {
    st.last().is_some_and(ignores_fallbacks)
}

/// §5.5 "carries ignored fallbacks" for a stack.
pub(crate) fn carries_stack(st: &[Val]) -> bool {
    if st.len() == 1 {
        return matches!(&st[0], Val::Obj(o) if o.carries());
    }
    stack_ignores_fallbacks(st) || st.iter().any(|e| matches!(e, Val::Obj(o) if o.carries()))
}

/// §5.3 presence: whether a resolved value has the whole `path`.
pub(crate) fn has_path(v: &Val, path: &Rest) -> bool {
    let mut v = v.clone();
    for k in path.iter() {
        let s = match &v {
            Val::Obj(o) => o.get_field(k),
            _ => None,
        };
        match s {
            Some(s) if s.stack.len() == 1 => v = s.stack[0].clone(),
            _ => return false,
        }
    }
    true
}

/// A restriction (§3.4): the suffix `path[start..]` of a lookup's path,
/// sharing the path instead of copying it (§10.2 item 10). It hashes and
/// compares by content; the suffix hashes are computed once per path.
#[derive(Clone)]
pub(crate) struct Rest {
    path: Rc<RestPath>,
    start: usize,
}

struct RestPath {
    segs: Path,
    hashes: Vec<u64>,
}

impl Rest {
    /// `path[start..]`; `start` is below `path.len()`.
    pub(crate) fn of(path: &Path, start: usize) -> Rest {
        let mut hashes = vec![0u64; path.len() + 1];
        let mut h = 0x9e37_79b9_7f4a_7c15u64;
        hashes[path.len()] = h;
        for i in (0..path.len()).rev() {
            let mut s = std::collections::hash_map::DefaultHasher::new();
            path[i].hash(&mut s);
            h.hash(&mut s);
            h = s.finish();
            hashes[i] = h;
        }
        Rest {
            path: Rc::new(RestPath {
                segs: path.clone(),
                hashes,
            }),
            start,
        }
    }

    pub(crate) fn head(&self) -> &str {
        &self.path.segs[self.start]
    }

    /// The suffix after the first key (empty when this has one key).
    pub(crate) fn tail(&self) -> Rest {
        Rest {
            path: self.path.clone(),
            start: self.start + 1,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.path.segs.len() - self.start
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.path.segs[self.start..].iter().map(String::as_str)
    }
}

impl PartialEq for Rest {
    fn eq(&self, other: &Self) -> bool {
        if Rc::ptr_eq(&self.path, &other.path) {
            return self.start == other.start;
        }
        self.len() == other.len()
            && self.path.hashes[self.start] == other.path.hashes[other.start]
            && self.iter().eq(other.iter())
    }
}

impl Eq for Rest {}

impl Hash for Rest {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.path.hashes[self.start].hash(h)
    }
}
