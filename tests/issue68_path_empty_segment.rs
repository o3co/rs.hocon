//! Cross-impl fix for xx.hocon#68 — two spec-compliance gaps that both let
//! syntactically-invalid text through the KEY/value lexer while the
//! substitution-path lexer already rejected it.
//!
//! **S11.7 — empty path segments in key position** (HOCON.md L515-519): "If a
//! path element is an empty string, it must always be quoted. That is,
//! `a."".b` is a valid path with three elements, and the middle element is an
//! empty string. But `a..b` is invalid and should generate an error. Following
//! the same rule, a path that starts or ends with a `.` is invalid and should
//! generate an error." Pre-fix `parse_key` split the unquoted key token on `.`
//! and *filtered out* the empty pieces, so `a..b: 3` silently collapsed to
//! `{"a":{"b":3}}` and `.a: 3` to `{"a":3}`. Trailing dots already errored,
//! and every substitution-position form already errored — only the key-side
//! leading/adjacent cases leaked.
//!
//! **S8.1 — backtick in unquoted strings** (HOCON.md L245-247): the forbidden
//! set for unquoted strings is ``$ " { } [ ] : = , + # ` ^ ? ! @ * & \``.
//! Backtick was the one member missing from `is_unquoted_start` /
//! `is_unquoted_continue`, so ``a = `t` `` lexed as an ordinary unquoted
//! string. `(` and `)` are deliberately NOT in the set (xx.hocon#34) and are
//! untouched. Backtick inside a quoted string is ordinary content.
//!
//! Pinning fixtures: `testdata/hocon/path-empty-segment/pe01–pe08` and
//! `testdata/hocon/unquoted-forbidden/uf01–uf04` (run `make testdata`).

use std::path::{Path, PathBuf};

// ── S11.7: empty path segments in key position ───────────────────────────────

#[test]
fn issue68_adjacent_dots_in_key_is_rejected() {
    // pe01 — pre-fix this parsed to {"a":{"b":3}}.
    assert!(hocon::parse("a..b: 3").is_err());
}

#[test]
fn issue68_leading_dot_in_key_is_rejected() {
    // pe02 — pre-fix this parsed to {"a":3}.
    assert!(hocon::parse(".a: 3").is_err());
}

#[test]
fn issue68_triple_dots_in_key_is_rejected() {
    // pe04 — pre-fix this parsed to {"a":{"c":4}}.
    assert!(hocon::parse("a...c: 4").is_err());
}

#[test]
fn issue68_adjacent_dots_nested_in_object_is_rejected() {
    // pe05 — the same key path one level down must not escape the check.
    assert!(hocon::parse("o { a..b: 3 }").is_err());
}

#[test]
fn issue68_triple_dots_before_quoted_empty_is_rejected() {
    // pe06 — a legal quoted `""` tail does not excuse the illegal `...` head;
    // pre-fix this parsed to {"a":{"c":{"":4}}}.
    assert!(hocon::parse("a...c.\"\": 4").is_err());
}

#[test]
fn issue68_quoted_empty_segment_still_parses() {
    // pe07 — S11.6: `a."".b` is a valid three-element path whose middle
    // element is the empty string. This must NOT regress.
    // Walked via `get` rather than a dotted getter path: the getter's own path
    // syntax cannot address an empty element, so the assertion goes through
    // the parsed tree directly.
    let cfg = hocon::parse("a.\"\".b: 3").unwrap();
    let a = match cfg.get("a") {
        Some(hocon::HoconValue::Object(m)) => m,
        other => panic!("a must be an object, got {:?}", other),
    };
    let empty = match a.get("") {
        Some(hocon::HoconValue::Object(m)) => m,
        other => panic!(
            "the empty-string element must be an object, got {:?}",
            other
        ),
    };
    match empty.get("b") {
        Some(hocon::HoconValue::Scalar(sv)) => assert_eq!(sv.raw, "3"),
        other => panic!("a.\"\".b must be 3, got {:?}", other),
    }
}

#[test]
fn issue68_trailing_dot_in_key_still_rejected() {
    // pe03 — regression guard: already correct before the fix.
    assert!(hocon::parse("a.: 3").is_err());
}

#[test]
fn issue68_substitution_path_forms_still_rejected() {
    // pe08 + siblings — regression guard: the substitution-path lexer already
    // enforced S11.7 and must keep doing so.
    for input in ["y = ${?a..b}", "y = ${?.a}", "y = ${?a.}", "y = ${a..b}"] {
        assert!(
            hocon::parse(input).is_err(),
            "{} must be rejected (empty segment in substitution path)",
            input
        );
    }
}

#[test]
fn issue68_path_whitespace_forms_are_unaffected() {
    // E13 (xx.hocon#42) guard: whitespace around dots yields real (non-empty)
    // segments and stays legal — the S11.7 check must not swallow these.
    //   `a . b = 1`  → ['a ', ' b']
    //   `a. .b = 1`  → ['a', ' ', 'b']
    let cfg = hocon::parse("a . b = 1").unwrap();
    assert_eq!(cfg.get_config("a ").unwrap().get_i64(" b").unwrap(), 1);

    let cfg = hocon::parse("a. .b = 1").unwrap();
    assert_eq!(
        cfg.get_config("a")
            .unwrap()
            .get_config(" ")
            .unwrap()
            .get_i64("b")
            .unwrap(),
        1
    );
}

#[test]
fn issue68_ordinary_dotted_keys_still_parse() {
    // Plain sanity: the common case must be untouched.
    let cfg = hocon::parse("a.b: 3\nc.d.e: 4").unwrap();
    assert_eq!(cfg.get_i64("a.b").unwrap(), 3);
    assert_eq!(cfg.get_i64("c.d.e").unwrap(), 4);
}

// ── S8.1: backtick is forbidden in unquoted strings ──────────────────────────

#[test]
fn issue68_backtick_in_value_is_rejected() {
    // uf01 — pre-fix this parsed to {"a":"`t`"}.
    assert!(hocon::parse("a = `t`").is_err());
}

#[test]
fn issue68_backtick_in_key_is_rejected() {
    // uf02 — pre-fix this parsed to {"`k`":1}.
    assert!(hocon::parse("`k` = 1").is_err());
}

#[test]
fn issue68_backtick_mid_token_is_rejected() {
    // uf03 — pre-fix this parsed to {"a":"x`y"}; the backtick must terminate
    // the unquoted run and then be reported, not absorbed into it.
    assert!(hocon::parse("a = x`y").is_err());
}

#[test]
fn issue68_backtick_inside_quotes_still_parses() {
    // uf04 — inside quotes a backtick is ordinary content.
    let cfg = hocon::parse("a = \"x`y\"").unwrap();
    assert_eq!(cfg.get_string("a").unwrap(), "x`y");
}

#[test]
fn issue68_parens_in_unquoted_strings_still_allowed() {
    // xx.hocon#34 guard: `(` and `)` are NOT in the S8.1 forbidden set — the
    // backtick fix must not widen the exclusion list.
    let cfg = hocon::parse("a = foo(bar)").unwrap();
    assert_eq!(cfg.get_string("a").unwrap(), "foo(bar)");
}

// ── S8.1: `:` and `=` never belong to an unquoted value (rs.hocon#212) ───────

#[test]
fn colon_or_equals_after_a_value_is_rejected_at_its_position() {
    for (input, reserved, col) in [
        ("a = x:y", ':', 6),
        ("a = x=y", '=', 6),
        ("a = x = y", '=', 7),
        ("a = 1:2", ':', 6),
        ("a = [x:y]", ':', 7),
        ("a { b = x=y }", '=', 10),
        ("a = {b = 1} : 2", ':', 13),
        ("a = \"x\":y", ':', 8),
        ("a = ${?b}:x", ':', 10),
    ] {
        match hocon::parse(input) {
            Err(hocon::HoconError::Parse(e)) => {
                assert!(
                    e.message
                        .contains(&format!("reserved character '{reserved}'")),
                    "{input}: {e}"
                );
                assert_eq!((e.line, e.col), (1, col), "{input}: {e}");
            }
            other => panic!("{input}: expected a parse error, got {other:?}"),
        }
    }
}

#[test]
fn quoted_colon_or_equals_is_text() {
    let cfg = hocon::parse("a = \"x:y\"\nb = x\":\"y\nc = x\"=\"y").unwrap();
    assert_eq!(cfg.get_string("a").unwrap(), "x:y");
    assert_eq!(cfg.get_string("b").unwrap(), "x:y");
    assert_eq!(cfg.get_string("c").unwrap(), "x=y");
}

// ── Fixture parity (xx.hocon shared corpus) ──────────────────────────────────

fn fixture_dir(group: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/testdata/hocon/{}", group))
}

fn expected_dir(group: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/testdata/expected/{}", group))
}

/// How a fixture fares against its sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Rejected with an `.error` sidecar, or parsed with a `-expected.json`.
    Pass,
    /// Carries an `.error` sidecar, but parses.
    Accepted,
    /// Carries a `-expected.json` sidecar, but is rejected.
    Rejected,
}

/// A known gap: (fixture id, the one outcome it shows, reason). It holds only
/// while the fixture shows exactly that outcome: a fixture that passes, or
/// fails another way, fails the run. An entry whose fixture is not on disk is
/// not yet published (its xx.hocon PR is not merged): neither a pass nor a
/// failure, and an ordinary typed gap once the fixture is on disk.
type Gap = (&'static str, Outcome, &'static str);

/// The fixture ids of one group, by result.
#[derive(Debug, Default)]
struct Tally {
    passed: Vec<String>,
    known_gaps: Vec<String>,
    failed: Vec<String>,
    unpublished: Vec<&'static str>,
}

/// Checks every fixture in `dir` against its sidecar in `expected`: it must
/// error iff it carries an `.error` sidecar and succeed iff it carries a
/// `-expected.json` sidecar, unless it is one of `gaps`.
fn check_group(dir: &Path, expected: &Path, gaps: &[Gap]) -> Tally {
    let mut stems: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{} missing ({}); run `make testdata`", dir.display(), e))
        .filter_map(|e| {
            let p = e.ok()?.path();
            (p.extension()? == "conf").then(|| p.file_stem()?.to_str().map(str::to_string))?
        })
        .collect();
    stems.sort();

    let mut tally = Tally::default();
    let mut on_disk = Vec::new();
    for stem in stems {
        let id = stem.split('-').next().unwrap_or(&stem).to_owned();
        on_disk.push(id.clone());
        let must_error = expected.join(format!("{}.error", stem)).exists();
        let must_succeed = expected.join(format!("{}-expected.json", stem)).exists();
        if must_error == must_succeed {
            eprintln!(
                "FAIL {}: expected exactly one sidecar (.error xor -expected.json)",
                stem
            );
            tally.failed.push(id);
            continue;
        }
        let result = hocon::parse_file(dir.join(format!("{}.conf", stem)));
        let outcome = match (must_error, &result) {
            (true, Ok(_)) => Outcome::Accepted,
            (false, Err(_)) => Outcome::Rejected,
            _ => Outcome::Pass,
        };
        let gap = gaps.iter().find(|(gap_id, _, _)| *gap_id == id);
        match (outcome, gap) {
            (Outcome::Pass, None) => tally.passed.push(id),
            (got, Some((_, want, reason))) if got == *want => {
                eprintln!("KNOWN GAP {} ({:?}): {}", stem, want, reason);
                tally.known_gaps.push(id);
            }
            (Outcome::Pass, Some((_, _, reason))) => {
                eprintln!(
                    "FAIL {}: listed as a known gap but passes — remove the entry ({})",
                    stem, reason
                );
                tally.failed.push(id);
            }
            (got, listed) => {
                eprintln!(
                    "FAIL {}: {:?} (listed as {:?}); parse result: {:?}",
                    stem,
                    got,
                    listed.map(|(_, want, _)| want),
                    result.map(|c| c.keys().into_iter().map(str::to_string).collect::<Vec<_>>())
                );
                tally.failed.push(id);
            }
        }
    }

    for (gap_id, _, reason) in gaps {
        if !on_disk.iter().any(|id| id == gap_id) {
            eprintln!("NOT YET PUBLISHED {}: {}", gap_id, reason);
            tally.unpublished.push(gap_id);
        }
    }
    tally
}

/// Every fixture in `group` passes or is one of `gaps`. If the fixtures are
/// missing, panic with guidance to run `make testdata`.
fn assert_fixture_group_parity(group: &str, gaps: &[Gap]) {
    let tally = check_group(&fixture_dir(group), &expected_dir(group), gaps);
    assert!(
        !tally.passed.is_empty() || !tally.known_gaps.is_empty() || !tally.failed.is_empty(),
        "no fixtures in {}",
        fixture_dir(group).display()
    );
    assert!(
        tally.failed.is_empty(),
        "{}: {} fixture(s) failed: {:?}",
        group,
        tally.failed.len(),
        tally.failed
    );
}

#[test]
fn issue68_path_empty_segment_fixtures() {
    assert_fixture_group_parity("path-empty-segment", &[]);
}

#[test]
fn issue68_unquoted_forbidden_fixtures() {
    assert_fixture_group_parity("unquoted-forbidden", &[]);
}

/// A fresh, empty fixture directory and expected directory.
fn group_dirs(name: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "uf-group-{}-{}",
        name,
        if cfg!(feature = "serde") {
            "serde"
        } else {
            "plain"
        }
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (dir, expected) = (root.join("conf"), root.join("expected"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&expected).unwrap();
    (dir, expected)
}

/// uf05 of o3co/xx.hocon#170 with its `.error` sidecar, its text `conf`.
fn write_uf05(dir: &Path, expected: &Path, conf: &str) {
    std::fs::write(dir.join("uf05-colon-in-value.conf"), conf).unwrap();
    std::fs::write(
        expected.join("uf05-colon-in-value.error"),
        "Exception class: com.typesafe.config.ConfigException$Parse\n",
    )
    .unwrap();
}

/// A known gap whose fixture is not on disk is not yet published: no failure,
/// and the "listed gap passes" check does not fire. With the fixture on disk
/// the entry is an ordinary typed gap: it holds while uf05 is accepted, and
/// fails the run when uf05 is rejected (the gap closed) or fails another way.
/// The gaps here are made up: the group has none today.
#[test]
fn absent_known_gap_is_unpublished_until_on_disk() {
    const GAPS: &[Gap] = &[
        ("uf05", Outcome::Accepted, "sample"),
        ("uf06", Outcome::Accepted, "sample"),
    ];
    let (dir, expected) = group_dirs("two-state");
    let absent = check_group(&dir, &expected, GAPS);
    assert!(absent.failed.is_empty());
    assert!(absent.known_gaps.is_empty());
    assert_eq!(absent.unpublished, ["uf05", "uf06"]);

    write_uf05(&dir, &expected, "a = x y\n");
    let present = check_group(&dir, &expected, GAPS);
    assert_eq!(present.known_gaps, ["uf05"]);
    assert!(present.failed.is_empty());
    assert!(!present.unpublished.contains(&"uf05"));

    // The gap closes: rs.hocon rejects uf05. The listed gap fails the run.
    write_uf05(&dir, &expected, "a = x`y\n");
    let closed = check_group(&dir, &expected, GAPS);
    assert_eq!(closed.failed, ["uf05"]);
    assert!(closed.known_gaps.is_empty());

    // Another failure: uf05 with a -expected.json sidecar that rs.hocon
    // rejects is not the listed gap.
    std::fs::remove_file(expected.join("uf05-colon-in-value.error")).unwrap();
    std::fs::write(expected.join("uf05-colon-in-value-expected.json"), "{}").unwrap();
    let other = check_group(&dir, &expected, GAPS);
    assert_eq!(other.failed, ["uf05"]);
    assert!(other.known_gaps.is_empty());
}
