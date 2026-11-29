//! S13c — env-var list expansion `${X[]}` / `${?X[]}` conformance tests.
//!
//! Fixtures loaded from `tests/testdata/hocon/env-var-list/` (synced from
//! xx.hocon via `make testdata`). Expected JSON from
//! `tests/testdata/expected/env-var-list/` (also synced via `make testdata`).
//! Both directories are populated by the Makefile's tarball fetch from xx.hocon
//! main and persisted under the crate root so CI (which only checks out
//! rs.hocon) can resolve them without depending on a sibling xx.hocon worktree.
//!
//! Env injection uses `parse_file_with_env` (hermetic — no `std::env::set_var`).

#[path = "common/fixtures.rs"]
mod fixtures;

use hocon::HoconValue;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const GROUP: &str = "env-var-list";

// ── Paths ─────────────────────────────────────────────────────────────────────

fn fixture_dir() -> PathBuf {
    fixtures::hocon_dir(GROUP)
}

fn expected_dir() -> PathBuf {
    // Synced by `make testdata` from xx.hocon main into a crate-local path so CI
    // (which only checks out rs.hocon, no sibling xx.hocon worktree) can find it.
    fixtures::expected_dir(GROUP)
}

fn fixture_path(name: &str) -> PathBuf {
    fixture_dir().join(format!("{}.conf", name))
}

fn env_path(name: &str) -> PathBuf {
    fixture_dir().join(format!("{}.env", name))
}

fn expected_path(name: &str) -> PathBuf {
    expected_dir().join(format!("{}-expected.json", name))
}

// ── Sidecar parser ────────────────────────────────────────────────────────────

/// Parse a KEY=VALUE sidecar file into a `HashMap<String, String>`.
///
/// Rules:
/// - Lines beginning with `#` (after optional leading ASCII space/tab) are comments.
/// - Blank lines are ignored.
/// - `KEY=VALUE` — value is everything after the first `=`; value may be empty.
/// - Keys and values are NOT unquoted / unescaped (fixtures use plain ASCII).
fn parse_env_sidecar(path: &std::path::Path) -> HashMap<String, String> {
    let content = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read env sidecar {}: {}", path.display(), e));
    let mut map = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(eq) = trimmed.find('=') {
            let key = trimmed[..eq].to_string();
            let val = trimmed[eq + 1..].to_string();
            map.insert(key, val);
        }
    }
    map
}

// ── JSON helpers (mirrors lightbend_test.rs) ─────────────────────────────────

fn normalize(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(map) => {
            let mut m = serde_json::Map::new();
            for (k, val) in map {
                m.insert(k.clone(), normalize(val));
            }
            serde_json::Value::Object(m)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(normalize).collect())
        }
        serde_json::Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            serde_json::json!(f)
        }
        other => other.clone(),
    }
}

fn hocon_to_json(v: &hocon::HoconValue) -> serde_json::Value {
    match v {
        hocon::HoconValue::Object(map) => {
            let mut m = serde_json::Map::new();
            for (k, val) in map {
                m.insert(k.clone(), hocon_to_json(val));
            }
            serde_json::Value::Object(m)
        }
        hocon::HoconValue::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(hocon_to_json).collect())
        }
        hocon::HoconValue::Scalar(sv) => match sv.value_type {
            hocon::ScalarType::Null => serde_json::Value::Null,
            hocon::ScalarType::Boolean => serde_json::Value::Bool(sv.raw == "true"),
            hocon::ScalarType::Number => {
                if !sv.raw.contains('.') && !sv.raw.contains('e') && !sv.raw.contains('E') {
                    if let Ok(n) = sv.raw.parse::<i64>() {
                        return serde_json::json!(n as f64);
                    }
                }
                if let Ok(f) = sv.raw.parse::<f64>() {
                    return serde_json::json!(f);
                }
                serde_json::Value::String(sv.raw.clone())
            }
            hocon::ScalarType::String => serde_json::Value::String(sv.raw.clone()),
            _ => serde_json::Value::String(sv.raw.clone()),
        },
        _ => unreachable!("unknown HoconValue variant"),
    }
}

fn key_to_lookup_path(key: &str) -> String {
    if key.is_empty()
        || key.contains('.')
        || key.contains('"')
        || key.contains('\\')
        || key.contains(' ')
        || key.contains('\t')
    {
        let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", escaped)
    } else {
        key.to_string()
    }
}

fn config_to_json(config: &hocon::Config) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for key in config.keys() {
        let path = key_to_lookup_path(key);
        if let Some(val) = config.get(&path) {
            m.insert(key.to_string(), hocon_to_json(val));
        }
    }
    normalize(&serde_json::Value::Object(m))
}

// ── Fixture helpers ───────────────────────────────────────────────────────────

/// Fixtures with no `.env` sidecar by design: ev12c routes through native
/// Lightbend (xx.hocon docs/fixture-conventions.md, "Hybrid mode").
const NO_ENV_SIDECAR: &[&str] = &["ev12c"];

/// Parses a fixture with its `.env` sidecar as the whole environment. Only a
/// [`NO_ENV_SIDECAR`] fixture may lack one (it gets an empty environment);
/// for any other, a missing sidecar is a broken fetch and fails.
fn parse_fixture_with_env(name: &str) -> Result<hocon::Config, hocon::HoconError> {
    let ep = env_path(name);
    let env = if NO_ENV_SIDECAR.contains(&fixtures::id(name)) {
        HashMap::new()
    } else {
        assert!(
            ep.exists(),
            "env-var-list/{name}: missing .env sidecar {} — run `make testdata`",
            ep.display()
        );
        parse_env_sidecar(&ep)
    };
    hocon::parse_file_with_env(fixture_path(name), &env)
}

fn load_expected_json(name: &str) -> serde_json::Value {
    let path = expected_path(name);
    let s = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read expected {}: {}", path.display(), e));
    let v: serde_json::Value = serde_json::from_str(&s)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {}", path.display(), e));
    normalize(&v)
}

fn assert_fixture_matches(name: &str) {
    let cfg = parse_fixture_with_env(name)
        .unwrap_or_else(|e| panic!("s13c {}: unexpected parse/resolve error: {:?}", name, e));
    let got = config_to_json(&cfg);
    let expected = load_expected_json(name);
    assert_eq!(
        got,
        expected,
        "s13c {}: output mismatch\n  got:      {}\n  expected: {}",
        name,
        serde_json::to_string_pretty(&got).unwrap(),
        serde_json::to_string_pretty(&expected).unwrap(),
    );
}

// ── Every fixture in the group ───────────────────────────────────────────────

/// The generic check: a fixture with an `.error` sidecar must fail to
/// parse/resolve, one with a `-expected.json` sidecar must match it. A
/// fixture with neither fails — except an include-only helper (a stem ending
/// in `-inner`, e.g. `ev11-inner`), which only another fixture includes.
fn run_fixture(stem: &str) {
    let has_error = expected_dir().join(format!("{}.error", stem)).exists();
    let has_json = expected_path(stem).exists();
    match (has_error, has_json) {
        (false, false) if stem.ends_with("-inner") => {}
        (true, false) => {
            let result = parse_fixture_with_env(stem);
            assert!(
                result.is_err(),
                "s13c {}: expected an error (.error sidecar), got Ok",
                stem
            );
        }
        (false, true) => assert_fixture_matches(stem),
        _ => panic!(
            "s13c {}: expected exactly one sidecar (.error xor -expected.json) — run `make testdata`",
            stem
        ),
    }
}

/// Impl-specific assertions beyond the sidecar check, keyed by fixture ID.
/// An include-only helper shares its fixture's ID and is not one.
fn run_override(stem: &str) {
    if stem.ends_with("-inner") {
        return;
    }
    match fixtures::id(stem) {
        // ev03: required `${S13C_EV03_MY_LIST[]}` with no _0 → ResolveError
        // (not any error).
        "ev03" => {
            let result = parse_fixture_with_env(stem);
            assert!(
                matches!(result, Err(hocon::HoconError::Resolve(_))),
                "ev03: required list with no _0 must raise ResolveError, got: {:?}",
                result
            );
        }
        "ev12c" => ev12c_e6_cross_source_include_config_wins(stem),
        _ => {}
    }
}

const OVERRIDES: &[&str] = &["ev03", "ev12c"];

/// Runs every `env-var-list/*.conf` fetched from xx.hocon, so a fixture
/// xx.hocon adds is run without a change here. Fails when the directory is
/// missing or empty (a broken fetch).
#[test]
fn env_var_list_fixtures() {
    let stems = fixtures::stems(GROUP, "conf");
    fixtures::check_keys_on_disk(GROUP, &stems, OVERRIDES.iter().copied());
    fixtures::run_all(GROUP, &stems, |stem| {
        run_fixture(stem);
        run_override(stem);
    });
}

// ── Unit 8: S13c.5 — scalar env fallback suppressed when list_suffix=true ────

/// When `list_suffix=true` and config lookup misses AND no `_0` element exists,
/// the resolver must NOT fall through to the scalar env fallback.
/// Required form must raise ResolveError.
#[test]
fn s13c_s5_required_no_scalar_fallback() {
    let mut env = HashMap::new();
    env.insert("S13C_BARE".into(), "scalar".into());
    // No S13C_BARE_0 → list lookup finds nothing → must error (not "scalar").
    let result = hocon::parse_with_env("x = ${S13C_BARE[]}", &env);
    assert!(
        matches!(result, Err(hocon::HoconError::Resolve(_))),
        "S13c.5: required list with no _0 must raise ResolveError even when bare key exists, got: {:?}",
        result
    );
}

/// Optional form with `list_suffix=true` and no `_0` → key absent, not scalar fallback.
#[test]
fn s13c_s5_optional_no_scalar_fallback() {
    let mut env = HashMap::new();
    env.insert("S13C_BARE_OPT".into(), "scalar".into());
    // No S13C_BARE_OPT_0 → optional list lookup finds nothing → key removed.
    let cfg = hocon::parse_with_env("x = ${?S13C_BARE_OPT[]}", &env)
        .expect("s13c.5: optional list with no _0 must parse OK (key dropped)");
    // x must be absent (not "scalar")
    assert!(
        cfg.get("x").is_none(),
        "S13c.5: optional list with no _0 must drop key (got {:?})",
        cfg.get("x")
    );
}

// ── Multi-agent-review regressions ───────────────────────────────────────────
//
// The following tests pin three bugs caught during /multi-agent-review of this
// branch (Codex Critical C1 + Important I1/I2; convergent with ts.hocon).

/// C1: `${X}` and `${X[]}` must NOT collide in the substitution cache.
///
/// Before the fix, the cache key was `segments_to_key(s.segments)` only, so
/// whichever form resolved first poisoned the cache for the other. Verified
/// in both directions to ensure neither path wins by accident.
#[test]
fn s13c_cache_disambiguation_scalar_then_list() {
    let mut env = HashMap::new();
    env.insert("S13C_CACHE_X".to_string(), "scalar-val".to_string());
    env.insert("S13C_CACHE_X_0".to_string(), "a".to_string());
    env.insert("S13C_CACHE_X_1".to_string(), "b".to_string());
    let cfg = hocon::parse_with_env("a = ${S13C_CACHE_X}\nb = ${S13C_CACHE_X[]}", &env)
        .expect("parse_with_env");
    assert_eq!(cfg.get_string("a").unwrap(), "scalar-val");
    let b = cfg.get_list("b").expect("b should be list");
    let texts: Vec<String> = b
        .iter()
        .map(|v| match v {
            HoconValue::Scalar(sv) => sv.raw.clone(),
            _ => panic!("expected scalar element in b"),
        })
        .collect();
    assert_eq!(texts, vec!["a", "b"]);
}

#[test]
fn s13c_cache_disambiguation_list_then_scalar() {
    let mut env = HashMap::new();
    env.insert("S13C_CACHE2_X".to_string(), "scalar-val".to_string());
    env.insert("S13C_CACHE2_X_0".to_string(), "a".to_string());
    env.insert("S13C_CACHE2_X_1".to_string(), "b".to_string());
    let cfg = hocon::parse_with_env("a = ${S13C_CACHE2_X[]}\nb = ${S13C_CACHE2_X}", &env)
        .expect("parse_with_env");
    let a = cfg.get_list("a").expect("a should be list");
    let texts: Vec<String> = a
        .iter()
        .map(|v| match v {
            HoconValue::Scalar(sv) => sv.raw.clone(),
            _ => panic!("expected scalar element in a"),
        })
        .collect();
    assert_eq!(texts, vec!["a", "b"]);
    assert_eq!(cfg.get_string("b").unwrap(), "scalar-val");
}

/// Bracket-quoted cache disambiguation (Copilot rs#88 round-1 finding).
///
/// `${"X[]"}` is a quoted segment whose literal text is `X[]`; resolved via
/// env lookup of the bare key `X[]` (no `_N` suffix expansion). `${X[]}` is the
/// list-suffix form on bare path `X`; resolved via env scan of `X_0, X_1, …`.
/// These two MUST occupy distinct cache slots — before the round-2 fix
/// (`segments_to_key` quote trigger gained `[` and `]`), both produced the
/// raw cache key `X[]` because `segments_to_key` didn't escape brackets.
/// Now `${"X[]"}` keys as `"X[]"` (quoted) and `${X[]}` keys as `X[]` (raw +
/// list_suffix `[]` append). This test pins both directions so the regression
/// would surface if either the bracket trigger or the `[]` append is removed.
#[test]
fn s13c_cache_disambiguation_quoted_brackets_then_list() {
    let mut env = HashMap::new();
    env.insert("X[]".to_string(), "literal-bracket-key".to_string());
    env.insert("X_0".to_string(), "first".to_string());
    env.insert("X_1".to_string(), "second".to_string());
    let cfg = hocon::parse_with_env("a = ${\"X[]\"}\nb = ${X[]}", &env).expect("parse_with_env");
    assert_eq!(cfg.get_string("a").unwrap(), "literal-bracket-key");
    let b = cfg
        .get_list("b")
        .expect("b should be list, not the cached scalar");
    let texts: Vec<String> = b
        .iter()
        .map(|v| match v {
            HoconValue::Scalar(sv) => sv.raw.clone(),
            _ => panic!("expected scalar element in b"),
        })
        .collect();
    assert_eq!(texts, vec!["first", "second"]);
}

#[test]
fn s13c_cache_disambiguation_list_then_quoted_brackets() {
    let mut env = HashMap::new();
    env.insert("X[]".to_string(), "literal-bracket-key".to_string());
    env.insert("X_0".to_string(), "first".to_string());
    env.insert("X_1".to_string(), "second".to_string());
    let cfg = hocon::parse_with_env("a = ${X[]}\nb = ${\"X[]\"}", &env).expect("parse_with_env");
    let a = cfg.get_list("a").expect("a should be list");
    let texts: Vec<String> = a
        .iter()
        .map(|v| match v {
            HoconValue::Scalar(sv) => sv.raw.clone(),
            _ => panic!("expected scalar element in a"),
        })
        .collect();
    assert_eq!(texts, vec!["first", "second"]);
    assert_eq!(
        cfg.get_string("b").unwrap(),
        "literal-bracket-key",
        "b should be scalar, not the cached list"
    );
}

/// `${X.[]}` must be rejected as empty-segment-before-suffix at parse time.
///
/// The empty-segment guard at the `'[' =>` arm fires when `!cur_started` (no
/// segment text is being accumulated), uniformly handling both `${[]}` (no
/// segments at all) and `${X.[]}` (trailing dot just reset cur_started but
/// segments already has entries from prior parsing).
///
/// Tests assert specifically `Err(HoconError::Parse(_))` rather than any error
/// because an empty env map could otherwise let resolution fail with
/// HoconError::Resolve and mask a lexer regression (Copilot review on rs#88).
#[test]
fn s13c_lex_trailing_dot_before_suffix_errors() {
    let env = HashMap::new();
    let err = hocon::parse_with_env("x = ${A.[]}", &env);
    assert!(
        matches!(err, Err(hocon::HoconError::Parse(_))),
        "expected HoconError::Parse for ${{A.[]}}, got {:?}",
        err
    );
}

#[test]
fn s13c_lex_trailing_dot_space_before_suffix_errors() {
    let env = HashMap::new();
    let err = hocon::parse_with_env("x = ${A . []}", &env);
    assert!(
        matches!(err, Err(hocon::HoconError::Parse(_))),
        "expected HoconError::Parse for ${{A . []}}, got {:?}",
        err
    );
}

/// E7 narrow-allow-list — only ASCII SPACE / TAB allowed before `[]`.
///
/// The `[` arm validates pending_ws and rejects any non-{space,tab} char.
/// General subst-body inter-segment whitespace is broader (S6 set: NBSP, CR,
/// Zs, BOM, …) but at the `[` arm we are strict per extra-spec E7.
///
/// Tests assert specifically `Err(HoconError::Parse(_))` for the same reason as
/// the trailing-dot tests above (Copilot review on rs#88).
#[test]
fn s13c_lex_nbsp_before_suffix_errors() {
    let env = HashMap::new();
    let err = hocon::parse_with_env("x = ${A\u{00A0}[]}", &env);
    assert!(
        matches!(err, Err(hocon::HoconError::Parse(_))),
        "expected HoconError::Parse for ${{A\\u00A0[]}} (NBSP), got {:?}",
        err
    );
}

#[test]
fn s13c_lex_cr_before_suffix_errors() {
    let env = HashMap::new();
    let err = hocon::parse_with_env("x = ${A\r[]}", &env);
    assert!(
        matches!(err, Err(hocon::HoconError::Parse(_))),
        "expected HoconError::Parse for ${{A\\r[]}} (CR), got {:?}",
        err
    );
}

#[test]
fn s13c_lex_zs_em_space_before_suffix_errors() {
    let env = HashMap::new();
    let err = hocon::parse_with_env("x = ${A\u{2003}[]}", &env);
    assert!(
        matches!(err, Err(hocon::HoconError::Parse(_))),
        "expected HoconError::Parse for ${{A\\u2003[]}} (em-space), got {:?}",
        err
    );
}

/// E7 positive sanity: ASCII space + tab should still pass.
#[test]
fn s13c_lex_e7_ascii_space_tab_before_suffix_ok() {
    let mut env = HashMap::new();
    env.insert("S13C_E7_OK_0".to_string(), "v".to_string());
    let cfg = hocon::parse_with_env("x = ${S13C_E7_OK []}", &env)
        .expect("space before [] should be accepted");
    assert!(cfg.has("x"));
    let cfg2 = hocon::parse_with_env("x = ${S13C_E7_OK\t[]}", &env)
        .expect("tab before [] should be accepted");
    assert!(cfg2.has("x"));
}

/// `${"a"[]}` — quoted segment followed by suffix. Sanity-pin positive.
#[test]
fn s13c_lex_quoted_segment_with_suffix_ok() {
    let mut env = HashMap::new();
    env.insert("a_0".to_string(), "v".to_string());
    let cfg = hocon::parse_with_env(r#"x = ${"a"[]}"#, &env)
        .expect("quoted segment + suffix should be accepted");
    let list = cfg.get_list("x").expect("x should be list");
    assert_eq!(list.len(), 1);
    match &list[0] {
        HoconValue::Scalar(sv) => assert_eq!(sv.raw, "v"),
        _ => panic!("expected scalar element"),
    }
}

// ── E6 cross-source: ev12c (xx.hocon#22) ─────────────────────────────────────

/// ev12c — E6 cross-source: `${X[]}` in an included file falls back to root
/// config when `X` is defined in the including (parent) file at root, AND
/// must win over a competing env-var list expansion candidate.
///
/// Fixture has no `.env` sidecar; this test seeds explicit env entries
/// (`S13C_EV12C_X_0 = "env-val"`) so the assertion proves resolver ORDER,
/// not just S14c.2 reachability. With config-first ordering (Lightbend 1.4.6
/// reference behavior) the result is `["root-val"]`; with a hypothetical
/// env-list-first ordering it would be `["env-val"]`.
///
/// `SubstitutionResolver::resolve_substitution` runs (in order): primary
/// lookup → S14c.2 original-path fallback → listSuffix env expansion →
/// scalar env fallback. The S14c.2 hit at root wins before the listSuffix
/// branch runs. Pinned here as a cross-impl regression after xx.hocon#22
/// (cluster C1) shipped the fixture.
fn ev12c_e6_cross_source_include_config_wins(stem: &str) {
    // Seed an env-list candidate that would beat config IF the resolver
    // erroneously consulted listSuffix before S14c.2. Per E6 / Lightbend 1.4.6
    // semantics, root config `S13C_EV12C_X = ["root-val"]` must win.
    let mut env = HashMap::new();
    env.insert("S13C_EV12C_X_0".to_string(), "env-val".to_string());

    let cfg = hocon::parse_file_with_env(fixture_path(stem), &env)
        .expect("ev12c: cross-source resolution should succeed");
    let got = config_to_json(&cfg);
    let expected = load_expected_json(stem);
    assert_eq!(
        got,
        expected,
        "ev12c: cross-source config-defined wins mismatch (env-list candidate present — \
         a failure here likely means listSuffix ran before S14c.2)\n  \
         got:      {}\n  expected: {}",
        serde_json::to_string_pretty(&got).unwrap(),
        serde_json::to_string_pretty(&expected).unwrap(),
    );
}

// Note: resolver-order unit test (spec OQ-4) was considered but dropped as
// redundant: ev05 already pins same-source config-wins-over-env (with sidecar
// env vars set), and ev12c above pins cross-source config-wins via S14c.2.
// Together they cover the full ordering: primary → S14c.2 → listSuffix.
