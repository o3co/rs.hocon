// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! resolution-model §1.3 rule 0: an object next to a list is converted at that
//! join, also when it holds a substitution, so the next object does not merge
//! into it. Every value is Lightbend 1.4.10's.

fn load(text: &str) -> Result<hocon::Config, hocon::HoconError> {
    hocon::parse(&format!("v = 1\nl = [7]\na = {text}\n"))
}

#[test]
fn each_object_is_converted_where_it_meets_the_list() {
    for (text, want) in [
        ("[0] {0 = ${v}} {0 = 2}", "[0, 1, 2]"),
        ("[0] {0 = ${v}} {1 = 2} {0 = 3}", "[0, 1, 2, 3]"),
        ("[0] {0 = ${?no}} {0 = 2}", "[0, 2]"),
        (
            "[0] {0 = {k = ${v}}} {0 = {j = 2}}",
            r#"[0, {"k": 1}, {"j": 2}]"#,
        ),
        ("{0 = ${v}} [0] {0 = 2}", "[1, 0, 2]"),
        ("{0 = ${v}} {0 = 2} [0]", "[2, 0]"),
        ("${l} {0 = ${v}} {0 = 2}", "[7, 2]"),
        // an index key assigned twice: its value is known only when it is resolved
        ("[0] {0 = 1, 0 = ${?no}} {0 = 2}", "[0, 1, 2]"),
        ("[0] {0 = 1, 0 = ${?no}} {0 = 2} {0 = 3}", "[0, 1, 2, 3]"),
        ("[0] {0 = 1, 0 = ${?no}} {0 = ${?no}}", "[0, 1]"),
        (
            "[0] {0 = 1, 0 = ${?no}} {0 = 2, 0 = ${?no}} {0 = 3} {0 = 4}",
            "[0, 1, 2, 3, 4]",
        ),
        ("{0 = 1, 0 = ${?no}} [0] {0 = 2}", "[1, 0, 2]"),
        ("[0] {0 = 1, 0 = ${?no}} [5] {0 = 2}", "[0, 1, 5, 2]"),
    ] {
        let cfg = load(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let got: serde_json::Value =
            serde_json::from_str(&hocon::_render_json_for_test(&cfg)).expect("valid JSON");
        let want: serde_json::Value = serde_json::from_str(want).unwrap();
        assert_eq!(got["a"], want, "{text}");
    }
}

#[test]
fn without_an_index_key_it_is_a_type_error() {
    for text in [
        "[0] {k = ${v}} {0 = 2}",
        "{k = ${v}} [0]",
        "[0] {0 = 1, 0 = ${?no}} {k = 1}",
    ] {
        let got = load(text);
        assert!(
            matches!(got, Err(hocon::HoconError::Resolve(_))),
            "{text}: {got:?}"
        );
    }
}
