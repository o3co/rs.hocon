// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! The limits after a cycle break (xx.hocon resolution-model §10.3), through
//! the public API. The counts themselves are checked against the reference
//! model in `src/resolver/window/limits.rs`; the fixtures rv139–rv149 run in
//! `conformance_corpus.rs`.

use hocon::{Config, HoconError, ParseOptions, ResolveErrorKind, ResolveOptions};
use std::collections::HashMap;

fn deferred(src: &str) -> Config {
    let opts = ParseOptions::defaults().with_resolve_substitutions(false);
    hocon::parse_string_with_options(src, opts).unwrap()
}

fn opts() -> ResolveOptions {
    ResolveOptions::defaults().with_use_system_environment(false)
}

fn is_limit(r: &Result<Config, HoconError>) -> bool {
    matches!(r, Err(HoconError::Resolve(e)) if e.kind == ResolveErrorKind::ResolutionLimit)
}

/// rv142: 40 values, whose region builds 405,531 weight units. The limit is
/// 10,000 units per value, so one value more loads (rv141).
fn forty_values() -> String {
    format!(
        "r = ${{?t}}\nt = [${{?r}}, ${{s}}]\ns = \"{}\"\n{}s = {{}}\npad = [1, 1, 1, 1]\n",
        "x".repeat(99),
        "s = ${s}${s}\n".repeat(14)
    )
}

#[test]
fn the_error_names_the_limit_and_where() {
    let Err(HoconError::Resolve(e)) = hocon::parse(&forty_values()) else {
        panic!("expected a resolve error");
    };
    assert_eq!(e.kind, ResolveErrorKind::ResolutionLimit);
    assert_eq!(
        e.message,
        "resolution limit exceeded after a cycle break: \
         more than 400000 weight units built (at the concatenation in s)"
    );
    assert_eq!((e.path.as_str(), e.line), ("s", 17));
}

#[test]
fn any_other_resolve_error_is_of_the_other_kind() {
    for src in ["a = ${b}\n", "a = ${b}\nb = ${a}\n", "a = [1] {x = y}\n"] {
        match hocon::parse_with_env(src, &HashMap::new()) {
            Err(HoconError::Resolve(e)) => assert_eq!(e.kind, ResolveErrorKind::Other, "{src:?}"),
            other => panic!("{src:?}: expected a resolve error, got {other:?}"),
        }
    }
}

#[test]
fn no_optional_substitution_catches_the_limit() {
    // `${?r}` drops a cycle, not the limit. (Its list and itself are two
    // values, so two fewer in `pad` keep the document at 40.)
    let src = format!("first = [${{?r}}]\n{}", forty_values());
    let src = src.replace("pad = [1, 1, 1, 1]", "pad = [1, 1]");
    assert!(is_limit(&hocon::parse(&src)));
}

#[test]
fn resolve_with_counts_the_receiver_and_the_source() {
    let receiver = deferred(&forty_values());
    assert!(is_limit(&receiver.resolve(opts())));
    // The source is a document of its own: its root is the 41st value.
    let empty = hocon::parse("").unwrap();
    receiver.resolve_with(&empty, opts()).unwrap();
}

#[test]
fn with_fallback_counts_the_combined_root() {
    // The two roots are one value; a fallback's key adds its own.
    let receiver = deferred(&forty_values());
    let fallback = |src: &str| receiver.with_fallback(&hocon::parse(src).unwrap());
    assert!(is_limit(&fallback("").resolve(opts())));
    assert!(is_limit(&fallback("pad = 7").resolve(opts())));
    fallback("more = 1").resolve(opts()).unwrap();
}

#[test]
fn allow_unresolved_is_limited_too() {
    let r = deferred(&forty_values()).resolve(opts().with_allow_unresolved(true));
    assert!(is_limit(&r));
}
