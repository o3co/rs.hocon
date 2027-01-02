// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

use hocon::ParseOptions;

fn unresolved_config() -> hocon::Config {
    hocon::parse_string_with_options(
        r#"a = ${b}
           lit = "hello""#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap()
}

fn unresolved_typed_config() -> hocon::Config {
    hocon::parse_string_with_options(
        r#"dur = ${b}
           bytes = ${b}
           period = ${b}"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap()
}

#[test]
fn get_string_on_unresolved_path_errors() {
    let c = unresolved_config();
    let err = c.get_string("a").unwrap_err();
    assert!(
        err.message.contains("not resolved") || err.message.contains("unresolved"),
        "error message must mention resolution state; got: {}",
        err.message
    );
    assert_eq!(err.path, "a");
}

#[test]
fn get_string_on_literal_within_unresolved_config_succeeds() {
    let c = unresolved_config();
    assert_eq!(c.get_string("lit").unwrap(), "hello");
}

#[test]
fn get_i64_on_unresolved_path_errors() {
    let c = unresolved_config();
    assert!(c.get_i64("a").is_err());
}

#[test]
fn get_bool_on_unresolved_path_errors() {
    let c = unresolved_config();
    assert!(c.get_bool("a").is_err());
}

#[test]
fn get_string_option_on_unresolved_returns_none() {
    let c = unresolved_config();
    assert!(c.get_string_option("a").is_none());
}

#[test]
fn get_config_on_unresolved_path_errors() {
    let c = hocon::parse_string_with_options(
        r#"sub = ${?missing}"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap();
    assert!(c.get_config("sub").is_err());
}

#[test]
fn get_duration_on_unresolved_path_errors_as_not_resolved() {
    let c = unresolved_typed_config();
    let err = c.get_duration("dur").unwrap_err();
    assert!(
        err.is_not_resolved(),
        "get_duration on unresolved path must return is_not_resolved(); got: {}",
        err.message
    );
}

#[test]
fn get_bytes_on_unresolved_path_errors_as_not_resolved() {
    let c = unresolved_typed_config();
    let err = c.get_bytes("bytes").unwrap_err();
    assert!(
        err.is_not_resolved(),
        "get_bytes on unresolved path must return is_not_resolved(); got: {}",
        err.message
    );
}

#[test]
fn get_period_on_unresolved_path_errors_as_not_resolved() {
    let c = unresolved_typed_config();
    let err = c.get_period("period").unwrap_err();
    assert!(
        err.is_not_resolved(),
        "get_period on unresolved path must return is_not_resolved(); got: {}",
        err.message
    );
}

#[test]
fn config_error_is_not_resolved_detects_unresolved_string_access() {
    let c = unresolved_config();
    let err = c.get_string("a").unwrap_err();
    assert!(
        err.is_not_resolved(),
        "ConfigError::is_not_resolved() must return true for placeholder access; got: {}",
        err.message
    );
}

#[test]
fn config_error_is_not_resolved_false_for_missing_key() {
    let c = unresolved_config();
    let err = c.get_string("no_such_key").unwrap_err();
    assert!(
        !err.is_not_resolved(),
        "ConfigError::is_not_resolved() must return false for missing-key error"
    );
}

fn deferred(src: &str) -> hocon::Config {
    hocon::parse_string_with_options(
        src,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap()
}

#[test]
fn a_collection_getter_reads_a_resolved_child_through_a_kept_stack() {
    // `a` keeps `${missing}` under its object. `xs` (a resolved list) and `f`
    // (an object over a scalar) ignore fallbacks, so the peek reads them, for
    // collection getters as for scalars. `o` does not: `${missing}` may still
    // add keys to it.
    let cfg = deferred("a = ${missing}\na = {xs = [1], f = 0, f = {k = 2}, o = {k = 2}}\n")
        .resolve(hocon::ResolveOptions::defaults().with_allow_unresolved(true))
        .unwrap();
    assert!(!cfg.is_resolved());
    assert_eq!(cfg.get_list("a.xs").unwrap().len(), 1);
    assert_eq!(cfg.get_config("a.f").unwrap().get_i64("k").unwrap(), 2);
    assert!(cfg.get_config("a.o").unwrap_err().is_not_resolved());
    // A scalar getter on a list or an object is still a type error.
    assert!(cfg
        .get_string("a.xs")
        .unwrap_err()
        .message
        .starts_with("expected "));
}

#[test]
fn a_deferred_list_keeps_its_structure() {
    // Only the unresolved item is a placeholder; the list is still a list.
    let cfg = deferred("a = [1, ${b}]\nb = 2\n");
    match cfg.get("a") {
        Some(hocon::HoconValue::Array(items)) => {
            assert_eq!(items.len(), 2);
            assert!(matches!(items[0], hocon::HoconValue::Scalar(_)));
            assert!(matches!(items[1], hocon::HoconValue::Placeholder(_)));
        }
        other => panic!("expected an array, got {other:?}"),
    }
}

#[test]
fn a_sub_config_taken_out_before_resolving_can_still_be_resolved() {
    // `get_config` keeps what each value was written as: a concatenation with
    // its pieces, a key with every assignment.
    let resolve = |src: &str, fallback: &str| {
        let cfg = deferred(src)
            .get_config("p")
            .unwrap()
            .with_fallback(&hocon::parse(fallback).unwrap())
            .resolve(hocon::ResolveOptions::defaults().with_use_system_environment(false))
            .unwrap();
        hocon::_render_json_for_test(&cfg)
    };
    assert_eq!(
        resolve("p { x = ${u} suffix }", "u = ok"),
        r#"{"u":"ok","x":"ok suffix"}"#
    );
    assert_eq!(
        resolve("p { a = ${u}\n a = {x = 1} }", "u = {y = 2}"),
        r#"{"a":{"x":1,"y":2},"u":{"y":2}}"#
    );
    // `${v} ${w}`: the unquoted space between two objects is dropped.
    assert_eq!(
        resolve(
            "p { o { x = ${v} ${w}, l = [${n}] } }",
            "v = {a = 1}\nw = {b = 2}\nn = 3"
        ),
        r#"{"n":3,"o":{"l":[3],"x":{"a":1,"b":2}},"v":{"a":1},"w":{"b":2}}"#
    );
    assert_eq!(
        resolve("p { x = ${\"k.k\"} }", "\"k.k\" = 1"),
        r#"{"k.k":1,"x":1}"#
    );
}

#[test]
fn a_sub_config_says_whether_it_is_resolved() {
    let opts = || hocon::ResolveOptions::defaults().with_use_system_environment(false);
    let cfg = deferred("s { a = ${missing}, l = [{ b = ${missing} }] }\nt { a = 1 }\nu = ${t}");
    let s = cfg.get_config("s").unwrap();
    assert!(!s.is_resolved());
    // A resolve does its work: it used to return Ok without looking.
    let err = s.resolve(opts()).unwrap_err().to_string();
    assert!(err.contains("missing"), "{err}");
    let found = s.resolve_with(&hocon::parse("missing = 2").unwrap(), opts());
    assert_eq!(
        hocon::_render_json_for_test(&found.unwrap()),
        r#"{"a":2,"l":[{"b":2}]}"#
    );
    // E12 decision 10: a source must be resolved.
    assert!(matches!(
        deferred("x = ${a}").resolve_with(&s, opts()),
        Err(hocon::HoconError::NotResolved(_))
    ));

    // An unresolved sibling does not matter.
    let t = cfg.get_config("t").unwrap();
    assert!(t.is_resolved());
    assert!(deferred("x = ${a}").resolve_with(&t, opts()).is_ok());
}

#[test]
fn a_sub_config_cannot_nest_a_key_past_the_depth_limit() {
    // Under `p` these refer to the root's `a`; taken out, to their own key.
    let sub = |n: usize| {
        let lines = "a = ${?missing} [${a}]\n".repeat(n);
        deferred(&format!("p {{\na = 0\n{lines}}}"))
            .get_config("p")
            .unwrap()
            .with_fallback(&hocon::parse("").unwrap())
            .resolve(hocon::ResolveOptions::defaults().with_use_system_environment(false))
    };
    assert_eq!(
        hocon::_render_json_for_test(&sub(2).unwrap()),
        r#"{"a":[[0]]}"#
    );
    // The last line's `${a}` stands for the 257 levels of the lines before.
    let err = sub(258).expect_err("too deep").to_string();
    assert!(err.contains("resolved value nested too deeply"), "{err}");
}
