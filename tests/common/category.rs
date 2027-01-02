// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! rs.hocon's errors in the vocabulary of xx.hocon's fixtures: the error
//! categories of the deferred-resolution scenarios (`errorCategory`) and of
//! the model corpora (`category`), which are one list (xx.hocon
//! docs/resolution-model.md §0). Every fixture runner maps an rs.hocon error
//! here, at the boundary, and compares the category exactly.
//!
//! rs.hocon raises an undefined substitution, a cycle and a concatenation of
//! mismatched kinds (Lightbend's WrongType) all as a `ResolveError`, told
//! apart by the start of the message; a resolution limit (§10.3, §10.4) by the
//! error's kind, which must come with one of [`RESOLUTION_LIMIT_MESSAGES`], and
//! such a message with no other kind. An error that matches no category is
//! `None`, which equals no expected category.
//!
//! Include with `#[path = "common/category.rs"] mod category;`.

#![allow(dead_code)]

use hocon::{ConfigError, HoconError, ResolveErrorKind};

/// What a resolution-limit error's message contains (resolution-model
/// §10.3 and §10.4, which pin one each).
pub const RESOLUTION_LIMIT_MESSAGES: [&str; 2] = [
    "resolution limit exceeded after a cycle break",
    "resolved value too large",
];

/// An error category of the fixtures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// A syntax error (Lightbend `ConfigException.Parse`).
    Parse,
    /// An undefined required substitution (Lightbend
    /// `ConfigException.UnresolvedSubstitution`).
    Resolve,
    /// A substitution cycle.
    Cycle,
    /// A value read or used while unresolved (Lightbend
    /// `ConfigException.NotResolved`).
    NotResolved,
    /// A value of the wrong type (Lightbend `ConfigException.WrongType`).
    Type,
    /// A resolution limit (resolution-model §10.3).
    ResolutionLimit,
}

impl Category {
    /// The name in the deferred-resolution scenarios' `errorCategory`.
    pub fn scenario_name(self) -> &'static str {
        match self {
            Category::Parse => "ParseError",
            Category::Resolve => "ResolveError",
            Category::Cycle => "CycleError",
            Category::NotResolved => "NotResolved",
            Category::Type => "TypeError",
            Category::ResolutionLimit => "ResolutionLimit",
        }
    }

    /// The name in the model corpora's `category`.
    pub fn corpora_name(self) -> &'static str {
        match self {
            Category::Parse => "parse",
            other => other.scenario_name(),
        }
    }
}

/// The category of an error a parse or a resolve returns.
pub fn of_hocon_error(e: &HoconError) -> Option<Category> {
    match e {
        HoconError::Parse(_) => Some(Category::Parse),
        HoconError::NotResolved(_) => Some(Category::NotResolved),
        // An array at file root (S3.5): Lightbend's WrongType.
        HoconError::Config(c) if c.message.contains("rather than object at file root") => {
            Some(Category::Type)
        }
        HoconError::Config(c) => of_config_error(c),
        HoconError::Resolve(r) => {
            let m = r.message.as_str();
            let limit = r.kind == ResolveErrorKind::ResolutionLimit;
            if limit != RESOLUTION_LIMIT_MESSAGES.iter().any(|l| m.contains(l)) {
                return None;
            }
            if limit {
                Some(Category::ResolutionLimit)
            } else if m.starts_with("could not resolve substitution: ${") {
                Some(Category::Resolve)
            } else if m.starts_with("circular substitution: ") {
                Some(Category::Cycle)
            } else if m.starts_with("value concatenation requires same-kind operands") {
                Some(Category::Type)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The category of a getter's error (`get_config` in an `extract` step):
/// NotResolved, or WrongType when the value is there but of another type. A
/// missing key (Lightbend's `ConfigException.Missing`) is none of them.
pub fn of_config_error(e: &ConfigError) -> Option<Category> {
    if e.is_not_resolved() {
        Some(Category::NotResolved)
    } else if e.message.starts_with("expected ") {
        Some(Category::Type)
    } else {
        None
    }
}
