//! A long chain of `+=` appends to one key no longer aborts the process
//! ([rs.hocon#220](https://github.com/o3co/rs.hocon/issues/220)).
//!
//! `a += x` is `a = ${?a} [x]`. Each such line folded the key's previous value
//! into the new one, so N appends built a value N levels deep, and resolving
//! it recursed once per level until the stack ran out.
//!
//! - A chain whose lines start with the self-reference (`+=`, `a = ${a} …`)
//!   now stays one level deep; the unit tests in
//!   `src/resolver/fold_self_ref.rs` check the saved value's shape. Here,
//!   short chains keep their values.
//! - A chain that still nests (the self-reference later in the line, or
//!   inside an object or list) fails with a `ResolveError` past
//!   `MAX_SELF_REF_CHAIN_DEPTH` (1,000) levels. One input just over it, in
//!   one file and across includes, checks the error.

use std::collections::HashMap;
use std::fmt::Write as _;

use hocon::HoconError;

const LIMIT: usize = 1000;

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

#[test]
fn a_chain_that_nests_fails_just_past_the_limit() {
    // `a = []` is line 1, so the (LIMIT + 1)th prepend is on line LIMIT + 2.
    let src = format!(
        "a = []\n{}",
        lines(LIMIT + 1, |i| format!("a = [{i}] ${{?a}}"))
    );
    match parse(&src) {
        Err(HoconError::Resolve(e)) => {
            assert_eq!(
                e.message,
                format!(
                    "self-referential value too deep to resolve: a builds on its previous value more than {LIMIT} levels deep"
                )
            );
            assert_eq!(e.path, "a");
            assert_eq!((e.line, e.col), (LIMIT + 2, 1));
        }
        Err(other) => panic!("expected a resolve error, got {other}"),
        Ok(_) => panic!("expected a resolve error, the document loaded"),
    }
}

#[test]
fn a_chain_that_nests_across_includes_fails_at_the_include() {
    // Two includes of a 501-line chain: just past the limit.
    let dir = tempfile::tempdir().unwrap();
    let body = lines(LIMIT / 2 + 1, |i| format!("a = [{i}] ${{?a}}"));
    std::fs::write(dir.path().join("inc.conf"), body).unwrap();
    let root = dir.path().join("root.conf");
    std::fs::write(
        &root,
        "a = []\ninclude \"inc.conf\"\ninclude \"inc.conf\"\n",
    )
    .unwrap();
    match hocon::parse_file_with_env(&root, &HashMap::new()) {
        Err(HoconError::Resolve(e)) => {
            assert!(
                e.message
                    .starts_with("self-referential value too deep to resolve: a "),
                "{}",
                e.message
            );
            // The second include's position (its path, column 9).
            assert_eq!((e.line, e.col), (3, 9));
        }
        Err(other) => panic!("expected a resolve error, got {other}"),
        Ok(_) => panic!("expected a resolve error, the document loaded"),
    }
}

#[test]
fn a_long_object_concatenation_chain_loads_on_a_test_thread() {
    // `o = ${?o} { k_i = i }`: each line concatenates an object onto the
    // field's previous value. The resolved objects nest one lazy layer per
    // line (an overlay over the previous value); the resolver and every
    // accessor walk that on the heap, so this loads on the 2 MiB test thread
    // in any build profile (theoretically: the accessors are iterative by
    // construction, so the depth is carried by that, not by a large N here).
    // It refers to its key first, so it does not count towards the #220
    // ceiling. Each line's look-back walks every line below it (E16), so the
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
