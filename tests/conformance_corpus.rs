// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! The xx.hocon fixture groups that have no runner of their own.
//!
//! Every directory under `tests/testdata/hocon/` is either run by a dedicated
//! runner ([`DEDICATED`], which names the file), holds inputs that are not
//! cases ([`INPUTS_ONLY`]), or is run here. A group xx.hocon adds is
//! therefore run here as soon as it is fetched, with no change to this file;
//! it cannot sit on disk unrun.
//!
//! Each case is a `<stem>.conf` with one sidecar in
//! `tests/testdata/expected/<group>/`: `<stem>.error` (it must fail to parse
//! or resolve) or `<stem>-expected.json` (it must resolve to that JSON). A
//! `<stem>-inner.conf` (or `-inner-inner.conf`) with no sidecar is an include
//! target, not a case. Any other `.conf` without a sidecar fails: it would
//! otherwise pass unchecked. These groups are hermetic
//! (`HERMETIC_NO_ENV_GROUPS` in xx.hocon), so each case resolves with an
//! empty environment.
//!
//! An `.error` case whose `<stem>.expectation.md` says `kind: o3co-limit`
//! must also fail with a resolution-limit error (resolution-model §10.3), not
//! with another one (docs/fixture-conventions.md, "Resolution-model
//! fixtures", Runner contract).

#[path = "common/category.rs"]
mod category;
#[path = "common/fixtures.rs"]
mod fixtures;
#[path = "common/rs_c.rs"]
mod rs_c;

use std::collections::HashMap;
use std::path::Path;

/// Groups run by a dedicated runner: (group, test file).
const DEDICATED: &[(&str, &str)] = &[
    ("array-root", "spec_s3_5_array_root.rs"),
    ("byte-single-letter", "conformance_bsl.rs"),
    ("concat-errors", "concat_errors_test.rs"),
    ("deferred-resolution", "deferred_resolution_fixtures.rs"),
    ("empty-file", "conformance_empty_file.rs"),
    ("env-var-list", "env_var_list_test.rs"),
    ("equiv01", "lightbend_test.rs"),
    ("equiv02", "lightbend_test.rs"),
    ("equiv03", "lightbend_test.rs"),
    ("equiv04", "lightbend_test.rs"),
    ("equiv05", "lightbend_test.rs"),
    ("include-package", "include_package_test.rs"),
    ("include-reservation", "include_reservation_test.rs"),
    ("key-hyphen-position", "conformance_key_hyphen_position.rs"),
    ("numeric-obj-array", "s15_fixtures.rs"),
    (
        "optional-cycle-repeat",
        "issue199_optional_cycle_reentry.rs",
    ),
    ("path-empty-segment", "issue68_path_empty_segment.rs"),
    (
        "path-expr-whitespace",
        "conformance_path_expr_whitespace.rs",
    ),
    ("properties-conflict", "conformance_properties_conflict.rs"),
    ("properties-syntax", "conformance_properties_syntax.rs"),
    ("quoted-control", "issue130_quoted_control.rs"),
    ("self-ref-lookback", "self_ref_lookback_test.rs"),
    ("subst-tokenize", "lightbend_test.rs"),
    ("units-default", "units_default_test.rs"),
    ("unquoted-forbidden", "issue68_path_empty_segment.rs"),
    ("unquoted-parens", "conformance_unquoted_parens.rs"),
    ("unquoted-starts", "s8_unquoted_starts.rs"),
    (
        "whitespace-predicate",
        "conformance_whitespace_predicate.rs",
    ),
];

/// Directories that hold inputs, not cases: (directory, why).
const INPUTS_ONLY: &[(&str, &str)] = &[
    (
        "beanconfig",
        "Lightbend's ConfigBeanFactory input; xx.hocon generates no expected output for it",
    ),
    (
        "subdir",
        "include targets of the root mirror's file-include.conf (run by lightbend_test.rs)",
    ),
];

/// How a case fares against its sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Rejected with an `.error` sidecar, or the expected JSON.
    Pass,
    /// Carries an `.error` sidecar, but resolves.
    Accepted,
    /// Carries a `-expected.json` sidecar, but fails.
    Rejected,
    /// Carries a `-expected.json` sidecar and resolves, to other JSON.
    Mismatch,
    /// An `o3co-limit` case with an `.error` sidecar that fails with an error
    /// other than a resolution limit.
    NotLimit,
}

/// A known gap: (`group/id`, the one outcome it shows, reason). It holds only
/// while the case shows exactly that outcome: a case that passes, or fails
/// another way, fails the run. An entry whose case is not on disk is not yet
/// published: neither a pass nor a failure.
type Gap = (&'static str, Outcome, &'static str);

const XX115: &str = "S13.11 / S14b.3 (o3co/xx.hocon#115): an included root-level value \
     discards the including file's prior value instead of keeping it — pending rs window \
     port (o3co/xx.hocon#67)";

const XX123: &str = "S13.10 (o3co/xx.hocon#123): a required substitution whose target an \
     undefined optional removed resolves silently instead of failing; the -pending-125 and \
     -window cases need the #125 merge stacks too — pending rs window port (o3co/xx.hocon#67)";

const XX125: &str = "#67 / #125 window step (a): resolved values memoized per value instance, \
     not per path (resolve-memo), and a stack that re-enters its own object (E23, \
     stack-override) — pending rs window port (o3co/xx.hocon#67)";

const XX188: &str = "E23 rule 1 (o3co/xx.hocon#188, resolution-model §6.3): a cycle whose \
     closing substitution is required passes out to the first optional member further out, \
     which gives MISSING — window step (b), xx#188; port pending";

const XX67: &str = "resolution-model (o3co/xx.hocon#67, #125–#128 window): merge stacks, \
     look-back views, restricted lookup, memo and the interim cycle rule — pending rs window \
     port";

const XX134: &str = "o3co/xx.hocon#134: rs.hocon rejects a valid \\uXXXX surrogate-pair escape \
     in a quoted string (ParseError \"invalid unicode escape\"), so the document fails to parse \
     before it resolves";

use Outcome::{Accepted, Mismatch, NotLimit, Rejected};

/// Known gaps that hold only while the case fails with one particular error:
/// (`group/id` of a [`KNOWN_GAPS`] entry, a substring its detail must
/// contain). An outcome alone would accept any error: rv148 (`Rejected`)
/// would take a resolution-limit error, and rv149 (`NotLimit`) any error
/// that is not one, under a reason that names a parse error.
const GAP_DETAILS: &[(&str, &str)] = &[
    (
        "resolution-model/rv148",
        "ParseError at 4:6: invalid unicode escape",
    ),
    (
        "resolution-model/rv149",
        "ParseError at 4:6: invalid unicode escape",
    ),
];

const KNOWN_GAPS: &[Gap] = &[
    // include-optional-prior (12)
    ("include-optional-prior/io01", Mismatch, XX115),
    ("include-optional-prior/io02", Mismatch, XX115),
    ("include-optional-prior/io03", Mismatch, XX115),
    ("include-optional-prior/io04", Mismatch, XX115),
    ("include-optional-prior/io05", Mismatch, XX115),
    ("include-optional-prior/io06", Mismatch, XX115),
    ("include-optional-prior/io07", Mismatch, XX115),
    ("include-optional-prior/io08", Mismatch, XX115),
    ("include-optional-prior/io16", Mismatch, XX115),
    ("include-optional-prior/io18", Mismatch, XX115),
    ("include-optional-prior/io19", Accepted, XX115),
    ("include-optional-prior/io20", Mismatch, XX115),
    // resolution-model (74)
    ("resolution-model/rv005", Mismatch, XX67),
    ("resolution-model/rv011", Accepted, XX67),
    ("resolution-model/rv012", Rejected, XX67),
    ("resolution-model/rv013", Rejected, XX67),
    ("resolution-model/rv014", Mismatch, XX67),
    ("resolution-model/rv015", Mismatch, XX67),
    ("resolution-model/rv016", Rejected, XX67),
    ("resolution-model/rv017", Rejected, XX67),
    ("resolution-model/rv018", Mismatch, XX67),
    ("resolution-model/rv020", Mismatch, XX67),
    ("resolution-model/rv021", Accepted, XX67),
    ("resolution-model/rv022", Rejected, XX67),
    ("resolution-model/rv024", Rejected, XX67),
    ("resolution-model/rv031", Rejected, XX67),
    ("resolution-model/rv033", Accepted, XX67),
    ("resolution-model/rv034", Accepted, XX67),
    ("resolution-model/rv036", Rejected, XX67),
    ("resolution-model/rv049", Rejected, XX67),
    ("resolution-model/rv050", Mismatch, XX67),
    ("resolution-model/rv051", Accepted, XX67),
    ("resolution-model/rv053", Mismatch, XX67),
    ("resolution-model/rv054", Rejected, XX67),
    ("resolution-model/rv057", Mismatch, XX67),
    ("resolution-model/rv058", Mismatch, XX67),
    ("resolution-model/rv061", Accepted, XX67),
    ("resolution-model/rv064", Rejected, XX67),
    ("resolution-model/rv066", Accepted, XX67),
    ("resolution-model/rv067", Accepted, XX67),
    ("resolution-model/rv072", Mismatch, XX67),
    ("resolution-model/rv073", Mismatch, XX67),
    ("resolution-model/rv075", Rejected, XX67),
    ("resolution-model/rv078", Rejected, XX67),
    ("resolution-model/rv089", Accepted, XX67),
    ("resolution-model/rv095", Accepted, XX67),
    ("resolution-model/rv096", Accepted, XX67),
    ("resolution-model/rv097", Accepted, XX67),
    ("resolution-model/rv098", Rejected, XX67),
    ("resolution-model/rv099", Accepted, XX67),
    ("resolution-model/rv105", Mismatch, XX67),
    ("resolution-model/rv106", Mismatch, XX67),
    ("resolution-model/rv109", Mismatch, XX67),
    ("resolution-model/rv113", Mismatch, XX67),
    ("resolution-model/rv114", Rejected, XX67),
    ("resolution-model/rv115", Accepted, XX67),
    ("resolution-model/rv117", Accepted, XX67),
    ("resolution-model/rv118", Accepted, XX67),
    ("resolution-model/rv120", Accepted, XX67),
    // Published by o3co/xx.hocon#188 (renamed from rv121-e23-x5-pending-step-b);
    // must be on disk (PUBLISHED_GAPS).
    ("resolution-model/rv121", Rejected, XX188),
    ("resolution-model/rv122", Accepted, XX67),
    ("resolution-model/rv123", Accepted, XX67),
    ("resolution-model/rv124", Rejected, XX67),
    ("resolution-model/rv126", Mismatch, XX67),
    ("resolution-model/rv129", Rejected, XX67),
    ("resolution-model/rv131", Mismatch, XX67),
    ("resolution-model/rv135", Mismatch, XX67),
    ("resolution-model/rv137", Mismatch, XX67),
    ("resolution-model/rv141", Mismatch, XX67),
    ("resolution-model/rv142", Accepted, XX67),
    ("resolution-model/rv145", Mismatch, XX67),
    ("resolution-model/rv146", Mismatch, XX67),
    ("resolution-model/rv147", Accepted, XX67),
    ("resolution-model/rv148", Rejected, XX134),
    // An o3co-limit case: it must fail with a resolution-limit error.
    ("resolution-model/rv149", NotLimit, XX134),
    ("resolution-model/rv150", Mismatch, XX67),
    ("resolution-model/rv154", Accepted, XX67),
    ("resolution-model/rv155", Mismatch, XX67),
    ("resolution-model/rv158", Rejected, XX67),
    ("resolution-model/rv159", Rejected, XX67),
    ("resolution-model/rv160", Mismatch, XX67),
    ("resolution-model/rv162", Rejected, XX67),
    ("resolution-model/rv164", Rejected, XX67),
    ("resolution-model/rv166", Rejected, XX67),
    ("resolution-model/rv168", Rejected, XX67),
    ("resolution-model/rv169", Accepted, XX67),
    // resolve-memo (2)
    ("resolve-memo/rm01", Mismatch, XX125),
    ("resolve-memo/rm02", Accepted, XX125),
    // stack-override (2)
    ("stack-override/so01", Rejected, XX125),
    ("stack-override/so04", Mismatch, XX125),
    // subst-removed-target (25)
    ("subst-removed-target/rq01", Accepted, XX123),
    ("subst-removed-target/rq02", Accepted, XX123),
    ("subst-removed-target/rq03", Accepted, XX123),
    ("subst-removed-target/rq04", Accepted, XX123),
    ("subst-removed-target/rq05", Accepted, XX123),
    ("subst-removed-target/rq06", Accepted, XX123),
    ("subst-removed-target/rq07", Accepted, XX123),
    ("subst-removed-target/rq08", Accepted, XX123),
    ("subst-removed-target/rq09", Accepted, XX123),
    ("subst-removed-target/rq10", Accepted, XX123),
    ("subst-removed-target/rq11", Accepted, XX123),
    ("subst-removed-target/rq12", Accepted, XX123),
    ("subst-removed-target/rq13", Accepted, XX123),
    ("subst-removed-target/rq14", Accepted, XX123),
    ("subst-removed-target/rq15", Accepted, XX123),
    ("subst-removed-target/rq16", Accepted, XX123),
    ("subst-removed-target/rq27", Mismatch, XX123),
    ("subst-removed-target/rq29", Accepted, XX123),
    ("subst-removed-target/rq30", Mismatch, XX123),
    ("subst-removed-target/rq31", Mismatch, XX123),
    ("subst-removed-target/rq32", Mismatch, XX123),
    ("subst-removed-target/rq33", Mismatch, XX123),
    ("subst-removed-target/rq34", Mismatch, XX123),
    ("subst-removed-target/rq39", Mismatch, XX123),
    ("subst-removed-target/rq40", Accepted, XX123),
];

/// Known gaps whose xx.hocon PR has merged. Each must be on disk as a case
/// this file runs: a key that is not on disk would otherwise count as not yet
/// published, so a rename or removal in xx.hocon would silently stop testing
/// the gap.
const PUBLISHED_GAPS: &[&str] = &["resolution-model/rv121"];

/// The groups this file runs: every directory under `tests/testdata/hocon/`
/// that is neither [`DEDICATED`] nor [`INPUTS_ONLY`]. Fails when the fetched
/// tree is missing or has no group directory.
fn corpus_groups() -> Vec<String> {
    let root = fixtures::hocon_dir("");
    let entries = std::fs::read_dir(&root).unwrap_or_else(|e| {
        panic!(
            "{} is missing ({e}) — run `make testdata` to fetch it from xx.hocon",
            root.display()
        )
    });
    let dirs: Vec<String> = entries
        .map(|e| e.expect("read_dir entry").path())
        .filter(|p| p.is_dir())
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        !dirs.is_empty(),
        "{} holds no fixture group — the fetch is broken; run `make testdata`",
        root.display()
    );
    let mut groups: Vec<String> = dirs
        .into_iter()
        .filter(|d| !DEDICATED.iter().chain(INPUTS_ONLY).any(|(g, _)| g == d))
        .collect();
    groups.sort();
    groups
}

/// An include target: a `-inner` stem with no sidecar. A `-inner` stem that
/// has a sidecar is a case like any other.
fn is_include_target(group: &str, stem: &str) -> bool {
    let expected = fixtures::expected_dir(group);
    stem.ends_with("-inner")
        && !expected.join(format!("{stem}.error")).exists()
        && !expected.join(format!("{stem}-expected.json")).exists()
}

// ── Runner ────────────────────────────────────────────────────────────────────

/// The kinds an `.expectation.md` may name (docs/fixture-conventions.md,
/// "Resolution-model fixtures").
const EXPECTATION_KINDS: &[&str] = &[
    "e23-order",
    "e23-view-reentry",
    "e23-memo",
    "e23-cycle-break",
    "o3co-J1",
    "o3co-J2",
    "o3co-J3",
    "o3co-J4",
    "o3co-J5",
    "o3co-J7",
    "o3co-J8",
    "o3co-J10",
    "o3co-limit",
];

/// The `Exception class:` line of an `.error` written by the reference
/// model rather than by Lightbend.
const MODEL_ERROR_CLASS: &str = "Exception class: o3co reference model";

/// The `kind:` of a case's `<stem>.expectation.md` next to `conf` (a case
/// the reference model gives), or `None` when it has none (a Lightbend case).
/// A kind outside the contract's list is an error, and so is a missing
/// sidecar when the case's `.error` (`error`, if it exists) says the
/// reference model wrote it: either would silently make a case a Lightbend
/// case, or a limit case not one.
fn expectation_kind(conf: &Path, error: &Path) -> Result<Option<String>, String> {
    let sidecar = conf.with_extension("expectation.md");
    let text = match std::fs::read_to_string(&sidecar) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let by_model = std::fs::read_to_string(error)
                .map(|t| t.starts_with(MODEL_ERROR_CLASS))
                .unwrap_or(false);
            if by_model {
                return Err(format!(
                    "{} says the reference model wrote it, but {} is missing",
                    error.display(),
                    sidecar.display()
                ));
            }
            return Ok(None);
        }
        Err(e) => return Err(format!("read {}: {e}", sidecar.display())),
    };
    let kind = text
        .lines()
        .find_map(|l| l.strip_prefix("kind:"))
        .map(|k| k.trim().to_owned())
        .ok_or_else(|| format!("{} has no kind: line", sidecar.display()))?;
    if !EXPECTATION_KINDS.contains(&kind.as_str()) {
        return Err(format!(
            "{}: kind {kind:?} is not one of {EXPECTATION_KINDS:?}",
            sidecar.display()
        ));
    }
    Ok(Some(kind))
}

/// The outcome of one case, or why it cannot be judged (no sidecar, or both).
fn outcome(conf: &Path, error: &Path, json: &Path) -> Result<(Outcome, String), String> {
    let (must_error, must_match) = (error.exists(), json.exists());
    if must_error == must_match {
        return Err("expected exactly one sidecar (.error xor -expected.json)".into());
    }
    let limit = expectation_kind(conf, error)?.as_deref() == Some("o3co-limit");
    let result = hocon::parse_file_with_env(conf, &HashMap::new());
    Ok(match (must_error, result) {
        (true, Err(e))
            if limit
                && category::of_hocon_error(&e) != Some(category::Category::ResolutionLimit) =>
        {
            (NotLimit, e.to_string())
        }
        (true, Err(_)) => (Outcome::Pass, String::new()),
        (true, Ok(cfg)) => (
            Accepted,
            format!("resolved to {}", fixtures::config_to_json(&cfg)),
        ),
        (false, Err(e)) => (Rejected, e.to_string()),
        (false, Ok(cfg)) => {
            let (got, want) = (fixtures::config_to_json(&cfg), fixtures::read_json(json));
            if got == want {
                (Outcome::Pass, String::new())
            } else {
                (Mismatch, format!("got {got}, want {want}"))
            }
        }
    })
}

/// Checks one case against its sidecar and `gaps`.
fn check_case(group: &str, stem: &str, gaps: &[Gap]) {
    let conf = fixtures::hocon_dir(group).join(format!("{stem}.conf"));
    let expected = fixtures::expected_dir(group);
    let (got, detail) = outcome(
        &conf,
        &expected.join(format!("{stem}.error")),
        &expected.join(format!("{stem}-expected.json")),
    )
    .unwrap_or_else(|why| panic!("{why}"));
    let key = format!("{group}/{}", fixtures::id(stem));
    match verdict(&key, got, &detail, gaps, GAP_DETAILS) {
        Ok(None) => {}
        Ok(Some(reason)) => eprintln!("KNOWN GAP {group}/{stem} ({got:?}): {reason}\n  {detail}"),
        Err(why) => panic!("{why}"),
    }
}

/// A case's outcome against `gaps` and `details`: `Ok(None)` when it passes
/// unlisted, `Ok(Some(reason))` when it is its listed gap, else why it fails
/// the run (a listed gap that passes, another outcome, or the listed
/// outcome without its pinned detail).
fn verdict(
    key: &str,
    got: Outcome,
    detail: &str,
    gaps: &[Gap],
    details: &[(&str, &str)],
) -> Result<Option<&'static str>, String> {
    let pin = details.iter().find(|(k, _)| *k == key).map(|(_, d)| *d);
    match (got, gaps.iter().find(|(k, _, _)| *k == key)) {
        (Outcome::Pass, None) => Ok(None),
        (Outcome::Pass, Some((_, _, reason))) => Err(format!(
            "listed as a known gap but passes — remove the entry ({reason})"
        )),
        (got, Some((_, want, reason))) if got == *want => match pin {
            Some(pin) if !detail.contains(pin) => Err(format!(
                "{got:?} as listed, but not with the error the gap names ({pin:?}): {detail}"
            )),
            _ => Ok(Some(*reason)),
        },
        (got, listed) => Err(format!(
            "{got:?} (listed as {:?}): {detail}",
            listed.map(|(_, want, _)| want)
        )),
    }
}

/// Every case of every group without a dedicated runner passes or is one of
/// [`KNOWN_GAPS`].
#[test]
fn corpus_fixtures() {
    let groups = corpus_groups();
    // `group/stem` of every case, run in one pass so a failing group does
    // not hide the groups after it.
    let mut cases = Vec::new();
    for group in &groups {
        for stem in fixtures::stems(group, "conf") {
            if is_include_target(group, &stem) {
                continue;
            }
            cases.push(format!("{group}/{stem}"));
        }
    }
    assert!(
        !cases.is_empty(),
        "no corpus case in {groups:?} — the fetch is broken; run `make testdata`"
    );
    let on_disk: Vec<String> = cases
        .iter()
        .map(|c| {
            let (group, stem) = c.split_once('/').unwrap();
            format!("{group}/{}", fixtures::id(stem))
        })
        .collect();
    fixtures::check_keys_on_disk("corpus", &on_disk, KNOWN_GAPS.iter().map(|(k, _, _)| *k));
    let unlisted: Vec<&str> = GAP_DETAILS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !KNOWN_GAPS.iter().any(|(g, _, _)| g == k))
        .collect();
    assert!(
        unlisted.is_empty(),
        "GAP_DETAILS entries without a KNOWN_GAPS entry: {unlisted:?}"
    );
    let unpublished: Vec<&str> = PUBLISHED_GAPS
        .iter()
        .copied()
        .filter(|k| !on_disk.iter().any(|c| c == k))
        .collect();
    assert!(
        unpublished.is_empty(),
        "published known gaps not on disk as a run case (renamed or removed in xx.hocon?): {unpublished:?}"
    );
    let waiting: Vec<&str> = rs_c::RS_C_SKIPPED
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| k.contains('/'))
        .filter(|k| !on_disk.iter().any(|c| c == k))
        .collect();
    assert!(
        waiting.is_empty(),
        "RS_C_SKIPPED corpus cases not on disk (renamed or removed in xx.hocon?): {waiting:?}"
    );
    // A case that waits for the §10.3 port is not run (rs_c.rs).
    let cases: Vec<String> = cases
        .into_iter()
        .filter(|c| {
            let (group, stem) = c.split_once('/').unwrap();
            let skip = rs_c::skipped(&format!("{group}/{}", fixtures::id(stem)));
            if skip {
                eprintln!("KNOWN GAP, NOT RUN {c}: {}", rs_c::RS_C_LIMITS);
            }
            !skip
        })
        .collect();
    fixtures::run_all("corpus", &cases, |case| {
        let (group, stem) = (case.split_once('/').unwrap().0.to_owned(), case.to_owned());
        // A thread with the 8 MiB a main thread gets: the resolution-limit
        // cases (resolution-model §10.3, e.g. rv140) recurse deeper than a
        // test thread's 2 MiB allows in a debug build, and a stack overflow
        // aborts the whole binary instead of failing one case.
        let worker = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                let stem = &stem[group.len() + 1..];
                check_case(&group, stem, KNOWN_GAPS)
            })
            .expect("spawn case thread");
        if let Err(panic) = worker.join() {
            std::panic::resume_unwind(panic);
        }
    });
    eprintln!(
        "corpus: {} case(s) in {} group(s): {groups:?}",
        cases.len(),
        groups.len()
    );
}

/// Every [`DEDICATED`] and [`INPUTS_ONLY`] entry is a directory on disk, so a
/// group xx.hocon renames or removes is noticed instead of listed forever.
#[test]
fn listed_groups_are_on_disk() {
    let missing: Vec<&str> = DEDICATED
        .iter()
        .chain(INPUTS_ONLY)
        .map(|(g, _)| *g)
        .filter(|g| !fixtures::hocon_dir(g).is_dir())
        .collect();
    assert!(
        missing.is_empty(),
        "listed groups not on disk (run `make testdata`, or drop the entry): {missing:?}"
    );
}

/// An `o3co-limit` `.error` case passes only on a resolution-limit error:
/// another error is [`Outcome::NotLimit`]. Without the `.expectation.md` (a
/// Lightbend case), or with another kind, any error passes.
#[test]
fn limit_case_needs_a_limit_error() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("corpus-limit-case");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conf = dir.join("rv999-limit.conf");
    let error = dir.join("rv999-limit.error");
    let json = dir.join("rv999-limit-expected.json");
    std::fs::write(&conf, "a = ${missing}\n").unwrap();
    std::fs::write(
        &error,
        "Exception class: com.typesafe.config.ConfigException$UnresolvedSubstitution\n",
    )
    .unwrap();
    let sidecar = dir.join("rv999-limit.expectation.md");
    let run = || outcome(&conf, &error, &json).map(|(o, _)| o);

    assert_eq!(run(), Ok(Outcome::Pass));
    std::fs::write(&sidecar, "# rv999\n\nkind: o3co-J7\n").unwrap();
    assert_eq!(run(), Ok(Outcome::Pass));
    std::fs::write(&sidecar, "# rv999\n\nkind: o3co-limit\n").unwrap();
    assert_eq!(run(), Ok(NotLimit));
    std::fs::write(&sidecar, "# rv999\n\nno kind line\n").unwrap();
    assert!(run().is_err());
    // A kind outside the contract's list is an error, not "not a limit".
    std::fs::write(&sidecar, "# rv999\n\nkind: o3co-limt\n").unwrap();
    assert!(run().is_err());
    // An .error the reference model wrote needs its sidecar.
    std::fs::remove_file(&sidecar).unwrap();
    assert_eq!(run(), Ok(Outcome::Pass));
    std::fs::write(
        &error,
        "Exception class: o3co reference model (generate/reference-model, not Lightbend)\n",
    )
    .unwrap();
    assert!(run().is_err());
}

/// A gap with a pinned detail holds only with that error: the listed
/// outcome with another error fails the run, as does another outcome or a
/// pass. A gap without a pin holds on its outcome alone.
#[test]
fn pinned_gap_needs_its_error() {
    const GAPS: &[Gap] = &[("g/rv1", Rejected, "r1"), ("g/rv2", NotLimit, "r2")];
    const PINS: &[(&str, &str)] = &[("g/rv1", "invalid unicode escape")];
    let parse = "ParseError at 4:6: invalid unicode escape";
    let limit = "ResolveError at 1:1: resolution limit exceeded after a cycle break: lookups";
    assert_eq!(
        verdict("g/rv1", Rejected, parse, GAPS, PINS),
        Ok(Some("r1"))
    );
    assert!(verdict("g/rv1", Rejected, limit, GAPS, PINS).is_err());
    assert!(verdict("g/rv1", Mismatch, parse, GAPS, PINS).is_err());
    assert!(verdict("g/rv1", Outcome::Pass, "", GAPS, PINS).is_err());
    assert_eq!(
        verdict("g/rv2", NotLimit, limit, GAPS, PINS),
        Ok(Some("r2"))
    );
    assert_eq!(verdict("g/rv3", Outcome::Pass, "", GAPS, PINS), Ok(None));
    assert!(verdict("g/rv3", Rejected, parse, GAPS, PINS).is_err());
}
