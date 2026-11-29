// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! YAML scenario types for the E12 cross-impl deferred-resolution fixture runner.
//!
//! Schema reference:
//!   repos/xx.hocon/testdata/hocon/deferred-resolution/README.md

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Deserialize)]
pub struct Scenario {
    #[allow(dead_code)]
    pub description: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub xref: Vec<String>,
    #[serde(default, rename = "lightbendSkip")]
    #[allow(dead_code)]
    pub lightbend_skip: bool,
    pub sources: HashMap<String, Source>,
    pub build: Vec<Step>,
    pub expect: Expect,
}

#[derive(Debug, Deserialize)]
pub struct Source {
    #[serde(default, rename = "parseString")]
    pub parse_string: Option<String>,
    #[serde(default, rename = "parseOptions")]
    pub parse_options: Option<ParseOpts>,
    #[serde(default, rename = "fromMap")]
    pub from_map: Option<serde_yaml::Value>,
    #[serde(default, rename = "originDescription")]
    pub origin_description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ParseOpts {
    #[serde(default, rename = "resolveSubstitutions")]
    pub resolve_substitutions: Option<bool>,
    #[serde(default, rename = "originDescription")]
    pub origin_description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Step {
    pub op: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default, rename = "this")]
    pub this: Option<String>,
    #[serde(default)]
    pub other: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default, rename = "allowUnresolved")]
    pub allow_unresolved: Option<bool>,
    #[serde(default, rename = "useSystemEnvironment")]
    pub use_system_environment: Option<bool>,
    #[serde(default, rename = "as")]
    pub r#as: String,
}

/// The `expect:` block. An unknown key is a schema error that fails the
/// scenario, not a key to skip (xx docs/fixture-conventions.md, "Unknown
/// keys"): a skipped key would pass without being checked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub outcome: String,
    #[serde(default, deserialize_with = "non_null")]
    pub json: Option<String>,
    #[serde(default, rename = "isResolved", deserialize_with = "non_null")]
    pub is_resolved: Option<bool>,
    #[serde(default)]
    pub getter: Vec<GetterAssert>,
    #[serde(default, rename = "errorAt", deserialize_with = "non_null")]
    pub error_at: Option<usize>,
    #[serde(default, rename = "errorCategory", deserialize_with = "non_null")]
    pub error_category: Option<String>,
    #[serde(default, rename = "errorContains", deserialize_with = "non_null")]
    pub error_contains: Option<String>,
}

/// One getter assertion. It sets exactly one `expect…` key (checked by the
/// runner); `probe` applies to `expectError` only. An unknown key is a schema
/// error, as on [`Expect`].
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetterAssert {
    pub path: String,
    /// `int` or `double`: probe `expectError` with that getter instead of
    /// the string getter.
    #[serde(default, deserialize_with = "non_null")]
    pub probe: Option<String>,
    #[serde(default, rename = "expectString", deserialize_with = "yaml_string")]
    pub expect_string: Option<String>,
    #[serde(default, rename = "expectInt", deserialize_with = "non_null")]
    pub expect_int: Option<i64>,
    #[serde(default, rename = "expectDouble", deserialize_with = "yaml_float")]
    pub expect_double: Option<f64>,
    #[serde(default, rename = "expectArray", deserialize_with = "non_null")]
    pub expect_array: Option<serde_yaml::Value>,
    #[serde(default, rename = "expectObject", deserialize_with = "non_null")]
    pub expect_object: Option<serde_yaml::Value>,
    #[serde(default, rename = "expectError", deserialize_with = "non_null")]
    pub expect_error: Option<String>,
}

/// An `expectString` written as a YAML string. An unquoted `true` or `1` is
/// another YAML type: Lightbend's runner rejects it rather than compare a
/// value the author did not write, and so does this one. (serde_yaml reads
/// an unquoted `010` as the string "010"; SnakeYAML, as an integer.)
fn yaml_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match serde_yaml::Value::deserialize(d)? {
        serde_yaml::Value::String(s) => Ok(Some(s)),
        other => Err(serde::de::Error::custom(format!(
            "expectString must be a YAML string, got {:?}",
            other
        ))),
    }
}

/// An `expectDouble` written as a YAML float (`1.0`, not `1`), as
/// Lightbend's runner requires. (serde_yaml reads `1e3` as the float 1000.0
/// and accepts it; SnakeYAML reads it as a string, which Lightbend's runner
/// rejects.)
fn yaml_float<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let v = serde_yaml::Value::deserialize(d)?;
    match v.as_f64() {
        Some(f) if v.as_i64().is_none() && v.as_u64().is_none() => Ok(Some(f)),
        _ => Err(serde::de::Error::custom(format!(
            "expectDouble must be a YAML float with a decimal point, got {:?}",
            v
        ))),
    }
}

/// An optional key that, when written, is not null. An omitted key is `None`
/// (`serde(default)`); `key: null` is a schema error, not an omitted key —
/// otherwise `expectInt: null` next to another `expect…` key would not count
/// as a second expectation, and `isResolved: null` would skip its check.
fn non_null<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    match serde_yaml::Value::deserialize(d)? {
        serde_yaml::Value::Null => Err(serde::de::Error::custom(
            "a key that is written must not be null",
        )),
        v => T::deserialize(v)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}
