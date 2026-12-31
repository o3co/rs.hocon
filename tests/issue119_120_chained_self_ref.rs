// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! Regression tests for rs.hocon#119 (cross-impl with go.hocon#118 — chained
//! self-referential append) and rs.hocon-equivalent of go.hocon#120
//! (value-interior self-references inside ArrayVal / ObjectVal). Both bug
//! classes are fixed by the same change set (foldSelfRef walker + is_self_ref
//! widening + fold_nested_self_refs pre-pass at structure_builder), so a
//! single regression file covers them.
//!
//! Each test runs in isolation when failing — a stack overflow on rs.hocon's
//! recursive resolver terminates the entire test binary. Use
//! `cargo test --test issue119_120_chained_self_ref <name>` to debug one
//! scenario at a time.

use std::fs;
use tempfile::tempdir;

// ---- helpers ----

fn get_string_array(cfg: &hocon::Config, path: &str) -> Vec<String> {
    cfg.get_list(path)
        .unwrap_or_else(|e| panic!("{path}: {e:?}"))
        .into_iter()
        .map(|hv| match hv {
            hocon::HoconValue::Scalar(s) => s.raw,
            other => panic!("{path}: unexpected element {:?}", other),
        })
        .collect()
}

// ---- #119 — chained self-referential append (cross-impl with go.hocon#118) ----

#[test]
fn issue119_flat_array_chain_3() {
    let src = r#"
branches = ["main"]
branches = ${branches} ["dev"]
branches = ${branches} ["release"]
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(
        get_string_array(&cfg, "branches"),
        vec!["main", "dev", "release"]
    );
}

#[test]
fn issue119_flat_array_chain_4() {
    let src = r#"
a = ["a"]
a = ${a} ["b"]
a = ${a} ["c"]
a = ${a} ["d"]
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(get_string_array(&cfg, "a"), vec!["a", "b", "c", "d"]);
}

#[test]
fn issue119_chained_include() {
    let dir = tempdir().unwrap();
    let dir_str = dir.path().display().to_string().replace('\\', "/");
    fs::write(dir.path().join("common.conf"), r#"branches = ["main"]"#).unwrap();
    fs::write(
        dir.path().join("child.conf"),
        r#"branches = ${branches} ["dev"]"#,
    )
    .unwrap();
    let input = format!(
        r#"include "{}/common.conf"
include "{}/child.conf"
branches = ${{branches}} ["release"]"#,
        dir_str, dir_str
    );
    let cfg = hocon::parse(&input).expect("parse/resolve");
    assert_eq!(
        get_string_array(&cfg, "branches"),
        vec!["main", "dev", "release"]
    );
}

#[test]
fn issue119_object_concat_chain_3() {
    // obj = ${obj} {b=2} chain — concat-pattern with object payload.
    let src = r#"
obj = { a = 1 }
obj = ${obj} { b = 2 }
obj = ${obj} { c = 3 }
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(cfg.get_i64("obj.a").unwrap(), 1);
    assert_eq!(cfg.get_i64("obj.b").unwrap(), 2);
    assert_eq!(cfg.get_i64("obj.c").unwrap(), 3);
}

#[test]
fn issue119_multi_segment_chain() {
    let src = r#"
r.x = ["a"]
r.x = ${r.x} ["b"]
r.x = ${r.x} ["c"]
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(get_string_array(&cfg, "r.x"), vec!["a", "b", "c"]);
}

#[test]
fn issue119_nested_object_scoped_chain() {
    // Nested-object form where the inner field uses an explicit parent-qualified
    // self-reference.
    let src = r#"
r {
  x = ["a"]
  x = ${r.x} ["b"]
  x = ${r.x} ["c"]
}
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(get_string_array(&cfg, "r.x"), vec!["a", "b", "c"]);
}

#[test]
fn issue119_multi_segment_chain_4() {
    // Codex review on rs.hocon#119: induction must hold beyond length 3.
    // Chain-4 over a dotted path stresses fold_nested_self_refs's leaf-prior
    // lookup at each step — if any intermediate save misses the full-key fold,
    // step 4 re-introduces ${r.x} into the saved root prior and loops.
    let src = r#"
r.x = ["a"]
r.x = ${r.x} ["b"]
r.x = ${r.x} ["c"]
r.x = ${r.x} ["d"]
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(get_string_array(&cfg, "r.x"), vec!["a", "b", "c", "d"]);
}

#[test]
fn issue119_nested_object_scoped_chain_4() {
    let src = r#"
r {
  x = ["a"]
  x = ${r.x} ["b"]
  x = ${r.x} ["c"]
  x = ${r.x} ["d"]
}
"#;
    let cfg = hocon::parse(src).expect("parse/resolve");
    assert_eq!(get_string_array(&cfg, "r.x"), vec!["a", "b", "c", "d"]);
}

// ---- #120 equivalent — value-interior self-reference ----
//
// Re-pinned by the window port (o3co/xx.hocon#67, resolution-model at
// c5c1e15): a self-reference *inside* a list or object entry is not a
// look-back. Only an entry that is itself a substitution or a concatenation
// sees the key's earlier values (§3.2 W3); a list or an object entry is
// resolved forward (W4), so its `${a}` needs the whole key again: a cycle,
// as in Lightbend and py.hocon main (checked on each document below). The
// values these tests pinned before were the pre-window fold
// (`fold_self_ref.rs`), which nested the previous value into the entry.

fn assert_cycle(result: Result<hocon::Config, hocon::HoconError>, what: &str) {
    match result {
        Err(hocon::HoconError::Resolve(e)) => assert!(
            e.message.starts_with("circular substitution: "),
            "{what}: {}",
            e.message
        ),
        Err(other) => panic!("{what}: expected a cycle error, got {other}"),
        Ok(_) => panic!("{what}: expected a cycle error, the document loaded"),
    }
}

#[test]
fn issue120_array_element_chain() {
    // `a = [${a}, "x"]` repeated — substitution as an array element.
    let src = "a = [\"init\"]\na = [${a}, \"x\"]\na = [${a}, \"y\"]\n";
    assert_cycle(hocon::parse(src), src);
}

#[test]
fn issue120_object_field_chain_2() {
    let src = "o = { v = 1 }\no = { history = ${o}, v = 2 }\n";
    assert_cycle(hocon::parse(src), src);
}

#[test]
fn issue120_object_field_chain_3() {
    let src = "o = { v = 1 }\no = { history = ${o}, v = 2 }\no = { history = ${o}, v = 3 }\n";
    assert_cycle(hocon::parse(src), src);
}

#[test]
fn issue120_object_field_chain_2_retained_key() {
    let src = "o = { a = 1, v = 1 }\no = { history = ${o}, v = 2 }\n";
    assert_cycle(hocon::parse(src), src);
}

#[test]
fn issue120_nested_path_object_merge() {
    let src = "r.s = { v = 1 }\nr.s = { history = ${r.s}, v = 2 }\n";
    assert_cycle(hocon::parse(src), src);
}

#[test]
fn issue120_include_merge_object_form() {
    let dir = tempdir().unwrap();
    let dir_str = dir.path().display().to_string().replace('\\', "/");
    fs::write(
        dir.path().join("inc.conf"),
        r#"o = { history = ${o}, v = 2 }"#,
    )
    .unwrap();
    let input = format!("o = {{ v = 1 }}\ninclude \"{dir_str}/inc.conf\"");
    assert_cycle(hocon::parse(&input), &input);
}

#[test]
fn issue120_nested_include_merge_under_object() {
    // The include under `r` is relativized: `${s}` becomes `${r.s}` (§7.1).
    let dir = tempdir().unwrap();
    let dir_str = dir.path().display().to_string().replace('\\', "/");
    fs::write(
        dir.path().join("inc.conf"),
        r#"s = { history = ${s}, v = 2 }"#,
    )
    .unwrap();
    let input = format!("r {{ s = {{ v = 1 }} }}\nr {{ include \"{dir_str}/inc.conf\" }}");
    assert_cycle(hocon::parse(&input), &input);
}

#[test]
fn issue120_mixed_concat_array_chain() {
    // Step 2 is a concatenation (a look-back, as in #119); step 3 puts the
    // reference inside a list, which is not one.
    let src = "a = [\"init\"]\na = ${a} [\"x\"]\na = [${a}, \"y\"]\n";
    assert_cycle(hocon::parse(src), src);
}
