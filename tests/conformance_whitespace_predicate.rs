// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! The HOCON whitespace predicate (xx.hocon#168) — wp01-wp16.
//!
//! Fixture suite: tests/testdata/hocon/whitespace-predicate/wp*.conf
//! Expected:      tests/testdata/expected/whitespace-predicate/wp*-expected.json,
//!                or wp*.error for a document Lightbend rejects.
//!
//! Lightbend's whitespace is exactly 29 code points and its newline is U+000A
//! only. U+0085 (NEL) is not whitespace: it is an ordinary character of an
//! unquoted run (wp01-wp10). wp11-wp16 pin members of the set (NBSP, U+3000,
//! U+2028, U+001C, a mid-document BOM, CR).
//!
//! Every fixture on disk is checked. A missing or empty group directory
//! fails the run (a broken fetch).

#[path = "common/fixtures.rs"]
mod fixtures;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GROUP: &str = "whitespace-predicate";

fn fixture_dir() -> PathBuf {
    fixtures::hocon_dir(GROUP)
}

fn expected_dir() -> PathBuf {
    fixtures::expected_dir(GROUP)
}

/// The resolved tree as JSON. Not `_render_json_for_test`: it does not escape
/// control characters, and wp14 has U+001C in a value.
fn to_json(v: &hocon::HoconValue) -> serde_json::Value {
    use hocon::{HoconValue, ScalarType};
    match v {
        HoconValue::Object(m) => m.iter().map(|(k, v)| (k.clone(), to_json(v))).collect(),
        HoconValue::Array(a) => a.iter().map(to_json).collect(),
        HoconValue::Scalar(sv) => match sv.value_type {
            ScalarType::Null => serde_json::Value::Null,
            ScalarType::Boolean => serde_json::Value::Bool(sv.raw == "true"),
            ScalarType::Number => serde_json::from_str(&sv.raw)
                .unwrap_or_else(|_| panic!("number lexeme {:?} is not JSON", sv.raw)),
            _ => serde_json::Value::String(sv.raw.clone()),
        },
        other => panic!("unexpected value {other:?}"),
    }
}

fn config_to_json(cfg: &hocon::Config) -> serde_json::Value {
    cfg.keys()
        .into_iter()
        .map(|k| {
            let path = format!("\"{}\"", k.replace('\\', "\\\\").replace('"', "\\\""));
            let v = cfg
                .get(&path)
                .unwrap_or_else(|| panic!("key {k:?} not found"));
            (k.to_owned(), to_json(v))
        })
        .collect()
}

fn check(conf: &Path) -> Result<(), String> {
    let stem = conf.file_stem().unwrap().to_string_lossy().into_owned();
    let json = expected_dir().join(format!("{stem}-expected.json"));
    let error = expected_dir().join(format!("{stem}.error"));
    let env: HashMap<String, String> = HashMap::new();
    let parsed = hocon::parse_file_with_env(conf, &env);
    match (json.exists(), error.exists(), parsed) {
        (true, false, Ok(cfg)) => {
            let want: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(&json).map_err(|e| format!("{stem}: {e}"))?,
            )
            .map_err(|e| format!("{stem}: expected JSON does not parse: {e}"))?;
            let got = config_to_json(&cfg);
            if got == want {
                Ok(())
            } else {
                Err(format!("{stem}: got {got}, want {want}"))
            }
        }
        (true, false, Err(e)) => Err(format!("{stem}: unexpected error: {e}")),
        (false, true, Ok(cfg)) => Err(format!(
            "{stem}: Lightbend rejects it, rs.hocon gives {}",
            config_to_json(&cfg)
        )),
        (false, true, Err(_)) => Ok(()),
        _ => Err(format!(
            "{stem}: needs exactly one of -expected.json and .error"
        )),
    }
}

#[test]
fn whitespace_predicate_fixtures() {
    // Fails when the directory is missing or empty: a broken fetch.
    let dir = fixture_dir();
    let confs: Vec<PathBuf> = fixtures::stems(GROUP, "conf")
        .iter()
        .map(|s| dir.join(format!("{s}.conf")))
        .collect();
    let failures: Vec<String> = confs.iter().filter_map(|c| check(c).err()).collect();
    eprintln!(
        "whitespace-predicate: {} fixtures, {} failed",
        confs.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
