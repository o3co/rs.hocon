//! S18.4 — string value with no unit → default unit — conformance tests.
//!
//! Runs every fixture in xx.hocon testdata/hocon/units-default/ (fetched by
//! `make testdata`). No expected sidecars — per-impl assertions carry the
//! assertion burden (the xx.hocon generator does not yet support accessor-time
//! output capture; see spec §Test strategy), so every fixture on disk must have
//! an entry in [`OVERRIDES`].
//!
//! Coverage:
//!   ud01-ud08  Duration family (bare int, WS variants, fractional, negative, regression)
//!   up01-up05  Period family  (bare int, WS, fractional-rejected, negative, regression)
//!   ub01-ub06  Bytes family   (bare int, WS, fractional-truncated, negative-accessor, unit, empty)
//!   un01-un03  Cross-family negative edge cases (empty, WS-only, unit-only)
//!   ud09-ud11, ub07-ub08  E20 exact decimal unit arithmetic
//!   ud12-ud13  E21 a duration past the representable range is an error
//!   ud14-ud20, ub09-ub13  E20 exponent forms in unit values

#[path = "common/fixtures.rs"]
mod fixtures;

const GROUP: &str = "units-default";

// ── Fixture runner ────────────────────────────────────────────────────────────

/// units-default has no sidecars (the xx.hocon generator does not capture
/// accessor-time output), so a fixture must parse and must have an override:
/// one on disk without an override fails, since nothing would check it.
fn run_fixture(stem: &str) {
    let fp = fixtures::hocon_dir(GROUP).join(format!("{stem}.conf"));
    let cfg =
        hocon::parse_file(&fp).unwrap_or_else(|e| panic!("{GROUP}/{stem}: failed to load: {e}"));
    let Some((_, check)) = OVERRIDES.iter().find(|(id, _)| *id == fixtures::id(stem)) else {
        panic!("{GROUP}/{stem}: no override asserts this fixture — add one to OVERRIDES");
    };
    check(&cfg);
}

/// Runs every `units-default/*.conf`. Fails when the directory is missing or empty
/// (a broken fetch).
#[test]
fn units_default_fixtures() {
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
    ("ud01", ud01_duration_bare),
    ("ud02", ud02_duration_leading_ws),
    ("ud03", ud03_duration_trailing_ws),
    ("ud04", ud04_duration_both_ws),
    ("ud05", ud05_duration_fractional),
    ("ud06", ud06_duration_negative),
    ("ud07", ud07_duration_with_unit),
    ("ud08", ud08_duration_ws_between),
    ("up01", up01_period_bare),
    ("up02", up02_period_leading_trailing_ws),
    ("up03", up03_period_fractional_rejected),
    ("up04", up04_period_negative),
    ("up05", up05_period_with_unit),
    ("ub01", ub01_bytes_bare),
    ("ub02", ub02_bytes_leading_trailing_ws),
    ("ub03", ub03_bytes_fractional_truncated),
    ("ub04", ub04_bytes_negative_accessor_rejects),
    ("ub05", ub05_bytes_with_unit),
    ("ub06", ub06_bytes_empty_rejected),
    ("un01", un01_empty_duration),
    ("un02", un02_ws_only_duration),
    ("un03", un03_unit_only_duration),
    ("ud09", ud09_duration_fractional_exact),
    ("ud10", ud10_duration_fractional_exact_hours),
    ("ud11", ud11_duration_fractional_exact_no_unit),
    ("ub07", ub07_bytes_fractional_unit_truncated),
    ("ub08", ub08_bytes_fractional_unit_exact),
    ("ud12", ud12_duration_overflow_rejected),
    ("ud13", ud13_duration_overflow_fractional_rejected),
    ("ud14", ud14_duration_exponent_unit),
    ("ud15", ud15_duration_exponent_fraction),
    ("ud16", ud16_duration_exponent_no_unit),
    ("ud17", ud17_duration_exponent_number_value),
    ("ud18", ud18_duration_negative_exponent),
    ("ud19", ud19_duration_exponent_overflow),
    ("ud20", ud20_duration_exponent_bad_mantissa),
    ("ub09", ub09_bytes_exponent_unit),
    ("ub10", ub10_bytes_exponent_no_unit),
    ("ub11", ub11_bytes_exponent_binary),
    ("ub12", ub12_bytes_negative_exponent_truncated),
    ("ub13", ub13_bytes_exponent_overflow),
];

// ─────────────────────────────────────────────────────────────────────────────
// Duration family (ud01–ud08)
// ─────────────────────────────────────────────────────────────────────────────

/// ud01: bare integer string → 500 ms (default unit).
fn ud01_duration_bare(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud01: bare '500' must default to 500 ms"
    );
}

/// ud02: leading whitespace before number → still 500 ms.
fn ud02_duration_leading_ws(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud02: leading-WS '\" 500\"' must default to 500 ms"
    );
}

/// ud03: trailing whitespace after number → still 500 ms.
fn ud03_duration_trailing_ws(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud03: trailing-WS '\"500 \"' must default to 500 ms"
    );
}

/// ud04: leading + trailing whitespace → still 500 ms.
fn ud04_duration_both_ws(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud04: both-WS '\" 500 \"' must default to 500 ms"
    );
}

/// ud05: fractional bare string → 500_500_000 nanos (Lightbend Double×nanos_per_unit).
///
/// Lightbend-faithful: duration accepts fractional; `"500.5"` with ms default =
/// 500.5 × 1_000_000 ns = 500_500_000 ns.
fn ud05_duration_fractional(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap().as_nanos(),
        500_500_000,
        "ud05: fractional '500.5' must yield 500_500_000 nanos (Lightbend Double path)"
    );
}

/// ud06: negative bare string → Err (rs-specific limitation).
///
/// rs-specific: `std::time::Duration` is unsigned. Lightbend's `java.time.Duration` is
/// signed. For `"-500"` rs.hocon returns `Err` rather than −500 ms. This is a documented
/// rs-specific divergence; see CHANGELOG.
fn ud06_duration_negative(cfg: &hocon::Config) {
    assert!(
        cfg.get_duration("t").is_err(),
        // rs-specific: std::time::Duration cannot represent negative durations.
        // Lightbend java.time.Duration CAN represent negatives. See CHANGELOG.
        "ud06 (rs-specific): get_duration(\"-500\") must Err (std::time::Duration is unsigned)"
    );
}

/// ud07: string with explicit unit `"500ms"` → 500 ms (regression guard for existing path).
fn ud07_duration_with_unit(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud07 (regression): explicit unit '500ms' must still parse correctly"
    );
}

/// ud08: WS between number and unit `"500 ms"` → 500 ms (regression guard).
fn ud08_duration_ws_between(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(500),
        "ud08 (regression): WS between number and unit must parse correctly"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Period family (up01–up05)
// ─────────────────────────────────────────────────────────────────────────────

/// up01: bare integer string → 7 days (default unit = days, HOCON.md L1321).
fn up01_period_bare(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_period("p").unwrap(),
        hocon::Period::new(0, 0, 7),
        "up01: bare '7' must default to 7 days"
    );
}

/// up02: leading + trailing whitespace → still 7 days.
fn up02_period_leading_trailing_ws(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_period("p").unwrap(),
        hocon::Period::new(0, 0, 7),
        "up02: whitespace-padded '\" 7 \"' must default to 7 days"
    );
}

/// up03: fractional string `"7.5"` → Err (period is integer-only, Lightbend Integer.parseInt).
fn up03_period_fractional_rejected(cfg: &hocon::Config) {
    assert!(
        cfg.get_period("p").is_err(),
        "up03: fractional '7.5' must Err (period is integer-only per Lightbend Integer.parseInt)"
    );
}

/// up04: negative `"-7"` → Period { years:0, months:0, days:-7 } — period allows negative at accessor (Lightbend).
fn up04_period_negative(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_period("p").unwrap(),
        hocon::Period::new(0, 0, -7),
        "up04: negative '-7' must yield Period {{ years:0, months:0, days:-7 }}"
    );
}

/// up05: `"7w"` → Period { years:0, months:0, days:49 } (regression guard: explicit weeks unit).
fn up05_period_with_unit(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_period("p").unwrap(),
        hocon::Period::new(0, 0, 49),
        "up05 (regression): '7w' must yield Period {{ years:0, months:0, days:49 }}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Bytes family (ub01–ub06)
// ─────────────────────────────────────────────────────────────────────────────

/// ub01: bare integer string `"1024"` → 1024 bytes (default unit = bytes).
fn ub01_bytes_bare(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1024,
        "ub01: bare '1024' must default to 1024 bytes"
    );
}

/// ub02: whitespace-padded `" 1024 "` → 1024 bytes.
fn ub02_bytes_leading_trailing_ws(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1024,
        "ub02: whitespace-padded '\" 1024 \"' must yield 1024 bytes"
    );
}

/// ub03: fractional `"1024.5"` → 1024 bytes (truncated, Lightbend BigDecimal.toBigInteger).
fn ub03_bytes_fractional_truncated(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1024,
        "ub03: fractional '1024.5' must truncate to 1024 bytes (not round to 1025)"
    );
}

/// ub04: negative `"-1"` → Err at accessor (Lightbend positive-only invariant on byte sizes).
fn ub04_bytes_negative_accessor_rejects(cfg: &hocon::Config) {
    assert!(
        cfg.get_bytes("b").is_err(),
        "ub04: negative byte size '-1' must Err at accessor (positive-only invariant)"
    );
}

/// ub05: `"1024K"` → 1_048_576 bytes (Lightbend ground truth: K = 1024 binary, HOCON.md L1385).
///
/// BREAKING since 1.3.0: K was previously treated as SI decimal (1_000), yielding
/// 1_024_000 for "1024K". Per HOCON.md L1385, single-letter K maps to powers of two
/// (1_024). Correct result: 1024 × 1024 = 1_048_576. See CHANGELOG.md for migration.
fn ub05_bytes_with_unit(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1_048_576,
        "ub05: '1024K' must yield 1_048_576 bytes (K = 1024 binary, HOCON.md L1385 Lightbend ground truth)"
    );
}

/// ub06: empty string `""` → Err (no number to parse, HOCON.md L1284).
fn ub06_bytes_empty_rejected(cfg: &hocon::Config) {
    assert!(
        cfg.get_bytes("b").is_err(),
        "ub06: empty string must Err (no number present)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Cross-family negative edge cases (un01–un03)
// ─────────────────────────────────────────────────────────────────────────────

/// un01: empty string `""` → getDuration Err (no number, HOCON.md L1284).
fn un01_empty_duration(cfg: &hocon::Config) {
    assert!(
        cfg.get_duration("t").is_err(),
        "un01: empty string must Err for getDuration"
    );
}

/// un02: whitespace-only string `"   "` → getDuration Err.
fn un02_ws_only_duration(cfg: &hocon::Config) {
    assert!(
        cfg.get_duration("t").is_err(),
        "un02: whitespace-only string must Err for getDuration"
    );
}

/// un03: unit-only string `"ms"` → getDuration Err (number is required per L1284).
fn un03_unit_only_duration(cfg: &hocon::Config) {
    assert!(
        cfg.get_duration("t").is_err(),
        "un03: unit-only 'ms' must Err for getDuration (number required)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// E20 — unit arithmetic is exact decimal (ud09–ud11, ub07–ub08)
// ─────────────────────────────────────────────────────────────────────────────

/// ud09: `"1.001s"` → exactly 1001 ms (float path gives 1000999999 ns).
fn ud09_duration_fractional_exact(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_nanos(1_001_000_000),
        "ud09 (E20): 1.001s must be exactly 1001 ms"
    );
}

/// ud10: `"2.3h"` → exactly 8280000 ms.
fn ud10_duration_fractional_exact_hours(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_millis(8_280_000),
        "ud10 (E20): 2.3h must be exactly 8280000 ms"
    );
}

/// ud11: `"1.001"` (no unit = ms) → exactly 1001000 ns.
fn ud11_duration_fractional_exact_no_unit(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_duration("t").unwrap(),
        std::time::Duration::from_nanos(1_001_000),
        "ud11 (E20): 1.001 (ms) must be exactly 1001000 ns"
    );
}

/// ub07: `"1.0009kB"` → 1000 (truncation toward zero, not rounding).
fn ub07_bytes_fractional_unit_truncated(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1000,
        "ub07 (E20): 1.0009kB must truncate to 1000"
    );
}

/// ub08: `"1.001kB"` → 1001 (exact before truncation; float gives 1000).
fn ub08_bytes_fractional_unit_exact(cfg: &hocon::Config) {
    assert_eq!(
        cfg.get_bytes("b").unwrap(),
        1001,
        "ub08 (E20): 1.001kB must be exactly 1001"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// E21 — a duration the implementation cannot represent is an error (ud12–ud13)
// ─────────────────────────────────────────────────────────────────────────────

/// ud12: `10^400` days (integer form) → Err.
fn ud12_duration_overflow_rejected(cfg: &hocon::Config) {
    let err = cfg.get_duration("t").unwrap_err();
    assert!(
        err.message.starts_with("duration too large"),
        "ud12 (E21): must Err as too large, got {}",
        err.message
    );
}

/// ud13: `10^400 + 0.5` days (fractional form) → Err.
fn ud13_duration_overflow_fractional_rejected(cfg: &hocon::Config) {
    let err = cfg.get_duration("t").unwrap_err();
    assert!(
        err.message.starts_with("duration too large"),
        "ud13 (E21): must Err as too large, got {}",
        err.message
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// E20 exponent forms (S18.2 / S18.4 / S18.1): ud14–ud20, ub09–ub13
// ─────────────────────────────────────────────────────────────────────────────

fn ms(n: u64) -> std::time::Duration {
    std::time::Duration::from_millis(n)
}

fn exp_duration(cfg: &hocon::Config, id: &str, expected: std::time::Duration) {
    assert_eq!(cfg.get_duration("t").unwrap(), expected, "{id}");
}

fn ud14_duration_exponent_unit(cfg: &hocon::Config) {
    exp_duration(cfg, "ud14", ms(100_000));
}

fn ud15_duration_exponent_fraction(cfg: &hocon::Config) {
    exp_duration(cfg, "ud15", ms(150_000));
}

fn ud16_duration_exponent_no_unit(cfg: &hocon::Config) {
    exp_duration(cfg, "ud16", ms(1000));
}

fn ud17_duration_exponent_number_value(cfg: &hocon::Config) {
    exp_duration(cfg, "ud17", ms(1000));
}

fn ud18_duration_negative_exponent(cfg: &hocon::Config) {
    exp_duration(cfg, "ud18", ms(1));
}

fn ud19_duration_exponent_overflow(cfg: &hocon::Config) {
    let err = cfg.get_duration("t").unwrap_err();
    assert!(
        err.message.starts_with("duration too large"),
        "ud19 (E21): {}",
        err.message
    );
}

fn ud20_duration_exponent_bad_mantissa(cfg: &hocon::Config) {
    assert!(cfg.get_duration("t").is_err(), "ud20");
}

fn ub09_bytes_exponent_unit(cfg: &hocon::Config) {
    assert_eq!(cfg.get_bytes("b").unwrap(), 1_000_000, "ub09");
}

fn ub10_bytes_exponent_no_unit(cfg: &hocon::Config) {
    assert_eq!(cfg.get_bytes("b").unwrap(), 1000, "ub10");
}

fn ub11_bytes_exponent_binary(cfg: &hocon::Config) {
    assert_eq!(cfg.get_bytes("b").unwrap(), 204_800, "ub11");
}

fn ub12_bytes_negative_exponent_truncated(cfg: &hocon::Config) {
    assert_eq!(cfg.get_bytes("b").unwrap(), 1, "ub12");
    assert_eq!(cfg.get_bytes("b2").unwrap(), 1000, "ub12");
}

fn ub13_bytes_exponent_overflow(cfg: &hocon::Config) {
    assert!(cfg.get_bytes("b").is_err(), "ub13");
}
