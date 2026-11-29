//! S3.1 conformance — empty-file fixtures from xx.hocon.
//!
//! Every empty-file fixture parses to the empty object `{}` per HOCON.md §Omit
//! root braces L134-136 (L130-132 is the JSON baseline, not HOCON-normative).
//! Runs every fixture in tests/testdata/hocon/empty-file/ (fetched by
//! `make testdata`) against its sidecar in tests/testdata/expected/empty-file/
//! — the `-expected.json` sidecars contain `{}` and are normative as-is; the
//! former per-impl override list (assert-error) was revoked 2026-07-23
//! (xx.hocon E10).

#[path = "common/fixtures.rs"]
mod fixtures;

const GROUP: &str = "empty-file";

// ── Fixture runner ────────────────────────────────────────────────────────────

/// The generic sidecar check, then the fixture's override if it has one.
fn run_fixture(stem: &str) {
    let cfg = fixtures::sidecar_check(GROUP, stem)
        .unwrap_or_else(|| panic!("{GROUP}/{stem}: an empty file must parse, not error"));
    // The sidecar is `{}`; also check the keys directly, as config_to_json
    // only sees keys `get` can reach.
    let keys = cfg.keys();
    assert!(
        keys.is_empty(),
        "S3.1 conformance: {stem}.conf must produce an empty config, got keys {keys:?}"
    );
}

/// Runs every `empty-file/*.conf`. Fails when the directory is missing or
/// empty (a broken fetch).
#[test]
fn empty_file_fixtures() {
    let stems = fixtures::stems(GROUP, "conf");
    fixtures::run_all(GROUP, &stems, run_fixture);
}
