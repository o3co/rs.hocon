//! The o3co resolution model (xx.hocon `docs/resolution-model.md`), behind
//! the resolver's interface: parse a document into a tree that keeps every
//! assignment, and resolve `${}` only when a value is taken out.
//!
//! Inside, the responsibilities follow the model:
//!
//! - [`doc`] / [`build`]: the parsed document, every key's stack (§1, §2),
//!   includes (§7.1), the API merge (§8.3); plain owned data a `Config`
//!   keeps between parse and resolve.
//! - [`values`] / [`objects`]: the resolver's own values (§1), the lazy
//!   objects and the merge and join rules (§1.3, §2.1, §5.5, §10.2).
//! - [`views`]: look-back views (§4); [`memo`]: the memo journal (§5).
//! - [`resolve`]: walking stacks, lookup, cycles (§3, §6, §7.2, §8.2).
//! - [`replace`]: the substitutions of a document replaced by a source's
//!   values (§8.4, `resolve_with`); [`env`]: the environment lookup (§7.2).
//! - [`limits`]: the limits after a cycle break (§10.3) and on the size of a
//!   value (§10.4).
//! - [`task`]: the resolver's recursion on the heap, so a chain of
//!   look-backs nests on no thread's stack.
//! - [`convert`]: translation to and from the public value types;
//!   [`marks`]: what those types cannot show of a resolved value; and
//!   [`error`]: the module's errors, translated to `HoconError` here, at
//!   this boundary only. `ScalarValue` is the one public type used inside:
//!   a plain value type (raw text and its kind), kept as data.

mod build;
mod convert;
mod doc;
mod env;
mod error;
mod key;
mod limits;
mod marks;
mod memo;
mod objects;
mod replace;
mod resolve;
mod task;
mod values;
mod views;

use indexmap::IndexMap;

use crate::error::HoconError;
use crate::parser::AstNode;
use crate::value::HoconValue;

use super::types::InternalResolveOptions;

pub(crate) use convert::resolved_kept;
pub(crate) use doc::DObj as Tree;
pub use marks::Marks;
pub(crate) use replace::For;

/// A document's tree, every assignment kept (phase 1).
pub(crate) fn build(ast: AstNode, opts: &InternalResolveOptions) -> Result<Tree, HoconError> {
    build::Builder::new(opts)
        .build(ast)
        .map_err(error::Error::into_hocon)
}

/// Resolve a tree (phase 2): the root object's fields as public values, and
/// its marks; under `allow_unresolved` a value kept unresolved is a placeholder.
pub(crate) fn resolve(
    tree: &Tree,
    opts: &InternalResolveOptions,
) -> Result<(IndexMap<String, HoconValue>, Marks), HoconError> {
    let written = limits::Written::count(tree);
    let root = resolve_model(tree, written, opts).map_err(error::Error::into_hocon)?;
    Ok(convert::to_hocon_fields(&root))
}

/// [`resolve`] for `resolve_with`: `tree` is what [`replace`] made of
/// `receiver` and `source`, and those two are what the caller wrote (§10.4).
pub(crate) fn resolve_replaced(
    tree: &Tree,
    receiver: &Tree,
    source: &Tree,
    opts: &InternalResolveOptions,
) -> Result<(IndexMap<String, HoconValue>, Marks), HoconError> {
    let written = limits::Written::count(receiver).and(limits::Written::count(source));
    let root = resolve_model(tree, written, opts).map_err(error::Error::into_hocon)?;
    Ok(convert::to_hocon_fields(&root))
}

fn resolve_model(
    tree: &Tree,
    written: limits::Written,
    opts: &InternalResolveOptions,
) -> Result<std::rc::Rc<objects::Obj>, error::Error> {
    let r = resolve::Resolver::new(
        convert::load(tree),
        limits::Limits::new(limits::Written::count(tree).values, written),
        resolve::Options {
            env: opts.env.clone(),
            use_env: opts.use_system_environment,
            allow_unresolved: opts.allow_unresolved,
        },
    );
    r.resolve()
}

/// §8.3 `withFallback`: the receiver's assignments on top, its keys first.
pub(crate) fn with_fallback(receiver: &Tree, fallback: &Tree) -> Tree {
    doc::merge_trees(receiver, fallback)
}

/// `resolve_with`: `receiver` with its substitutions replaced by the values of
/// `source` (a resolved tree) and of the environment `opts` allows.
pub(crate) fn replace(
    receiver: &Tree,
    source: Tree,
    made_for: For,
    opts: &InternalResolveOptions,
) -> Result<Tree, HoconError> {
    let env = opts.use_system_environment.then_some(&opts.env);
    replace::replace(receiver, source, env, made_for).map_err(error::Error::into_hocon)
}

/// A resolved object as a tree (a Config without a tree of its own).
pub(crate) fn tree_from_values(m: &IndexMap<String, HoconValue>, marks: &Marks) -> Tree {
    convert::from_hocon_map(m, marks)
}

/// A tree not resolved yet as public values, each value that is not
/// resolved a placeholder, and its marks.
pub(crate) fn pending_view(tree: &Tree) -> (IndexMap<String, HoconValue>, Marks) {
    convert::pending_view(tree)
}

/// Test support (the model-corpora runner): the kept form, as JSON text in
/// the corpora's encoding, and the written-out weight of `tree` resolved
/// under `opts`.
#[cfg(feature = "test-support")]
pub(crate) fn kept_for_test(
    tree: &Tree,
    opts: &InternalResolveOptions,
) -> Result<(String, i64), HoconError> {
    let written = limits::Written::count(tree);
    let root = resolve_model(tree, written, opts).map_err(error::Error::into_hocon)?;
    let v = values::Val::Obj(root);
    let weight = limits::Weigher::new(i64::MAX as u64).weigh(&v);
    Ok((convert::kept_form_json(&v), weight as i64))
}
