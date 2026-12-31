//! A long chain of `+=` appends to one key no longer aborts the process
//! ([rs.hocon#220](https://github.com/o3co/rs.hocon/issues/220)).
//!
//! `a += x` is `a = ${?a} [x]`. Each such line folded the key's previous value
//! into the new one, so N appends built a value N levels deep, and resolving
//! it recursed once per level until the stack ran out.
//!
//! - The resolver keeps its nesting on the heap, so a chain loads at any
//!   length as long as its value stays flat.
//! - A value that nests (the self-reference inside an object or a list, or a
//!   chain of keys that each hold the one before, rs#245) fails with a
//!   `ResolveError` past `MAX_VALUE_DEPTH` (256) levels.

use std::collections::HashMap;
use std::fmt::Write as _;

use hocon::HoconError;

const LIMIT: usize = 256;

fn parse(src: &str) -> Result<hocon::Config, HoconError> {
    hocon::parse_with_env(src, &HashMap::new())
}

fn lines(n: usize, line: impl Fn(usize) -> String) -> String {
    (0..n).fold(String::new(), |mut s, i| {
        writeln!(s, "{}", line(i)).unwrap();
        s
    })
}

fn json(src: &str) -> String {
    hocon::_render_json_for_test(&parse(src).unwrap())
}

#[test]
fn short_chains_keep_their_values() {
    let cases: Vec<(String, &str)> = vec![
        (
            lines(10, |i| format!("a += {i}")),
            r#"{"a":[0,1,2,3,4,5,6,7,8,9]}"#,
        ),
        (
            format!("a = [z]\n{}", lines(3, |i| format!("a += {i}"))),
            r#"{"a":["z",0,1,2]}"#,
        ),
        (
            format!("a = []\n{}", lines(3, |i| format!("a = ${{a}} [{i}]"))),
            r#"{"a":[0,1,2]}"#,
        ),
        (
            lines(3, |i| format!("a = ${{?a}} [{i}]")),
            r#"{"a":[0,1,2]}"#,
        ),
        (
            lines(3, |i| format!("s = ${{?s}} x{i}")),
            r#"{"s":" x0 x1 x2"}"#,
        ),
        (
            lines(3, |i| format!("s = ${{?s}}x{i}")),
            r#"{"s":"x0x1x2"}"#,
        ),
        (
            lines(3, |i| {
                format!("o = ${{?o}} {{ k{} = {i}, last = {i} }}", i % 2)
            }),
            r#"{"o":{"k0":2,"k1":1,"last":2}}"#,
        ),
        (
            format!(
                "a = [9]\n{}",
                lines(3, |i| format!("a = ${{a}} {{ \"{i}\" = {i} }}"))
            ),
            r#"{"a":[9,0,1,2]}"#,
        ),
        (
            lines(3, |i| format!("x.a += {i}")),
            r#"{"x":{"a":[0,1,2]}}"#,
        ),
        (
            format!(
                "x {{\n{}}}\nx {{ a += end }}\n",
                lines(3, |i| format!("a += {i}"))
            ),
            r#"{"x":{"a":[0,1,2,"end"]}}"#,
        ),
        (
            format!("{}a = [x]\na += 0\n", lines(3, |i| format!("a += {i}"))),
            r#"{"a":["x",0]}"#,
        ),
        (
            lines(3, |i| format!("a = [{i}] ${{?a}}")),
            r#"{"a":[2,1,0]}"#,
        ),
    ];
    for (src, want) in &cases {
        assert_eq!(&json(src), want, "{src}");
    }
}

#[test]
fn a_separator_only_start_still_fails_as_before() {
    // `${?x} ${?y}` on its own is the string " ", which cannot meet an array.
    // Spliced into the appends, its separator would be dropped and `[1,2]`
    // would load; it stays nested, so the document fails as it did before.
    for src in [
        "a = ${?x} ${?y}\na += 1\n",
        "a = ${?x} ${?y}\na += 1\na += 2\n",
    ] {
        match parse(src) {
            Err(HoconError::Resolve(e)) => {
                assert!(
                    e.message.contains("got string + array"),
                    "{src:?}: {}",
                    e.message
                )
            }
            Err(other) => panic!("{src:?}: expected a resolve error, got {other}"),
            Ok(_) => panic!("{src:?}: expected a resolve error, the document loaded"),
        }
    }
}

#[test]
fn appends_across_includes_keep_their_values() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("inc.conf"),
        lines(3, |i| format!("a += {i}")),
    )
    .unwrap();
    let root = dir.path().join("root.conf");
    std::fs::write(
        &root,
        "a = [s]\ninclude \"inc.conf\"\na += mid\ninclude \"inc.conf\"\n",
    )
    .unwrap();
    let cfg = hocon::parse_file_with_env(&root, &HashMap::new()).unwrap();
    assert_eq!(
        hocon::_render_json_for_test(&cfg),
        r#"{"a":["s",0,1,2,"mid",0,1,2]}"#
    );
}

/// The error past `LIMIT`, at a substitution of `key` (for a chain resolved
/// from its top, the one that enters the first level too many).
fn too_deep(r: Result<hocon::Config, HoconError>, key: &str, line: usize) {
    match r {
        Err(HoconError::Resolve(e)) => {
            assert_eq!(
                e.message,
                format!(
                    "resolved value nested too deeply: more than {LIMIT} levels of objects and lists"
                )
            );
            assert_eq!((e.path.as_str(), e.line), (key, line));
        }
        Err(other) => panic!("expected a resolve error, got {other}"),
        Ok(_) => panic!("expected a resolve error, the document loaded"),
    }
}

/// `f` on a thread with three quarters of the stack a spawned thread gets.
fn on_small_stack<T: Send>(step: &str, f: impl FnOnce() -> T + Send) -> T {
    on_stack(3 * 512, step, f)
}

/// The thread is named, so an overflow says which step it was.
fn on_stack<T: Send>(kib: usize, step: &str, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name(step.to_string())
            .stack_size(kib * 1024)
            .spawn_scoped(s, f)
            .unwrap()
            .join()
            .unwrap()
    })
}

/// Every walk over a value's own nesting, each on a small stack.
fn walk(cfg: &hocon::Config) {
    let copy = on_small_stack("clone", || cfg.clone());
    on_small_stack("compare", || assert!(copy == *cfg));
    on_small_stack("render", || {
        assert!(!hocon::_render_json_for_test(cfg).is_empty())
    });
    on_small_stack("debug", || assert!(!format!("{cfg:?}").is_empty()));
    on_small_stack("drop", move || drop(copy));
}

#[test]
fn a_flat_chain_of_prepends_loads_past_the_limit() {
    // The self-reference comes last, but the value stays one list: only
    // nesting counts. (#228 counted such a line as a level and refused the
    // 1,001st.) Across includes too.
    let n = 1001;
    let prepends = lines(n, |i| format!("a = [{i}] ${{?a}}"));
    let cfg = parse(&format!("a = []\n{prepends}")).unwrap();
    assert_eq!(cfg.get_list("a").unwrap().len(), n);

    let dir = tempfile::tempdir().unwrap();
    let body = lines(501, |i| format!("a = [{i}] ${{?a}}"));
    std::fs::write(dir.path().join("inc.conf"), body).unwrap();
    let root = dir.path().join("root.conf");
    std::fs::write(
        &root,
        "a = []\ninclude \"inc.conf\"\ninclude \"inc.conf\"\n",
    )
    .unwrap();
    let cfg = hocon::parse_file_with_env(&root, &HashMap::new()).unwrap();
    assert_eq!(cfg.get_list("a").unwrap().len(), 2 * 501);
}

#[test]
fn a_key_nests_itself_up_to_the_limit() {
    // Each line holds the key's value so far; the last line's substitution
    // stands for the levels of the lines before it.
    let line = "o = ${?missing} [${?o}]\n";
    walk(&parse(&line.repeat(LIMIT + 1)).unwrap());
    assert!(parse(&line.repeat(LIMIT + 2)).is_err());
}

#[test]
fn a_long_chain_fails_before_its_levels_are_built() {
    // Theoretically, the look-backs of these object chains merge about n^3
    // values for n lines (the reference model does too), so the error must
    // come on the way down: the last line enters level 1, the line before it
    // level 2, and so on.
    let n = 1001;
    for line in [
        "o = { prev = ${?o} }\n",
        "o = ${?missing} { v = ${?o} }\n",
        "o = ${?missing} [${?o}]\n",
    ] {
        too_deep(parse(&line.repeat(n)), "o", n - LIMIT - 1);
    }
}

#[test]
fn a_chain_of_keys_nests_up_to_the_limit() {
    // rs#245: `k0 = []`, `k1 = [${k0}]`, …: k_i is i + 1 levels deep.
    for (open, close) in [("[", "]"), ("{ v = ", " }")] {
        let chain = |n: usize| -> Vec<String> {
            let mut l = vec!["k0 = []".to_string()];
            l.extend((1..=n).map(|i| format!("k{i} = {open}${{k{}}}{close}", i - 1)));
            l
        };
        walk(&parse(&chain(LIMIT).join("\n")).unwrap());
        // In document order each key is kept before the next one reads it.
        let mut lines = chain(LIMIT + 1);
        too_deep(parse(&lines.join("\n")), &format!("k{LIMIT}"), LIMIT + 2);
        // The deepest key first: its lookup starts all the others.
        lines.reverse();
        assert!(parse(&lines.join("\n")).is_err());
        lines.remove(0);
        walk(&parse(&lines.join("\n")).unwrap());
    }
}

#[test]
fn the_deepest_value_in_the_deepest_document_is_walked() {
    // The value of `${k}` at the limit, inside nearly all the levels the
    // document may have, with stack to spare in a debug build too.
    for (open, close) in [("[", "]"), ("{ v = ", " }")] {
        let mut src = String::from("k0 = []\n");
        for i in 1..LIMIT {
            src += &format!("k{i} = {open}${{k{}}}{close}\n", i - 1);
        }
        let outer = format!("${{k{}}}", LIMIT - 1);
        src += &format!(
            "out = {}{outer}{}\n",
            "{ w = ".repeat(126),
            " }".repeat(126)
        );
        let cfg = on_small_stack("parse", || parse(&src).unwrap());
        walk(&cfg);
        let merged = on_small_stack("merge", || {
            let sub = cfg.get_config("out").unwrap();
            let more = hocon::parse("more = 1").unwrap();
            sub.with_fallback(&more)
                .resolve(hocon::ResolveOptions::defaults())
                .unwrap()
        });
        walk(&merged);
        on_small_stack("render_hocon", || {
            assert!(!cfg.render_hocon().unwrap().is_empty())
        });
        let with = on_small_stack("resolve_with", || {
            hocon::parse_string_with_options(
                &format!("r = {}", &src[src.find("out = ").unwrap() + 6..]),
                hocon::ParseOptions::defaults().with_resolve_substitutions(false),
            )
            .unwrap()
            .resolve_with(&cfg, hocon::ResolveOptions::defaults())
            .unwrap()
        });
        walk(&with);
    }
}

#[cfg(feature = "serde")]
#[test]
fn the_deepest_value_is_read_through_serde() {
    #[derive(serde::Deserialize)]
    struct N {
        v: Option<Box<N>>,
        w: Option<Box<N>>,
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum U {
        Obj(HashMap<String, U>),
        List(Vec<U>),
    }
    let levels = |n: &N| {
        let (mut n, mut count) = (n, 0);
        while let Some(next) = n.v.as_ref().or(n.w.as_ref()) {
            (n, count) = (next, count + 1);
        }
        count
    };
    let mut src = String::from("k0 = {}\n");
    for i in 1..LIMIT {
        src += &format!("k{i} = {{ v = ${{k{}}} }}\n", i - 1);
    }
    // `list` is an object with a numeric key, read as a list (by value).
    src += &format!(
        "out = {o}${{k{k}}}{c}\nlist {{ \"0\" = {o}${{k{k}}}{c} }}\n",
        o = "{ w = ".repeat(125),
        k = LIMIT - 1,
        c = " }".repeat(125)
    );
    let want = 125 + LIMIT - 1;
    let cfg = on_small_stack("parse", || parse(&src).unwrap());
    on_small_stack("serde struct", || {
        assert_eq!(levels(&cfg.get_as::<N>("out").unwrap()), want)
    });
    on_small_stack("serde json", || {
        assert!(cfg.get_as::<serde_json::Value>("out").unwrap().is_object())
    });
    on_small_stack("serde untagged", || match cfg.get_as::<U>("out").unwrap() {
        U::Obj(o) => assert_eq!(o.len(), 1),
        U::List(l) => panic!("a list of {}", l.len()),
    });
    // The costliest one gets all of what a spawned thread has.
    on_stack(2048, "serde struct by value", || {
        assert_eq!(levels(&cfg.get_as::<Vec<N>>("list").unwrap()[0]), want)
    });
}

#[test]
fn the_deepest_kept_value_is_walked() {
    // The same under `allow_unresolved`: the concatenation with `${unknown}`
    // keeps the deep value as one of its pieces.
    for (open, close) in [("[", "]"), ("{ v = ", " }")] {
        let mut src = String::from("k0 = []\n");
        for i in 1..LIMIT {
            src += &format!("k{i} = {open}${{k{}}}{close}\n", i - 1);
        }
        src += &format!(
            "out = {}${{unknown}}${{k{}}}{}\n",
            "{ w = ".repeat(126),
            LIMIT - 1,
            " }".repeat(126)
        );
        let partly = |cfg: hocon::Config| {
            cfg.resolve(hocon::ResolveOptions::defaults().with_allow_unresolved(true))
                .unwrap()
        };
        let cfg = on_small_stack("parse", || {
            partly(
                hocon::parse_string_with_options(
                    &src,
                    hocon::ParseOptions::defaults().with_resolve_substitutions(false),
                )
                .unwrap(),
            )
        });
        assert!(!cfg.is_resolved());
        walk(&cfg);
        let more = hocon::parse("more = 1").unwrap();
        let again = on_small_stack("merge", || partly(cfg.with_fallback(&more)));
        walk(&again);
    }
}

#[test]
fn flat_values_in_nested_lookups_are_not_deep() {
    // Each line's look-back passes through an object of the line before, but
    // the list it reads stays flat.
    let n = LIMIT + 100;
    let src = format!(
        "s = {{ l = [] }}\n{}",
        lines(n, |i| format!("s = ${{?missing}} {{ l = ${{s.l}} [{i}] }}"))
    );
    assert_eq!(parse(&src).unwrap().get_list("s.l").unwrap().len(), n);
}

#[test]
fn nesting_inside_a_concatenated_object_is_limited() {
    // rs#245: `a.x` nests, `a` itself refers only to a missing key.
    let line = "a = ${?missing} { x = [${a.x}] }\n";
    let src = |n: usize| format!("a.x = []\n{}", line.repeat(n));
    walk(&parse(&src(10)).unwrap());
    too_deep(parse(&src(LIMIT + 1)), "a.x", LIMIT + 2);
}

#[test]
fn a_long_object_concatenation_chain_loads_on_a_test_thread() {
    // `o = ${?o} { k_i = i }`: each line concatenates an object onto the
    // field's previous value. The resolved objects nest one lazy layer per
    // line (an overlay over the previous value); the resolver and every
    // accessor walk that on the heap, so this loads on the 2 MiB test thread
    // in any build profile (theoretically: the accessors are iterative by
    // construction, so the depth is carried by that, not by a large N here).
    // The value stays two levels deep. Each line's look-back walks every line below it (E16), so the
    // work is theoretically O(N²), the model's `selfcat` probe: a few hundred
    // lines keep the test to seconds in a debug build.
    const N: usize = 300;
    let src = format!(
        "{}r = ${{o.k0}}\n",
        lines(N, |i| format!("o = ${{?o}} {{ k{i} = {i} }}"))
    );
    let cfg = parse(&src).unwrap();
    assert_eq!(cfg.get_i64("r").unwrap(), 0);
    assert_eq!(cfg.get_i64("o.k0").unwrap(), 0);
    assert_eq!(
        cfg.get_i64(&format!("o.k{}", N - 1)).unwrap(),
        (N - 1) as i64
    );
    assert_eq!(cfg.get_config("o").unwrap().keys().len(), N);
}

#[test]
fn a_long_object_concatenation_reads_each_key() {
    // `a = ${p0}${p1}…${p19}`: one overlay of twenty layers, folded join by
    // join (resolution-model §10.2 item 1, through its key index past eight
    // layers): each `k_i` from its layer, `c` from the last piece.
    let n = 20;
    let mut src = lines(n, |i| format!("p{i} = {{ k{i} = {i}, c = {i} }}"));
    src += &format!(
        "a = {}\n",
        (0..n).map(|i| format!("${{p{i}}}")).collect::<String>()
    );
    let cfg = parse(&src).unwrap();
    for i in 0..n {
        assert_eq!(cfg.get_i64(&format!("a.k{i}")).unwrap(), i as i64);
    }
    assert_eq!(cfg.get_i64("a.c").unwrap(), (n - 1) as i64);
    assert_eq!(cfg.get_config("a").unwrap().keys().len(), n + 1);
}

#[test]
fn long_overlays_are_read_through_an_alias() {
    // `a = ${p0}` / … / `a = ${p19}`: one walk overlay of twenty layers,
    // listed through the alias `b` first; `c` joins one object twenty times.
    let n = 20;
    let mut src = String::from("b = ${a}\n");
    src += &lines(n, |i| {
        format!("p{i} = {{ k{i} = {i}, c = {i}, d = {{ k{i} = {i} }} }}")
    });
    src += &lines(n, |i| format!("a = ${{p{i}}}"));
    src += "p = { x = {} }\n";
    src += &format!("c = {}\n", "${p}".repeat(n));
    let cfg = parse(&src).unwrap();
    for o in ["a", "b"] {
        for i in 0..n {
            assert_eq!(cfg.get_i64(&format!("{o}.k{i}")).unwrap(), i as i64);
            assert_eq!(cfg.get_i64(&format!("{o}.d.k{i}")).unwrap(), i as i64);
        }
        assert_eq!(cfg.get_i64(&format!("{o}.c")).unwrap(), (n - 1) as i64);
        assert_eq!(cfg.get_config(o).unwrap().keys().len(), n + 2);
    }
    assert!(cfg.get_config("c.x").unwrap().keys().is_empty());
}
