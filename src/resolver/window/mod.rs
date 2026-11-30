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

// Wired in by the next commits of the window port.
#![allow(dead_code)]

pub(crate) mod build;
pub(crate) mod doc;
pub(crate) mod key;
pub(crate) mod objects;
pub(crate) mod values;
