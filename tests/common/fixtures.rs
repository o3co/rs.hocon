// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! Enumerates an xx.hocon fixture group fetched by `make testdata`.
//!
//! xx.hocon is the only source of these fixtures: the tree under
//! `tests/testdata/{hocon,expected}/` is fetched, never committed. A runner
//! enumerates its group's directory instead of naming fixtures, so a fixture
//! xx.hocon adds is run the next time the tree is fetched.
//!
//! Two states apply, at two levels:
//!
//! - **Per group** — [`stems`] fails when the group directory is missing or
//!   holds no fixture. A broken or partial fetch then fails the run instead
//!   of passing with nothing checked.
//! - **Per fixture** — an override or a known gap keyed by a fixture ID that
//!   is not on disk is *not yet published* (its xx.hocon PR is not merged):
//!   neither a pass nor a failure. [`check_keys_on_disk`] reports those keys
//!   and never fails on them.
//!
//! Include with `#[path = "common/fixtures.rs"] mod fixtures;` so a test
//! binary does not also compile the YAML scenario types in `common/mod.rs`.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;

/// `tests/testdata/hocon/<group>` (`group = ""` is the Lightbend root mirror).
pub fn hocon_dir(group: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testdata/hocon")
        .join(group)
}

/// `tests/testdata/expected/<group>`.
pub fn expected_dir(group: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testdata/expected")
        .join(group)
}

/// The stem of every `*.<ext>` file directly in `hocon_dir(group)`, sorted.
///
/// Panics when the directory is missing or holds no `*.<ext>` file: that is
/// a broken fetch, and it must fail rather than run nothing.
pub fn stems(group: &str, ext: &str) -> Vec<String> {
    stems_in(&hocon_dir(group), ext)
}

/// [`stems`] for an arbitrary fetched directory (e.g. `expected_dir(group)`).
pub fn stems_in(dir: &std::path::Path, ext: &str) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| {
        panic!(
            "fixture directory {} is missing ({e}) — run `make testdata` to fetch it from xx.hocon",
            dir.display()
        )
    });
    let mut stems: Vec<String> = entries
        .map(|e| e.expect("read_dir entry").path())
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()) == Some(ext))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    stems.sort();
    assert!(
        !stems.is_empty(),
        "fixture directory {} holds no *.{ext} file — the fetch is broken; run `make testdata`",
        dir.display()
    );
    stems
}

/// The fixture ID: the stem up to its first `-` (`"na13-concat-…"` → `"na13"`).
pub fn id(stem: &str) -> &str {
    stem.split('-').next().unwrap_or(stem)
}

/// Runs `check` on every stem, collecting each failure, then fails once with
/// all of them. One failing fixture does not hide the others, as it would if
/// the loop stopped at the first panic.
pub fn run_all(group: &str, stems: &[String], mut check: impl FnMut(&str)) {
    let mut failed = Vec::new();
    for stem in stems {
        eprintln!("RUN {group}/{stem}");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(stem)));
        if let Err(p) = r {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            failed.push(format!("{stem}: {msg}"));
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {} {group} fixture(s) failed:\n{}",
        failed.len(),
        stems.len(),
        failed.join("\n\n")
    );
}

/// Keys of an override or known-gap table whose fixture is not on disk.
/// They are not yet published — reported, never failed. `stems` are the
/// group's enumerated stems; a key matches a stem or a stem's [`id`].
pub fn check_keys_on_disk<'a>(
    group: &str,
    stems: &[String],
    keys: impl IntoIterator<Item = &'a str>,
) {
    for key in keys {
        if !stems.iter().any(|s| s == key || id(s) == key) {
            eprintln!("not yet published: {group}/{key} is not on disk — neither pass nor fail");
        }
    }
}

// ── Sidecar check ─────────────────────────────────────────────────────────────

/// The generic check of one case against its sidecar in `expected_dir(group)`:
/// `<stem>.error` means `<stem>.conf` must fail to parse or resolve, and
/// `<stem>-expected.json` means it must resolve to that JSON. Panics on a
/// mismatch, or unless exactly one sidecar exists. Returns the config of a
/// JSON case (for per-fixture overrides), `None` for an `.error` case.
pub fn sidecar_check(group: &str, stem: &str) -> Option<hocon::Config> {
    let fp = hocon_dir(group).join(format!("{stem}.conf"));
    let ep = expected_dir(group).join(format!("{stem}.error"));
    let jp = expected_dir(group).join(format!("{stem}-expected.json"));
    assert!(
        ep.exists() != jp.exists(),
        "{group}/{stem}: expected exactly one sidecar (.error xor -expected.json)"
    );
    let result = hocon::parse_file_with_env(&fp, &HashMap::new());
    if ep.exists() {
        assert!(
            result.is_err(),
            "{group}/{stem}: expected a parse/resolve error, got Ok"
        );
        return None;
    }
    let cfg = result.unwrap_or_else(|e| panic!("{group}/{stem}: unexpected error: {e}"));
    let got = config_to_json(&cfg);
    assert_eq!(
        got,
        read_json(&jp),
        "{group}/{stem}: output mismatch\n  got: {}",
        serde_json::to_string_pretty(&got).unwrap()
    );
    Some(cfg)
}

/// A `-expected.json` sidecar, normalized as [`config_to_json`] output is.
pub fn read_json(path: &std::path::Path) -> serde_json::Value {
    let src =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let v: serde_json::Value = serde_json::from_str(&src)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()));
    normalize(&v)
}

/// Every number as f64, so `1` and `1.0` compare equal.
pub fn normalize(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(map) => {
            serde_json::Value::Object(map.iter().map(|(k, v)| (k.clone(), normalize(v))).collect())
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(normalize).collect())
        }
        serde_json::Value::Number(n) => serde_json::json!(n.as_f64().unwrap_or(0.0)),
        other => other.clone(),
    }
}

/// The resolved config as normalized JSON, root key by root key.
pub fn config_to_json(config: &hocon::Config) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for key in config.keys() {
        if let Some(val) = config.get(&key_to_lookup_path(key)) {
            m.insert(key.to_string(), hocon_to_json(val));
        }
    }
    normalize(&serde_json::Value::Object(m))
}

fn hocon_to_json(v: &hocon::HoconValue) -> serde_json::Value {
    match v {
        hocon::HoconValue::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), hocon_to_json(v)))
                .collect(),
        ),
        hocon::HoconValue::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(hocon_to_json).collect())
        }
        hocon::HoconValue::Scalar(sv) => match sv.value_type {
            hocon::ScalarType::Null => serde_json::Value::Null,
            hocon::ScalarType::Boolean => serde_json::Value::Bool(sv.raw == "true"),
            hocon::ScalarType::Number => match sv.raw.parse::<f64>() {
                Ok(f) => serde_json::json!(f),
                Err(_) => serde_json::Value::String(sv.raw.clone()),
            },
            _ => serde_json::Value::String(sv.raw.clone()),
        },
        _ => panic!("hocon_to_json: unknown HoconValue variant: {v:?}"),
    }
}

/// A root key as a one-segment path for `Config::get`.
fn key_to_lookup_path(key: &str) -> String {
    if key.is_empty() || key.contains(['.', '"', '\\', ' ', '\t']) {
        format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        key.to_string()
    }
}
