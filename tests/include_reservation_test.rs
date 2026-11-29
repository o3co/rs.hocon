//! S12.5 — `include` reserved at start of key path — conformance tests.
//! Fixtures: tests/testdata/hocon/include-reservation/ (ir01–ir14).
//! Sidecars:  tests/testdata/expected/include-reservation/.
//!
//! Convention:
//! - `.error` sidecar present → assert `parse_file_with_env(...).is_err()`
//! - `-expected.json` present → assert `parse_file_with_env(...).is_ok()` + compare JSON
//! - neither present → checked against KNOWN_LIGHTBEND_QUIRKS; error if not listed
//!   (an include-only helper — a stem ending in `-inner`, e.g. `ir05-inner` —
//!   is skipped: only another fixture includes it)
//!
//! ir03/ir04 have no xx.hocon sidecar (Lightbend silently accepts them
//! due to tokenizer quirk — see spec §Strict-spec posture). These are
//! listed in KNOWN_LIGHTBEND_QUIRKS and tested via per-impl override
//! functions that assert is_err() directly (strict HOCON.md compliance).

#[path = "common/fixtures.rs"]
mod fixtures;

use std::collections::HashMap;
use std::path::PathBuf;

const GROUP: &str = "include-reservation";

/// Fixtures that are intentionally missing a sidecar because the Lightbend reference
/// implementation silently accepts them (quirk, not a conformance gap).
/// rs.hocon enforces strict HOCON.md compliance; see `run_override` below.
const KNOWN_LIGHTBEND_QUIRKS: &[&str] =
    &["ir03-include-dot-foo-equals", "ir04-include-nested-object"];

// ── Paths ─────────────────────────────────────────────────────────────────────

fn fixture_dir() -> PathBuf {
    fixtures::hocon_dir(GROUP)
}

fn expected_dir() -> PathBuf {
    fixtures::expected_dir(GROUP)
}

fn fixture_path(stem: &str) -> PathBuf {
    fixture_dir().join(format!("{}.conf", stem))
}

fn error_sidecar_path(stem: &str) -> PathBuf {
    expected_dir().join(format!("{}.error", stem))
}

fn expected_json_path(stem: &str) -> PathBuf {
    expected_dir().join(format!("{}-expected.json", stem))
}

// ── JSON helpers (mirrors concat_errors_test.rs) ──────────────────────────────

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
                        return serde_json::json!(n);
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
        _ => panic!("hocon_to_json: unknown HoconValue variant: {:?}", v),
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

// ── Fixture runner ────────────────────────────────────────────────────────────

fn run_fixture(stem: &str) {
    let fp = fixture_path(stem);
    let ep = error_sidecar_path(stem);
    let jp = expected_json_path(stem);

    let has_error = ep.exists();
    let has_json = jp.exists();

    if !has_error && !has_json {
        if stem.ends_with("-inner") {
            return;
        }
        if KNOWN_LIGHTBEND_QUIRKS.contains(&stem) {
            eprintln!(
                "note: include-reservation/{}.conf is a known Lightbend quirk — \
                 skipping Lightbend-sidecar validation (per-impl override test applies instead)",
                stem
            );
            return;
        }
        panic!(
            "include-reservation/{stem}.conf has no expected sidecar (.error or -expected.json).\n\
             Run `make testdata` first to fetch expected sidecars from xx.hocon.\n\
             If this fixture is intentionally unsupported by Lightbend, add \"{stem}\" to \
             KNOWN_LIGHTBEND_QUIRKS in tests/include_reservation_test.rs."
        );
    }

    let env: HashMap<String, String> = HashMap::new();
    let result = hocon::parse_file_with_env(&fp, &env);

    if has_error {
        assert!(
            result.is_err(),
            "include-reservation {}: expected parse/resolve error but got Ok (fixture: {})",
            stem,
            fp.display()
        );
    } else {
        // has_json
        let cfg = result.unwrap_or_else(|e| {
            panic!(
                "include-reservation {}: unexpected error {:?} (fixture: {})",
                stem,
                e,
                fp.display()
            )
        });
        let got = config_to_json(&cfg);

        let json_src = std::fs::read_to_string(&jp)
            .unwrap_or_else(|e| panic!("failed to read expected JSON {}: {}", jp.display(), e));
        let expected: serde_json::Value = serde_json::from_str(&json_src)
            .unwrap_or_else(|e| panic!("invalid JSON in {}: {}", jp.display(), e));
        let expected = normalize(&expected);

        assert_eq!(
            got,
            expected,
            "include-reservation {}: output mismatch\n  got:      {}\n  expected: {}",
            stem,
            serde_json::to_string_pretty(&got).unwrap(),
            serde_json::to_string_pretty(&expected).unwrap(),
        );
    }
}

// ── Per-impl overrides for Lightbend quirks ───────────────────────────────────

/// Impl-specific assertions beyond the sidecar check, keyed by fixture ID.
fn run_override(stem: &str) {
    let env: HashMap<String, String> = HashMap::new();
    match fixtures::id(stem) {
        // ir03 per-impl: rs.hocon strictly enforces S12.5 — `include.foo = 1` must fail.
        "ir03" => assert!(
            hocon::parse_file_with_env(fixture_path(stem), &env).is_err(),
            "ir03: include.foo = 1 must be a parse error (S12.5, HOCON.md L570)"
        ),
        // ir04 per-impl: rs.hocon strictly enforces S12.5 — `a = { include.bar = 1 }` must fail.
        "ir04" => assert!(
            hocon::parse_file_with_env(fixture_path(stem), &env).is_err(),
            "ir04: a = {{ include.bar = 1 }} must be a parse error (S12.5, HOCON.md L570)"
        ),
        _ => {}
    }
}

const OVERRIDES: &[&str] = &["ir03", "ir04"];

// ── Every fixture in the group ───────────────────────────────────────────────

/// Runs every `include-reservation/*.conf` fetched from xx.hocon, so a
/// fixture xx.hocon adds is run without a change here. Fails when the
/// directory is missing or empty (a broken fetch).
#[test]
fn include_reservation_fixtures() {
    let stems = fixtures::stems(GROUP, "conf");
    fixtures::check_keys_on_disk(GROUP, &stems, KNOWN_LIGHTBEND_QUIRKS.iter().copied());
    fixtures::check_keys_on_disk(GROUP, &stems, OVERRIDES.iter().copied());
    fixtures::run_all(GROUP, &stems, |stem| {
        run_fixture(stem);
        if !stem.ends_with("-inner") {
            run_override(stem);
        }
    });
}
