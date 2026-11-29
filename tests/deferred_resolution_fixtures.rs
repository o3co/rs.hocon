// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! Layer-2 E12 YAML scenario runner.
//!
//! Each scenario YAML in tests/testdata/hocon/deferred-resolution/ is driven
//! through the public hocon API and compared against Lightbend ground truth.

mod common;
use common::yaml_scenario::{Expect, Scenario, Step};

use hocon::{Config, HoconValue, ParseOptions, ResolveOptions, ScalarType};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DR_YAML_DIR: &str = "tests/testdata/hocon/deferred-resolution";
const DR_EXPECTED_DIR: &str = "tests/testdata/expected/deferred-resolution";

/// Scenarios skipped in the YAML runner with reasons.
/// Each entry: (scenario id prefix, reason).
const SCENARIO_SKIP: &[(&str, &str)] = &[
    (
        "dr17",
        "E11 package-include — covered by programmatic tests; YAML runner cannot register packages",
    ),
    (
        "dr12",
        "origin format differs from Lightbend — rs.hocon position info diverges; \
         resolution semantics covered by other error scenarios",
    ),
    // Scenarios that use fromMap as a source — gated on the `serde` feature.
    // Without `serde`, the runner emits a skip rather than a hard failure.
    // CI runs them under `cargo test --features serde`.
    #[cfg(not(feature = "serde"))]
    (
        "dr01",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
    #[cfg(not(feature = "serde"))]
    (
        "dr02",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
    #[cfg(not(feature = "serde"))]
    (
        "dr03",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
    #[cfg(not(feature = "serde"))]
    (
        "dr15",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
    #[cfg(not(feature = "serde"))]
    (
        "dr16",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
    #[cfg(not(feature = "serde"))]
    (
        "dr29",
        "fromMap source — requires the 'serde' feature (run `cargo test --features serde`)",
    ),
];

const XX139_KNOWN_GAP: &str = "o3co/xx.hocon#139 (resolution-model §8.3): a cycle of \
     optionals across a nested withFallback nests both fields instead of keeping the nested \
     value in the receiver's field only — fixed by the resolution layer (o3co/xx.hocon#67 \
     window); py: o3co/py.hocon#67";

const XX_WINDOW_KNOWN_GAP: &str = "xx.hocon window (#147/#150/#167): pending rs window port";

/// The message rs.hocon gives where these scenarios keep a stack next to a
/// list or a string instead of concatenating it.
const SAME_KIND_CONCAT: &str = "value concatenation requires same-kind operands";

/// The failure a known gap is expected to show. Each kind matches exactly one
/// `Failure` variant (see `GapKind::matches`), so a gap that fails some other
/// way is still counted.
#[derive(Clone, Copy, Debug)]
enum GapKind {
    /// The resolved tree differs from the expected JSON.
    JsonMismatch,
    /// `outcome: error` with this category, but every step succeeded.
    NoError { want: &'static str },
    /// `isResolved` is true where the scenario wants false.
    StillResolved,
    /// The error is raised at the expected step but is not of the expected
    /// category; its message contains `got`.
    WrongCategory {
        want: &'static str,
        got: &'static str,
    },
    /// A success scenario's step `step` raises an error containing `got`.
    StepError { step: usize, got: &'static str },
    /// The `expectError: NotResolved` getter at `path` does not raise
    /// NotResolved.
    GetterNotNotResolved { path: &'static str },
    /// The value or TypeError getter at `path` fails with a message
    /// containing `got`.
    Getter {
        path: &'static str,
        got: &'static str,
    },
}

impl GapKind {
    fn matches(self, failure: &Failure) -> bool {
        match (self, failure) {
            (GapKind::JsonMismatch, Failure::JsonMismatch(_)) => true,
            (GapKind::NoError { want }, Failure::NoError { category }) => {
                category.as_deref() == Some(want)
            }
            (
                GapKind::StillResolved,
                Failure::IsResolved {
                    got: true,
                    want: false,
                },
            ) => true,
            (GapKind::WrongCategory { want, got }, Failure::WrongCategory { category, msg }) => {
                category == want && msg.contains(got)
            }
            (GapKind::StepError { step, got }, Failure::StepError { step: s, msg }) => {
                *s == step && msg.contains(got)
            }
            (
                GapKind::GetterNotNotResolved { path },
                Failure::GetterNotNotResolved { path: p, .. },
            ) => p == path,
            (GapKind::Getter { path, got }, Failure::Getter { path: p, msg }) => {
                p == path && msg.contains(got)
            }
            _ => false,
        }
    }
}

const fn no_error(id: &'static str) -> (&'static str, &'static [GapKind], &'static str) {
    (
        id,
        &[GapKind::NoError {
            want: "NotResolved",
        }],
        XX_WINDOW_KNOWN_GAP,
    )
}

const fn concat_not_kept(id: &'static str) -> (&'static str, &'static [GapKind], &'static str) {
    (
        id,
        &[GapKind::WrongCategory {
            want: "NotResolved",
            got: SAME_KIND_CONCAT,
        }],
        XX_WINDOW_KNOWN_GAP,
    )
}

/// Scenarios rs.hocon does not pass yet: (scenario id, the failures it
/// shows, reason). Each is a strict expected failure: the scenario is a known
/// gap only when it fails exactly these ways, every failure observed matching
/// a listed kind and every listed kind observed. Any other failure (another
/// kind, step or path, a malformed scenario) is counted, and so is a scenario
/// that passes or no longer shows a listed failure, so the entry is updated or
/// removed as the gap closes. Matched on the exact scenario id; an entry whose
/// scenario is not on disk has no effect.
const SCENARIO_KNOWN_GAPS: &[(&str, &[GapKind], &str)] = &[
    ("dr31", &[GapKind::JsonMismatch], XX139_KNOWN_GAP),
    ("dr32", &[GapKind::JsonMismatch], XX139_KNOWN_GAP),
    no_error("dr36"),
    no_error("dr37"),
    no_error("dr38"),
    no_error("dr39"),
    (
        "dr40",
        &[
            GapKind::StillResolved,
            GapKind::Getter {
                path: "p",
                got: "key not found",
            },
        ],
        XX_WINDOW_KNOWN_GAP,
    ),
    no_error("dr41"),
    no_error("dr42"),
    no_error("dr43"),
    no_error("dr44"),
    no_error("dr45"),
    no_error("dr46"),
    no_error("dr47"),
    no_error("dr48"),
    no_error("dr51"),
    no_error("dr52"),
    (
        "dr53",
        &[GapKind::GetterNotNotResolved { path: "c.y.x" }],
        XX_WINDOW_KNOWN_GAP,
    ),
    (
        "dr54",
        &[
            GapKind::StillResolved,
            GapKind::GetterNotNotResolved { path: "a" },
        ],
        XX_WINDOW_KNOWN_GAP,
    ),
    concat_not_kept("dr55"),
    ("dr56", &[GapKind::StillResolved], XX_WINDOW_KNOWN_GAP),
    ("dr57", &[GapKind::StillResolved], XX_WINDOW_KNOWN_GAP),
    concat_not_kept("dr58"),
    concat_not_kept("dr60"),
    (
        "dr61",
        &[GapKind::StepError {
            step: 1,
            got: SAME_KIND_CONCAT,
        }],
        XX_WINDOW_KNOWN_GAP,
    ),
];

/// Why a scenario did not pass. The typed variants are the ones a known gap
/// can name; `Other` never matches one.
#[derive(Debug)]
enum Failure {
    /// The resolved tree differs from the expected JSON.
    JsonMismatch(String),
    /// `outcome: error`, but every step succeeded.
    NoError {
        category: Option<String>,
    },
    /// `isResolved()` differs from the scenario's `isResolved`.
    IsResolved {
        got: bool,
        want: bool,
    },
    /// The error is not of the expected category.
    WrongCategory {
        category: String,
        msg: String,
    },
    /// A success scenario's build step raised an error.
    StepError {
        step: usize,
        msg: String,
    },
    /// An `expectError: NotResolved` getter did not raise NotResolved.
    GetterNotNotResolved {
        path: String,
        got: String,
    },
    /// A value or TypeError getter assertion at `path` failed.
    Getter {
        path: String,
        msg: String,
    },
    Other(String),
    /// More than one of the above (a success scenario reports each).
    Several(Vec<Failure>),
}

impl Failure {
    fn parts(&self) -> Vec<&Failure> {
        match self {
            Failure::Several(all) => all.iter().collect(),
            one => vec![one],
        }
    }
}

/// Whether `failure` is exactly the known gap `kinds`: each observed failure
/// matches a listed kind, and each listed kind matches an observed failure.
fn gap_matches(kinds: &[GapKind], failure: &Failure) -> bool {
    let parts = failure.parts();
    parts.iter().all(|f| kinds.iter().any(|k| k.matches(f)))
        && kinds.iter().all(|k| parts.iter().any(|f| k.matches(f)))
}

impl From<String> for Failure {
    fn from(msg: String) -> Self {
        Failure::Other(msg)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::JsonMismatch(msg) | Failure::Other(msg) | Failure::Getter { msg, .. } => {
                f.write_str(msg)
            }
            Failure::NoError { category } => write!(
                f,
                "expected error (category={:?}) but all steps succeeded",
                category
            ),
            Failure::IsResolved { got, want } => write!(f, "isResolved = {}, want {}", got, want),
            Failure::WrongCategory { category, msg } => write!(
                f,
                "error category mismatch: want {:?}, got msg={:?}",
                category, msg
            ),
            Failure::StepError { step, msg } => {
                write!(f, "unexpected error at step {}: {}", step, msg)
            }
            Failure::GetterNotNotResolved { path, got } => write!(
                f,
                "getter {:?}: expected NotResolved error, got {}",
                path, got
            ),
            Failure::Several(all) => {
                for (i, one) in all.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{}", one)?;
                }
                Ok(())
            }
        }
    }
}

fn scenario_id(filename: &str) -> String {
    // "dr01-basic-fallback.yaml" -> "dr01"
    // "dr11a-resolve-with.yaml"  -> "dr11a"
    let base = filename.strip_suffix(".yaml").unwrap_or(filename);
    if let Some(dash) = base.find('-') {
        base[..dash].to_owned()
    } else {
        base.to_owned()
    }
}

fn known_gap(id: &str) -> Option<(&'static [GapKind], &'static str)> {
    SCENARIO_KNOWN_GAPS
        .iter()
        .find_map(|(gap_id, kinds, reason)| (*gap_id == id).then_some((*kinds, *reason)))
}

fn skip_reason(id: &str) -> Option<&'static str> {
    SCENARIO_SKIP.iter().find_map(|(prefix, reason)| {
        if id.starts_with(prefix) {
            Some(*reason)
        } else {
            None
        }
    })
}

#[test]
fn deferred_resolution_fixtures() {
    let yaml_dir = Path::new(DR_YAML_DIR);
    if !yaml_dir.exists() {
        eprintln!(
            "SKIP: {} does not exist; run 'make testdata' to fetch fixture corpus",
            DR_YAML_DIR
        );
        return;
    }

    let mut entries: Vec<_> = std::fs::read_dir(yaml_dir)
        .expect("read_dir failed")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "yaml"))
        .collect();
    entries.sort_by_key(|e| e.file_name());

    let mut failures = 0usize;
    let mut skipped = 0usize;
    let mut passed = 0usize;
    let mut known_gaps = 0usize;

    for entry in &entries {
        let path = entry.path();
        let name = entry.file_name();
        let filename = name.to_string_lossy();
        let id = scenario_id(&filename);

        if let Some(reason) = skip_reason(&id) {
            eprintln!("SKIP {}: {}", id, reason);
            skipped += 1;
            continue;
        }

        match (run_scenario(&id, &path), known_gap(&id)) {
            (Ok(()), None) => {
                passed += 1;
            }
            (Err(failure), Some((kinds, reason))) if gap_matches(kinds, &failure) => {
                eprintln!("KNOWN GAP {} ({:?}): {}\n  {}", id, kinds, reason, failure);
                known_gaps += 1;
            }
            (Ok(()), Some((_, reason))) => {
                eprintln!(
                    "FAIL {}: listed in SCENARIO_KNOWN_GAPS but passes — remove the entry ({})",
                    id, reason
                );
                failures += 1;
            }
            (Err(failure), Some((kinds, _))) => {
                eprintln!(
                    "FAIL {}: {} (listed in SCENARIO_KNOWN_GAPS as {:?}, failed another way)",
                    id, failure, kinds
                );
                failures += 1;
            }
            (Err(failure), None) => {
                eprintln!("FAIL {}: {}", id, failure);
                failures += 1;
            }
        }
    }

    eprintln!(
        "\nDeferred-resolution fixtures: {} passed, {} skipped, {} known gaps, {} failed",
        passed, skipped, known_gaps, failures
    );

    assert_eq!(failures, 0, "{} scenario(s) failed", failures);
}

fn run_scenario(id: &str, yaml_path: &Path) -> Result<(), Failure> {
    let data = std::fs::read_to_string(yaml_path)
        .map_err(|e| format!("read {}: {}", yaml_path.display(), e))?;
    let sc: Scenario = serde_yaml::from_str(&data)
        .map_err(|e| format!("yaml parse {}: {}", yaml_path.display(), e))?;

    // Build sources -> Config artefacts.
    let mut artefacts: HashMap<String, Config> = HashMap::new();
    let mut source_errors: HashMap<String, String> = HashMap::new();

    for (name, src) in &sc.sources {
        match build_source(src) {
            Ok(cfg) => {
                artefacts.insert(name.clone(), cfg);
            }
            Err(e) => {
                source_errors.insert(name.clone(), e);
            }
        }
    }

    // Walk build steps; record per-step errors for errorAt assertions.
    let mut step_errors: Vec<Option<String>> = Vec::new();
    let mut final_name = "result".to_owned();

    for (i, step) in sc.build.iter().enumerate() {
        let err = execute_step(i, step, &mut artefacts, &source_errors);
        if !step.r#as.is_empty() {
            final_name = step.r#as.clone();
        }
        step_errors.push(err);
    }

    match sc.expect.outcome.as_str() {
        "success" => validate_success(id, &sc.expect, &artefacts, &final_name, &step_errors),
        "error" => validate_error(id, &sc.expect, &step_errors),
        other => Err(format!("unknown expect.outcome {:?}", other).into()),
    }
}

fn build_source(src: &common::yaml_scenario::Source) -> Result<Config, String> {
    if let Some(ref text) = src.parse_string {
        let mut opts = ParseOptions::defaults();
        if let Some(ref po) = src.parse_options {
            // Fixture convention: default resolveSubstitutions=false per runner contract.
            let resolve_subst = po.resolve_substitutions.unwrap_or(false);
            opts = opts.with_resolve_substitutions(resolve_subst);
            if let Some(ref od) = po.origin_description {
                opts = opts.with_origin_description(od.clone());
            }
        } else {
            // When no parseOptions block, default to deferred (false) per fixture convention.
            opts = opts.with_resolve_substitutions(false);
        }
        if let Some(ref od) = src.origin_description {
            opts = opts.with_origin_description(od.clone());
        }
        hocon::parse_string_with_options(text, opts).map_err(|e| format!("{}", e))
    } else if src.from_map.is_some() {
        // fromMap: requires serde feature. Build via yaml_to_json + from_map_serde.
        build_from_map_source(src)
    } else {
        // Source with no content: empty config.
        Ok(hocon::empty(src.origin_description.as_deref()))
    }
}

#[cfg(feature = "serde")]
fn build_from_map_source(src: &common::yaml_scenario::Source) -> Result<Config, String> {
    let yaml_val = src.from_map.as_ref().unwrap();
    let json_val = yaml_to_json(yaml_val);
    let map = match json_val {
        serde_json::Value::Object(m) => m,
        other => return Err(format!("fromMap must be a mapping, got {:?}", other)),
    };
    hocon::from_map(map, src.origin_description.as_deref()).map_err(|e| format!("{}", e))
}

#[cfg(not(feature = "serde"))]
fn build_from_map_source(src: &common::yaml_scenario::Source) -> Result<Config, String> {
    let _ = src;
    Err("fromMap requires the 'serde' feature; rerun with --features serde".to_owned())
}

fn yaml_to_json(val: &serde_yaml::Value) -> serde_json::Value {
    match val {
        serde_yaml::Value::Null => serde_json::Value::Null,
        serde_yaml::Value::Bool(b) => serde_json::Value::Bool(*b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::Value::Number(serde_json::Number::from(i))
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(serde_json::Value::Number)
                    .unwrap_or(serde_json::Value::Null)
            } else {
                serde_json::Value::Null
            }
        }
        serde_yaml::Value::String(s) => serde_json::Value::String(s.clone()),
        serde_yaml::Value::Sequence(arr) => {
            serde_json::Value::Array(arr.iter().map(yaml_to_json).collect())
        }
        serde_yaml::Value::Mapping(m) => {
            let mut map = serde_json::Map::new();
            for (k, v) in m {
                if let serde_yaml::Value::String(ks) = k {
                    map.insert(ks.clone(), yaml_to_json(v));
                } else {
                    // Non-string keys: convert to string
                    map.insert(format!("{:?}", k), yaml_to_json(v));
                }
            }
            serde_json::Value::Object(map)
        }
        serde_yaml::Value::Tagged(tv) => yaml_to_json(&tv.value),
    }
}

fn execute_step(
    _i: usize,
    step: &Step,
    artefacts: &mut HashMap<String, Config>,
    source_errors: &HashMap<String, String>,
) -> Option<String> {
    match step.op.as_str() {
        "take" => {
            let src_name = step.source.as_deref().unwrap_or("");
            if let Some(e) = source_errors.get(src_name) {
                return Some(e.clone());
            }
            if let Some(cfg) = artefacts.get(src_name).cloned() {
                artefacts.insert(step.r#as.clone(), cfg);
                None
            } else {
                Some(format!("take: source {:?} not found", src_name))
            }
        }
        "withFallback" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let other_name = step.other.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => return Some(format!("withFallback: this={:?} not found", this_name)),
            };
            let fb = match artefacts.get(other_name).cloned() {
                Some(c) => c,
                None => {
                    if let Some(e) = source_errors.get(other_name) {
                        return Some(e.clone());
                    }
                    return Some(format!("withFallback: other={:?} not found", other_name));
                }
            };
            artefacts.insert(step.r#as.clone(), base.with_fallback(&fb));
            None
        }
        "resolve" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => return Some(format!("resolve: this={:?} not found", this_name)),
            };
            let mut opts = ResolveOptions::defaults().with_use_system_environment(false);
            if let Some(b) = step.allow_unresolved {
                opts = opts.with_allow_unresolved(b);
            }
            if let Some(b) = step.use_system_environment {
                opts = opts.with_use_system_environment(b);
            }
            match base.resolve(opts) {
                Ok(resolved) => {
                    artefacts.insert(step.r#as.clone(), resolved);
                    None
                }
                Err(e) => Some(format!("{}", e)),
            }
        }
        "resolveWith" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let src_name = step.source.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => return Some(format!("resolveWith: this={:?} not found", this_name)),
            };
            let src_cfg = match artefacts.get(src_name).cloned() {
                Some(c) => c,
                None => {
                    if let Some(e) = source_errors.get(src_name) {
                        return Some(e.clone());
                    }
                    return Some(format!("resolveWith: source={:?} not found", src_name));
                }
            };
            let mut opts = ResolveOptions::defaults().with_use_system_environment(false);
            if let Some(b) = step.allow_unresolved {
                opts = opts.with_allow_unresolved(b);
            }
            if let Some(b) = step.use_system_environment {
                opts = opts.with_use_system_environment(b);
            }
            match base.resolve_with(&src_cfg, opts) {
                Ok(resolved) => {
                    artefacts.insert(step.r#as.clone(), resolved);
                    None
                }
                Err(e) => Some(format!("{}", e)),
            }
        }
        "extract" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let path = step.path.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => return Some(format!("extract: this={:?} not found", this_name)),
            };
            match base.get_config(path) {
                Ok(sub) => {
                    artefacts.insert(step.r#as.clone(), sub);
                    None
                }
                Err(e) => Some(format!("extract: get_config({:?}): {}", path, e)),
            }
        }
        other => Some(format!("unknown op {:?}", other)),
    }
}

fn validate_success(
    id: &str,
    expect: &Expect,
    artefacts: &HashMap<String, Config>,
    final_name: &str,
    step_errors: &[Option<String>],
) -> Result<(), Failure> {
    for (i, e) in step_errors.iter().enumerate() {
        if let Some(msg) = e {
            return Err(Failure::StepError {
                step: i,
                msg: msg.clone(),
            });
        }
    }
    let cfg = artefacts
        .get(final_name)
        .ok_or_else(|| format!("final artefact {:?} not found", final_name))?;

    // Every assertion is checked and each failure reported, so a known gap
    // that names one of them cannot hide another.
    let mut failures = Vec::new();

    // isResolved assertion.
    if let Some(expected_resolved) = expect.is_resolved {
        if cfg.is_resolved() != expected_resolved {
            failures.push(Failure::IsResolved {
                got: cfg.is_resolved(),
                want: expected_resolved,
            });
        }
    }

    // JSON comparison vs Lightbend ground truth. Skipped for a scenario that
    // wants the config unresolved: it has no expected JSON (its Lightbend
    // render is a .txt), and the isResolved failure above already reports it.
    if cfg.is_resolved() && expect.is_resolved != Some(false) {
        let actual_json = hocon::_render_json_for_test(cfg);
        // Try expected file first, then fall back to in-YAML hint.
        let expected_path = find_expected_json(id)?;
        if let Some(path) = expected_path {
            let expected_raw =
                std::fs::read_to_string(&path).map_err(|e| format!("read expected JSON: {}", e))?;
            if !json_equal(&expected_raw, &actual_json)? {
                failures.push(Failure::JsonMismatch(format!(
                    "JSON mismatch\n want: {}\n got:  {}",
                    expected_raw.trim(),
                    actual_json
                )));
            }
        } else if let Some(ref hint) = expect.json {
            // Fall back to in-YAML hint.
            if !json_equal(hint, &actual_json)? {
                failures.push(Failure::JsonMismatch(format!(
                    "in-YAML JSON mismatch\n want: {}\n got:  {}",
                    hint, actual_json
                )));
            }
        }
    }

    // Getter assertions.
    for g in &expect.getter {
        if let Err(failure) = run_getter_assert(id, cfg, g) {
            failures.push(failure);
        }
    }

    match failures.len() {
        0 => Ok(()),
        1 => Err(failures.pop().unwrap()),
        _ => Err(Failure::Several(failures)),
    }
}

fn validate_error(
    _id: &str,
    expect: &Expect,
    step_errors: &[Option<String>],
) -> Result<(), Failure> {
    let first_err = step_errors
        .iter()
        .enumerate()
        .find_map(|(i, e)| e.as_ref().map(|msg| (i, msg.as_str())));

    let (err_idx, err_msg) = first_err.ok_or_else(|| Failure::NoError {
        category: expect.error_category.clone(),
    })?;

    if let Some(expected_at) = expect.error_at {
        if err_idx != expected_at {
            return Err(format!(
                "errorAt = {}, want {} (err={})",
                err_idx, expected_at, err_msg
            )
            .into());
        }
    }

    if let Some(ref category) = expect.error_category {
        if !category_matches_msg(category, err_msg) {
            return Err(Failure::WrongCategory {
                category: category.clone(),
                msg: err_msg.to_owned(),
            });
        }
    }

    // errorContains: soft check (impl message text differs); log but do not fail.
    if let Some(ref contains) = expect.error_contains {
        if !err_msg.contains(contains.as_str()) {
            eprintln!(
                "note: errorContains hint {:?} not in {:?} (impl-specific; not failing)",
                contains, err_msg
            );
        }
    }

    Ok(())
}

fn category_matches_msg(category: &str, err_msg: &str) -> bool {
    let lower = err_msg.to_lowercase();
    match category {
        "ParseError" => {
            lower.contains("parse") || lower.contains("lex") || lower.contains("syntax")
        }
        "ResolveError" => {
            lower.contains("resolve")
                || lower.contains("substitut")
                || lower.contains("circular")
                || lower.contains("cycle")
                || lower.contains("self-referential")
                || lower.contains("could not resolve")
        }
        "NotResolved" => lower.contains("not resolved") || lower.contains("unresolved"),
        "TypeError" => {
            lower.contains("type")
                || lower.contains("concat")
                || lower.contains("cannot concat")
                || lower.contains("parse")
                || lower.contains("resolve")
        }
        "CycleError" => {
            lower.contains("circular")
                || lower.contains("cycle")
                || lower.contains("self-referential")
                || lower.contains("resolve")
                || lower.contains("could not resolve")
        }
        _ => false,
    }
}

fn run_getter_assert(
    id: &str,
    cfg: &Config,
    g: &common::yaml_scenario::GetterAssert,
) -> Result<(), Failure> {
    if let Some(ref expect_error) = g.expect_error {
        match expect_error.as_str() {
            "NotResolved" => {
                return match cfg.get_string(&g.path) {
                    Err(e) if e.is_not_resolved() => Ok(()),
                    other => Err(Failure::GetterNotNotResolved {
                        path: g.path.clone(),
                        got: format!("{:?}", other),
                    }),
                };
            }
            "TypeError" => {
                // The string getter raises WrongType on a value of another
                // type, resolved or not (Lightbend's
                // ConfigException.WrongType): a type mismatch, not a missing
                // key, a null or NotResolved (xx fixture-conventions, "Getter
                // assertions").
                return match cfg.get_string(&g.path) {
                    Err(e) if is_type_error(cfg, &g.path, &e) => Ok(()),
                    other => Err(Failure::Getter {
                        path: g.path.clone(),
                        msg: format!(
                            "[{}] getter {:?}: expected TypeError (WrongType), got {:?}",
                            id, g.path, other
                        ),
                    }),
                };
            }
            other => {
                return Err(format!(
                    "[{}] getter {:?}: unknown expectError {:?}",
                    id, g.path, other
                )
                .into());
            }
        }
    }

    check_getter_value(id, cfg, g).map_err(|msg| Failure::Getter {
        path: g.path.clone(),
        msg,
    })
}

/// The value assertions of a getter (`expectString`, `expectInt`,
/// `expectBool`).
fn check_getter_value(
    id: &str,
    cfg: &Config,
    g: &common::yaml_scenario::GetterAssert,
) -> Result<(), String> {
    if let Some(ref expected) = g.expect_string {
        let got = cfg
            .get_string(&g.path)
            .map_err(|e| format!("[{}] getter {:?}: {}", id, g.path, e))?;
        if &got != expected {
            return Err(format!(
                "[{}] getter {:?}: got {:?}, want {:?}",
                id, g.path, got, expected
            ));
        }
    }
    if let Some(expected_int) = g.expect_int {
        let got = cfg
            .get_i64(&g.path)
            .map_err(|e| format!("[{}] getter {:?}: {}", id, g.path, e))?;
        if got != expected_int {
            return Err(format!(
                "[{}] getter {:?}: got {}, want {}",
                id, g.path, got, expected_int
            ));
        }
    }
    if let Some(expected_bool) = g.expect_bool {
        let got = cfg
            .get_bool(&g.path)
            .map_err(|e| format!("[{}] getter {:?}: {}", id, g.path, e))?;
        if got != expected_bool {
            return Err(format!(
                "[{}] getter {:?}: got {}, want {}",
                id, g.path, got, expected_bool
            ));
        }
    }
    Ok(())
}

/// Whether a getter error at `path` is Lightbend's WrongType: a type mismatch
/// (`expected <type>`), not a missing key or NotResolved, and not a null —
/// rs.hocon reports a null as `expected <type>` too, where Lightbend raises
/// ConfigException.Null.
fn is_type_error(cfg: &Config, path: &str, e: &hocon::ConfigError) -> bool {
    let is_null = matches!(
        cfg.get(path),
        Some(HoconValue::Scalar(sv)) if sv.value_type == ScalarType::Null
    );
    !is_null && !e.is_not_resolved() && e.message.starts_with("expected ")
}

fn find_expected_json(id: &str) -> Result<Option<PathBuf>, String> {
    let dir = Path::new(DR_EXPECTED_DIR);
    if !dir.exists() {
        return Ok(None);
    }
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("read_dir {}: {}", dir.display(), e))?;
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&format!("{}-", id)) && name.ends_with("-expected.json") {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

/// Structural equality of two JSON texts. Text that does not parse is an
/// error, not a mismatch, so it can never pass as a known gap's JSON mismatch.
fn json_equal(want: &str, got: &str) -> Result<bool, String> {
    let parse = |label: &str, text: &str| {
        serde_json::from_str::<serde_json::Value>(text)
            .map_err(|e| format!("{} JSON does not parse: {}\n {}", label, e, text))
    };
    Ok(parse("expected", want)? == parse("rendered", got)?)
}

/// A gap kind matches only its own failure: another kind, another category,
/// another step or another getter path is still a failure.
#[test]
fn known_gap_kind_matches_only_its_failure() {
    let not_resolved = GapKind::NoError {
        want: "NotResolved",
    };
    assert!(not_resolved.matches(&Failure::NoError {
        category: Some("NotResolved".into())
    }));
    assert!(!not_resolved.matches(&Failure::NoError {
        category: Some("ResolveError".into())
    }));
    assert!(!not_resolved.matches(&Failure::IsResolved {
        got: true,
        want: false
    }));
    assert!(GapKind::StillResolved.matches(&Failure::IsResolved {
        got: true,
        want: false
    }));
    assert!(!GapKind::StillResolved.matches(&Failure::IsResolved {
        got: false,
        want: true
    }));
    let concat = GapKind::WrongCategory {
        want: "NotResolved",
        got: SAME_KIND_CONCAT,
    };
    assert!(concat.matches(&Failure::WrongCategory {
        category: "NotResolved".into(),
        msg: format!(
            "ResolveError at 3:5: {}; got object + array",
            SAME_KIND_CONCAT
        ),
    }));
    assert!(!concat.matches(&Failure::WrongCategory {
        category: "NotResolved".into(),
        msg: "ResolveError at 3:5: circular reference".into(),
    }));
    let step = GapKind::StepError {
        step: 1,
        got: SAME_KIND_CONCAT,
    };
    assert!(step.matches(&Failure::StepError {
        step: 1,
        msg: SAME_KIND_CONCAT.into()
    }));
    assert!(!step.matches(&Failure::StepError {
        step: 0,
        msg: SAME_KIND_CONCAT.into()
    }));
    let getter = GapKind::GetterNotNotResolved { path: "c.y.x" };
    assert!(getter.matches(&Failure::GetterNotNotResolved {
        path: "c.y.x".into(),
        got: String::new()
    }));
    assert!(!getter.matches(&Failure::GetterNotNotResolved {
        path: "a".into(),
        got: String::new()
    }));
    assert!(!GapKind::JsonMismatch.matches(&Failure::Other("JSON mismatch".into())));
}

/// A known gap names every failure its scenario shows: an extra failure, or a
/// listed one that no longer shows, fails it.
#[test]
fn known_gap_needs_exactly_its_failures() {
    let resolved = || Failure::IsResolved {
        got: true,
        want: false,
    };
    let getter = || Failure::Getter {
        path: "p".into(),
        msg: "key not found".into(),
    };
    let kinds = [
        GapKind::StillResolved,
        GapKind::Getter {
            path: "p",
            got: "key not found",
        },
    ];
    assert!(gap_matches(
        &kinds,
        &Failure::Several(vec![resolved(), getter()])
    ));
    assert!(!gap_matches(&kinds, &resolved()));
    assert!(!gap_matches(
        &kinds[..1],
        &Failure::Several(vec![resolved(), getter()])
    ));
    assert!(!gap_matches(
        &kinds,
        &Failure::Several(vec![resolved(), getter(), Failure::Other("x".into())])
    ));
    assert!(gap_matches(&kinds[..1], &resolved()));
}

/// `expectError: TypeError` holds on an object or a list only: a string, a
/// null, a missing key and an unresolved value each fail it.
#[test]
fn getter_type_error_assertion() {
    let cfg = hocon::parse_string_with_options(
        "obj { x = 1 }\nlist = [1, 2]\ns = hi\nz = null\nu = ${m}\n",
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .expect("parse")
    .resolve(
        ResolveOptions::defaults()
            .with_use_system_environment(false)
            .with_allow_unresolved(true),
    )
    .expect("resolve");
    let probe = |path: &str, kind: &str| {
        let g = common::yaml_scenario::GetterAssert {
            path: path.to_owned(),
            expect_string: None,
            expect_int: None,
            expect_bool: None,
            expect_error: Some(kind.to_owned()),
        };
        run_getter_assert("unit", &cfg, &g).is_ok()
    };
    assert!(probe("obj", "TypeError"));
    assert!(probe("list", "TypeError"));
    assert!(!probe("s", "TypeError"));
    assert!(!probe("z", "TypeError"));
    assert!(!probe("nope", "TypeError"));
    assert!(!probe("u", "TypeError"));
    assert!(probe("u", "NotResolved"));
    assert!(!probe("obj", "NotResolved"));
    assert!(!probe("obj", "Weird"));
}
