// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! rs.hocon#236 — a key that reads a self-referential key declared elsewhere
//! got a wrong value: the look-back used the reference's own surroundings
//! instead of the history of the key it points at. Expected values are
//! Lightbend 1.4.10 unless a test says otherwise.

fn check(src: &str, want: &str) {
    let cfg = hocon::parse(src).unwrap_or_else(|e| panic!("{src:?}: must parse, got {e}"));
    let got: serde_json::Value =
        serde_json::from_str(&hocon::_render_json_for_test(&cfg)).expect("valid JSON");
    let want: serde_json::Value = serde_json::from_str(want).unwrap();
    assert_eq!(got, want, "{src:?}");
}

#[test]
fn a_field_of_the_same_name_next_to_the_reference_is_not_used() {
    check(
        "sink { a = PRIVATE, a = 0, out = ${a} }\na = public\na = ${a}\"!\"\n",
        r#"{"sink":{"a":0,"out":"public!"},"a":"public!"}"#,
    );
    check(
        "sink { a = { b = PRIVATE }, a = 0, out = ${a.b} }\na { b = public, b = ${a.b}\"!\" }\n",
        r#"{"sink":{"a":0,"out":"public!"},"a":{"b":"public!"}}"#,
    );
    check(
        "sink { a = { b = PRIVATE }, a = 0, out = ${a.b} }\na.b = ${?a.b}\"!\"\n",
        r#"{"sink":{"a":0,"out":"!"},"a":{"b":"!"}}"#,
    );
}

#[test]
fn a_field_of_the_same_name_inside_the_target_is_not_used() {
    check(
        "o { o = in1, o = in2, h = ${?o} }\n",
        r#"{"o":{"o":"in2"}}"#,
    );
    check(
        "o.a { a = zz, a = yy, h = ${?o.a} }\n",
        r#"{"o":{"a":{"a":"yy"}}}"#,
    );
}

#[test]
fn a_self_reference_is_applied_once() {
    // An unrelated sibling merged in last used to save the object with the
    // self-reference already expanded, and it was expanded again.
    check(
        "out = ${a.b}\na { b = x, b = ${a.b}\"!\" }\na.extra = 0\n",
        r#"{"out":"x!","a":{"b":"x!","extra":0}}"#,
    );
    check(
        "x = ${a.b.c}\na.b.c = 1\na.b = { c = ${a.b.c}2 }\na = { b.d = 3 }\n",
        r#"{"x":"12","a":{"b":{"c":"12","d":3}}}"#,
    );
    // Read through the object that holds the self-referential key.
    check(
        "out = ${?a}\na.b += 3\na.b += 3\n",
        r#"{"out":{"b":[3,3]},"a":{"b":[3,3]}}"#,
    );
}

#[test]
fn a_chain_is_read_whole() {
    check(
        "out = ${a.b}\na.b = [1]\na.b += 2\na.b += 3\na.c = 0\n",
        r#"{"out":[1,2,3],"a":{"b":[1,2,3],"c":0}}"#,
    );
    check(
        "out = ${a.b}\na.b = x\na.b = ${a.b}\"1\"\na.b = ${a.b}\"2\"\na.c = 1\n",
        r#"{"out":"x12","a":{"b":"x12","c":1}}"#,
    );
    check(
        "out = ${a.b}\na.b = {x = 1}\na.b = ${a.b}{y = 2}\na.c = 0\n",
        r#"{"out":{"x":1,"y":2},"a":{"b":{"x":1,"y":2},"c":0}}"#,
    );
    check(
        "out = ${p.q.r}\np.q { r = x, r = ${p.q.r}\"!\" }\np.q.z = 1\np.y = 2\n",
        r#"{"out":"x!","p":{"q":{"r":"x!","z":1},"y":2}}"#,
    );
}

#[test]
fn an_undefined_previous_value_falls_through_to_the_one_below() {
    check(
        "out = ${a.b}\na { b = base, b = ${?missing} }\na.b = ${a.b}\n",
        r#"{"out":"base","a":{"b":"base"}}"#,
    );
}

#[test]
fn a_key_with_no_previous_value_does_not_read_the_object_around_it() {
    check(
        "out = ${?a.b}\na = { secret = OLD }\na = { secret = 0, b = ${?a.b} }\n",
        r#"{"a":{"secret":0}}"#,
    );
    check("out = ${?a.b}\na = OLD\na.b = ${?a.b}\n", r#"{"a":{}}"#);
}

/// A reference to a key still being resolved further up looks back, also when
/// it is reached through another key.
#[test]
fn a_key_waiting_further_up_is_still_looked_back() {
    check(
        "a.a.c = s3\nc.c = ${?a.a.c}8\na = ${c.c}\n",
        r#"{"a":"s38","c":{"c":"s38"}}"#,
    );
}

/// Resolving the previous value of `a` must not leave its old fields cached.
#[test]
fn an_overwritten_value_is_not_read_from_the_cache() {
    check(
        "c.a += ${?a}\na.a.b = [${a.c}]\na.c = 1\na.c = ${?a.c}1\na.c = 3\n",
        r#"{"a":{"a":{"b":[3]},"c":3},"c":{"a":[{"a":{"b":[3]},"c":3}]}}"#,
    );
}

/// Two keys whose previous values lead to each other: an error, never a stack
/// overflow.
#[test]
fn an_unbreakable_cycle_is_an_error() {
    let src = "out = ${a.b}\na { b = ${c}, b = ${a.b} }\nc = ${a.b}\nc = ${c}\na.extra = 0\n";
    assert!(matches!(
        hocon::parse(src),
        Err(hocon::HoconError::Resolve(_))
    ));
}
