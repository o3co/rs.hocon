//! S15 cross-impl fixture tests.
//!
//! Runs every xx.hocon fixture in `testdata/hocon/numeric-obj-array/`
//! (fetched by `make testdata`), so a fixture xx.hocon adds is run without a
//! change here. Each fixture is checked against its sidecar: an `.error`
//! sidecar means parse/resolve must fail, a `-expected.json` sidecar means it
//! must parse to that JSON. The sidecar is Lightbend's output, which keeps a
//! numerically keyed object an object, so the o3co accessor-time conversion
//! (`get_list`) is asserted per fixture by [`OVERRIDES`].
//!
//! Per-fixture notes:
//! - na04: empty object → getList errors (S15.4 — not converted)
//! - na08: leading-zero key rejected (E2 divergence from Lightbend)
//! - na10a: leading-plus key rejected (E3 divergence)
//! - na10b: leading-minus-zero key rejected (E4 divergence)
//! - na12: no eligible keys → getList errors
//! - na03a/na03b: concat-side conversion (tested after resolver wiring)
//! - na03c/na03d: multi-piece concat (tested after resolver wiring)

#[path = "common/fixtures.rs"]
mod fixtures;

const GROUP: &str = "numeric-obj-array";

// ── Fixture runner ────────────────────────────────────────────────────────────

/// The generic sidecar check, then the fixture's override if it has one.
fn run_fixture(stem: &str) {
    if let Some(cfg) = fixtures::sidecar_check(GROUP, stem) {
        if let Some((_, check)) = OVERRIDES.iter().find(|(id, _)| *id == fixtures::id(stem)) {
            check(&cfg);
        }
    }
}

/// Runs every `numeric-obj-array/*.conf`. Fails when the directory is
/// missing or empty (a broken fetch).
#[test]
fn numeric_obj_array_fixtures() {
    let stems = fixtures::stems(GROUP, "conf");
    fixtures::check_keys_on_disk(GROUP, &stems, OVERRIDES.iter().map(|(id, _)| *id));
    fixtures::run_all(GROUP, &stems, run_fixture);
}

// ── Per-fixture overrides: the o3co accessor-time assertions ──────────────────

/// A fixture ID and the check run on its parsed config.
type Override = (&'static str, fn(&hocon::Config));

/// Fixture ID → the `get_list` / `get_config` assertions for it, run after
/// its sidecar check. An ID not on disk is not yet published.
const OVERRIDES: &[Override] = &[
    ("na01", na01_basic_get_list_returns_two_elements),
    (
        "na02",
        na02_lazy_get_config_still_works_and_get_list_also_works,
    ),
    ("na03a", na03a_concat_left_list_produces_three_elements),
    ("na03b", na03b_concat_right_list_produces_three_elements),
    (
        "na03c",
        na03c_concat_two_objs_produces_merged_object_or_list,
    ),
    ("na03d", na03d_concat_multi_piece_left_to_right_pairwise),
    ("na03e", na03e_multi_piece_overlap_pairwise_fold),
    ("na04", na04_empty_object_not_converted),
    ("na05", na05_non_int_keys_ignored),
    ("na06", na06_gaps_compacted),
    ("na07", na07_sorted_by_key),
    (
        "na08",
        na08_leading_zero_rejected_only_canonical_zero_eligible,
    ),
    ("na09", na09_negative_key_rejected),
    ("na10a", na10a_plus_sign_rejected),
    ("na10b", na10b_minus_zero_rejected),
    ("na11", na11_overflow_key_rejected),
    ("na12", na12_no_eligible_keys_errors),
];

fn scalar_raw(v: &hocon::HoconValue) -> &str {
    match v {
        hocon::HoconValue::Scalar(sv) => &sv.raw,
        other => panic!("expected Scalar, got {:?}", other),
    }
}

// ── na01: basic conversion (S15.1) ────────────────────────────────────────────

fn na01_basic_get_list_returns_two_elements(cfg: &hocon::Config) {
    let items = cfg
        .get_list("items")
        .expect("na01: getList on {\"0\":\"a\",\"1\":\"b\"} must succeed");
    assert_eq!(items.len(), 2, "na01: expected 2 elements");
    assert_eq!(scalar_raw(&items[0]), "a", "na01: items[0] must be \"a\"");
    assert_eq!(scalar_raw(&items[1]), "b", "na01: items[1] must be \"b\"");
}

// ── na02: laziness (S15.2) ────────────────────────────────────────────────────

fn na02_lazy_get_config_still_works_and_get_list_also_works(cfg: &hocon::Config) {
    // Object access must NOT be blocked even though the object is numeric-keyed
    assert!(
        cfg.get_config("items").is_ok(),
        "na02: get_config must still succeed (laziness preserved)"
    );
    // List access must trigger conversion
    let items = cfg
        .get_list("items")
        .expect("na02: getList must trigger lazy conversion");
    assert_eq!(items.len(), 2, "na02: expected 2 elements after conversion");
}

// ── na03a: concat-time conversion, left-literal-array (S15.3) ─────────────────

fn na03a_concat_left_list_produces_three_elements(cfg: &hocon::Config) {
    let items = cfg
        .get_list("arr")
        .expect("na03a: getList on concat result must succeed");
    // Expected: ["a", "x", "y"]
    assert_eq!(
        items.len(),
        3,
        "na03a: expected [\"a\",\"x\",\"y\"] (3 elements), got {:?}",
        items
    );
    assert_eq!(scalar_raw(&items[0]), "a", "na03a: items[0] must be \"a\"");
    assert_eq!(scalar_raw(&items[1]), "x", "na03a: items[1] must be \"x\"");
    assert_eq!(scalar_raw(&items[2]), "y", "na03a: items[2] must be \"y\"");
}

// ── na03b: concat-time conversion, right-literal-array (S15.3 symmetric) ──────

fn na03b_concat_right_list_produces_three_elements(cfg: &hocon::Config) {
    let items = cfg
        .get_list("arr")
        .expect("na03b: getList on concat result must succeed");
    // Expected: ["x", "y", "a"]
    assert_eq!(
        items.len(),
        3,
        "na03b: expected [\"x\",\"y\",\"a\"] (3 elements), got {:?}",
        items
    );
    assert_eq!(scalar_raw(&items[0]), "x", "na03b: items[0] must be \"x\"");
    assert_eq!(scalar_raw(&items[1]), "y", "na03b: items[1] must be \"y\"");
    assert_eq!(scalar_raw(&items[2]), "a", "na03b: items[2] must be \"a\"");
}

// ── na03c: two-object concat NOT converted at concat time, BUT accessible as list ─

fn na03c_concat_two_objs_produces_merged_object_or_list(cfg: &hocon::Config) {
    // S10.3: obj+obj → deep-merge object. Accessor-side conversion then fires.
    // Expected: arr as object {"0":"x","1":"y","2":"z","3":"w"}, but since
    // all keys are numeric, get_list must succeed via accessor-time conversion.
    let items = cfg
        .get_list("arr")
        .expect("na03c: getList on merged numeric object must succeed via accessor conversion");
    // {"0":"x","1":"y","2":"z","3":"w"} → ["x","y","z","w"]
    assert_eq!(
        items.len(),
        4,
        "na03c: expected 4 elements, got {:?}",
        items
    );
    assert_eq!(scalar_raw(&items[0]), "x");
    assert_eq!(scalar_raw(&items[1]), "y");
    assert_eq!(scalar_raw(&items[2]), "z");
    assert_eq!(scalar_raw(&items[3]), "w");
}

// ── na03d: multi-piece concat, left-to-right pairwise (NORMATIVE) ──────────────

fn na03d_concat_multi_piece_left_to_right_pairwise(cfg: &hocon::Config) {
    // obj1=${0:x,1:y}, obj2={2:z,3:w}, arr=${obj1} ${obj2} [a]
    // Step 1: join(obj1, obj2) → {0:x,1:y,2:z,3:w} (object merge)
    // Step 2: join(merged, [a]) → numericObjectToArray(merged) → [x,y,z,w] ++ [a]
    // Expected: ["x","y","z","w","a"]
    let items = cfg
        .get_list("arr")
        .expect("na03d: getList on multi-piece concat must succeed");
    assert_eq!(
        items.len(),
        5,
        "na03d: NORMATIVE multi-piece: expected [\"x\",\"y\",\"z\",\"w\",\"a\"], got {:?}",
        items
    );
    assert_eq!(scalar_raw(&items[0]), "x");
    assert_eq!(scalar_raw(&items[1]), "y");
    assert_eq!(scalar_raw(&items[2]), "z");
    assert_eq!(scalar_raw(&items[3]), "w");
    assert_eq!(scalar_raw(&items[4]), "a");
}

// ── na03e: multi-piece concat with overlapping keys (pairwise fold regression guard) ─────

fn na03e_multi_piece_overlap_pairwise_fold(cfg: &hocon::Config) {
    // obj1={"0":"x","1":"y"}, obj2={"0":"z"}, arr=${obj1} ${obj2} [a]
    // Step 1: join(obj1, obj2) → object-merge → {"0":"z","1":"y"} (later "0" wins)
    // Step 2: join(merged, [a]) → numericObjectToArray(merged) → ["z","y"] ++ ["a"]
    // Expected: ["z","y","a"]
    //
    // A single-pass loop that converts each Object element independently produces
    // wrong ["x","y","z","a"]. This fixture is the regression guard added after
    // multi-reviewer code review (2026-05-16).
    let items = cfg
        .get_list("arr")
        .expect("na03e: getList on multi-piece overlap concat must succeed");
    assert_eq!(
        items.len(),
        3,
        "na03e: NORMATIVE pairwise fold: expected [\"z\",\"y\",\"a\"], got {:?}",
        items
    );
    assert_eq!(
        scalar_raw(&items[0]),
        "z",
        "na03e: items[0] must be \"z\" (later obj2 key wins)"
    );
    assert_eq!(scalar_raw(&items[1]), "y", "na03e: items[1] must be \"y\"");
    assert_eq!(scalar_raw(&items[2]), "a", "na03e: items[2] must be \"a\"");
}

// ── na04: empty object NOT converted (S15.4) ──────────────────────────────────

fn na04_empty_object_not_converted(cfg: &hocon::Config) {
    assert!(
        cfg.get_list("items").is_err(),
        "na04: empty object must NOT convert — getList must return an error"
    );
}

// ── na05: non-integer keys ignored (S15.5) ────────────────────────────────────

fn na05_non_int_keys_ignored(cfg: &hocon::Config) {
    let items = cfg
        .get_list("items")
        .expect("na05: getList must succeed ignoring non-int key \"foo\"");
    assert_eq!(
        items.len(),
        2,
        "na05: only keys \"0\" and \"1\" are eligible"
    );
    assert_eq!(scalar_raw(&items[0]), "a");
    assert_eq!(scalar_raw(&items[1]), "c");
}

// ── na06: gaps compacted (S15.6) ──────────────────────────────────────────────

fn na06_gaps_compacted(cfg: &hocon::Config) {
    let items = cfg
        .get_list("items")
        .expect("na06: getList on gapped keys must succeed");
    assert_eq!(
        items.len(),
        2,
        "na06: keys 0+2 → 2-element array (gap compacted)"
    );
    assert_eq!(scalar_raw(&items[0]), "a");
    assert_eq!(scalar_raw(&items[1]), "c");
}

// ── na07: sort by integer key (S15.7) ─────────────────────────────────────────

fn na07_sorted_by_key(cfg: &hocon::Config) {
    let items = cfg
        .get_list("items")
        .expect("na07: getList on reversed-key object must succeed");
    assert_eq!(items.len(), 2, "na07: expected 2 elements");
    assert_eq!(scalar_raw(&items[0]), "a", "na07: key 0 comes first");
    assert_eq!(scalar_raw(&items[1]), "b", "na07: key 1 comes second");
}

// ── na08: leading-zero rejected (E2 — o3co divergence from Lightbend) ─────────

fn na08_leading_zero_rejected_only_canonical_zero_eligible(cfg: &hocon::Config) {
    // "00" is non-canonical → rejected. Only "0" is eligible → ["b"]
    let items = cfg
        .get_list("items")
        .expect("na08: getList must succeed with only key \"0\" eligible");
    assert_eq!(items.len(), 1, "na08: only \"0\" eligible → 1 element");
    assert_eq!(scalar_raw(&items[0]), "b");
}

// ── na09: negative keys rejected (Lightbend-aligned) ─────────────────────────

fn na09_negative_key_rejected(cfg: &hocon::Config) {
    // "-1" rejected. Only "0" eligible → ["b"]
    let items = cfg
        .get_list("items")
        .expect("na09: getList must succeed with only key \"0\" eligible");
    assert_eq!(items.len(), 1, "na09: only \"0\" eligible → 1 element");
    assert_eq!(scalar_raw(&items[0]), "b");
}

// ── na10a: leading-plus rejected (E3 — o3co divergence from Lightbend) ────────

fn na10a_plus_sign_rejected(cfg: &hocon::Config) {
    // "+1" non-canonical → rejected. Only "0" eligible → ["b"]
    let items = cfg
        .get_list("items")
        .expect("na10a: getList must succeed with only key \"0\" eligible");
    assert_eq!(items.len(), 1, "na10a: only \"0\" eligible → 1 element");
    assert_eq!(scalar_raw(&items[0]), "b");
}

// ── na10b: minus-zero rejected (E4 — o3co divergence from Lightbend) ──────────

fn na10b_minus_zero_rejected(cfg: &hocon::Config) {
    // "-0" non-canonical → rejected. Only "0" eligible → ["b"]
    let items = cfg
        .get_list("items")
        .expect("na10b: getList must succeed with only key \"0\" eligible");
    assert_eq!(items.len(), 1, "na10b: only \"0\" eligible → 1 element");
    assert_eq!(scalar_raw(&items[0]), "b");
}

// ── na11: overflow rejected ───────────────────────────────────────────────────

fn na11_overflow_key_rejected(cfg: &hocon::Config) {
    // "99999999999" > i32::MAX → rejected. Only "0" eligible → ["b"]
    let items = cfg
        .get_list("items")
        .expect("na11: getList must succeed with only key \"0\" eligible");
    assert_eq!(items.len(), 1, "na11: only \"0\" eligible → 1 element");
    assert_eq!(scalar_raw(&items[0]), "b");
}

// ── na12: no eligible keys → error ───────────────────────────────────────────

fn na12_no_eligible_keys_errors(cfg: &hocon::Config) {
    assert!(
        cfg.get_list("items").is_err(),
        "na12: no integer keys → getList must return an error"
    );
}
