//! Bounds on how deep a config tree may go.
//!
//! Three limits, because three different things can be too deep, and because
//! Rust leaves us no other option for any of them.
//!
//! [`MAX_PATH_SEGMENTS`] bounds a *name* that maps to a path — an environment
//! variable's `__` segments, a Properties file's dotted key. One name produces
//! one arbitrarily deep chain, so the input needed to exhaust the stack is a
//! single long string. ts.hocon and py.hocon cap the same mapping at the same
//! number, so a name that mounts in one implementation mounts in the other.
//!
//! [`MAX_DOCUMENT_DEPTH`] bounds nesting in the document itself, counted through
//! its includes: an included file counts on from the object it is included in.
//! The `json5` and `yaml` adapters hold their documents to it too. The sibling
//! implementations do *not* cap this: they catch the interpreter's or engine's
//! own error (`RecursionError`, `RangeError`) and rethrow it as their own type,
//! so a deep document fails cleanly without anyone having to name a number.
//! Rust has no equivalent — a stack overflow is `SIGABRT`, which no
//! `catch_unwind` contains and which takes the caller's whole process with it.
//! Refusing before the stack runs out is the only way to give the caller
//! something to handle.
//!
//! [`MAX_VALUE_DEPTH`] bounds what substitutions build out of a document that
//! is itself within that limit.
//!
//! # Why 128
//!
//! Measured, not guessed:
//!
//! - The limit has to hold on a **2 MiB stack**, which is what Rust gives a
//!   spawned thread — a library used from a request handler gets that, not the
//!   main thread's 8 MiB. On 2 MiB this parser survives depth 600 and aborts by
//!   1000, so a usable cap sits well under 600, with room left for the resolver
//!   pass that walks the built tree again.
//! - **`serde_json` refuses at 128**, and this crate's own `adapters::jsonc`
//!   has therefore been rejecting documents deeper than 127 since it shipped.
//!   JSON is a subset of HOCON, so a HOCON document deeper than that already
//!   could not round-trip through this crate's own JSONC adapter. Picking a
//!   different number for the core would mean the same crate enforced two.
//! - Every fixture in the shared xx.hocon corpus is at most **8** levels deep,
//!   apart from one adversarial file (`max_depth.conf`, 1728) harvested
//!   specifically to probe this. The margin over real configs is three orders
//!   of magnitude.
//!
//! Capping the parse also bounds the tree, which matters twice over: the
//! resolver's walk and `HoconValue`'s own `Drop` are both recursive, so an
//! uncapped depth could abort during teardown even after a successful parse.

/// Ceiling on the number of path segments one name may map to (F1.2 for env,
/// S23.x for Properties). Matches ts.hocon and py.hocon.
///
/// Only the env adapter reads it, and that adapter is feature-gated, so a
/// default build sees it unused.
#[cfg_attr(not(feature = "adapters-env"), allow(dead_code))]
pub(crate) const MAX_PATH_SEGMENTS: usize = 64;

/// Ceiling on object/array nesting in a document. See the module docs for why
/// this crate caps what the siblings catch, and why the number is 128.
pub(crate) const MAX_DOCUMENT_DEPTH: usize = 128;

/// The message for a document past [`MAX_DOCUMENT_DEPTH`].
pub(crate) fn document_too_deep() -> String {
    format!(
        "document nests deeper than {MAX_DOCUMENT_DEPTH} levels; this \
         limit exists because exhausting the stack in Rust aborts the \
         process rather than raising"
    )
}

/// Ceiling on how deep the value of a substitution may nest: objects, lists,
/// and what is kept unresolved under `allow_unresolved` (rs#220, rs#245).
///
/// Substitutions nest values deeper than any document is written: a key that
/// builds on its own value (`o = { prev = ${?o} }`, once per line), or a chain
/// of keys that each hold the one before (`a1 = [${a0}]`, `a2 = [${a1}]`, …).
/// Resolving keeps its own nesting on the heap, but converting, cloning,
/// comparing and dropping a value recurse once per level, so a value without
/// a ceiling could exhaust the thread's stack.
///
/// It is checked where a substitution's lookup finishes, the one step that
/// can put a value under another value again and again. Levels are counted on
/// the way down into nested lookups too, so that most long chains fail before
/// their levels are built; a chain that reaches itself by a path through a
/// concatenated object (`o = ${?x} { p = [${?o.p}] }`) is refused by the
/// first check only. Past the limit the resolve fails with a
/// [`ResolveError`](crate::error::ResolveError) at a substitution on the
/// chain. The document's own nesting around the value comes on top. This is a limit of the host's stack, not one of the resolution
/// model's (§10.3 leaves host depth to each implementation).
///
/// # Why 256
///
/// Twice [`MAX_DOCUMENT_DEPTH`], so a value inside 128 levels of a document
/// makes 384. On the 2 MiB a spawned thread gets, that leaves more than 5 KiB
/// for one level. What a level needs depends on the platform: theoretically about 2 KiB for objects in a debug build on
/// aarch64 macOS, and more on Windows, where 620 levels overflowed 2 MiB
/// (over 3.3 KiB each). `tests/issue220_self_ref_chain_depth.rs` runs the
/// walks over such a value on small threads, so each platform CI has checks it.
pub(crate) const MAX_VALUE_DEPTH: usize = 256;
