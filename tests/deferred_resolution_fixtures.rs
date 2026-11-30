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
//!
//! A success scenario's tree is compared with its Lightbend
//! `<stem>-expected.json` (the whole scenario file stem) when xx.hocon
//! generated one, else with its YAML `json` (xx.hocon
//! docs/fixture-conventions.md, "Per-impl test runner contract"). An expected
//! tree on an unresolved result is a [`Failure::JsonMismatch`] unless the
//! scenario states `isResolved: false`.
//!
//! The faults of a fixture are checked before any step runs, so that no known
//! gap, of a step error or any other kind, can accept one ("Order: checks no
//! known gap may accept, before step errors"): an unknown getter or `expect:`
//! key, a Lightbend `-expected.json` that differs from the YAML `json`, a YAML
//! `json` with `isResolved: false`, a success scenario Lightbend runs with no
//! tree that its `-expected.txt` says is resolved, and an error scenario
//! without a known `errorCategory`. Each is a [`Failure::Other`], which no
//! known gap matches. A `lightbendSkip` scenario with no tree is checked once
//! there is a result: a resolved one fails the same way.
//!
//! An error is compared by its category, exactly: rs.hocon's error is mapped
//! onto the fixtures' categories in one place (`common/category.rs`).

#[path = "common/category.rs"]
mod category;
mod common;
#[path = "common/fixtures.rs"]
mod fixtures;

use category::Category;
use common::yaml_scenario::{Expect, GetterAssert, Scenario, Step};

use hocon::{Config, HoconValue, ParseOptions, ResolveOptions, ScalarType};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DR_YAML_DIR: &str = "tests/testdata/hocon/deferred-resolution";
const DR_EXPECTED_DIR: &str = "tests/testdata/expected/deferred-resolution";

/// Scenarios skipped in the YAML runner with reasons.
/// Each entry: (scenario id prefix, reason).
/// Only the `fromMap` scenarios are skipped, and only without `serde`; a
/// skipped scenario is still read and checked for fixture faults.
const SCENARIO_SKIP: &[(&str, &str)] = &[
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
        "dr17",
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
    /// The `expectError: NotResolved` getter at `path`, read with `via`,
    /// does not raise NotResolved.
    GetterNotNotResolved { path: &'static str, via: Via },
    /// The value or TypeError getter at `path`, read with `via`, fails with
    /// a message containing `got`.
    Getter {
        path: &'static str,
        via: Via,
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
                GapKind::GetterNotNotResolved { path, via },
                Failure::GetterNotNotResolved {
                    path: p, via: v, ..
                },
            ) => p == path && *v == via,
            (
                GapKind::Getter { path, via, got },
                Failure::Getter {
                    path: p,
                    via: v,
                    msg,
                },
            ) => p == path && *v == via && msg.contains(got),
            _ => false,
        }
    }
}

const XX171_PADDING: &str = "pending xx.hocon#171 (fixtures: xx.hocon#172): Lightbend's \
     typed getters trim code points <= U+0020 around a number string; whether every \
     implementation must is open";

const XX171_FRACTION: &str = "pending xx.hocon#171 (fixtures: xx.hocon#172): Lightbend's \
     integer getter truncates the string \"1.5\" to 1; whether every implementation must \
     is open";

/// The double getter, and serde f64, reject a padded number string at `a`.
const PADDED_DOUBLE: &[GapKind] = &[
    GapKind::Getter {
        path: "a",
        via: Via::F64,
        got: "expected f64",
    },
    #[cfg(feature = "serde")]
    GapKind::Getter {
        path: "a",
        via: Via::SerdeF64,
        got: "as f64",
    },
];

/// The integer getter, and serde i64, reject a padded integer string or the
/// fraction "1.5" at `a`.
const STRING_INT: &[GapKind] = &[
    GapKind::Getter {
        path: "a",
        via: Via::I64,
        got: "expected i64",
    },
    #[cfg(feature = "serde")]
    GapKind::Getter {
        path: "a",
        via: Via::SerdeI64,
        got: "as i64",
    },
];

/// Both getters (and serde) reject a padded integer string at `a`.
const PADDED_INT_AND_DOUBLE: &[GapKind] = &[
    STRING_INT[0],
    #[cfg(feature = "serde")]
    STRING_INT[1],
    PADDED_DOUBLE[0],
    #[cfg(feature = "serde")]
    PADDED_DOUBLE[1],
];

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
/// removed as the gap closes. Matched on the exact scenario id. An entry whose
/// scenario is not on disk is not yet published (its xx.hocon PR is not
/// merged): it is reported, is neither a pass nor a failure, and applies as an
/// ordinary typed gap once the scenario is on disk.
const SCENARIO_KNOWN_GAPS: &[GapEntry] = &[
    ("dr31", &[GapKind::JsonMismatch], XX139_KNOWN_GAP),
    ("dr32", &[GapKind::JsonMismatch], XX139_KNOWN_GAP),
    // A required self-reference with no prior value is a cycle error
    // (resolution-model §6.2, E23-am3; Lightbend agrees); rs.hocon reports
    // an undefined substitution.
    (
        "dr06",
        &[GapKind::WrongCategory {
            want: "CycleError",
            got: "self-referential with no prior value",
        }],
        XX_WINDOW_KNOWN_GAP,
    ),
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
                via: Via::I64,
                got: "key not found",
            },
            #[cfg(feature = "serde")]
            GapKind::Getter {
                path: "p",
                via: Via::SerdeI64,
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
        &[GapKind::GetterNotNotResolved {
            path: "c.y.x",
            via: Via::String,
        }],
        XX_WINDOW_KNOWN_GAP,
    ),
    (
        "dr54",
        &[
            GapKind::StillResolved,
            GapKind::GetterNotNotResolved {
                path: "a",
                via: Via::String,
            },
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
    ("dr63", PADDED_DOUBLE, XX171_PADDING),
    ("dr64", PADDED_DOUBLE, XX171_PADDING),
    ("dr65", PADDED_INT_AND_DOUBLE, XX171_PADDING),
    ("dr66", PADDED_INT_AND_DOUBLE, XX171_PADDING),
    ("dr72", STRING_INT, XX171_FRACTION),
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
        via: Via,
        got: String,
    },
    /// A value or TypeError getter assertion at `path`, read with `via`,
    /// failed.
    Getter {
        path: String,
        via: Via,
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
                "error category mismatch: want {:?}, got {}",
                category, msg
            ),
            Failure::StepError { step, msg } => {
                write!(f, "unexpected error at step {}: {}", step, msg)
            }
            Failure::GetterNotNotResolved { path, via, got } => write!(
                f,
                "getter {:?} ({}): expected NotResolved error, got {}",
                path,
                via.name(),
                got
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

/// A known-gap entry: (scenario id, the failures it shows, reason).
type GapEntry = (&'static str, &'static [GapKind], &'static str);

fn known_gap(gaps: &[GapEntry], id: &str) -> Option<(&'static [GapKind], &'static str)> {
    gaps.iter()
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

/// The scenario ids of one corpus run, by outcome.
#[derive(Debug, Default)]
struct Tally {
    passed: Vec<String>,
    skipped: Vec<String>,
    known_gaps: Vec<String>,
    failed: Vec<String>,
    /// Known-gap entries whose scenario is not on disk: not yet published
    /// (an xx.hocon PR not merged yet). Neither a pass nor a failure; the
    /// entry applies, as a typed gap, once the scenario is on disk.
    unpublished: Vec<&'static str>,
}

/// Runs every scenario in `yaml_dir` (expected files in `expected_dir`)
/// against the known gaps `gaps`.
fn run_corpus(yaml_dir: &Path, expected_dir: &Path, gaps: &[GapEntry]) -> Tally {
    let mut entries: Vec<_> = std::fs::read_dir(yaml_dir)
        .expect("read_dir failed")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "yaml"))
        .collect();
    entries.sort_by_key(|e| e.file_name());

    let mut tally = Tally::default();
    let mut on_disk = Vec::new();

    for entry in &entries {
        let path = entry.path();
        let name = entry.file_name();
        let filename = name.to_string_lossy();
        let id = scenario_id(&filename);
        on_disk.push(id.clone());

        if let Some(reason) = skip_reason(&id) {
            // A skipped scenario is still read: an unknown or malformed key,
            // or another fault of the fixture, fails it, as on a scenario
            // that runs.
            if let Err(failure) = read_scenario(&id, &path, expected_dir) {
                eprintln!("FAIL {} (skipped): {}", id, failure);
                tally.failed.push(id);
                continue;
            }
            eprintln!("SKIP {}: {}", id, reason);
            tally.skipped.push(id);
            continue;
        }

        match (run_scenario(&id, &path, expected_dir), known_gap(gaps, &id)) {
            (Ok(()), None) => tally.passed.push(id),
            (Err(failure), Some((kinds, reason))) if gap_matches(kinds, &failure) => {
                eprintln!("KNOWN GAP {} ({:?}): {}\n  {}", id, kinds, reason, failure);
                tally.known_gaps.push(id);
            }
            (Ok(()), Some((_, reason))) => {
                eprintln!(
                    "FAIL {}: listed in SCENARIO_KNOWN_GAPS but passes — remove the entry ({})",
                    id, reason
                );
                tally.failed.push(id);
            }
            (Err(failure), Some((kinds, _))) => {
                eprintln!(
                    "FAIL {}: {} (listed in SCENARIO_KNOWN_GAPS as {:?}, failed another way)",
                    id, failure, kinds
                );
                tally.failed.push(id);
            }
            (Err(failure), None) => {
                eprintln!("FAIL {}: {}", id, failure);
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

#[test]
fn deferred_resolution_fixtures() {
    let yaml_dir = Path::new(DR_YAML_DIR);
    // A missing or empty directory is a broken fetch: fail, do not pass with
    // nothing run. The expected directory too, or every scenario would fall
    // back to its in-YAML `json:` hint without a word.
    fixtures::stems_in(yaml_dir, "yaml");
    fixtures::stems_in(Path::new(DR_EXPECTED_DIR), "json");

    let tally = run_corpus(yaml_dir, Path::new(DR_EXPECTED_DIR), SCENARIO_KNOWN_GAPS);

    eprintln!(
        "\nDeferred-resolution fixtures: {} passed, {} skipped, {} known gaps, \
         {} not yet published, {} failed",
        tally.passed.len(),
        tally.skipped.len(),
        tally.known_gaps.len(),
        tally.unpublished.len(),
        tally.failed.len()
    );

    assert!(
        tally.failed.is_empty(),
        "{} scenario(s) failed: {:?}",
        tally.failed.len(),
        tally.failed
    );
}

/// Reads a scenario. A key it does not know under `expect:` or in a getter
/// assertion, or a malformed getter assertion, is a schema error (xx
/// docs/fixture-conventions.md, "Unknown keys"): it fails the scenario, and
/// no known gap matches it.
fn load_scenario(id: &str, yaml_path: &Path) -> Result<Scenario, Failure> {
    let data = std::fs::read_to_string(yaml_path)
        .map_err(|e| format!("read {}: {}", yaml_path.display(), e))?;
    let sc: Scenario = serde_yaml::from_str(&data)
        .map_err(|e| format!("yaml parse {}: {}", yaml_path.display(), e))?;
    for g in &sc.expect.getter {
        getter_expectation(g).map_err(|msg| format!("[{}] getter {:?}: {}", id, g.path, msg))?;
    }
    Ok(sc)
}

/// The scenario categories an `errorCategory` may name (the fixture README,
/// "Error category mapping").
const SCENARIO_CATEGORIES: &[Category] = &[
    Category::Parse,
    Category::Resolve,
    Category::NotResolved,
    Category::Type,
    Category::Cycle,
];

/// The `isResolved` line of the scenario's Lightbend `<stem>-expected.txt`
/// in `dir`, or `None` when the file or the line is missing.
fn lightbend_is_resolved(dir: &Path, yaml_path: &Path) -> Result<Option<bool>, String> {
    let stem = yaml_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("no file stem: {}", yaml_path.display()))?;
    let path = dir.join(format!("{}-expected.txt", stem));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {}", path.display(), e)),
    };
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("isResolved:") {
            return match v.trim() {
                "true" => Ok(Some(true)),
                "false" => Ok(Some(false)),
                other => Err(format!("{}: isResolved {:?}", path.display(), other)),
            };
        }
    }
    Ok(None)
}

/// The faults of a fixture that the fixture alone decides (xx.hocon
/// docs/fixture-conventions.md, "Order: checks no known gap may accept,
/// before step errors"), checked before any step runs. Each is a
/// [`Failure::Other`], which no known gap matches. (Unknown and malformed
/// keys are refused by [`load_scenario`].)
fn fixture_faults(sc: &Scenario, yaml_path: &Path, expected_dir: &Path) -> Result<(), Failure> {
    let expect = &sc.expect;
    match expect.outcome.as_str() {
        "error" => {
            let known = |c: &str| SCENARIO_CATEGORIES.iter().any(|k| k.scenario_name() == c);
            match expect.error_category.as_deref() {
                Some(c) if known(c) => Ok(()),
                Some(c) => Err(format!("unknown errorCategory {:?}", c).into()),
                None => Err("an error scenario without errorCategory".to_owned().into()),
            }
        }
        "success" => {
            if expect.json.is_some() && expect.is_resolved == Some(false) {
                return Err(
                    "a YAML json with isResolved: false (an unresolved result has no \
                     tree to compare; fix it in xx.hocon)"
                        .to_owned()
                        .into(),
                );
            }
            // The Lightbend -expected.json against the YAML json.
            let lightbend = read_lightbend_json(expected_dir, yaml_path)?;
            let tree = expected_tree(expect, lightbend.as_deref())?;
            if tree.is_none() && !sc.lightbend_skip && expect.is_resolved != Some(false) {
                let lb = lightbend_is_resolved(expected_dir, yaml_path)?;
                if lb != Some(false) {
                    return Err(format!(
                        "a success scenario Lightbend runs with no Lightbend -expected.json \
                         and no YAML json, and its -expected.txt says isResolved: {} \
                         (fix it in xx.hocon): nothing checks its tree",
                        lb.map_or("(missing)".to_owned(), |b| b.to_string())
                    )
                    .into());
                }
            }
            Ok(())
        }
        other => Err(format!("unknown expect.outcome {:?}", other).into()),
    }
}

/// Reads a scenario and checks the faults of the fixture: the checks no
/// known gap may accept, made before any step runs.
fn read_scenario(id: &str, yaml_path: &Path, expected_dir: &Path) -> Result<Scenario, Failure> {
    let sc = load_scenario(id, yaml_path)?;
    fixture_faults(&sc, yaml_path, expected_dir)
        .map_err(|f| Failure::Other(format!("[{}] the fixture is faulty: {}", id, f)))?;
    Ok(sc)
}

/// An error a source or a build step raised, as its category and its
/// message. `None` is an error in no category: a missing key, a `fromMap`
/// that rs.hocon refuses, or the runner's own (an unknown op, a name not
/// built). It equals no `errorCategory`.
#[derive(Clone, Debug)]
struct StepError {
    category: Option<Category>,
    msg: String,
}

impl StepError {
    fn hocon(e: &hocon::HoconError) -> Self {
        StepError {
            category: category::of_hocon_error(e),
            msg: e.to_string(),
        }
    }

    fn getter(e: &hocon::ConfigError) -> Self {
        StepError {
            category: category::of_config_error(e),
            msg: e.to_string(),
        }
    }

    fn uncategorized(msg: String) -> Self {
        StepError {
            category: None,
            msg,
        }
    }

    /// The message, with the category it maps to.
    fn shown(&self) -> String {
        format!(
            "{:?} ({})",
            self.msg,
            self.category.map_or("no category", Category::scenario_name)
        )
    }
}

fn run_scenario(id: &str, yaml_path: &Path, expected_dir: &Path) -> Result<(), Failure> {
    let sc = read_scenario(id, yaml_path, expected_dir)?;

    // Build sources -> Config artefacts.
    let mut artefacts: HashMap<String, Config> = HashMap::new();
    let mut source_errors: HashMap<String, StepError> = HashMap::new();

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
    let mut step_errors: Vec<Option<StepError>> = Vec::new();
    let mut final_name = "result".to_owned();

    for (i, step) in sc.build.iter().enumerate() {
        let err = execute_step(i, step, &mut artefacts, &source_errors);
        if !step.r#as.is_empty() {
            final_name = step.r#as.clone();
        }
        step_errors.push(err);
    }

    match sc.expect.outcome.as_str() {
        "success" => validate_success(
            id,
            &sc.expect,
            &artefacts,
            &final_name,
            &step_errors,
            read_lightbend_json(expected_dir, yaml_path)?.as_deref(),
        ),
        "error" => validate_error(id, &sc.expect, &step_errors),
        other => Err(format!("unknown expect.outcome {:?}", other).into()),
    }
}

fn build_source(src: &common::yaml_scenario::Source) -> Result<Config, StepError> {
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
        hocon::parse_string_with_options(text, opts).map_err(|e| StepError::hocon(&e))
    } else if src.from_map.is_some() {
        // fromMap: requires serde feature. Build via yaml_to_json + from_map_serde.
        build_from_map_source(src)
    } else {
        // Source with no content: empty config.
        Ok(hocon::empty(src.origin_description.as_deref()))
    }
}

#[cfg(feature = "serde")]
fn build_from_map_source(src: &common::yaml_scenario::Source) -> Result<Config, StepError> {
    let yaml_val = src.from_map.as_ref().unwrap();
    let json_val = yaml_to_json(yaml_val);
    let map = match json_val {
        serde_json::Value::Object(m) => m,
        other => {
            return Err(StepError::uncategorized(format!(
                "fromMap must be a mapping, got {:?}",
                other
            )))
        }
    };
    hocon::from_map(map, src.origin_description.as_deref())
        .map_err(|e| StepError::uncategorized(e.to_string()))
}

#[cfg(not(feature = "serde"))]
fn build_from_map_source(src: &common::yaml_scenario::Source) -> Result<Config, StepError> {
    let _ = src;
    Err(StepError::uncategorized(
        "fromMap requires the 'serde' feature; rerun with --features serde".to_owned(),
    ))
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
    source_errors: &HashMap<String, StepError>,
) -> Option<StepError> {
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
                Some(StepError::uncategorized(format!(
                    "take: source {:?} not found",
                    src_name
                )))
            }
        }
        "withFallback" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let other_name = step.other.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => {
                    return Some(StepError::uncategorized(format!(
                        "withFallback: this={:?} not found",
                        this_name
                    )))
                }
            };
            let fb = match artefacts.get(other_name).cloned() {
                Some(c) => c,
                None => {
                    if let Some(e) = source_errors.get(other_name) {
                        return Some(e.clone());
                    }
                    return Some(StepError::uncategorized(format!(
                        "withFallback: other={:?} not found",
                        other_name
                    )));
                }
            };
            artefacts.insert(step.r#as.clone(), base.with_fallback(&fb));
            None
        }
        "resolve" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => {
                    return Some(StepError::uncategorized(format!(
                        "resolve: this={:?} not found",
                        this_name
                    )))
                }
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
                Err(e) => Some(StepError::hocon(&e)),
            }
        }
        "resolveWith" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let src_name = step.source.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => {
                    return Some(StepError::uncategorized(format!(
                        "resolveWith: this={:?} not found",
                        this_name
                    )))
                }
            };
            let src_cfg = match artefacts.get(src_name).cloned() {
                Some(c) => c,
                None => {
                    if let Some(e) = source_errors.get(src_name) {
                        return Some(e.clone());
                    }
                    return Some(StepError::uncategorized(format!(
                        "resolveWith: source={:?} not found",
                        src_name
                    )));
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
                Err(e) => Some(StepError::hocon(&e)),
            }
        }
        "extract" => {
            let this_name = step.this.as_deref().unwrap_or("");
            let path = step.path.as_deref().unwrap_or("");
            let base = match artefacts.get(this_name).cloned() {
                Some(c) => c,
                None => {
                    return Some(StepError::uncategorized(format!(
                        "extract: this={:?} not found",
                        this_name
                    )))
                }
            };
            match base.get_config(path) {
                Ok(sub) => {
                    artefacts.insert(step.r#as.clone(), sub);
                    None
                }
                // A null there is Lightbend's ConfigException.Null, not
                // WrongType: in no category, as in `is_type_error`.
                Err(e) if is_null(&base, path) => Some(StepError::uncategorized(e.to_string())),
                Err(e) => Some(StepError::getter(&e)),
            }
        }
        other => Some(StepError::uncategorized(format!("unknown op {:?}", other))),
    }
}

fn validate_success(
    id: &str,
    expect: &Expect,
    artefacts: &HashMap<String, Config>,
    final_name: &str,
    step_errors: &[Option<StepError>],
    lightbend: Option<&str>,
) -> Result<(), Failure> {
    for (i, e) in step_errors.iter().enumerate() {
        if let Some(e) = e {
            return Err(Failure::StepError {
                step: i,
                msg: e.msg.clone(),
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

    // The tree comparison (Lightbend's -expected.json, else the YAML json).
    failures.extend(tree_failure(expect, cfg, lightbend));

    // Getter assertions.
    for g in &expect.getter {
        failures.extend(run_getter_assert(id, cfg, g));
    }

    match failures.len() {
        0 => Ok(()),
        1 => Err(failures.pop().unwrap()),
        _ => Err(Failure::Several(failures)),
    }
}

/// An error scenario's first step error against `errorAt` and, exactly,
/// `errorCategory` (which [`fixture_faults`] made sure is set and known).
fn validate_error(
    _id: &str,
    expect: &Expect,
    step_errors: &[Option<StepError>],
) -> Result<(), Failure> {
    let first_err = step_errors
        .iter()
        .enumerate()
        .find_map(|(i, e)| e.as_ref().map(|e| (i, e)));

    let (err_idx, err) = first_err.ok_or_else(|| Failure::NoError {
        category: expect.error_category.clone(),
    })?;

    if let Some(expected_at) = expect.error_at {
        if err_idx != expected_at {
            return Err(format!(
                "errorAt = {}, want {} (err={})",
                err_idx,
                expected_at,
                err.shown()
            )
            .into());
        }
    }

    let want = expect.error_category.as_deref().unwrap_or_default();
    if err.category.map(Category::scenario_name) != Some(want) {
        return Err(Failure::WrongCategory {
            category: want.to_owned(),
            msg: err.shown(),
        });
    }

    // errorContains: soft check (impl message text differs); log but do not
    // fail. Asserting it is o3co/rs.hocon#217 (post-window).
    if let Some(ref contains) = expect.error_contains {
        if !err.msg.contains(contains.as_str()) {
            eprintln!(
                "note: errorContains hint {:?} not in {:?} (impl-specific; not failing, \
                 o3co/rs.hocon#217)",
                contains, err.msg
            );
        }
    }

    Ok(())
}

/// The getter a getter assertion reads with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Via {
    /// `get_string` (Lightbend `getString`): `expectString`, and
    /// `expectError` without `probe`.
    String,
    /// `get_i64` (Lightbend `getInt`): `expectInt`, `probe: int`.
    I64,
    /// `get_f64` (Lightbend `getDouble`): `expectDouble`, `probe: double`.
    F64,
    /// serde, `get_as::<i64>`: the typed decoding path, held to the same
    /// expectations as `get_i64` (xx fixture-conventions, "Typed number
    /// getters").
    #[cfg(feature = "serde")]
    SerdeI64,
    /// serde, `get_as::<f64>`, held to the same expectations as `get_f64`.
    #[cfg(feature = "serde")]
    SerdeF64,
    /// `get_list` (Lightbend `getList`): `expectArray`.
    List,
    /// `get_config` (Lightbend `getConfig`): `expectObject`.
    Config,
}

impl Via {
    fn name(self) -> &'static str {
        match self {
            Via::String => "get_string",
            Via::I64 => "get_i64",
            Via::F64 => "get_f64",
            #[cfg(feature = "serde")]
            Via::SerdeI64 => "get_as::<i64>",
            #[cfg(feature = "serde")]
            Via::SerdeF64 => "get_as::<f64>",
            Via::List => "get_list",
            Via::Config => "get_config",
        }
    }
}

/// The readers of an integer assertion: the integer getter and, with serde,
/// the typed decoding path, which must give the same result.
const INT_READERS: &[Via] = &[
    Via::I64,
    #[cfg(feature = "serde")]
    Via::SerdeI64,
];

/// The readers of a double assertion, as [`INT_READERS`].
const DOUBLE_READERS: &[Via] = &[
    Via::F64,
    #[cfg(feature = "serde")]
    Via::SerdeF64,
];

/// A value one reader returned.
#[derive(Debug, PartialEq)]
enum Read {
    Str(String),
    Int(i64),
    Double(f64),
    Json(serde_json::Value),
}

/// Why a reader gave no value: the getter's error, or (a collection reader)
/// a value left unresolved inside what the getter returned.
#[derive(Debug)]
enum ReadError {
    Getter(hocon::ConfigError),
    Unresolved(String),
}

impl From<hocon::ConfigError> for ReadError {
    fn from(e: hocon::ConfigError) -> Self {
        ReadError::Getter(e)
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Getter(e) => write!(f, "{}", e),
            ReadError::Unresolved(what) => write!(f, "an element is not resolved: {}", what),
        }
    }
}

fn read(cfg: &Config, path: &str, via: Via) -> Result<Read, ReadError> {
    Ok(match via {
        Via::String => Read::Str(cfg.get_string(path)?),
        Via::I64 => Read::Int(cfg.get_i64(path)?),
        Via::F64 => Read::Double(cfg.get_f64(path)?),
        #[cfg(feature = "serde")]
        Via::SerdeI64 => Read::Int(cfg.get_as::<i64>(path)?),
        #[cfg(feature = "serde")]
        Via::SerdeF64 => Read::Double(cfg.get_as::<f64>(path)?),
        Via::List => {
            let items = cfg.get_list(path)?;
            Read::Json(unwrapped(&HoconValue::Array(items))?)
        }
        Via::Config => {
            // The getter decides whether there is an object; the value it
            // read is then converted structurally.
            cfg.get_config(path)?;
            match cfg.get(path) {
                Some(v) => Read::Json(unwrapped(v)?),
                None => unreachable!("get_config({:?}) succeeded on no value", path),
            }
        }
    })
}

/// A value as Lightbend's `unwrapped()` gives it in JSON. A number is read
/// from its lexeme as a number (`05` is 5; an integer keeps its precision),
/// never as a string. A value left unresolved inside is an error, not a
/// null, so it cannot meet a `null` expectation.
fn unwrapped(v: &HoconValue) -> Result<serde_json::Value, ReadError> {
    use serde_json::Value;
    Ok(match v {
        HoconValue::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| Ok((k.clone(), unwrapped(v)?)))
                .collect::<Result<_, ReadError>>()?,
        ),
        HoconValue::Array(items) => {
            Value::Array(items.iter().map(unwrapped).collect::<Result<_, _>>()?)
        }
        HoconValue::Scalar(sv) => match sv.value_type {
            ScalarType::Null => Value::Null,
            ScalarType::Boolean => match sv.raw.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                other => Value::String(other.to_owned()),
            },
            ScalarType::Number => number_json(&sv.raw),
            _ => Value::String(sv.raw.clone()),
        },
        other => return Err(ReadError::Unresolved(format!("{:?}", other))),
    })
}

/// A HOCON number lexeme as a JSON number: an integer as i64 or u64, else a
/// finite f64. A lexeme none of those reads stays its text, so it compares
/// unequal to any number.
fn number_json(raw: &str) -> serde_json::Value {
    if let Ok(i) = raw.parse::<i64>() {
        return i.into();
    }
    if let Ok(u) = raw.parse::<u64>() {
        return u.into();
    }
    raw.parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map(serde_json::Value::Number)
        .unwrap_or_else(|| serde_json::Value::String(raw.to_owned()))
}

/// What a getter assertion wants from each of its readers.
#[derive(Debug)]
enum Want {
    Value(Read),
    NotResolved,
    TypeError,
}

/// The expectation of a getter assertion and the readers that must meet it.
/// A malformed assertion (not exactly one `expect…` key, a `probe` off an
/// `expectError` or not `int` / `double`, an unknown `expectError`) is a
/// schema error, as Lightbend's runner treats it.
fn getter_expectation(g: &GetterAssert) -> Result<(Want, &'static [Via]), String> {
    let present: Vec<&str> = [
        ("expectInt", g.expect_int.is_some()),
        ("expectDouble", g.expect_double.is_some()),
        ("expectString", g.expect_string.is_some()),
        ("expectArray", g.expect_array.is_some()),
        ("expectObject", g.expect_object.is_some()),
        ("expectError", g.expect_error.is_some()),
    ]
    .iter()
    .filter_map(|(k, set)| set.then_some(*k))
    .collect();
    if present.len() != 1 {
        return Err(format!(
            "must set exactly one expect… key, got {:?}",
            present
        ));
    }
    if g.probe.is_some() && g.expect_error.is_none() {
        return Err("'probe' applies only to expectError".to_owned());
    }
    if let Some(v) = g.expect_int {
        return Ok((Want::Value(Read::Int(v)), INT_READERS));
    }
    if let Some(v) = g.expect_double {
        return Ok((Want::Value(Read::Double(v)), DOUBLE_READERS));
    }
    if let Some(ref v) = g.expect_string {
        return Ok((Want::Value(Read::Str(v.clone())), &[Via::String]));
    }
    if let Some(ref v) = g.expect_array {
        return Ok((Want::Value(Read::Json(yaml_to_json(v))), &[Via::List]));
    }
    if let Some(ref v) = g.expect_object {
        return Ok((Want::Value(Read::Json(yaml_to_json(v))), &[Via::Config]));
    }
    let want = match g.expect_error.as_deref() {
        Some("NotResolved") => Want::NotResolved,
        Some("TypeError") => Want::TypeError,
        other => return Err(format!("unknown expectError {:?}", other)),
    };
    let readers: &'static [Via] = match g.probe.as_deref() {
        None => &[Via::String],
        Some("int") => INT_READERS,
        Some("double") => DOUBLE_READERS,
        Some(other) => return Err(format!("'probe' must be int or double, got {:?}", other)),
    };
    Ok((want, readers))
}

/// Runs one getter assertion with each of its readers; every reader that
/// does not meet it is one failure.
fn run_getter_assert(id: &str, cfg: &Config, g: &GetterAssert) -> Vec<Failure> {
    let (want, readers) = match getter_expectation(g) {
        Ok(x) => x,
        Err(msg) => {
            return vec![Failure::Other(format!(
                "[{}] getter {:?}: {}",
                id, g.path, msg
            ))]
        }
    };
    readers
        .iter()
        .filter_map(|&via| check_reader(id, cfg, &g.path, via, &want).err())
        .collect()
}

fn check_reader(id: &str, cfg: &Config, path: &str, via: Via, want: &Want) -> Result<(), Failure> {
    let got = read(cfg, path, via);
    let shown = || match &got {
        Ok(v) => format!("{:?}", v),
        Err(e) => format!("error: {}", e),
    };
    let ok = match (want, &got) {
        (Want::Value(w), Ok(v)) => v == w,
        (Want::Value(_), Err(_)) => false,
        (Want::NotResolved, Err(ReadError::Getter(e))) => e.is_not_resolved(),
        (Want::TypeError, Err(ReadError::Getter(e))) => is_type_error(cfg, path, e),
        (Want::NotResolved | Want::TypeError, Err(ReadError::Unresolved(_))) => false,
        (Want::NotResolved | Want::TypeError, Ok(_)) => false,
    };
    if ok {
        return Ok(());
    }
    if let Want::NotResolved = want {
        return Err(Failure::GetterNotNotResolved {
            path: path.to_owned(),
            via,
            got: shown(),
        });
    }
    let wanted = match want {
        Want::Value(w) => format!("{:?}", w),
        _ => "TypeError (WrongType)".to_owned(),
    };
    Err(Failure::Getter {
        path: path.to_owned(),
        via,
        msg: format!(
            "[{}] getter {:?} ({}): got {}, want {}",
            id,
            path,
            via.name(),
            shown(),
            wanted
        ),
    })
}

/// Whether a getter error at `path` is Lightbend's WrongType: the getter
/// rejects the type of what is there. Not a missing key, not NotResolved,
/// and not a null — rs.hocon rejects a null as a type mismatch too, where
/// Lightbend raises ConfigException.Null. Where there is a value, decided on
/// the value, not on the message: the getters say `expected <type>`, serde
/// `cannot parse … as <type>`, and on a value that is there and resolved
/// neither has another error to give. Where there is none, the path
/// continues below a scalar or a list, which is WrongType too (xx
/// fixture-conventions, "Getter assertions") when the getter says so
/// (`expected <type>`; today rs.hocon says "key not found", rs#218).
fn is_type_error(cfg: &Config, path: &str, e: &hocon::ConfigError) -> bool {
    if e.is_not_resolved() || is_null(cfg, path) {
        return false;
    }
    match cfg.get(path) {
        Some(_) => true,
        None => e.message.starts_with("expected "),
    }
}

/// Whether the value at `path` is a null.
fn is_null(cfg: &Config, path: &str) -> bool {
    matches!(
        cfg.get(path),
        Some(HoconValue::Scalar(sv)) if sv.value_type == ScalarType::Null
    )
}

/// The text of the scenario's Lightbend `<stem>-expected.json` in `dir`
/// (the scenario file name without `.yaml`, matched whole, so `dr98-a` does
/// not pick up `dr98-a-b`'s), or `None` when xx.hocon generated none.
fn read_lightbend_json(dir: &Path, yaml_path: &Path) -> Result<Option<String>, String> {
    let stem = yaml_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("no file stem: {}", yaml_path.display()))?;
    let path = dir.join(format!("{}-expected.json", stem));
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {}", path.display(), e)),
    }
}

/// A JSON text as a value. Text that does not parse is a [`Failure::Other`],
/// not a mismatch, so it can never pass as a known gap's JSON mismatch.
/// `serde_json::Value` equality keeps types and keys: the string `"1.5"` is
/// not the number `1.5`, and a null-valued key is not a missing one.
fn parse_json(label: &str, text: &str) -> Result<serde_json::Value, Failure> {
    serde_json::from_str(text)
        .map_err(|e| Failure::Other(format!("{} does not parse: {}\n {}", label, e, text)))
}

/// The tree a success scenario expects: `lightbend` (the text of its
/// Lightbend -expected.json) when xx.hocon generated one, else the YAML
/// `json`, or `None` when there is neither. Both, with different values, is
/// a fault of the fixture ([`Failure::Other`]).
fn expected_tree(
    expect: &Expect,
    lightbend: Option<&str>,
) -> Result<Option<serde_json::Value>, Failure> {
    let from_yaml = match expect.json.as_deref() {
        Some(text) => Some(parse_json("the YAML json", text)?),
        None => None,
    };
    let Some(text) = lightbend else {
        return Ok(from_yaml);
    };
    let from_file = parse_json("Lightbend's -expected.json", text)?;
    match from_yaml {
        Some(yaml) if yaml != from_file => Err(Failure::Other(format!(
            "the fixture disagrees with itself (fix it in xx.hocon): Lightbend -expected.json \
             is {}, expect.json is {}",
            from_file, yaml
        ))),
        _ => Ok(Some(from_file)),
    }
}

/// The tree comparison of a success scenario's result (xx.hocon
/// docs/fixture-conventions.md, "Per-impl test runner contract"), mirroring
/// ts.hocon#272 and go.hocon#251. None when the scenario states
/// `isResolved: false`. A resolved result with no expected tree, or a broken
/// expectation, is a fault of the fixture ([`Failure::Other`]). An unresolved
/// result where a tree is expected (whether or not the scenario says
/// `isResolved: true`), or a resolved tree that differs, is a
/// [`Failure::JsonMismatch`].
fn tree_failure(expect: &Expect, cfg: &Config, lightbend: Option<&str>) -> Option<Failure> {
    if expect.is_resolved == Some(false) {
        return None;
    }
    let want = match expected_tree(expect, lightbend) {
        Ok(want) => want,
        Err(fault) => return Some(fault),
    };
    match want {
        None if cfg.is_resolved() => Some(Failure::Other(
            "a resolved success scenario with no Lightbend -expected.json and no YAML json: \
             nothing checks its tree"
                .to_owned(),
        )),
        None => None,
        Some(want) if !cfg.is_resolved() => Some(Failure::JsonMismatch(format!(
            "a tree is expected, but the config is unresolved\n want: {}",
            want
        ))),
        Some(want) => {
            let rendered = hocon::_render_json_for_test(cfg);
            match parse_json("the rendered JSON", &rendered) {
                Err(fault) => Some(fault),
                Ok(got) if got != want => Some(Failure::JsonMismatch(format!(
                    "JSON mismatch\n want: {}\n got:  {}",
                    want, rendered
                ))),
                Ok(_) => None,
            }
        }
    }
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
    let getter = GapKind::GetterNotNotResolved {
        path: "c.y.x",
        via: Via::String,
    };
    assert!(getter.matches(&Failure::GetterNotNotResolved {
        path: "c.y.x".into(),
        via: Via::String,
        got: String::new()
    }));
    assert!(!getter.matches(&Failure::GetterNotNotResolved {
        path: "a".into(),
        via: Via::String,
        got: String::new()
    }));
    assert!(!getter.matches(&Failure::GetterNotNotResolved {
        path: "c.y.x".into(),
        via: Via::I64,
        got: String::new()
    }));
    let double = GapKind::Getter {
        path: "a",
        via: Via::F64,
        got: "expected f64",
    };
    let double_failure = |via| Failure::Getter {
        path: "a".into(),
        via,
        msg: "got error: ConfigError: expected f64 (path: a)".into(),
    };
    assert!(double.matches(&double_failure(Via::F64)));
    assert!(!double.matches(&double_failure(Via::I64)));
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
        via: Via::I64,
        msg: "key not found".into(),
    };
    let kinds = [
        GapKind::StillResolved,
        GapKind::Getter {
            path: "p",
            via: Via::I64,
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
        let g = GetterAssert {
            path: path.to_owned(),
            expect_error: Some(kind.to_owned()),
            ..GetterAssert::default()
        };
        run_getter_assert("unit", &cfg, &g).is_empty()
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

fn resolved(text: &str) -> Config {
    hocon::parse_string_with_options(
        text,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .expect("parse")
    .resolve(ResolveOptions::defaults().with_use_system_environment(false))
    .expect("resolve")
}

/// The vias of the failures one getter assertion shows.
fn failing_vias(cfg: &Config, g: &GetterAssert) -> Vec<Via> {
    run_getter_assert("unit", cfg, g)
        .iter()
        .map(|f| match f {
            Failure::Getter { via, .. } | Failure::GetterNotNotResolved { via, .. } => *via,
            other => panic!("not a getter failure: {}", other),
        })
        .collect()
}

/// `expectInt` / `expectDouble` read with the integer / double getter, and
/// with serde too, each reader failing on its own; `probe` moves an
/// `expectError` onto those readers.
#[test]
fn typed_number_getter_assertions() {
    let cfg = resolved("i = 2\nd = \"1.5\"\nobj { x = 1 }\nu = \"1_000\"\n");
    let int = |path: &str, v: i64| GetterAssert {
        path: path.to_owned(),
        expect_int: Some(v),
        ..GetterAssert::default()
    };
    let double = |path: &str, v: f64| GetterAssert {
        path: path.to_owned(),
        expect_double: Some(v),
        ..GetterAssert::default()
    };
    let probe = |path: &str, probe: &str| GetterAssert {
        path: path.to_owned(),
        probe: Some(probe.to_owned()),
        expect_error: Some("TypeError".to_owned()),
        ..GetterAssert::default()
    };
    assert_eq!(failing_vias(&cfg, &int("i", 2)), []);
    assert_eq!(failing_vias(&cfg, &int("i", 3)), INT_READERS);
    assert_eq!(failing_vias(&cfg, &double("i", 2.0)), []);
    assert_eq!(failing_vias(&cfg, &double("d", 1.5)), []);
    assert_eq!(failing_vias(&cfg, &double("d", 2.5)), DOUBLE_READERS);
    assert_eq!(failing_vias(&cfg, &probe("u", "int")), []);
    assert_eq!(failing_vias(&cfg, &probe("u", "double")), []);
    assert_eq!(failing_vias(&cfg, &probe("obj", "int")), []);
    assert_eq!(failing_vias(&cfg, &probe("i", "int")), INT_READERS);
    assert_eq!(failing_vias(&cfg, &probe("i", "double")), DOUBLE_READERS);
    assert_eq!(failing_vias(&cfg, &probe("missing", "int")), INT_READERS);
}

/// `expectArray` and `expectObject` compare the value there, unwrapped, with
/// the YAML value: a different element, element type or member fails.
#[test]
fn array_and_object_getter_assertions() {
    let cfg = resolved("list = [1, 2.5, \"3\", null, [true]]\nobj { x = 1, y { z = [a] } }\n");
    let yaml = |text: &str| serde_yaml::from_str::<serde_yaml::Value>(text).unwrap();
    let array = |path: &str, v: &str| GetterAssert {
        path: path.to_owned(),
        expect_array: Some(yaml(v)),
        ..GetterAssert::default()
    };
    let object = |path: &str, v: &str| GetterAssert {
        path: path.to_owned(),
        expect_object: Some(yaml(v)),
        ..GetterAssert::default()
    };
    assert_eq!(
        failing_vias(&cfg, &array("list", "[1, 2.5, \"3\", null, [true]]")),
        []
    );
    assert_eq!(
        failing_vias(&cfg, &array("list", "[1, 2.5, 3, null, [true]]")),
        [Via::List]
    );
    assert_eq!(failing_vias(&cfg, &array("list", "[1, 2.5]")), [Via::List]);
    assert_eq!(failing_vias(&cfg, &array("obj", "[1]")), [Via::List]);
    assert_eq!(
        failing_vias(&cfg, &object("obj", "{x: 1, y: {z: [a]}}")),
        []
    );
    assert_eq!(
        failing_vias(&cfg, &object("obj", "{x: 1, y: {z: [b]}}")),
        [Via::Config]
    );
    assert_eq!(failing_vias(&cfg, &object("list", "{x: 1}")), [Via::Config]);
}

/// `expectArray` / `expectObject` read the value structurally: a number
/// lexeme is a number (`05` is 5, not "05"), a key with a quote or a
/// backslash is kept, and an element left unresolved fails the assertion
/// instead of meeting a `null`.
#[test]
fn collection_getters_read_the_value_structurally() {
    let yaml = |text: &str| serde_yaml::from_str::<serde_yaml::Value>(text).unwrap();
    let array = |v: &str| GetterAssert {
        path: "list".to_owned(),
        expect_array: Some(yaml(v)),
        ..GetterAssert::default()
    };
    let cfg =
        resolved("list = [05, 9007199254740993, true]\nobj { \"k\\\"q\" = 1, \"b\\\\s\" = [x] }\n");
    assert_eq!(
        failing_vias(&cfg, &array("[5, 9007199254740993, true]")),
        []
    );
    assert_eq!(
        failing_vias(&cfg, &array("[\"05\", 9007199254740993, true]")),
        [Via::List]
    );
    assert_eq!(
        failing_vias(&cfg, &array("[5, 9007199254740992, true]")),
        [Via::List]
    );
    let object = GetterAssert {
        path: "obj".to_owned(),
        expect_object: Some(yaml("{'k\"q': 1, 'b\\s': [x]}")),
        ..GetterAssert::default()
    };
    assert_eq!(failing_vias(&cfg, &object), []);

    let kept = hocon::parse_string_with_options(
        "list = [${missing}]\nobj { x = ${missing} }\n",
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .expect("parse")
    .resolve(
        ResolveOptions::defaults()
            .with_use_system_environment(false)
            .with_allow_unresolved(true),
    )
    .expect("resolve");
    assert_eq!(failing_vias(&kept, &array("[null]")), [Via::List]);
    let null_member = GetterAssert {
        path: "obj".to_owned(),
        expect_object: Some(yaml("{x: null}")),
        ..GetterAssert::default()
    };
    assert_eq!(failing_vias(&kept, &null_member), [Via::Config]);
}

/// A getter assertion that does not set exactly one `expect…` key, or sets
/// `probe` off an `expectError` or to another getter, is a schema error that
/// no known gap can match.
#[test]
fn malformed_getter_assertion_is_a_schema_error() {
    let cfg = resolved("a = 1\n");
    let malformed = [
        GetterAssert {
            path: "a".into(),
            ..GetterAssert::default()
        },
        GetterAssert {
            path: "a".into(),
            expect_int: Some(1),
            expect_double: Some(1.0),
            ..GetterAssert::default()
        },
        GetterAssert {
            path: "a".into(),
            probe: Some("int".into()),
            expect_int: Some(1),
            ..GetterAssert::default()
        },
        GetterAssert {
            path: "a".into(),
            probe: Some("float".into()),
            expect_error: Some("TypeError".into()),
            ..GetterAssert::default()
        },
    ];
    for g in &malformed {
        let failures = run_getter_assert("unit", &cfg, g);
        assert!(
            matches!(failures.as_slice(), [Failure::Other(_)]),
            "{:?}: {:?}",
            g,
            failures
        );
    }
}

/// The scenario dr63 of o3co/xx.hocon#172, a listed gap: rs.hocon's double
/// getter (and serde f64) reject the padded string "1.0 ".
const DR63: &str = r#"description: The string "1.0 " read with the integer and the double getter.
sources:
  receiver:
    parseString: |
      a = "1.0 "
build:
  - { op: take, source: receiver, as: r0 }
  - { op: resolve, this: r0, allowUnresolved: false, useSystemEnvironment: false, as: result }
expect:
  outcome: success
  isResolved: true
  json: '{"a":"1.0 "}'
  getter:
    - { path: "a", expectInt: 1 }
    - { path: "a", expectDouble: 1.0 }
"#;

/// A getter value of another YAML type than its key's is a schema error, as
/// in Lightbend's runner: `expectString: true` is a boolean, `expectDouble:
/// 1` an integer.
#[test]
fn getter_value_must_be_its_yaml_type() {
    let parse = |text: &str| serde_yaml::from_str::<GetterAssert>(text);
    assert!(parse("{ path: a, expectString: \"010\" }").is_ok());
    assert!(parse("{ path: a, expectString: true }").is_err());
    assert_eq!(
        parse("{ path: a, expectDouble: 1.5 }")
            .unwrap()
            .expect_double,
        Some(1.5)
    );
    assert!(parse("{ path: a, expectDouble: 1 }").is_err());
    assert!(parse("{ path: a, expectDouble: \"1.0\" }").is_err());
    assert_eq!(parse("{ path: a }").unwrap().expect_double, None);
    // A key that is written is not null: null is not an omitted key.
    for key in [
        "probe",
        "expectInt",
        "expectDouble",
        "expectString",
        "expectArray",
        "expectObject",
        "expectError",
    ] {
        assert!(
            parse(&format!("{{ path: a, {}: null }}", key)).is_err(),
            "{}: null",
            key
        );
    }
}

/// A fresh, empty scenario directory (and expected directory) under the
/// cargo target tmpdir.
fn corpus_dir(name: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "dr-corpus-{}-{}",
        name,
        if cfg!(feature = "serde") {
            "serde"
        } else {
            "plain"
        }
    ));
    let _ = std::fs::remove_dir_all(&root);
    let (yaml, expected) = (root.join("yaml"), root.join("expected"));
    std::fs::create_dir_all(&yaml).unwrap();
    std::fs::create_dir_all(&expected).unwrap();
    (yaml, expected)
}

/// An unknown getter key or `expect:` key fails the run, also on a scenario
/// that is a listed known gap: the key is not skipped. The mutation of each
/// is checked against the unmutated scenario, which is the known gap.
#[test]
fn unknown_keys_fail_the_run() {
    let unmutated = {
        let (yaml, expected) = corpus_dir("unmutated");
        std::fs::write(yaml.join("dr63-number-string-trailing-space.yaml"), DR63).unwrap();
        run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS)
    };
    assert_eq!(unmutated.known_gaps, ["dr63"]);
    assert!(unmutated.failed.is_empty());

    let mutations = [
        (
            "getter",
            DR63.replace("expectInt: 1 }", "expectInt: 1, expectFloat: 1.0 }"),
        ),
        (
            "getter-bool",
            DR63.replace("expectInt: 1 }", "expectInt: 1, expectBool: true }"),
        ),
        (
            "explicit-null-second-key",
            DR63.replace(
                "expectDouble: 1.0 }",
                "expectDouble: 1.0, expectInt: null }",
            ),
        ),
        (
            "explicit-null-expect-key",
            DR63.replace(
                "  isResolved: true\n",
                "  isResolved: true\n  errorAt: null\n",
            ),
        ),
        (
            "double-written-as-int",
            DR63.replace("expectDouble: 1.0", "expectDouble: 1"),
        ),
        (
            "expect",
            DR63.replace(
                "  isResolved: true\n",
                "  isResolved: true\n  expectJson: x\n",
            ),
        ),
    ];
    for (name, text) in &mutations {
        assert_ne!(text, DR63, "mutation {} did not apply", name);
        let (yaml, expected) = corpus_dir(name);
        std::fs::write(yaml.join("dr63-number-string-trailing-space.yaml"), text).unwrap();
        let tally = run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS);
        assert_eq!(tally.failed, ["dr63"], "mutation {}", name);
        assert!(tally.known_gaps.is_empty(), "mutation {}", name);
    }

    // A scenario the runner skips (a fromMap scenario, without serde) is
    // read all the same: unmutated it is skipped, mutated it fails.
    if let Some((skipped_id, _)) = SCENARIO_SKIP.first() {
        let (yaml, expected) = corpus_dir("skipped");
        let file = yaml.join(format!("{}-skipped.yaml", skipped_id));
        std::fs::write(&file, DR63).unwrap();
        assert_eq!(
            run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS).skipped,
            [*skipped_id]
        );
        std::fs::write(&file, &mutations[0].1).unwrap();
        let skipped = run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS);
        assert_eq!(skipped.failed, [*skipped_id]);
        assert!(skipped.skipped.is_empty());
    }
}

/// A known gap whose scenario is not on disk yet (the xx.hocon PR is not
/// merged) is "not yet published": neither a pass nor a failure, and the
/// "listed gap passes" check does not fire. Once the scenario is on disk the
/// same entry is an ordinary typed gap: it holds when the scenario fails its
/// listed way, and fails the run when the scenario passes.
#[test]
fn absent_known_gap_is_unpublished_until_on_disk() {
    let (yaml, expected) = corpus_dir("absent");
    let absent = run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS);
    assert!(absent.failed.is_empty());
    assert!(absent.known_gaps.is_empty());
    assert_eq!(absent.unpublished.len(), SCENARIO_KNOWN_GAPS.len());
    assert!(absent.unpublished.contains(&"dr63"));

    std::fs::write(yaml.join("dr63-number-string-trailing-space.yaml"), DR63).unwrap();
    let present = run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS);
    assert_eq!(present.known_gaps, ["dr63"]);
    assert!(present.failed.is_empty());
    assert!(!present.unpublished.contains(&"dr63"));
    assert_eq!(present.unpublished.len(), SCENARIO_KNOWN_GAPS.len() - 1);

    // The scenario on disk passes (here, without the padding, its YAML json
    // too): the listed gap fails the run.
    let path = yaml.join("dr63-number-string-trailing-space.yaml");
    std::fs::write(
        &path,
        DR63.replace("a = \"1.0 \"", "a = \"1.0\"")
            .replace(r#"{"a":"1.0 "}"#, r#"{"a":"1.0"}"#),
    )
    .unwrap();
    let result = run_scenario("dr63", &path, &expected);
    assert!(result.is_ok(), "{:?}", result);
    let passing = run_corpus(&yaml, &expected, SCENARIO_KNOWN_GAPS);
    assert_eq!(passing.failed, ["dr63"]);
    assert!(passing.known_gaps.is_empty());
}

/// A synthetic success scenario `dr99-tree` resolving `hocon` with
/// allowUnresolved, with this YAML `json` and `isResolved` (each if given),
/// and with this Lightbend -expected.json (if given), run alone and under a
/// known gap of `JsonMismatch`, and its own result. Lightbend runs it, and
/// its -expected.txt says `isResolved: <is_resolved>` (when given).
fn tree_case(
    name: &str,
    hocon: &str,
    json: Option<&str>,
    is_resolved: Option<bool>,
    lightbend: Option<&str>,
) -> (Tally, Tally, Result<(), Failure>) {
    let txt = is_resolved.map(|r| format!("isResolved: {}\n", r));
    tree_case_with(
        name,
        hocon,
        json,
        is_resolved,
        lightbend,
        false,
        txt.as_deref(),
    )
}

/// [`tree_case`] with `lightbendSkip: <skip>` and this Lightbend
/// -expected.txt (if given).
fn tree_case_with(
    name: &str,
    hocon: &str,
    json: Option<&str>,
    is_resolved: Option<bool>,
    lightbend: Option<&str>,
    skip: bool,
    txt: Option<&str>,
) -> (Tally, Tally, Result<(), Failure>) {
    let mut extra = String::new();
    if let Some(r) = is_resolved {
        extra += &format!("  isResolved: {}\n", r);
    }
    if let Some(j) = json {
        extra += &format!("  json: '{}'\n", j);
    }
    let scenario = format!(
        "description: a tree-comparison self-check\n{}\
         sources:\n  receiver:\n    parseString: |\n      {}\n\
         build:\n  - {{ op: take, source: receiver, as: r0 }}\n  \
         - {{ op: resolve, this: r0, allowUnresolved: true, useSystemEnvironment: false, as: result }}\n\
         expect:\n  outcome: success\n{}",
        if skip { "lightbendSkip: true\n" } else { "" },
        hocon,
        extra
    );
    let (yaml, expected) = corpus_dir(&format!("tree-{}", name));
    std::fs::write(yaml.join("dr99-tree.yaml"), scenario).unwrap();
    if let Some(text) = lightbend {
        std::fs::write(expected.join("dr99-tree-expected.json"), text).unwrap();
    }
    if let Some(text) = txt {
        std::fs::write(expected.join("dr99-tree-expected.txt"), text).unwrap();
    }
    const JSON_GAP: &[GapEntry] = &[("dr99", &[GapKind::JsonMismatch], "a stand-in")];
    (
        run_corpus(&yaml, &expected, &[]),
        run_corpus(&yaml, &expected, JSON_GAP),
        run_scenario("dr99", &yaml.join("dr99-tree.yaml"), &expected),
    )
}

/// The tree comparison, mirroring ts.hocon#272's and go.hocon#251's synthetic
/// cases: the Lightbend file when xx.hocon generated one, else the YAML json;
/// both must agree; a resolved scenario with neither fails; a scenario that
/// wants its result unresolved is not compared; an unresolved result where a
/// tree is expected fails the comparison; the comparison keeps types and
/// keys. A JSON mismatch is what a `JsonMismatch` gap accepts; a fixture
/// fault no gap accepts.
#[test]
fn tree_comparison() {
    const RESOLVED: &str = "a = \"1.0\"";
    const UNRESOLVED: &str = "a = ${m}";
    #[derive(Debug, PartialEq)]
    enum Want {
        Pass,
        Mismatch,
        Fault,
    }
    /// (name, HOCON, YAML json, isResolved, Lightbend file, outcome).
    type Case = (
        &'static str,
        &'static str,
        Option<&'static str>,
        Option<bool>,
        Option<&'static str>,
        Want,
    );
    let cases: &[Case] = &[
        (
            "file-matching",
            RESOLVED,
            None,
            None,
            Some(r#"{"a": "1.0"}"#),
            Want::Pass,
        ),
        (
            "file-differing",
            RESOLVED,
            None,
            None,
            Some(r#"{"a": "2.0"}"#),
            Want::Mismatch,
        ),
        (
            "yaml-matching",
            RESOLVED,
            Some(r#"{"a": "1.0"}"#),
            None,
            None,
            Want::Pass,
        ),
        (
            "yaml-differing",
            RESOLVED,
            Some(r#"{"a": "2.0"}"#),
            None,
            None,
            Want::Mismatch,
        ),
        (
            "both-equal-as-values",
            RESOLVED,
            Some(r#"{"a":"1.0"}"#),
            None,
            Some("{\n  \"a\" : \"1.0\"\n}\n"),
            Want::Pass,
        ),
        (
            "both-differing",
            RESOLVED,
            Some(r#"{"a": "1.0"}"#),
            None,
            Some(r#"{"a": "1"}"#),
            Want::Fault,
        ),
        ("neither-resolved", RESOLVED, None, None, None, Want::Fault),
        // Lightbend runs it and no -expected.txt says it stays unresolved:
        // a fault before any step, whatever the result.
        (
            "neither-unresolved",
            UNRESOLVED,
            None,
            None,
            None,
            Want::Fault,
        ),
        (
            "wants-unresolved",
            UNRESOLVED,
            None,
            Some(false),
            None,
            Want::Pass,
        ),
        (
            "wants-unresolved-with-a-file",
            UNRESOLVED,
            None,
            Some(false),
            Some(r#"{"a": "x"}"#),
            Want::Pass,
        ),
        // A YAML json with isResolved: false is a fault of the fixture.
        (
            "wants-unresolved-with-a-yaml-json",
            UNRESOLVED,
            Some(r#"{"a": "x"}"#),
            Some(false),
            None,
            Want::Fault,
        ),
        (
            "unresolved-with-a-file",
            UNRESOLVED,
            None,
            None,
            Some(r#"{"a": "x"}"#),
            Want::Mismatch,
        ),
        (
            "unresolved-with-a-yaml-json",
            UNRESOLVED,
            Some(r#"{"a": "x"}"#),
            None,
            None,
            Want::Mismatch,
        ),
        (
            "invalid-file",
            RESOLVED,
            None,
            None,
            Some(r#"{"a":"#),
            Want::Fault,
        ),
        // The comparison keeps JSON types and key presence.
        (
            "number-for-a-number-string",
            "a = \"1.5\"",
            None,
            None,
            Some(r#"{"a": 1.5}"#),
            Want::Mismatch,
        ),
        (
            "bool-for-a-number",
            "a = 1",
            None,
            None,
            Some(r#"{"a": true}"#),
            Want::Mismatch,
        ),
        (
            "null-for-a-missing-key",
            RESOLVED,
            None,
            None,
            Some(r#"{"a": "1.0", "b": null}"#),
            Want::Mismatch,
        ),
        (
            "both-a-string-and-a-number",
            "a = \"1\"",
            Some(r#"{"a": "1"}"#),
            None,
            Some(r#"{"a": 1}"#),
            Want::Fault,
        ),
    ];
    for (name, hocon, json, is_resolved, lightbend, want) in cases {
        let (alone, under_gap, _) = tree_case(name, hocon, *json, *is_resolved, *lightbend);
        match want {
            Want::Pass => {
                assert_eq!(alone.passed, ["dr99"], "{}", name);
                // A listed gap that passes fails the run.
                assert_eq!(under_gap.failed, ["dr99"], "{}", name);
            }
            Want::Mismatch => {
                assert_eq!(alone.failed, ["dr99"], "{}", name);
                assert_eq!(under_gap.known_gaps, ["dr99"], "{}", name);
            }
            Want::Fault => {
                assert_eq!(alone.failed, ["dr99"], "{}", name);
                assert_eq!(under_gap.failed, ["dr99"], "{}", name);
                assert!(under_gap.known_gaps.is_empty(), "{}", name);
            }
        }
    }

    // A tree on an unresolved result with isResolved: true stated: both the
    // isResolved and the tree comparison fail, so a JSON gap alone does not
    // accept it.
    let (alone, under_gap, result) = tree_case(
        "unresolved-isresolved-true",
        UNRESOLVED,
        None,
        Some(true),
        Some(r#"{"a": "x"}"#),
    );
    assert_eq!(alone.failed, ["dr99"]);
    assert_eq!(under_gap.failed, ["dr99"]);
    match result {
        Err(Failure::Several(all)) => assert!(
            matches!(
                all.as_slice(),
                [
                    Failure::IsResolved {
                        got: false,
                        want: true
                    },
                    Failure::JsonMismatch(_)
                ]
            ),
            "{:?}",
            all
        ),
        other => panic!(
            "want isResolved and the tree comparison to fail: {:?}",
            other
        ),
    }
}

/// A scenario with no tree: Lightbend's -expected.txt decides for a scenario
/// Lightbend runs, before any step; the result decides for a `lightbendSkip`
/// one.
#[test]
fn no_tree_decided_by_expected_txt_or_result() {
    const RESOLVED: &str = "a = \"1.0\"";
    const UNRESOLVED: &str = "a = ${m}";
    // (name, HOCON, lightbendSkip, -expected.txt, passes).
    let cases: &[(&str, &str, bool, Option<&str>, bool)] = &[
        (
            "txt-unresolved",
            UNRESOLVED,
            false,
            Some("isResolved: false\n"),
            true,
        ),
        (
            "txt-resolved",
            UNRESOLVED,
            false,
            Some("isResolved: true\n"),
            false,
        ),
        ("txt-no-line", UNRESOLVED, false, Some("getter:\n"), false),
        ("skip-unresolved", UNRESOLVED, true, None, true),
        ("skip-resolved", RESOLVED, true, None, false),
    ];
    for (name, hocon, skip, txt, passes) in cases {
        let (alone, under_gap, _) = tree_case_with(name, hocon, None, None, None, *skip, *txt);
        if *passes {
            assert_eq!(alone.passed, ["dr99"], "{}", name);
        } else {
            assert_eq!(alone.failed, ["dr99"], "{}", name);
            assert_eq!(under_gap.failed, ["dr99"], "{}", name);
        }
    }
}

/// A synthetic scenario `dr97-order` whose one source does not parse, so its
/// `take` (step 0) raises a ParseError, with this `expect:` block and this
/// Lightbend -expected.json and -expected.txt (each if given), run under a
/// known gap that accepts that step error (or, for an error scenario, a
/// category mismatch).
fn step_error_case(name: &str, expect: &str, lightbend: Option<&str>, txt: Option<&str>) -> Tally {
    let scenario = format!(
        "description: an order self-check\n\
         sources:\n  receiver:\n    parseString: |\n      a = {{\n\
         build:\n  - {{ op: take, source: receiver, as: r0 }}\n  \
         - {{ op: resolve, this: r0, allowUnresolved: false, useSystemEnvironment: false, as: result }}\n\
         expect:\n{}",
        expect
    );
    let (yaml, expected) = corpus_dir(&format!("order-{}", name));
    std::fs::write(yaml.join("dr97-order.yaml"), scenario).unwrap();
    if let Some(text) = lightbend {
        std::fs::write(expected.join("dr97-order-expected.json"), text).unwrap();
    }
    if let Some(text) = txt {
        std::fs::write(expected.join("dr97-order-expected.txt"), text).unwrap();
    }
    const STEP_GAP: &[GapEntry] = &[(
        "dr97",
        &[GapKind::StepError {
            step: 0,
            got: "ParseError",
        }],
        "a stand-in",
    )];
    const CATEGORY_GAP: &[GapEntry] = &[(
        "dr97",
        &[GapKind::WrongCategory {
            want: "ResolveError",
            got: "ParseError",
        }],
        "a stand-in",
    )];
    let gaps = if expect.contains("outcome: error") {
        CATEGORY_GAP
    } else {
        STEP_GAP
    };
    run_corpus(&yaml, &expected, gaps)
}

/// The checks no known gap may accept come before a step error is acted on
/// (xx docs/fixture-conventions.md, "Order"): a fixture whose two trees
/// differ, a YAML json with isResolved: false, a success scenario Lightbend
/// runs with no tree and no -expected.txt saying it stays unresolved, an
/// unknown or missing errorCategory each fail the run, even where a known
/// gap accepts the step error the scenario raises.
#[test]
fn fixture_faults_come_before_step_errors() {
    const SUCCESS: &str = "  outcome: success\n";
    // The control: a consistent fixture whose step error the gap accepts.
    let control = step_error_case(
        "control",
        &format!("{}  json: '{{\"a\": 1}}'\n", SUCCESS),
        Some(r#"{"a": 1}"#),
        None,
    );
    assert_eq!(control.known_gaps, ["dr97"]);
    let faults = [
        (
            "trees-differ",
            format!("{}  json: '{{\"a\": 1}}'\n", SUCCESS),
            Some(r#"{"a": 2}"#),
            None,
        ),
        (
            "yaml-json-unresolved",
            format!("{}  isResolved: false\n  json: '{{\"a\": 1}}'\n", SUCCESS),
            None,
            None,
        ),
        ("no-tree-no-txt", SUCCESS.to_owned(), None, None),
        (
            "no-tree-txt-resolved",
            SUCCESS.to_owned(),
            None,
            Some("isResolved: true\n"),
        ),
        (
            "unknown-category",
            "  outcome: error\n  errorCategory: Weird\n".to_owned(),
            None,
            None,
        ),
        (
            "no-category",
            "  outcome: error\n  errorAt: 0\n".to_owned(),
            None,
            None,
        ),
    ];
    for (name, expect, lightbend, txt) in &faults {
        let tally = step_error_case(name, expect, *lightbend, *txt);
        assert_eq!(tally.failed, ["dr97"], "{}", name);
        assert!(tally.known_gaps.is_empty(), "{}", name);
    }
    // The error-side control: a known category the step error does not
    // have is a category mismatch, which the gap accepts.
    let wrong = step_error_case(
        "wrong-category",
        "  outcome: error\n  errorCategory: ResolveError\n",
        None,
        None,
    );
    assert_eq!(wrong.known_gaps, ["dr97"]);
}

/// A synthetic error scenario resolving `hocon`, wanting `category`, run
/// alone: whether it passes.
fn category_case(name: &str, hocon: &str, category: &str) -> bool {
    let scenario = format!(
        "description: a category self-check\n\
         sources:\n  receiver:\n    parseString: |\n      {}\n\
         build:\n  - {{ op: take, source: receiver, as: r0 }}\n  \
         - {{ op: resolve, this: r0, allowUnresolved: false, useSystemEnvironment: false, as: result }}\n\
         expect:\n  outcome: error\n  errorCategory: {}\n",
        hocon, category
    );
    let (yaml, expected) = corpus_dir(&format!("category-{}-{}", name, category));
    std::fs::write(yaml.join("dr96-category.yaml"), scenario).unwrap();
    let tally = run_corpus(&yaml, &expected, &[]);
    assert!(tally.failed.len() + tally.passed.len() == 1, "{:?}", tally);
    !tally.passed.is_empty()
}

/// An `extract` of a value of another type is a TypeError; of a null, which
/// Lightbend raises as ConfigException.Null, it is in no category.
#[test]
fn extract_of_a_null_is_no_type_error() {
    let run = |name: &str, hocon: &str| {
        let scenario = format!(
            "description: an extract self-check\n\
             sources:\n  receiver:\n    parseString: |\n      {}\n\
             build:\n  - {{ op: take, source: receiver, as: r0 }}\n  \
             - {{ op: extract, this: r0, path: a, as: result }}\n\
             expect:\n  outcome: error\n  errorAt: 1\n  errorCategory: TypeError\n",
            hocon
        );
        let (yaml, expected) = corpus_dir(&format!("extract-{}", name));
        std::fs::write(yaml.join("dr95-extract.yaml"), scenario).unwrap();
        run_corpus(&yaml, &expected, &[])
    };
    assert_eq!(run("string", "a = x").passed, ["dr95"]);
    assert_eq!(run("null", "a = null").failed, ["dr95"]);
}

/// An error matches its scenario's category exactly: each error rs.hocon
/// raises meets its own category and no other (the runner once accepted
/// any error whose message mentioned "resolve" as a TypeError or a
/// CycleError).
#[test]
fn error_category_is_exact() {
    let cases: &[(&str, &str, &str)] = &[
        ("parse", "a = {", "ParseError"),
        ("undefined", "a = ${missing}", "ResolveError"),
        ("cycle", "a = ${b}\n      b = ${a}", "CycleError"),
        ("concat", "a = [1] {x = 1}", "TypeError"),
    ];
    let all = [
        "ParseError",
        "ResolveError",
        "CycleError",
        "TypeError",
        "NotResolved",
    ];
    for (name, hocon, category) in cases {
        for other in all {
            assert_eq!(
                category_case(name, hocon, other),
                other == *category,
                "{} ({:?}) wanting {}",
                name,
                hocon,
                other
            );
        }
    }
}

/// The Lightbend file is found by the whole scenario stem.
#[test]
fn lightbend_file_by_the_whole_stem() {
    let (_, expected) = corpus_dir("stem");
    std::fs::write(expected.join("dr98-a-b-expected.json"), "{}").unwrap();
    assert_eq!(
        read_lightbend_json(&expected, Path::new("x/dr98-a.yaml")),
        Ok(None)
    );
    assert_eq!(
        read_lightbend_json(&expected, Path::new("x/dr98-a-b.yaml")),
        Ok(Some("{}".to_owned()))
    );
}
