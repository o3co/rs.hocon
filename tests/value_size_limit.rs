// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! The size of a value (xx.hocon resolution-model §10.4, E25): substitutions
//! add at most 5,000,000 weight units to the document's own size. The shapes
//! and outcomes are those of xx.hocon
//! `generate/reference-model/limit_probes.py`.

use hocon::{Config, HoconError, ParseOptions, ResolveError, ResolveErrorKind, ResolveOptions};

fn deferred(src: &str) -> Config {
    let opts = ParseOptions::defaults().with_resolve_substitutions(false);
    hocon::parse_string_with_options(src, opts).unwrap()
}

fn opts() -> ResolveOptions {
    ResolveOptions::defaults().with_use_system_environment(false)
}

/// The size error, or `None` if it loads.
fn size_error(r: Result<Config, HoconError>) -> Option<ResolveError> {
    match r {
        Ok(_) => None,
        Err(HoconError::Resolve(e)) if e.message.starts_with("resolved value too large: ") => {
            assert_eq!(e.kind, ResolveErrorKind::ResolutionLimit);
            Some(e)
        }
        Err(e) => panic!("{e}"),
    }
}

fn resolve(src: &str) -> Option<ResolveError> {
    size_error(deferred(src).resolve(opts()))
}

fn resolve_kept(src: &str) -> Option<ResolveError> {
    size_error(deferred(src).resolve(opts().with_allow_unresolved(true)))
}

/// n lines, `%` standing for each line's number.
fn lines(n: usize, line: &str) -> String {
    (0..n).map(|i| line.replace('%', &i.to_string())).collect()
}

/// a0 = first and a_i = body, `P` standing for a_(i-1): no cycle.
fn doubling(first: &str, body: &str, n: usize) -> String {
    let line = |i: usize| {
        let body = body.replace('P', &format!("${{a{}}}", i - 1));
        format!("a{i} = {body}\n")
    };
    format!("a0 = {first}\n") + &(1..=n).map(line).collect::<String>()
}

fn x16() -> String {
    "x".repeat(16)
}

/// A quoted string that weighs w.
fn text_of(w: usize) -> String {
    format!("\"{}\"", "x".repeat(16 * (w - 1)))
}

/// A document that adds 5,000,000 + extra to its own size.
fn past_size(extra: usize) -> String {
    let (t, e) = (text_of(50_001), text_of(100 + extra));
    format!("t = {t}\nb = {}\ne = {e}\nc = ${{e}}\n", "${t}".repeat(100))
}

/// Loads doubled `last` times, fails doubled once more, and fails at once
/// doubled 60 times.
fn doubles(
    last: usize,
    resolve: fn(&str) -> Option<ResolveError>,
    build: impl Fn(usize) -> String,
) {
    assert_eq!(
        resolve(&build(last)).map(|e| e.message),
        None,
        "{last} times"
    );
    for n in [last + 1, 60] {
        assert!(resolve(&build(n)).is_some(), "{n} times");
    }
}

#[test]
fn the_limit_is_five_million_over_the_document() {
    assert!(resolve(&past_size(0)).is_none());
    let e = resolve(&past_size(1)).unwrap();
    assert_eq!(
        e.message,
        "resolved value too large: more than 5050204 weight units"
    );
    assert_eq!((e.path.as_str(), e.line), ("", 0));
}

#[test]
fn a_doubled_list() {
    doubles(19, resolve, |n| doubling("[1]", "[P, P]", n));
}

#[test]
fn a_doubled_object() {
    doubles(19, resolve, |n| {
        doubling("{ v = 1 }", "{ x = P, y = P }", n)
    });
}

#[test]
fn a_doubled_text() {
    doubles(21, resolve, |n| doubling(&x16(), "PP", n));
}

#[test]
fn a_doubled_joined_list() {
    doubles(21, resolve, |n| doubling("[1]", "P P", n));
}

#[test]
fn a_doubled_wide_list() {
    let wide = format!("[1{}]", ", 1".repeat(1999));
    doubles(10, resolve, |n| doubling(&wide, "[P, P]", n));
}

#[test]
fn a_doubled_long_key() {
    let object = format!("{{ {} = 1 }}", "k".repeat(100_000));
    doubles(8, resolve, |n| doubling(&object, "[P, P]", n));
}

#[test]
fn a_doubled_kept_concatenation() {
    doubles(20, resolve_kept, |n| doubling("x${missing}", "PP", n));
}

#[test]
fn a_doubled_kept_stack() {
    doubles(20, resolve_kept, |n| {
        let line = |i: usize| format!("s{i} = ${{s{}}}\n", i - 1).repeat(2);
        "s0 = [${missing}]\n".to_string() + &(1..=n).map(line).collect::<String>()
    });
}

/// What is built is summed, so many values under the limit do not get past it.
#[test]
fn what_is_built_is_summed() {
    let text20 = doubling(&x16(), "PP", 20);
    assert!(resolve(&(text20.clone() + &lines(40, "b% = ${a20}x\n"))).is_some());
    let rebuilt = "b = x\nb = ${a20}x${b}\n".to_string() + &"b = ${b}x\n".repeat(40);
    assert!(resolve(&(text20.clone() + &rebuilt)).is_some());
    let kept = format!("b = {}${{missing}}\n", "${a20}".repeat(40));
    assert!(resolve_kept(&(text20 + &kept)).is_some());
    let read = "z = ${?a60.x.y}\n".to_string() + &doubling("${missing}", "P", 60).repeat(2);
    assert!(resolve_kept(&read).is_some());
}

/// V² / 8 makes room for a value appended to line by line.
#[test]
fn a_value_appended_to_4000_times_loads() {
    assert!(resolve(&lines(4000, "a += %\n")).is_none());
    let text = "a = x\n".to_string() + &lines(4000, "a = ${a}\" line % of a text\"\n");
    assert!(resolve(&text).is_none());
}

#[test]
fn no_optional_substitution_catches_it() {
    let e = resolve(&("z = ${?a20}\n".to_string() + &doubling(&x16(), "PP", 30))).unwrap();
    assert!(e.message.contains(" weight units built (at a"), "{e}");
    assert!(e.path.starts_with('a') && e.line > 0, "{e:?}");
}

/// For `resolve_with` the document is the receiver, before its substitutions
/// are replaced, and the source: 103 and 50,506 + 1 + w here.
#[test]
fn resolve_with_counts_the_receiver_and_the_source() {
    let receiver = deferred(&format!(
        "b = {}\nc = ${{u}}\nd = ${{u}}\n",
        "${t}".repeat(100)
    ));
    for (w, fails) in [(108, false), (109, true)] {
        let source = format!("t = {}\nu = {}\n", text_of(50_506), text_of(w));
        let r = receiver.resolve_with(&hocon::parse(&source).unwrap(), opts());
        assert_eq!(size_error(r).is_some(), fails, "u of weight {w}");
    }
}
