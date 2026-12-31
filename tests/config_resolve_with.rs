// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

use hocon::{ParseOptions, ResolveOptions};

#[test]
fn source_keys_absent_from_result() {
    let r = hocon::parse_string_with_options(
        r#"r = ${value}"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap();
    let src = hocon::parse(r#"value = "found""#).unwrap();
    let out = r.resolve_with(&src, ResolveOptions::defaults()).unwrap();
    assert_eq!(out.get_string("r").unwrap(), "found");
    assert!(
        !out.has("value"),
        "source key 'value' must not appear in result"
    );
}

#[test]
fn unresolved_source_raises_not_resolved_error() {
    let r = hocon::parse_string_with_options(
        r#"r = ${value}"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap();
    let src = hocon::parse_string_with_options(
        r#"value = ${still_missing}"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap();
    let err = r
        .resolve_with(&src, ResolveOptions::defaults())
        .unwrap_err();
    match err {
        hocon::HoconError::NotResolved(_) => {}
        other => panic!("expected HoconError::NotResolved, got {:?}", other),
    }
}

#[test]
fn on_resolved_receiver_is_noop() {
    let r = hocon::parse(r#"r = 5"#).unwrap();
    let src = hocon::parse(r#"unused = 99"#).unwrap();
    let out = r.resolve_with(&src, ResolveOptions::defaults()).unwrap();
    assert_eq!(out.get_i64("r").unwrap(), 5);
    assert!(!out.has("unused"));
}

#[test]
fn nested_keys_do_not_leak_from_source() {
    // Regression: recursive filter. receiver {a:{x:${y}}}, source {a:{z:99}, y:"ok"}
    // result must be {a:{x:"ok"}} NOT {a:{x:"ok",z:99}}.
    let r = hocon::parse_string_with_options(
        r#"a { x = ${y} }"#,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap();
    let src = hocon::parse(
        r#"a { z = 99 }
                               y = "ok""#,
    )
    .unwrap();
    let out = r.resolve_with(&src, ResolveOptions::defaults()).unwrap();
    assert_eq!(out.get_string("a.x").unwrap(), "ok");
    assert!(
        !out.get_config("a").unwrap().has("z"),
        "nested source key a.z must NOT appear (recursive filter required)"
    );
    assert!(!out.has("y"));
}

/// The result has the keys written in the receiver's last assignment when it
/// is an object, also over a substitution (rs#233 review); a substitution on
/// top keeps everything it brings in. Unspecified in the resolution model
/// (§8.4); this is what py.hocon and ts.hocon do.
#[test]
fn an_object_over_a_substitution_keeps_its_own_keys() {
    let resolve = |receiver: &str, source: &str| {
        let deferred = ParseOptions::defaults().with_resolve_substitutions(false);
        hocon::parse_string_with_options(receiver, deferred)
            .unwrap()
            .resolve_with(&hocon::parse(source).unwrap(), ResolveOptions::defaults())
            .unwrap()
    };
    let out = resolve("a = ${u}\na = {x = 1}", "u = {}\na = {y = 2}");
    assert_eq!(out.get_config("a").unwrap().keys(), ["x"]);
    let out = resolve(
        "p.a = ${u}\np.a = {x = 1}",
        "u = {}\np = {a = {y = 2}, q = 3}",
    );
    assert_eq!(out.keys(), ["p"]);
    assert_eq!(out.get_config("p").unwrap().keys(), ["a"]);
    assert_eq!(out.get_config("p.a").unwrap().keys(), ["x"]);

    let out = resolve("a = {x = 1}\na = ${u}", "u = {z = 3}");
    assert_eq!(out.get_config("a").unwrap().keys(), ["x", "z"]);
}

/// What `resolve_with` leaves out stays out when more is resolved later, and
/// is not read through a value kept unresolved.
#[test]
fn source_keys_stay_out_of_a_partly_resolved_result() {
    let deferred = |s: &str| {
        let deferred = ParseOptions::defaults().with_resolve_substitutions(false);
        hocon::parse_string_with_options(s, deferred).unwrap()
    };
    let partly = || {
        ResolveOptions::defaults()
            .with_allow_unresolved(true)
            .with_use_system_environment(false)
    };

    let first = hocon::parse("first = 1\nprivate = 42").unwrap();
    let second = hocon::parse("second = 2").unwrap();
    let out = deferred("x = ${first}\ny = ${second}")
        .resolve_with(&first, partly())
        .unwrap();
    assert_eq!(out.keys(), ["x", "y"]);
    assert_eq!(out.resolve(partly()).unwrap().keys(), ["x", "y"]);
    let out = out
        .resolve_with(&second, ResolveOptions::defaults())
        .unwrap();
    assert_eq!(out.keys(), ["x", "y"]);
    assert_eq!(out.get_i64("x").unwrap(), 1);
    assert_eq!(out.get_i64("y").unwrap(), 2);

    let out = deferred("a = ${missing}\na = ${v}\na = { x = 1 }")
        .resolve_with(&hocon::parse("v = { y = [2] }").unwrap(), partly())
        .unwrap();
    assert_eq!(out.get_i64("a.x").unwrap(), 1);
    assert!(out.get_list("a.y").is_err());
}
