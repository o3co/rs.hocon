//! `resolve_with` looks substitutions up in the source only
//! (o3co/xx.hocon#202; resolution-model §8.4).

use hocon::{Config, HoconError, ParseOptions, ResolveOptions};

fn deferred(s: &str) -> Config {
    let options = ParseOptions::defaults().with_resolve_substitutions(false);
    hocon::parse_string_with_options(s, options).unwrap()
}

fn source(s: &str) -> Config {
    hocon::parse_with_env(s, &Default::default()).unwrap()
}

fn opts() -> ResolveOptions {
    ResolveOptions::defaults().with_use_system_environment(false)
}

fn partly() -> ResolveOptions {
    opts().with_allow_unresolved(true)
}

fn json(r: Result<Config, HoconError>) -> String {
    match r {
        Ok(c) => hocon::_render_json_for_test(&c),
        Err(HoconError::Resolve(_)) => "error".into(),
        Err(e) => panic!("{e:?}"),
    }
}

/// Receiver, source, result. Every result is Lightbend 1.4.10's.
const LIGHTBEND: &[(&str, &str, &str)] = &[
    ("x = ${a}\na = 1", "a = 2", r#"{"a":1,"x":2}"#),
    ("x = ${a}\na = 1", "b = 2", "error"),
    ("x = ${?a}\na = 1", "b = 2", r#"{"a":1}"#),
    ("x = ${a}", "a = 2\nb = 3", r#"{"x":2}"#),
    ("x = ${a}", "a = null", r#"{"x":null}"#),
    ("x = ${a.b}", "a.b = 2", r#"{"x":2}"#),
    ("x = ${a.b}", "a = 2", "error"),
    ("x = ${x}", "x = 2", r#"{"x":2}"#),
    ("x = ${?x}", "y = 2", "{}"),
    ("a.x = ${?m}", "a.x = 2", r#"{"a":{}}"#),
    ("v = ${?m}", "v = 2", "{}"),
    ("a += 2", "a = [7]", r#"{"a":[7,2]}"#),
    ("a = ${a} [2]", "a = [7]", r#"{"a":[7,2]}"#),
    ("a += 2", "b = 1", r#"{"a":[2]}"#),
    (
        "a = {x = 1, y = ${a.x}}",
        "a.x = 5",
        r#"{"a":{"x":1,"y":5}}"#,
    ),
    (
        "a = {x = 1}\na = {y = ${a.x}}",
        "a.x = 5",
        r#"{"a":{"x":1,"y":5}}"#,
    ),
    ("a = {x = 1}\na = {y = ${a.x}}", "b = 1", "error"),
    ("a = [1]\na = [${a}]", "a = 5", r#"{"a":[5]}"#),
    ("a = [1]\na = [${a}]", "b = 5", "error"),
    ("a = null\na = {x = ${a}}", "a = 5", r#"{"a":{"x":5}}"#),
    ("x = ${o}", "o = {k = 1}", r#"{"x":{"k":1}}"#),
    ("x = ${o}{c = 1}", "o = {d = 2}", r#"{"x":{"c":1,"d":2}}"#),
    ("x = ${o}[3]", "o = [1, 2]", r#"{"x":[1,2,3]}"#),
    ("x = ${a}${b}", "a = 1\nb = 2", r#"{"x":"12"}"#),
    ("x = ${a}[1]", "a = 2", "error"),
    ("x = ${a} ${?m} s", "a = 1", r#"{"x":"1  s"}"#),
    ("x = ${?m}${?n}", "a = 1", "{}"),
    ("x = [${?m}, ${a}, 3]", "a = 1", r#"{"x":[1,3]}"#),
    ("x = [{y = ${a}}]", "a = 1", r#"{"x":[{"y":1}]}"#),
    ("x = ${m}\ny = ${x}", "x = 3\nm = 4", r#"{"x":4,"y":3}"#),
    ("x = ${m}\nx = 5", "a = 1", r#"{"x":5}"#),
    ("x = {y = ${m}}\nx = 5", "a = 1", r#"{"x":5}"#),
    // a scalar or a list hides what is assigned before it
    (
        "a = {k = [1]}\na = [5]\na.k += 2",
        "a.k = [7]",
        r#"{"a":{"k":[7,2]}}"#,
    ),
];

/// Lightbend has no answer here (`ConfigException.BugOrBroken`): a field with
/// several assignments left. Its own earlier ones are read by a look-back, and
/// merged as in any document.
const SEVERAL_ASSIGNMENTS: &[(&str, &str, &str)] = &[
    ("a = [1]\na += 2", "a = [7]", r#"{"a":[1,2]}"#),
    ("a = [1]\na = ${a} [2]", "b = 1", r#"{"a":[1,2]}"#),
    (
        "a = {x = 1}\na = ${a}{y = 2}",
        "b = 1",
        r#"{"a":{"x":1,"y":2}}"#,
    ),
    (
        "a = {b = {c = 1}}\na = ${a.b}",
        "a.b = {d = 5}",
        r#"{"a":{"b":{"c":1},"c":1}}"#,
    ),
    ("a = ${?m}\na += 2", "a = [7]", r#"{"a":[7,2]}"#),
    (
        "a = {x = 1}\na = ${b}",
        "b = {y = 2}",
        r#"{"a":{"x":1,"y":2}}"#,
    ),
    (
        "a = ${b}\na = {x = 1}",
        "b = {z = 3}\na = {y = 2}",
        r#"{"a":{"x":1,"z":3}}"#,
    ),
    ("a = 1\na = ${?m}", "b = 1", r#"{"a":1}"#),
    ("a = ${m}\na = ${b}", "b = 5", r#"{"a":5}"#),
    ("a = ${m}\na = ${b}", "b = {k = 1}", "error"),
    (
        "x = ${o}\nx.k += 2",
        "o = {k = [1]}\nx.k = [7]",
        r#"{"x":{"k":[1,2]}}"#,
    ),
    (
        "x = ${o}\nx.j.k = ${x.j.k} [2]",
        "o.j.k = [1]",
        r#"{"x":{"j":{"k":[1,2]}}}"#,
    ),
    (
        "x = {k = [1]}\nx = ${?m}\nx.k += 2",
        "b = 1",
        r#"{"x":{"k":[1,2]}}"#,
    ),
    // a scalar or a list hides what is assigned before it
    (
        "a = ${o}\na = ${s}\na.k += 2",
        "o.k = [1]\ns = 3\na.k = [7]",
        r#"{"a":{"k":[7,2]}}"#,
    ),
    (
        "a = ${o}\na = ${s} x\na.k += 2",
        "o.k = [1]\ns = y\na.k = [7]",
        r#"{"a":{"k":[7,2]}}"#,
    ),
    (
        "a = ${o}\na = ${l} [1]\na.k += 2",
        "o.k = [1]\nl = [3]\na.k = [7]",
        r#"{"a":{"k":[7,2]}}"#,
    ),
    // nothing inside a list is looked back to
    (
        "a = [{b = 1, b = ${?a.b}}]",
        "a.b = 2",
        r#"{"a":[{"b":2}]}"#,
    ),
    ("a = [{b = 1, b = ${a.b}}]", "a.b = 2", r#"{"a":[{"b":2}]}"#),
    (
        "a = [[{b = {c = 1}, b = {c = ${a.b.c}}}]]",
        "a.b.c = 2",
        r#"{"a":[[{"b":{"c":2}}]]}"#,
    ),
    ("a = [{b = 1, b = ${a.b}}]", "c = 2", "error"),
];

#[test]
fn a_substitution_reads_the_source_and_not_the_receiver() {
    for (receiver, src, want) in LIGHTBEND.iter().chain(SEVERAL_ASSIGNMENTS) {
        let receiver = deferred(receiver);
        if receiver.is_resolved() {
            continue;
        }
        let got = json(receiver.resolve_with(&source(src), opts()));
        assert_eq!(&got, want, "{receiver:?} with {src:?}");
    }
}

/// Receiver, source, fallback, result: resolved with the source as far as it
/// goes, then with the fallback. Every result is Lightbend 1.4.10's.
const PARTLY: &[(&str, &str, &str, &str)] = &[
    (
        "x = ${a}\ny = ${m}",
        "a = 1",
        "m = 2",
        r#"{"m":2,"x":1,"y":2}"#,
    ),
    (
        "x = ${a}\ny = ${m}",
        "a = 1",
        "a = 9\nm = 2",
        r#"{"a":9,"m":2,"x":1,"y":2}"#,
    ),
    (
        "x = ${?a}\ny = ${m}",
        "b = 1",
        "a = 9\nm = 2",
        r#"{"a":9,"m":2,"y":2}"#,
    ),
    ("x = ${a}${m}", "a = 1", "m = 2", r#"{"m":2,"x":"12"}"#),
    (
        "x = [${?a}, ${m}]",
        "b = 1",
        "a = 9\nm = 2",
        r#"{"a":9,"m":2,"x":[2]}"#,
    ),
    (
        "x = ${m}\ny = ${x}",
        "x = 3",
        "m = 9",
        r#"{"m":9,"x":9,"y":3}"#,
    ),
    (
        "x = ${m}\nm = 1",
        "a = 1",
        "b = 2",
        r#"{"b":2,"m":1,"x":1}"#,
    ),
    (
        "x = ${o}\ny = ${m}",
        "o = {k = 1}",
        "x = {j = 2}\nm = 3",
        r#"{"m":3,"x":{"j":2,"k":1},"y":3}"#,
    ),
    (
        "x = ${o}\ny = ${m}",
        "o = null\no = {k = 1}",
        "x = {j = 2}\nm = 3",
        r#"{"m":3,"x":{"j":2,"k":1},"y":3}"#,
    ),
    (
        "a = null\na = {k = ${v}}\ny = ${m}",
        "v = 1",
        "a = {j = 2}\nm = 3",
        r#"{"a":{"k":1},"m":3,"y":3}"#,
    ),
    (
        "a.x = ${v}\ny = ${m}",
        "a.z = 1\nv = 2",
        "m = 3",
        r#"{"a":{"x":2},"m":3,"y":3}"#,
    ),
    (
        "x = ${o} ${p} {j = 2}\ny = ${m}",
        "o = {k = 1, l = {a = 1}}\np = {k = 3, l = {b = 2}}",
        "m = 1",
        r#"{"m":1,"x":{"j":2,"k":3,"l":{"a":1,"b":2}},"y":1}"#,
    ),
    (
        "a = {k = [1]}\na = [5]\na.k += 2\nz = ${m}",
        "a.k = [7]",
        "m = 1",
        r#"{"a":{"k":[7,2]},"m":1,"z":1}"#,
    ),
    (
        "a = ${o}\na = [${u}]\na.k += 2\nz = ${m}",
        "o.k = [1]\na.k = [7]",
        "m = 1\nu = 1",
        r#"{"a":{"k":[7,2]},"m":1,"u":1,"z":1}"#,
    ),
];

#[test]
fn what_a_partial_resolve_with_left_is_a_document_of_its_own() {
    for (receiver, src, fallback, want) in PARTLY {
        let left = deferred(receiver)
            .resolve_with(&source(src), partly())
            .unwrap();
        assert!(!left.is_resolved());
        let got = left.with_fallback(&source(fallback)).resolve(opts());
        assert_eq!(&json(got), want, "{receiver:?} with {src:?}");
    }
}

/// Lightbend has no answer here (ConfigException.BugOrBroken).
#[test]
fn what_a_partial_resolve_with_left_without_an_answer_of_lightbends() {
    for (receiver, src, fallback, want) in [
        // never joined: a later value hides it
        (
            "x = ${a}[1]\nx = ${b}\ny = ${m}",
            "a = 2\nb = 5",
            "m = 3",
            r#"{"m":3,"x":5,"y":3}"#,
        ),
        // a scalar or a list hides what is assigned before it
        (
            "a = ${o}\na = ${s}\na.k += 2\nz = ${m}",
            "o.k = [1]\ns = 3\na.k = [7]",
            "m = 1",
            r#"{"a":{"k":[7,2]},"m":1,"z":1}"#,
        ),
        // joined once the object can be read as a list
        (
            "x = ${l}{0 = 1, 0 = ${m}}",
            "l = [7]",
            "m = 2",
            r#"{"m":2,"x":[7,2]}"#,
        ),
    ] {
        let left = deferred(receiver)
            .resolve_with(&source(src), partly())
            .unwrap();
        let got = left.with_fallback(&source(fallback)).resolve(opts());
        assert_eq!(json(got), want, "{receiver:?} with {src:?}");
    }
}

#[test]
fn a_value_used_twice_is_not_changed_by_what_is_written_on_it() {
    let left = deferred("x = ${o}{j = 1}\nx.k = 5\nx.l.a = 6\ny = ${o}\nz = ${m}")
        .resolve_with(&source("o = {k = 1, l = {a = 1}}"), partly())
        .unwrap();
    let got = left.with_fallback(&source("m = 2")).resolve(opts());
    assert_eq!(
        json(got),
        r#"{"m":2,"x":{"j":1,"k":5,"l":{"a":6}},"y":{"k":1,"l":{"a":1}},"z":2}"#
    );
}

/// o3co/rs.hocon#255: no key and no value of the source is read later.
#[test]
fn a_partial_result_does_not_remember_the_source() {
    let left = deferred("x = ${m}\ny = ${?a}")
        .resolve_with(&source("a = {k = 1}\nb = 2"), partly())
        .unwrap();
    let out = left.with_fallback(&source("m = ${?b}")).resolve(opts());
    assert!(matches!(out, Err(HoconError::Resolve(_))));
    let out = left.with_fallback(&source("m = 3")).resolve(opts());
    assert_eq!(json(out), r#"{"m":3,"x":3,"y":{"k":1}}"#);
}

/// A document resolved against its own result again and again: refused like
/// any value that nests too deeply, before it exhausts the stack.
#[test]
fn a_value_cannot_grow_without_end_through_the_source() {
    for (receiver, start) in [("a = [${a}]", "a = []"), ("a = {b = ${a}}", "a = {}")] {
        let receiver = deferred(receiver);
        let mut result = source(start);
        let error = (0..1000).find_map(|_| match receiver.resolve_with(&result, opts()) {
            Ok(next) => {
                result = next;
                None
            }
            Err(e) => Some(e.to_string()),
        });
        let error = error.expect("grew 1000 levels");
        assert!(error.contains("nested too deeply"), "{error}");
    }
}

#[test]
fn an_included_substitution_reads_its_full_path_then_its_own() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("i.conf"), "x = ${v}\nv = 1").unwrap();
    let file = dir.path().join("main.conf");
    std::fs::write(&file, "p { include \"i.conf\" }").unwrap();
    let options = ParseOptions::defaults().with_resolve_substitutions(false);
    let receiver = hocon::parse_file_with_options(&file, options).unwrap();
    for (src, want) in [
        ("p.v = 2\nv = 3", r#"{"p":{"v":1,"x":2}}"#),
        ("v = 3", r#"{"p":{"v":1,"x":3}}"#),
        ("q = 3", "error"),
    ] {
        assert_eq!(json(receiver.resolve_with(&source(src), opts())), want);
    }
}

#[test]
fn the_environment_is_read_after_the_source() {
    std::env::set_var("RW_SOURCE_ONLY", "env");
    std::env::set_var("RW_SOURCE_LIST_0", "e0");
    let options = ResolveOptions::defaults();
    let receiver =
        deferred("x = ${RW_SOURCE_ONLY}\ny = ${?RW_SOURCE_LIST[]}\nz = ${m}\nRW_SOURCE_ONLY = own");
    for (src, x) in [("m = 1", "env"), ("m = 1\nRW_SOURCE_ONLY = src", "src")] {
        let want = format!(r#"{{"RW_SOURCE_ONLY":"own","x":"{x}","y":["e0"],"z":1}}"#);
        let got = receiver.resolve_with(&source(src), options.clone());
        assert_eq!(json(got), want);
    }
    // Put in place also when something else is left unresolved.
    let left = receiver.resolve_with(&source("a = 1"), options.with_allow_unresolved(true));
    let got = left
        .unwrap()
        .with_fallback(&source("m = 1"))
        .resolve(opts());
    assert_eq!(
        json(got),
        r#"{"RW_SOURCE_ONLY":"own","m":1,"x":"env","y":["e0"],"z":1}"#
    );
}
