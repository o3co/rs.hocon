// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! Objects merged over each other must not cost time and memory that double
//! with every level of nesting. Before, each merge kept a full copy of the
//! lower object, copies inside it included: 20 lines 20 levels deep took
//! gigabytes, so the larger documents here never finished.

use hocon::{ParseOptions, ResolveOptions};

const DEEP: usize = 40;

/// `k.k.….k0 = <value>`, `k.k.….k1 = <value>`, … — one leaf per line, all in
/// the same object `depth` levels down.
fn siblings(depth: usize, lines: usize, value: impl Fn(usize) -> String) -> String {
    let above = "k.".repeat(depth);
    (0..lines)
        .map(|i| format!("{above}k{i} = {}\n", value(i)))
        .collect()
}

fn leaf(depth: usize, i: usize) -> String {
    format!("{}k{i}", "k.".repeat(depth))
}

#[test]
fn plain_objects_merge_at_any_depth() {
    let cfg = hocon::parse(&siblings(DEEP, DEEP, |i| i.to_string())).unwrap();
    for i in 0..DEEP {
        assert_eq!(cfg.get_i64(&leaf(DEEP, i)).unwrap(), i as i64);
    }
}

#[test]
fn a_deep_key_written_twice() {
    let key = "k.".repeat(60) + "v";
    let cfg = hocon::parse(&format!("{key} = 1\n{key} = 2\n{key} = 3\n")).unwrap();
    assert_eq!(cfg.get_i64(&key).unwrap(), 3);
}

#[test]
fn plain_objects_merge_in_an_unresolved_config() {
    let deferred = || ParseOptions::defaults().with_resolve_substitutions(false);
    let parse = |src: &str| hocon::parse_string_with_options(src, deferred()).unwrap();
    let top = parse(&siblings(DEEP, DEEP, |i| i.to_string()));
    let below = parse(&siblings(DEEP, DEEP + 1, |_| "0".to_string()));
    let cfg = top
        .with_fallback(&below)
        .resolve(ResolveOptions::defaults())
        .unwrap();
    assert_eq!(cfg.get_i64(&leaf(DEEP, 3)).unwrap(), 3);
    assert_eq!(cfg.get_i64(&leaf(DEEP, DEEP)).unwrap(), 0);
}

/// With a substitution in the object the lower values are still needed, so
/// the work can still double per level. It is cut off with an error.
#[test]
fn too_many_overridden_values_is_an_error() {
    let src = siblings(DEEP, DEEP, |i| format!("${{?undefined{i}}}"));
    let err = hocon::parse(&src).unwrap_err().to_string();
    assert!(err.contains("too many overridden values"), "{err}");
}

#[test]
fn an_ordinary_depth_with_substitutions_loads() {
    let src = format!("x = 7\n{}", siblings(10, 60, |_| "${x}".to_string()));
    let cfg = hocon::parse(&src).unwrap();
    for i in 0..60 {
        assert_eq!(cfg.get_i64(&leaf(10, i)).unwrap(), 7);
    }
}

/// An include under a key rewrites every substitution path in the included
/// document, the ones in shared saved values too.
#[test]
fn an_include_under_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "ok.conf",
        &format!("x = 7\n{}", siblings(10, 30, |_| "${x}".to_string())),
    );
    write("deep.conf", &siblings(DEEP, DEEP, |_| "${?x}".to_string()));

    write("a.conf", "p { include \"ok.conf\" }\n");
    let cfg = hocon::parse_file(dir.path().join("a.conf")).unwrap();
    assert_eq!(cfg.get_i64(&format!("p.{}", leaf(10, 29))).unwrap(), 7);

    // Read only, not resolved: rewriting the paths alone must not double.
    write("b.conf", "p { include \"deep.conf\" }\n");
    let deferred = ParseOptions::defaults().with_resolve_substitutions(false);
    let cfg = hocon::parse_file_with_options(dir.path().join("b.conf"), deferred).unwrap();
    assert!(!cfg.is_resolved());
}

/// An object merged without saving a copy must also drop the copy an earlier
/// merge saved, and a value that is gone must not be read from it.
#[test]
fn no_out_of_date_value_is_left_behind() {
    let json = |src: &str| -> serde_json::Value {
        serde_json::from_str(&hocon::_render_json_for_test(&hocon::parse(src).unwrap())).unwrap()
    };
    let one = serde_json::json!({"c": {"b": 1}});
    assert_eq!(json("c.b = ${c.b} [1]\nc.b = 9\nc.b = 1\n"), one);
    assert_eq!(
        json("p.w = 5\np.q.r = 1\np.q = v\nout = ${?p.q.r}\n"),
        serde_json::json!({"p": {"w": 5, "q": "v"}})
    );
}
