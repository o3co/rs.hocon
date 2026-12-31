// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! rs.hocon#199 — a substitution cycle written twice (`a = ${?b}` /
//! `b = ${?a}` twice) overflowed the stack and aborted the process: the
//! in-progress branch of the resolver re-entered a key's saved prior forever.
//! The interim guard (`PriorReentry` in `substitution_resolver.rs`) treats a
//! re-entry in an unchanged state as an unbreakable cycle; the full fix is the
//! resolver redesign in o3co/xx.hocon#67 / #125. Expected values are
//! Lightbend 1.4.9.
//!
//! Fixtures: `testdata/hocon/optional-cycle-repeat/oc01–oc06`
//! (o3co/xx.hocon#136; the fixture test skips until xx main carries them).

#[path = "common/fixtures.rs"]
mod fixtures;

use hocon::{HoconError, ResolveErrorKind};
use std::path::PathBuf;

fn json(cfg: &hocon::Config) -> serde_json::Value {
    serde_json::from_str(&hocon::_render_json_for_test(cfg)).expect("valid JSON")
}

fn check(src: &str, want: &str) {
    let cfg = hocon::parse(src).unwrap_or_else(|e| panic!("{src:?}: must parse, got {e}"));
    let want: serde_json::Value = serde_json::from_str(want).unwrap();
    assert_eq!(json(&cfg), want, "{src:?}");
}

#[test]
fn issue199_unbreakable_cycle_through_priors() {
    check("a = ${?b}\nb = ${?a}\na = ${?b}\nb = ${?a}\n", "{}");
    check(
        "a = ${?b}\nb = ${?a}\na = ${?b}\nb = ${?a}\na = ${?b}\nb = ${?a}\n",
        "{}",
    );
    check(
        "a = ${?b}\nb = ${?c}\nc = ${?a}\na = ${?b}\nb = ${?c}\nc = ${?a}\n",
        "{}",
    );
    check(
        "o.a = ${?o.b}\no.b = ${?o.a}\no.a = ${?o.b}\no.b = ${?o.a}\n",
        r#"{"o":{}}"#,
    );
    check(
        "a = ${?b}\nb = ${?a}\na = ${?b}\nb = ${?a}\nc = ${?a}x\n",
        r#"{"c":"x"}"#,
    );
    check(
        "a = ${?b}\nb = ${?a}\na = ${?b}\nb = ${?a}\na = 1\n",
        r#"{"a":1,"b":1}"#,
    );
}

/// Re-entries the guard must let through: the second pass through a prior
/// sees new keys in progress and stops on its own.
#[test]
fn issue199_legal_reentry_unchanged() {
    check(
        "o = { y = ${?a} }\na = ${o.y}\no.x = 5\no.y += [3]\n",
        r#"{"a":[[3]],"o":{"x":5,"y":[[3]]}}"#,
    );
    check(
        "a = 1\na = ${a}x\na = ${a}y\nb = ${a}\n",
        r#"{"a":"1xy","b":"1xy"}"#,
    );
    check("a = ${?b}\nb = ${?a}\na = ${?b}\n", "{}");
    // Re-pinned by the window port (o3co/xx.hocon#67, resolution-model at
    // c5c1e15): `k = ${k}z` looks back to `${?o.x}`, which needs `o`, whose
    // `${?k}` re-enters `k` and is dropped (E23 rule 1), so `o.x` is not
    // there and the required `${k}` has nothing: an undefined substitution,
    // as py.hocon main gives on both documents. The `{"k":"z", …}` values
    // pinned before came from the pre-window prefix-prior guard.
    for src in [
        "o = ${?k}z\no.y = ${?o.y}\nk = ${?o.x}\nk = ${k}z\n",
        "o = ${?k}z\no.y.z = ${?o.y.z}\nk = ${?o.x}\nk = ${k}z\n",
    ] {
        match hocon::parse(src) {
            Err(hocon::HoconError::Resolve(e)) => assert!(
                e.message
                    .starts_with("could not resolve substitution: ${k}"),
                "{src:?}: {}",
                e.message
            ),
            other => panic!("{src:?}: expected an undefined substitution, got {other:?}"),
        }
    }
    check(
        "o = { y = ${?k} }\nk = [${?o.y}]\nk = ${?m}\nm = ${?k}\no = ${?k}\n",
        r#"{"k":[],"m":[],"o":[]}"#,
    );
}

/// The required form of an unbreakable cycle is an error, never an abort.
#[test]
fn issue199_required_cycle_is_an_error() {
    for src in [
        "a = ${b}\nb = ${a}\na = ${b}\nb = ${a}\n",
        "a = ${?b}\nb = ${a}\na = ${?b}\nb = ${a}\n",
    ] {
        assert!(hocon::parse(src).is_err(), "{src:?}: expected an error");
    }
}

/// Shapes that also aborted before and now terminate. The values still differ
/// from Lightbend's (a cycle through concatenation or nested objects); getting
/// them right is the resolver redesign, so only termination is asserted.
#[test]
fn issue199_other_cycle_shapes_terminate() {
    for src in [
        "a = ${?b}x\nb = ${?a}y\na = ${?b}x\nb = ${?a}y\n",
        "c = 4\no.x = 3\no.y = { x = ${?a} }\no.x = ${?o.y}\na = ${?o}\na += 0\n",
    ] {
        let _ = hocon::parse(src);
    }
}

/// A cycle through nested objects. The rs#199 guard stopped it with its value
/// budget; the resolution model resolves it, with no cycle break at all (value
/// from the reference model at xx.hocon 9a3ef14).
#[test]
fn issue199_nested_cycle_resolves() {
    check(
        "o.x = 2\no.x = ${?o}\no.y = { z = ${?o.y.z} }\no.y.z = ${?o}\no.x = ${?o.x}\n\
         o.y = { x = ${?o.y} }\no.y = ${?o.y.z}\no.y.q = ${?o.x}\n",
        r#"{"o": {"x": {"x": 2, "y": {"z": {"x": 2, "y": {}}, "x": 2, "y": {}, "q": 2}},
            "y": {"z": {"x": 2, "y": {}}, "x": 2, "y": {}, "q": 2}}}"#,
    );
}

fn limited(name: &str, src: &str) {
    match hocon::parse(src) {
        Err(HoconError::Resolve(e)) => {
            assert_eq!(e.kind, ResolveErrorKind::ResolutionLimit, "{name}: {e}");
            assert!(
                e.message
                    .starts_with("resolution limit exceeded after a cycle break: "),
                "{name}: {e}"
            );
        }
        Err(e) => panic!("{name}: unexpected error {e}"),
        Ok(_) => panic!("{name}: expected the limit"),
    }
}

/// rs.hocon#203 review: a ring of string substitutions written twice doubles
/// its value on every lap. The weight limit (resolution-model §10.3) stops it
/// while the value is being built. The same ring of lists builds 98,271
/// weight units, a tenth of its limit, and loads.
#[test]
fn issue199_doubling_rings() {
    let ring = |element: &str| -> String {
        let n = 16;
        (0..n)
            .map(|i| {
                format!(
                    "a{i} = {}\n",
                    element.replace('%', &((i + 1) % n).to_string())
                )
            })
            .collect::<String>()
            .repeat(2)
    };
    limited("string", &ring("${?a%}${?a%}x"));
    hocon::parse(&ring("[${?a%}, ${?a%}]")).expect("the list ring loads");
}

/// rs.hocon#203 review (resource exhaustion after a cut): a substitution that
/// broke a cycle is resolved again by its sibling references, so a dense web
/// of cycles explores ever more. The lookup limit stops it. Two keys reading
/// each other eight times need 133 lookups and load.
#[test]
fn issue199_post_cut_resource_bounds() {
    let refs = |key: &str, n: usize| format!("${{?{key}}}").repeat(n);
    check(
        &format!("a = {}\nb = {}\n", refs("b", 8), refs("a", 8)).repeat(2),
        "{}",
    );
    let keys: Vec<String> = (0..10).map(|i| format!("k{i}")).collect();
    let all: String = keys.iter().map(|k| refs(k, 1)).collect();
    let dense: String = keys
        .iter()
        .map(|k| format!("{k} = {all}\n"))
        .collect::<String>()
        .repeat(2);
    limited("dense cycle", &dense);
    // The same behind a chain of long keys, all of them in progress.
    let long: Vec<String> = (0..120)
        .map(|i| format!("k{i}{}", "x".repeat(2000)))
        .collect();
    let mut chain: String = long
        .windows(2)
        .map(|w| format!("{} = ${{?{}}}\n", w[0], w[1]))
        .collect();
    chain += &format!("{} = ${{?k0}}\n", long[119]);
    limited("long-key chain into a dense cycle", &(chain + &dense));
}

/// The limits count only after a cycle break, so large
/// acyclic configs that load today are never charged: an exponential chain of
/// references and a deeply nested object.
#[test]
fn issue199_value_budget_spares_acyclic_configs() {
    let mut src = String::from("a0 = { v = 1 }\n");
    for i in 1..=12 {
        src += &format!("a{i} = {{ x = ${{a{}}}, y = ${{a{}}} }}\n", i - 1, i - 1);
    }
    hocon::parse(&src).expect("an exponential but acyclic chain must still load");
    let deep = format!("{}x = 1{}\n", "a { ".repeat(120), " }".repeat(120));
    hocon::parse(&deep).expect("a deeply nested object must still load");
}

/// oc01–oc06: must error iff the fixture carries an `.error` sidecar; one with
/// a `-expected.json` sidecar must parse to exactly that value. `-inner.conf`
/// files are include targets, not fixtures.
#[test]
fn issue199_optional_cycle_repeat_fixtures() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/testdata");
    let dir = root.join("hocon/optional-cycle-repeat");
    let expected = root.join("expected/optional-cycle-repeat");
    // Fails when the directory is missing or empty: a broken fetch.
    let stems: Vec<String> = fixtures::stems_in(&dir, "conf")
        .into_iter()
        .filter(|s| !s.ends_with("-inner"))
        .collect();
    assert!(stems.len() >= 6, "expected oc01–oc06 in {}", dir.display());
    for stem in stems {
        let result = hocon::parse_file(dir.join(format!("{stem}.conf")));
        if expected.join(format!("{stem}.error")).exists() {
            assert!(result.is_err(), "{stem}: must be rejected, got success");
            continue;
        }
        let sidecar = expected.join(format!("{stem}-expected.json"));
        let want: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sidecar).unwrap()).unwrap();
        let cfg = result.unwrap_or_else(|e| panic!("{stem}: must parse, got {e}"));
        assert_eq!(json(&cfg), want, "{stem}");
    }
}
