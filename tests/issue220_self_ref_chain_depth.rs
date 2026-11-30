//! A long chain of `+=` appends to one key no longer aborts the process
//! ([rs.hocon#220](https://github.com/o3co/rs.hocon/issues/220)).
//!
//! `a += x` is `a = ${?a} [x]`. Each such line folded the key's previous value
//! into the new one, so N appends built a value N levels deep, and resolving
//! it recursed once per level. A release build aborted at 4,000 appends on a
//! 2 MiB thread stack (16,000 on 8 MiB); a debug build, sooner.
//!
//! - A chain whose lines start with the self-reference (`+=`, `a = ${a} …`)
//!   now stays one level deep, so its length no longer matters to the
//!   stack, and it loads with the value it had.
//! - A chain that still nests (`a = [x] ${?a}`) fails with a `ResolveError`
//!   past `MAX_SELF_REF_CHAIN_DEPTH` (1,000) levels.
//! - An object chain (`o = { prev = ${?o} }`) builds a value as deep as the
//!   chain is long. This fix does not cover it; it is a separate issue.
//!
//! The tests run on the default 2 MiB test thread of a debug build, at
//! realistic sizes. The one exception is a 100,000-line document, which shows
//! that the error comes back early whatever the length.

use std::collections::HashMap;
use std::fmt::Write as _;

use hocon::HoconError;

const LIMIT: usize = 1000;

/// Past where 1.14.3 aborted in a debug build on 2 MiB, and well past the
/// limit, which `+=` chains no longer count towards.
const LONG: usize = 2 * LIMIT;

fn parse(src: &str) -> Result<hocon::Config, HoconError> {
    hocon::parse_with_env(src, &HashMap::new())
}

fn lines(n: usize, line: impl Fn(usize) -> String) -> String {
    (0..n).fold(String::new(), |mut s, i| {
        writeln!(s, "{}", line(i)).unwrap();
        s
    })
}

fn int_list(cfg: &hocon::Config, path: &str) -> Vec<i64> {
    cfg.get_list(path)
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect()
}

fn upto(n: usize) -> Vec<i64> {
    (0..n as i64).collect()
}

fn expect_too_deep(result: Result<hocon::Config, HoconError>, path: &str, line: usize, col: usize) {
    match result {
        Err(HoconError::Resolve(e)) => {
            assert_eq!(
                e.message,
                format!(
                    "self-referential value too deep to resolve: {path} builds on its previous value more than {LIMIT} levels deep"
                )
            );
            assert_eq!(e.path, path);
            assert_eq!((e.line, e.col), (line, col));
        }
        Err(other) => panic!("expected a resolve error, got {other}"),
        Ok(_) => panic!("expected a resolve error, the document loaded"),
    }
}

#[test]
fn appends_load_at_any_length() {
    for n in [1, 2, 3, 100, LONG] {
        let src = format!("a = []\n{}", lines(n, |i| format!("a += {i}")));
        assert_eq!(int_list(&parse(&src).unwrap(), "a"), upto(n), "n = {n}");
        // Without `a = []` the first `a += 0` has no previous value.
        let src = lines(n, |i| format!("a += {i}"));
        assert_eq!(
            int_list(&parse(&src).unwrap(), "a"),
            upto(n),
            "n = {n}, no reset"
        );
    }
}

#[test]
fn the_written_out_forms_load_at_any_length() {
    let src = format!("a = []\n{}", lines(LONG, |i| format!("a = ${{a}} [{i}]")));
    assert_eq!(int_list(&parse(&src).unwrap(), "a"), upto(LONG));

    let src = lines(LONG, |i| format!("a = ${{?a}} [{i}]"));
    assert_eq!(int_list(&parse(&src).unwrap(), "a"), upto(LONG));

    // A string chain keeps its separators.
    let src = lines(LONG, |i| format!("s = ${{?s}} x{i}"));
    let want: Vec<String> = (0..LONG).map(|i| format!("x{i}")).collect();
    assert_eq!(
        parse(&src).unwrap().get_string("s").unwrap(),
        format!(" {}", want.join(" "))
    );

    // An object chain merges left to right: later keys win.
    let src = lines(LONG, |i| {
        format!("o = ${{?o}} {{ k{} = {i}, last = {i} }}", i % 10)
    });
    let cfg = parse(&src).unwrap();
    assert_eq!(cfg.get_i64("o.last").unwrap(), LONG as i64 - 1);
    assert_eq!(cfg.get_i64("o.k3").unwrap(), LONG as i64 - 7);
}

#[test]
fn nested_keys_and_mixed_lines_keep_their_values() {
    let src = format!("x.a = []\n{}", lines(LONG, |i| format!("x.a += {i}")));
    assert_eq!(int_list(&parse(&src).unwrap(), "x.a"), upto(LONG));

    let src = format!("x {{\n{}}}\n", lines(LONG, |i| format!("a += {i}")));
    assert_eq!(int_list(&parse(&src).unwrap(), "x.a"), upto(LONG));

    // `+=` and the written-out form, interleaved, with another key between.
    let src = lines(LONG, |i| {
        if i % 2 == 0 {
            format!("a += {i}\nb = {i}")
        } else {
            format!("a = ${{?a}} [{i}]")
        }
    });
    let cfg = parse(&src).unwrap();
    assert_eq!(int_list(&cfg, "a"), upto(LONG));
    assert_eq!(cfg.get_i64("b").unwrap(), LONG as i64 - 2);

    // A reset part way restarts the list.
    let src = format!(
        "{}a = [x]\n{}",
        lines(LONG, |i| format!("a += {i}")),
        lines(3, |i| format!("a += {i}"))
    );
    assert_eq!(
        hocon::_render_json_for_test(&parse(&src).unwrap()),
        r#"{"a":["x",0,1,2]}"#
    );
}

#[test]
fn appends_across_includes_load() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("inc.conf"),
        lines(LONG, |i| format!("a += {i}")),
    )
    .unwrap();
    let root = dir.path().join("root.conf");
    std::fs::write(
        &root,
        "a = []\ninclude \"inc.conf\"\ninclude \"inc.conf\"\na += end\n",
    )
    .unwrap();

    let cfg = hocon::parse_file_with_env(&root, &HashMap::new()).unwrap();
    let want: Vec<String> = (0..2 * LONG).map(|i| (i % LONG).to_string()).collect();
    assert_eq!(
        hocon::_render_json_for_test(&cfg),
        format!(r#"{{"a":[{},"end"]}}"#, want.join(","))
    );
}

/// `a = []` followed by `n` lines that put the self-reference last, so each
/// line nests the previous value one level deeper.
fn prepends(key: &str, n: usize) -> String {
    format!(
        "{key} = []\n{}",
        lines(n, |i| format!("{key} = [{i}] ${{?{key}}}"))
    )
}

#[test]
fn a_chain_that_nests_loads_below_the_limit() {
    let cfg = parse(&prepends("a", 100)).unwrap();
    assert_eq!(int_list(&cfg, "a"), (0..100).rev().collect::<Vec<i64>>());
}

#[test]
fn a_chain_that_nests_fails_one_line_past_the_limit() {
    // `a = []` is line 1, so the (LIMIT + 1)th prepend is on line LIMIT + 2.
    expect_too_deep(parse(&prepends("a", LIMIT + 1)), "a", LIMIT + 2, 1);
    // `x.a = …` rewrites `x`, whose saved previous value is the object `x`
    // around the chain: one level deeper, so it passes the limit a line sooner.
    expect_too_deep(parse(&prepends("x.a", LIMIT + 1)), "x", LIMIT + 1, 1);
}

#[test]
fn a_long_chain_that_nests_fails_at_the_same_line() {
    // 1.14.3 aborted the process on this document.
    expect_too_deep(parse(&prepends("a", 100_000)), "a", LIMIT + 2, 1);
}

#[test]
fn a_chain_that_nests_across_includes_fails_at_the_include() {
    let dir = tempfile::tempdir().unwrap();
    let half = LIMIT / 2 + 1;
    let body = lines(half, |i| format!("a = [{i}] ${{?a}}"));
    std::fs::write(dir.path().join("inc.conf"), body).unwrap();
    std::fs::write(
        dir.path().join("small.conf"),
        lines(50, |i| format!("a = [{i}] ${{?a}}")),
    )
    .unwrap();

    let small = dir.path().join("small_twice.conf");
    std::fs::write(
        &small,
        "a = []\ninclude \"small.conf\"\ninclude \"small.conf\"\n",
    )
    .unwrap();
    let cfg = hocon::parse_file_with_env(&small, &HashMap::new()).unwrap();
    assert_eq!(int_list(&cfg, "a").len(), 100);

    // Two includes nest 2 × 501 levels in all, past the limit. The error
    // has the second include's position (its path, column 9).
    let twice = dir.path().join("twice.conf");
    std::fs::write(
        &twice,
        "a = []\ninclude \"inc.conf\"\ninclude \"inc.conf\"\n",
    )
    .unwrap();
    expect_too_deep(
        hocon::parse_file_with_env(&twice, &HashMap::new()),
        "a",
        3,
        9,
    );
}
