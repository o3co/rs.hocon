// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! An override of an object's leaf from an unset environment variable keeps the
//! default, also when a sibling is overridden afterwards (o3co/rs.hocon#200,
//! xx.hocon rq39). Before, `db.port = ${?…}` after `db.host = ${?…}` dropped
//! `db.host`, so `url` became `jdbc://:5432`.
//!
//! The fix is narrow. The last tests pin what it leaves as it was, some of it
//! wrong; the resolution model of o3co/xx.hocon#67 replaces them.

use std::path::PathBuf;

fn json(src: &str) -> serde_json::Value {
    let cfg = hocon::parse(src).unwrap_or_else(|e| panic!("{src:?}: must parse, got {e}"));
    serde_json::from_str(&hocon::_render_json_for_test(&cfg)).expect("valid JSON")
}

fn check(src: &str, want: &str) {
    let want: serde_json::Value = serde_json::from_str(want).unwrap();
    assert_eq!(json(src), want, "{src:?}");
}

#[test]
fn rq39_object_default_then_sibling_dotted_overrides() {
    check(
        "db { host = localhost, port = 5432 }\n\
         db.host = ${?RQ39_UNSET_HOST}\n\
         db.port = ${?RQ39_UNSET_PORT}\n\
         url = \"jdbc://\"${db.host}\":\"${db.port}\n",
        r#"{"db":{"host":"localhost","port":5432},"url":"jdbc://localhost:5432"}"#,
    );
}

#[test]
fn rq39_all_dotted() {
    check(
        "db.host = localhost\n\
         db.port = 5432\n\
         db.host = ${?RQ39_UNSET_HOST}\n\
         db.port = ${?RQ39_UNSET_PORT}\n\
         url = \"jdbc://\"${db.host}\":\"${db.port}\n",
        r#"{"db":{"host":"localhost","port":5432},"url":"jdbc://localhost:5432"}"#,
    );
}

#[test]
fn rq39_set_variable_wins_over_the_default() {
    // Cargo sets CARGO_MANIFEST_DIR for the tests it runs.
    let cfg = hocon::parse(
        "db { host = localhost, port = 5432 }\n\
         db.host = ${?CARGO_MANIFEST_DIR}\n\
         db.port = ${?RQ39_UNSET_PORT}\n",
    )
    .unwrap();
    assert_eq!(
        cfg.get_string("db.host").unwrap(),
        std::env::var("CARGO_MANIFEST_DIR").unwrap()
    );
    assert_eq!(cfg.get_i64("db.port").unwrap(), 5432);
}

#[test]
fn rq39_object_override_then_sibling_dotted_override() {
    check(
        "db { host = localhost, port = 5432 }\n\
         db { host = ${?RQ39_UNSET_HOST} }\n\
         db.port = ${?RQ39_UNSET_PORT}\n\
         url = ${db.host}\":\"${db.port}\n",
        r#"{"db":{"host":"localhost","port":5432},"url":"localhost:5432"}"#,
    );
}

#[test]
fn rq34_default_then_env_override_in_object() {
    check(
        "db { host = localhost, url = \"jdbc://\"${db.host} }\n\
         db.host = ${?RQ39_UNSET_HOST}\n",
        r#"{"db":{"host":"localhost","url":"jdbc://localhost"}}"#,
    );
}

/// When the overriding object carries its own earlier value for the leaf,
/// that value is the fallback, not the outer default.
#[test]
fn rq39_src_own_prior_wins() {
    check(
        "db { host = localhost, port = 5432 }\n\
         db { host = 1, host = ${?RQ39_UNSET_HOST} }\n",
        r#"{"db":{"host":1,"port":5432}}"#,
    );
}

/// Guard rows from o3co/xx.hocon (include-optional-prior, optional-cycle-repeat),
/// pinned at their values before the fix. They need the synced corpus; a checkout
/// whose corpus predates those groups (release/1.14.x) skips them.
#[test]
fn rq39_guard_rows_unchanged() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/testdata/hocon");
    let rows = [
        (
            "include-optional-prior/io17-hidden-array-under-included-object",
            Some(r#"{"a":{"x":1}}"#),
        ),
        (
            "include-optional-prior/io18-scoped-prior-not-leaked",
            Some(r#"{"a":{"x":1},"c":{"b":{"x":1}}}"#),
        ),
        (
            "include-optional-prior/io19-live-prior-required-missing",
            Some(r#"{"a":{"y":1}}"#),
        ),
        (
            "optional-cycle-repeat/oc04-optional-cycle-repeated-by-include",
            Some("{}"),
        ),
    ];
    for (stem, want) in rows {
        let path = root.join(format!("{stem}.conf"));
        if !path.exists() {
            eprintln!("skip: {} missing (corpus predates it)", path.display());
            continue;
        }
        let got = hocon::parse_file(&path).map(|cfg| {
            serde_json::from_str::<serde_json::Value>(&hocon::_render_json_for_test(&cfg)).unwrap()
        });
        match want {
            Some(w) => {
                let w: serde_json::Value = serde_json::from_str(w).unwrap();
                assert_eq!(got.as_ref().ok(), Some(&w), "{stem}: {got:?}");
            }
            None => assert!(got.is_err(), "{stem}: expected an error"),
        }
    }
}

/// k4: an include that defines `a` from a reference into the outer `a`, then
/// `a = 1`: `${a.x}` stays unresolvable (Lightbend: UnresolvedSubstitution).
#[test]
fn rq39_guard_k4_include_then_scalar_override() {
    let dir = std::env::temp_dir().join(format!("rs-rq39-k4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k4-inner.conf"), "a = ${b}\nb = ${?a.x}\n").unwrap();
    std::fs::write(
        dir.join("k4.conf"),
        "a = { x = 1 }\ninclude \"k4-inner.conf\"\na = 1\nt = ${a.x}\n",
    )
    .unwrap();
    let result = hocon::parse_file(dir.join("k4.conf"));
    let _ = std::fs::remove_dir_all(&dir);
    let err = result.expect_err("k4: must not resolve").to_string();
    assert!(err.contains("${a.x}"), "k4: {err}");
}

/// Lightbend drops an included value that an undefined optional overrides
/// (`{"db":{}}` here), so nothing is kept from the first include on.
#[test]
fn rq39_nothing_kept_for_overrides_after_an_include() {
    let dir = std::env::temp_dir().join(format!("rs-rq39-inc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("inner.conf"), "db { x = 1, y = 2 }\n").unwrap();
    std::fs::write(
        dir.join("main.conf"),
        "include \"inner.conf\"\ndb.x = ${?RQ39_UNSET_X}\ndb.y = ${?RQ39_UNSET_Y}\n",
    )
    .unwrap();
    let cfg = hocon::parse_file(dir.join("main.conf")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let got: serde_json::Value = serde_json::from_str(&hocon::_render_json_for_test(&cfg)).unwrap();
    assert_eq!(got, serde_json::json!({"db": {"y": 2}}));
}

/// The kept default is only the override's own fallback: a reference elsewhere
/// that looks back does not find it.
#[test]
fn rq39_kept_default_is_not_an_earlier_value() {
    check(
        "x = [1]\n\
         db { x = 1, copy = ${x} }\n\
         db.x = ${?RQ39_UNSET_1}\n\
         x += 2\n",
        r#"{"x":[1,2],"db":{"x":1,"copy":[1,2]}}"#,
    );
    check(
        "o { o = 1 }\n\
         o { o = ${?RQ39_UNSET_1}, history = ${o} }\n",
        r#"{"o":{"o":1,"history":{"o":1}}}"#,
    );
}

/// Not only a single scalar: text with spaces, an array, null.
#[test]
fn rq39_other_literal_defaults() {
    check(
        "db { t = 10 s, l = [1, 2], z = null, n = 1 }\n\
         db.t = ${?RQ39_UNSET_1}\n\
         db.l = ${?RQ39_UNSET_2}\n\
         db.z = ${?RQ39_UNSET_3}\n\
         db.n = ${?RQ39_UNSET_4}\n",
        r#"{"db":{"t":"10 s","l":[1,2],"z":null,"n":1}}"#,
    );
}

/// The nearer of two defaults stays.
#[test]
fn rq39_nearer_default_wins() {
    check(
        "a.b.x = 1\n\
         a { b.x = 2, b.x = ${?RQ39_UNSET_1} }\n",
        r#"{"a":{"b":{"x":2}}}"#,
    );
}

/// An override that names a key of the document never gets the default, which
/// could hide the value that key has.
#[test]
fn rq39_default_does_not_hide_a_document_value() {
    check(
        "d.x = 1\n\
         d.x = ${?a.x}\n\
         d.y = ${a}\n\
         a { x = 2, x = ${?RQ39_UNSET_1} }\n",
        r#"{"a":{"x":2},"d":{"x":2,"y":{"x":2}}}"#,
    );
}

/// A required override never falls back to the default.
#[test]
fn rq39_required_override_does_not_fall_back() {
    let src = "db { host = localhost, port = 5432 }\n\
               db.host = ${RQ39_UNSET_HOST}\n\
               db.port = ${?RQ39_UNSET_PORT}\n";
    assert!(
        hocon::parse(src).is_err(),
        "required override must still fail"
    );
}

/// Not covered, and wrong: a second override of the same leaf, and one that
/// names a key of the document. The first key of its path decides.
#[test]
fn rq39_known_gaps() {
    // Not the leaf's first override.
    check(
        "db { host = localhost, port = 5432 }\n\
         db.host = ${?RQ39_UNSET_1}\n\
         db.host = ${?RQ39_UNSET_2}\n\
         db.port = ${?RQ39_UNSET_3}\n",
        r#"{"db":{"port":5432}}"#,
    );
    check(
        "env.h = 1\n\
         db { host = localhost, port = 5432 }\n\
         db.host = ${?env.h2}\n\
         db.port = ${?RQ39_UNSET_3}\n",
        r#"{"db":{"port":5432},"env":{"h":1}}"#,
    );
    // The override points into the leaf's own top-level object.
    check(
        "db { host = localhost, port = 5432, alt = \"a\" }\n\
         db.host = ${?db.nothost}\n\
         db.port = ${?RQ39_UNSET_3}\n",
        r#"{"db":{"alt":"a","port":5432}}"#,
    );
}
