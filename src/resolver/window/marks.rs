//! What a resolved value keeps that a public value cannot show.
//!
//! Two facts of a resolved value still matter when its `Config` is merged
//! again (`with_fallback`, `resolve_with`): whether an object ignores
//! fallbacks (§1.2, §2.1 F2), and whether a string of whitespace was written
//! unquoted (§1.3 rule 3 drops it after a list or an object; quotedness
//! matters nowhere else). A public [`HoconValue`](crate::value::HoconValue)
//! has no place for either, so [`super::convert`] records them here while it
//! makes the public values, and reads them back when it makes a tree of them.
//!
//! A [`Marks`] has the shape of the values it belongs to, but holds only the
//! parts where a fact is set: for most values it is empty and allocates
//! nothing. What is inside a list has none: a merge replaces a list whole, and
//! no path leads into one.

use indexmap::IndexMap;

use super::doc::{DObj, DVal};

/// The marks of one value and of the fields inside it.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Marks(Option<Box<Node>>);

#[derive(Debug, Clone, Default)]
struct Node {
    ignores_fallbacks: bool,
    unquoted_whitespace: bool,
    fields: IndexMap<String, Marks>,
}

static NONE: Marks = Marks(None);

impl Marks {
    /// A scalar's marks.
    pub(super) fn scalar(unquoted_whitespace: bool) -> Marks {
        let mut m = Marks::default();
        if unquoted_whitespace {
            m.node().unquoted_whitespace = true;
        }
        m
    }

    /// An object's own mark; its fields' are added with [`Marks::set_field`].
    pub(super) fn object(ignores_fallbacks: bool) -> Marks {
        let mut m = Marks::default();
        if ignores_fallbacks {
            m.node().ignores_fallbacks = true;
        }
        m
    }

    pub(super) fn set_field(&mut self, k: &str, m: Marks) {
        if m.0.is_some() {
            self.node().fields.insert(k.to_string(), m);
        }
    }

    fn node(&mut self) -> &mut Node {
        self.0.get_or_insert_with(Box::default)
    }

    pub(super) fn ignores_fallbacks(&self) -> bool {
        self.0.as_ref().is_some_and(|n| n.ignores_fallbacks)
    }

    pub(super) fn unquoted_whitespace(&self) -> bool {
        self.0.as_ref().is_some_and(|n| n.unquoted_whitespace)
    }

    /// The marks of the field `k`.
    pub(crate) fn field(&self, k: &str) -> &Marks {
        let m = self.0.as_ref().and_then(|n| n.fields.get(k));
        m.unwrap_or(&NONE)
    }

    /// The marks of a `resolve_with` result, of which `receiver` is the
    /// document. The source's values lay below the receiver's while it
    /// resolved, so whether an object ignores fallbacks is read from the
    /// receiver alone: as written, or as resolved where the receiver's own
    /// bottom value kept the source out.
    pub(super) fn of_receiver(&self, receiver: &DObj) -> Marks {
        let mut out = Marks::object(receiver.flag);
        for (k, s) in &receiver.fields {
            let m = self.field(k);
            out.set_field(
                k,
                match s.stack.as_slice() {
                    [DVal::Obj(o)] => m.of_receiver(o),
                    _ if s.ignores_fallbacks() => m.clone(),
                    _ => m.only_whitespace(),
                },
            );
        }
        out
    }

    /// These marks without any object that ignores fallbacks.
    fn only_whitespace(&self) -> Marks {
        let mut out = Marks::scalar(self.unquoted_whitespace());
        for (k, m) in self.0.iter().flat_map(|n| &n.fields) {
            out.set_field(k, m.only_whitespace());
        }
        out
    }
}
