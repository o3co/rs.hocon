//! S21.4 — byte-single-letter conformance tests against xx.hocon fixtures.
//!
//! Runs every fixture in `tests/testdata/hocon/byte-single-letter/` (fetched by
//! `make testdata`), so a fixture xx.hocon adds is run without a change here.
//! Each fixture has a raw HOCON value (e.g. `b = "1K"`) plus a `-expected.json`
//! sidecar with the parsed string value; the generic check compares it.
//!
//! [`OVERRIDES`] additionally asserts `get_bytes()` output, which is the
//! per-impl accessor-time assertion (byte count is not captured in the sidecar —
//! the sidecar stores the raw parse output as a string value).

#[path = "common/fixtures.rs"]
mod fixtures;

const GROUP: &str = "byte-single-letter";

// ── Fixture runner ────────────────────────────────────────────────────────────

/// The generic sidecar check, then the fixture's override if it has one.
fn run_fixture(stem: &str) {
    if let Some(cfg) = fixtures::sidecar_check(GROUP, stem) {
        if let Some((_, check)) = OVERRIDES.iter().find(|(id, _)| *id == fixtures::id(stem)) {
            check(&cfg);
        }
    }
}

/// Runs every `byte-single-letter/*.conf`. Fails when the directory is missing or empty
/// (a broken fetch).
#[test]
fn byte_single_letter_fixtures() {
    let stems = fixtures::stems(GROUP, "conf");
    fixtures::check_keys_on_disk(GROUP, &stems, OVERRIDES.iter().map(|(id, _)| *id));
    fixtures::run_all(GROUP, &stems, run_fixture);
}

// ── Per-fixture overrides ─────────────────────────────────────────────────────

/// A fixture ID and the check run on its parsed config.
type Override = (&'static str, fn(&hocon::Config));

/// Fixture ID → the assertions beyond its sidecar check, run after it. An ID
/// not on disk is not yet published.
const OVERRIDES: &[Override] = &[
    ("bsl01", bsl01_bare_k_uppercase_is_1024),
    ("bsl02", bsl02_bare_k_lowercase_is_1024),
    ("bsl03", bsl03_bare_m_is_1048576),
    ("bsl04", bsl04_bare_g_is_1073741824),
    ("bsl05", bsl05_bare_t_is_1099511627776),
    ("bsl06", bsl06_bare_p_is_1125899906842624),
    ("bsl07", bsl07_bare_e_is_1152921504606846976),
    ("bsl08", bsl08_multiplier_1024k_is_1048576),
    ("bsl09", bsl09_fractional_k_is_512),
];

/// bsl01: `b = "1K"` → get_bytes = 1024.
fn bsl01_bare_k_uppercase_is_1024(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1024,
        "bsl01: '1K' must yield 1024 bytes (K=2^10, HOCON.md L1385)"
    );
}

/// bsl02: `b = "1k"` → get_bytes = 1024.
fn bsl02_bare_k_lowercase_is_1024(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1024,
        "bsl02: '1k' must yield 1024 bytes (k=2^10)"
    );
}

/// bsl03: `b = "1M"` → get_bytes = 1048576.
fn bsl03_bare_m_is_1048576(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_048_576,
        "bsl03: '1M' must yield 1_048_576 bytes (M=2^20)"
    );
}

/// bsl04: `b = "1G"` → get_bytes = 1073741824.
fn bsl04_bare_g_is_1073741824(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_073_741_824,
        "bsl04: '1G' must yield 1_073_741_824 bytes (G=2^30)"
    );
}

/// bsl05: `b = "1T"` → get_bytes = 1099511627776.
fn bsl05_bare_t_is_1099511627776(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_099_511_627_776,
        "bsl05: '1T' must yield 1_099_511_627_776 bytes (T=2^40)"
    );
}

/// bsl06: `b = "1P"` → get_bytes = 1125899906842624.
fn bsl06_bare_p_is_1125899906842624(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_125_899_906_842_624,
        "bsl06: '1P' must yield 1_125_899_906_842_624 bytes (P=2^50)"
    );
}

/// bsl07: `b = "1E"` → get_bytes = 1152921504606846976.
fn bsl07_bare_e_is_1152921504606846976(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_152_921_504_606_846_976,
        "bsl07: '1E' must yield 1_152_921_504_606_846_976 bytes (E=2^60)"
    );
}

/// bsl08: `b = "1024K"` → get_bytes = 1048576 (BREAKING: K=1024 not 1000).
fn bsl08_multiplier_1024k_is_1048576(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_048_576,
        "bsl08: '1024K' must yield 1_048_576 bytes (K=1024 binary, Lightbend ground truth)"
    );
}

/// bsl09: `b = "0.5K"` → get_bytes = 512 (fractional × binary K).
fn bsl09_fractional_k_is_512(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        512,
        "bsl09: '0.5K' must yield 512 bytes (0.5 × 1024)"
    );
}
