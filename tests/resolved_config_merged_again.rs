//! A resolved `Config` merged again keeps what its values cannot show: which
//! objects ignore fallbacks, and which whitespace strings were unquoted
//! (xx.hocon `docs/resolution-model.md` §8.3, `deferred-resolution/`
//! dr33–dr35). Every expected value is Lightbend 1.4.10's.

use hocon::{Config, HoconError, ParseOptions, ResolveOptions};

fn deferred(s: &str) -> Config {
    hocon::parse_string_with_options(
        s,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .unwrap()
}

fn opts() -> ResolveOptions {
    ResolveOptions::defaults().with_use_system_environment(false)
}

/// Parsed first, then resolved.
fn resolved(s: &str) -> Config {
    deferred(s).resolve(opts()).unwrap()
}

/// Parsed and resolved at once.
fn fused(s: &str) -> Config {
    hocon::parse_with_env(s, &Default::default()).unwrap()
}

fn partly(s: &str) -> Config {
    deferred(s)
        .resolve(opts().with_allow_unresolved(true))
        .unwrap()
}

#[track_caller]
fn is(c: &Config, json: &str) {
    assert!(c.is_resolved());
    assert_eq!(hocon::_render_json_for_test(c), json);
}

const FLAGGED: &str = "a = null\na = {x = 1}";

#[test]
fn an_object_that_replaced_a_value_ignores_a_later_fallback() {
    let fb = deferred("a { helper = 0 }");
    for c in [fused(FLAGGED), resolved(FLAGGED), deferred(FLAGGED)] {
        is(&c.with_fallback(&fb), r#"{"a":{"x":1}}"#);
        // Also as a fallback itself, and after another merge.
        is(
            &fused("a { y = 2 }").with_fallback(&c).with_fallback(&fb),
            r#"{"a":{"x":1,"y":2}}"#,
        );
        is(
            &c.with_fallback(&fused("c = 1")).with_fallback(&fb),
            r#"{"a":{"x":1},"c":1}"#,
        );
    }
}

#[test]
fn an_object_the_resolve_rebuilt_ignores_a_later_fallback() {
    let src = "a = null\na = {x = ${y}}\ny = 1";
    let fb = deferred("a { helper = 0 }");
    for c in [fused(src), resolved(src)] {
        is(&c.with_fallback(&fb), r#"{"a":{"x":1},"y":1}"#);
    }
}

#[test]
fn an_object_that_replaced_nothing_still_merges() {
    is(
        &fused("a = {x = 1}").with_fallback(&fused("a { helper = 0 }")),
        r#"{"a":{"helper":0,"x":1}}"#,
    );
    // A substitution copies the object, not that it ignores fallbacks (§5.5).
    is(
        &fused("a = null\na = {x = 1}\nb = ${a}").with_fallback(&fused("b { helper = 0 }")),
        r#"{"a":{"x":1},"b":{"helper":0,"x":1}}"#,
    );
}

#[test]
fn unquoted_whitespace_is_still_dropped_after_a_list_or_an_object() {
    let ws = "x = ${?p} ${?q}";
    for fb in [fused(ws), resolved(ws)] {
        for (src, json) in [
            ("a = [1]${x}", r#"{"a":[1],"x":" "}"#),
            ("a = {k = 1}${x}", r#"{"a":{"k":1},"x":" "}"#),
        ] {
            let merged = deferred(src).with_fallback(&fb);
            is(&merged.resolve(opts()).unwrap(), json);
        }
        let c = deferred("a = [1]${x}").resolve_with(&fb, opts()).unwrap();
        is(&c, r#"{"a":[1]}"#);
    }
}

#[test]
fn quoted_whitespace_after_a_list_is_still_an_error() {
    let merged = deferred("a = [1]${x}").with_fallback(&fused("x = \" \""));
    assert!(matches!(
        merged.resolve(opts()),
        Err(HoconError::Resolve(_))
    ));
}

#[test]
fn a_sub_config_keeps_them_too() {
    let (helper, fb) = (fused("helper = 0"), fused("a { helper = 0 }"));
    for src in [FLAGGED, "a = null\na = {x = ${y}}\ny = 1"] {
        // The object taken out is the root, and ignores fallbacks itself.
        let a = fused(src).get_config("a").unwrap();
        is(&a.with_fallback(&helper), r#"{"x":1}"#);
    }
    let nested = "o { a = null\na = {x = 1} }";
    for c in [fused(nested), resolved(nested), deferred(nested)] {
        let o = c.get_config("o").unwrap();
        is(&o.with_fallback(&fb), r#"{"a":{"x":1}}"#);
    }
    let o = fused("o { x = ${?p} ${?q} }").get_config("o").unwrap();
    let c = deferred("a = [1]${x}").with_fallback(&o);
    is(&c.resolve(opts()).unwrap(), r#"{"a":[1],"x":" "}"#);
}

#[test]
fn a_sub_config_of_a_partly_resolved_config_keeps_them() {
    let fb = fused("a { helper = 0 }");
    for src in [
        "o { a = null\na = {x = 1} }\nq = ${nope}",
        "o { a = null\na = {x = ${y}} }\ny = 1\nq = ${nope}",
    ] {
        let o = partly(src).get_config("o").unwrap();
        is(&o.with_fallback(&fb), r#"{"a":{"x":1}}"#);
    }
}

#[test]
fn resolve_with_keeps_the_receivers_and_not_the_sources() {
    let fb = fused("a { helper = 0 }");
    // The receiver's own object ignores fallbacks.
    let c = deferred("a = null\na = {y = ${z}}")
        .resolve_with(&fused("z = 1"), opts())
        .unwrap();
    is(&c.with_fallback(&fb), r#"{"a":{"y":1}}"#);
    // The source's does, the receiver's does not.
    for source in [
        fused("z = 1\na = null\na = {x = 1}"),
        deferred("z = 1\na = null\na = {x = 1}"),
    ] {
        let c = deferred("a { y = ${z} }")
            .resolve_with(&source, opts())
            .unwrap();
        is(&c.with_fallback(&fb), r#"{"a":{"helper":0,"y":1}}"#);
    }
    // A copy out of the source merges as any other copy.
    let c = deferred("b = {helper = 0}${a}")
        .resolve_with(&fused(FLAGGED), opts())
        .unwrap();
    is(&c, r#"{"b":{"helper":0,"x":1}}"#);
}

#[test]
fn resolve_with_reads_the_source_below_an_object_that_ignores_fallbacks() {
    let source = fused("a.z = 2");
    for receiver in [
        deferred("b = ${a.z}").with_fallback(&fused(FLAGGED)),
        deferred("a = null\na = {x = 1}\nb = ${a.z}"),
    ] {
        let c = receiver.resolve_with(&source, opts()).unwrap();
        is(&c, r#"{"a":{"x":1},"b":2}"#);
        let c = c.with_fallback(&fused("a { helper = 0 }"));
        is(&c, r#"{"a":{"x":1},"b":2}"#);
    }
}

#[test]
fn a_source_value_that_is_no_object_leaves_the_receivers_object_as_it_is() {
    let source = fused("a = 0\nv = 2");
    let fb = fused("a.helper = 3");
    let c = deferred("a = ${v}")
        .resolve_with(&fused("a = 0\nv.x = 1"), opts())
        .unwrap();
    is(
        &c.with_fallback(&fused("a.y = 2")),
        r#"{"a":{"x":1,"y":2}}"#,
    );
    for (src, json) in [
        ("a.x = 1\nb = ${v}", r#"{"a":{"helper":3,"x":1},"b":2}"#),
        ("a.x = ${v}", r#"{"a":{"helper":3,"x":2}}"#),
    ] {
        let c = deferred(src).resolve_with(&source, opts()).unwrap();
        is(&c.with_fallback(&fb), json);
    }
}

#[test]
fn resolve_with_keeps_that_the_root_ignores_fallbacks() {
    let a = fused(FLAGGED).get_config("a").unwrap();
    let c = deferred("b = ${v}")
        .with_fallback(&a)
        .resolve_with(&fused("v = 2"), opts())
        .unwrap();
    is(&c.with_fallback(&fused("helper = 3")), r#"{"b":2,"x":1}"#);
}

#[test]
fn a_source_value_does_not_leak_into_an_object_that_ignores_fallbacks() {
    let c = deferred("a = null\na = {}\na.x = ${?missing}")
        .resolve_with(&fused("a.x = 2"), opts())
        .unwrap();
    is(&c, r#"{"a":{}}"#);
}

#[test]
fn a_partial_resolve_with_still_knows_the_receivers_objects() {
    let partial = opts().with_allow_unresolved(true);
    let (fb, missing) = (fused("a.helper = 0"), fused("missing = 5"));
    // `a` is an object over the source's value, also while it is unresolved.
    for (src, a) in [
        ("a.x = 1\nq = ${missing}", r#"{"helper":0,"x":1}"#),
        ("a.x = ${missing}\nq = ${missing}", r#"{"helper":0,"x":5}"#),
        // The receiver's own object ignores fallbacks.
        ("a = null\na = {x = 1}\nq = ${missing}", r#"{"x":1}"#),
    ] {
        let c = deferred(src).resolve_with(&fused("a = 0"), partial.clone());
        let c = c.unwrap();
        for c in [c.clone(), c.resolve(partial.clone()).unwrap()] {
            let done = c.resolve_with(&missing, opts()).unwrap();
            is(&done.with_fallback(&fb), &format!(r#"{{"a":{a},"q":5}}"#));
            let done = c.with_fallback(&missing).resolve(opts()).unwrap();
            is(
                &done.with_fallback(&fb),
                &format!(r#"{{"a":{a},"missing":5,"q":5}}"#),
            );
        }
    }
    let c = deferred("a.x = 1\nq = ${missing}")
        .resolve_with(&fused("a = 0"), partial.clone())
        .unwrap();
    for c in [
        c.resolve(partial.clone()).unwrap(),
        c.with_fallback(&fused("z = 1")),
    ] {
        let a = c.get_config("a").unwrap();
        is(
            &a.with_fallback(&fused("helper = 0")),
            r#"{"helper":0,"x":1}"#,
        );
    }
}
