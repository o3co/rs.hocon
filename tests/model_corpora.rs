// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! xx.hocon's model corpora (`testdata/model-corpora/`, fetched by `make
//! testdata` into `tests/testdata/model-corpora/`): every record of every
//! shard of both sets, in strict and allowUnresolved mode, compared with the
//! reference model's outcome as each set's README says.
//!
//! A record is one JSON line: a HOCON document and, per mode, `outcome`; an
//! error's `category`; the strict `value`, keys in order; under
//! allowUnresolved `isResolved`, `getters`, `keptForm` and `keptWeight`.
//! `lbStatus` (sibling set only) is metadata, never compared. A field the
//! runner does not know, or a category outside the corpora's list, fails the
//! record. rs.hocon's vocabulary (its errors, its value tree) is mapped to the
//! corpora's here, at the boundary.
//!
//! Known gaps are typed ([`Kind`]), by family ([`FAMILY_GAPS`]) or by record
//! ([`RECORD_GAPS`]); the family table is the port checklist of
//! o3co/xx.hocon#67 for rs.hocon.

use hocon::{Config, HoconError, HoconValue, ParseOptions, ResolveOptions, ScalarType};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

fn corpora_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testdata/model-corpora")
}

/// A set's record fields: `lbStatus` is metadata.
const RECORD_FIELDS: &[(&str, &[&str])] = &[
    (
        "concat-join-set",
        &["name", "family", "document", "strict", "allowUnresolved"],
    ),
    (
        "sibling-set",
        &[
            "name",
            "family",
            "document",
            "lbStatus",
            "strict",
            "allowUnresolved",
        ],
    ),
];

/// The corpora's error categories (resolution-model §0).
const CATEGORIES: &[&str] = &[
    "parse",
    "ResolveError",
    "CycleError",
    "NotResolved",
    "TypeError",
    "ResolutionLimit",
];

const MODES: &[&str] = &["strict", "allowUnresolved"];

/// A mode's time budget per record: past it the record fails and the runner
/// goes on (the resolve keeps its thread until the test binary ends; a Rust
/// thread cannot be stopped).
const BUDGET: Duration = Duration::from_secs(5);

// ── order-preserving JSON ────────────────────────────────────────────────

/// A JSON value, each object's keys in order (the order of a value's keys is
/// an outcome, resolution-model §8.3); a number as its canonical text.
#[derive(Debug, Clone, PartialEq)]
enum J {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(f) => f.iter().find(|(key, _)| key == k).map(|(_, v)| v),
            _ => None,
        }
    }
    fn keys(&self) -> Vec<&str> {
        match self {
            J::Obj(f) => f.iter().map(|(k, _)| k.as_str()).collect(),
            _ => vec![],
        }
    }
    fn str(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }
    fn obj(pairs: &[(&str, J)]) -> J {
        J::Obj(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }
}

/// A number's canonical text: an integer as itself, any other number as its
/// shortest f64 text.
fn num_text(s: &str) -> String {
    if let Ok(i) = s.parse::<i64>() {
        return i.to_string();
    }
    match s.parse::<f64>() {
        Ok(f) => format!("{f:?}"),
        Err(_) => s.to_string(),
    }
}

fn parse_json(text: &str) -> Result<J, String> {
    let b = text.as_bytes();
    let mut i = 0;
    let v = parse_value(text, b, &mut i)?;
    skip_ws(b, &mut i);
    if i != b.len() {
        return Err(format!("trailing text at offset {i}"));
    }
    Ok(v)
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\n' | b'\r') {
        *i += 1;
    }
}

fn parse_value(text: &str, b: &[u8], i: &mut usize) -> Result<J, String> {
    skip_ws(b, i);
    match b.get(*i) {
        Some(b'{') => {
            *i += 1;
            let mut fields: Vec<(String, J)> = vec![];
            skip_ws(b, i);
            if b.get(*i) == Some(&b'}') {
                *i += 1;
                return Ok(J::Obj(fields));
            }
            loop {
                skip_ws(b, i);
                let k = match parse_value(text, b, i)? {
                    J::Str(k) => k,
                    _ => return Err(format!("expected a key at offset {i}")),
                };
                skip_ws(b, i);
                if b.get(*i) != Some(&b':') {
                    return Err(format!("expected ':' at offset {i}"));
                }
                *i += 1;
                if fields.iter().any(|(key, _)| *key == k) {
                    return Err(format!("duplicate key {k:?}"));
                }
                let v = parse_value(text, b, i)?;
                fields.push((k, v));
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b'}') => {
                        *i += 1;
                        return Ok(J::Obj(fields));
                    }
                    _ => return Err(format!("expected ',' or '}}' at offset {i}")),
                }
            }
        }
        Some(b'[') => {
            *i += 1;
            let mut items = vec![];
            skip_ws(b, i);
            if b.get(*i) == Some(&b']') {
                *i += 1;
                return Ok(J::Arr(items));
            }
            loop {
                items.push(parse_value(text, b, i)?);
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b']') => {
                        *i += 1;
                        return Ok(J::Arr(items));
                    }
                    _ => return Err(format!("expected ',' or ']' at offset {i}")),
                }
            }
        }
        Some(b'"') => {
            let start = *i;
            *i += 1;
            while *i < b.len() && b[*i] != b'"' {
                *i += if b[*i] == b'\\' { 2 } else { 1 };
            }
            if *i >= b.len() {
                return Err("unterminated string".into());
            }
            *i += 1;
            serde_json::from_str::<String>(&text[start..*i])
                .map(J::Str)
                .map_err(|e| e.to_string())
        }
        _ => {
            let start = *i;
            while *i < b.len()
                && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                *i += 1;
            }
            match &text[start..*i] {
                "null" => Ok(J::Null),
                "true" => Ok(J::Bool(true)),
                "false" => Ok(J::Bool(false)),
                t if serde_json::from_str::<serde_json::Number>(t).is_ok() => {
                    Ok(J::Num(num_text(t)))
                }
                t => Err(format!("unexpected token {t:?} at offset {start}")),
            }
        }
    }
}

/// `v` as JSON text, keys in their order: two values are equal when this is.
fn show(v: &J) -> String {
    let mut s = String::new();
    write_json(&mut s, v);
    s
}

fn write_json(s: &mut String, v: &J) {
    match v {
        J::Null => s.push_str("null"),
        J::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => s.push_str(n),
        J::Str(t) => s.push_str(&serde_json::to_string(t).unwrap()),
        J::Arr(items) => {
            s.push('[');
            for (i, e) in items.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_json(s, e);
            }
            s.push(']');
        }
        J::Obj(fields) => {
            s.push('{');
            for (i, (k, e)) in fields.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&serde_json::to_string(k).unwrap());
                s.push(':');
                write_json(s, e);
            }
            s.push('}');
        }
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() > 400 {
        s.chars().take(400).collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

// ── reading the sets ─────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Record {
    name: String,
    document: String,
    strict: J,
    allow_unresolved: J,
}

fn same_keys(o: &J, want: &[&str]) -> bool {
    let mut got = o.keys();
    got.sort();
    let mut want = want.to_vec();
    want.sort();
    got == want
}

fn mode_problems(mode: &str, o: &J) -> Vec<String> {
    if !matches!(o, J::Obj(_)) {
        return vec![format!("{mode} is not an object")];
    }
    match o.get("outcome") {
        Some(J::Str(s)) if s == "error" => {
            if !same_keys(o, &["outcome", "category"]) {
                return vec![format!(
                    "{mode}: an error has fields {:?}, not outcome and category",
                    o.keys()
                )];
            }
            match o.get("category").and_then(J::str) {
                Some(c) if CATEGORIES.contains(&c) => vec![],
                _ => vec![format!(
                    "{mode}: unknown category {}",
                    show(o.get("category").unwrap())
                )],
            }
        }
        Some(J::Str(s)) if s == "value" => {
            if mode == "strict" {
                return if same_keys(o, &["outcome", "value"]) {
                    vec![]
                } else {
                    vec![format!(
                        "strict: a value has fields {:?}, not outcome and value",
                        o.keys()
                    )]
                };
            }
            let want = ["outcome", "isResolved", "getters", "keptForm", "keptWeight"];
            if !same_keys(o, &want) {
                return vec![format!(
                    "allowUnresolved: a value has fields {:?}, not {}",
                    o.keys(),
                    want.join(", ")
                )];
            }
            let mut p = vec![];
            if !matches!(o.get("isResolved"), Some(J::Bool(_))) {
                p.push("allowUnresolved: isResolved is not a boolean".to_string());
            }
            if !matches!(o.get("keptWeight"), Some(J::Num(n)) if n.parse::<i64>().is_ok()) {
                p.push("allowUnresolved: keptWeight is not an integer".to_string());
            }
            match o.get("getters") {
                Some(J::Obj(getters)) => {
                    for (path, g) in getters {
                        let ok = match g {
                            J::Obj(f) if f.len() == 1 => match (f[0].0.as_str(), &f[0].1) {
                                ("value", _) => true,
                                ("error", J::Str(e)) => e == "TypeError" || e == "NotResolved",
                                ("missing", J::Bool(true)) => true,
                                _ => false,
                            },
                            _ => false,
                        };
                        if !ok {
                            p.push(format!("allowUnresolved: getter {path} is {}, not {{value}}, {{error: TypeError | NotResolved}} or {{missing: true}}", show(g)));
                        }
                    }
                }
                _ => p.push("allowUnresolved: getters is not an object".to_string()),
            }
            p
        }
        other => vec![format!(
            "{mode}: unknown outcome {}",
            other.map(show).unwrap_or_default()
        )],
    }
}

/// One shard line as a record, or what is wrong with it.
fn read_record(
    set: &str,
    family: &str,
    line: &str,
) -> Result<Record, (Option<String>, Vec<String>)> {
    let r = parse_json(line).map_err(|e| (None, vec![format!("not JSON: {e}")]))?;
    if !matches!(r, J::Obj(_)) {
        return Err((None, vec!["not a JSON object".into()]));
    }
    let name = r.get("name").and_then(J::str).map(str::to_string);
    let Some((_, fields)) = RECORD_FIELDS.iter().find(|(s, _)| *s == set) else {
        return Err((name, vec![format!("unknown set {set}")]));
    };
    let mut p = vec![];
    for k in r.keys() {
        if !fields.contains(&k) {
            p.push(format!("unknown field {k:?}"));
        }
    }
    for k in *fields {
        if r.get(k).is_none() {
            p.push(format!("missing field {k:?}"));
        }
    }
    if name.is_none() {
        p.push("name is not a string".into());
    }
    if r.get("document").and_then(J::str).is_none() {
        p.push("document is not a string".into());
    }
    if r.get("family").and_then(J::str) != Some(family) {
        p.push(format!(
            "family {} is not its shard's ({family})",
            r.get("family").map(show).unwrap_or_default()
        ));
    }
    for mode in MODES {
        if let Some(m) = r.get(mode) {
            p.extend(mode_problems(mode, m));
        }
    }
    if !p.is_empty() {
        return Err((name, p));
    }
    Ok(Record {
        name: name.unwrap(),
        document: r.get("document").and_then(J::str).unwrap().to_string(),
        strict: r.get("strict").unwrap().clone(),
        allow_unresolved: r.get("allowUnresolved").unwrap().clone(),
    })
}

/// A set's shards, sorted: a missing or empty set, or a set short of the
/// families its README names, is an error.
fn set_shards(dir: &Path) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("{} is missing ({e}): run `make testdata`", dir.display()))?;
    let mut shards: Vec<String> = entries
        .map(|e| {
            e.expect("read_dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|n| n.ends_with(".jsonl"))
        .collect();
    shards.sort();
    if shards.is_empty() {
        return Err(format!(
            "{} has no <family>.jsonl shard: run `make testdata`",
            dir.display()
        ));
    }
    let readme = std::fs::read_to_string(dir.join("README.md"))
        .map_err(|e| format!("{} has no README.md ({e})", dir.display()))?;
    let n = readme
        .find(" families:")
        .and_then(|end| {
            let start = readme[..end].rfind('(')? + 1;
            readme[start..end].parse::<usize>().ok()
        })
        .ok_or_else(|| {
            format!(
                "{}/README.md does not say how many families the set has",
                dir.display()
            )
        })?;
    if n != shards.len() {
        return Err(format!(
            "{}: its README says {n} families, the directory has {} shards ({})",
            dir.display(),
            shards.len(),
            shards.join(", ")
        ));
    }
    Ok(shards)
}

/// A shard's records: an empty shard, a duplicate name or a record with any
/// problem is an error naming the record.
fn shard_records(set: &str, dir: &Path, shard: &str) -> Result<Vec<Record>, String> {
    let text =
        std::fs::read_to_string(dir.join(shard)).map_err(|e| format!("{set}/{shard}: {e}"))?;
    if text.is_empty() {
        return Err(format!("{set}/{shard} is empty"));
    }
    let family = shard.trim_end_matches(".jsonl");
    let mut out: Vec<Record> = vec![];
    let mut seen = BTreeSet::new();
    for (i, line) in text.trim_end_matches('\n').split('\n').enumerate() {
        match read_record(set, family, line) {
            Ok(r) => {
                if !seen.insert(r.name.clone()) {
                    return Err(format!(
                        "{set}/{shard} line {} ({}): duplicate record name",
                        i + 1,
                        r.name
                    ));
                }
                out.push(r);
            }
            Err((name, p)) => {
                let at = match name {
                    Some(n) => format!("{set}/{shard} line {} ({n})", i + 1),
                    None => format!("{set}/{shard} line {}", i + 1),
                };
                return Err(format!("{at}: {}", p.join("; ")));
            }
        }
    }
    Ok(out)
}

// ── rs.hocon at the boundary ─────────────────────────────────────────────

/// An rs.hocon error as a corpora category, or `None` when it is none of
/// them. rs.hocon raises an undefined substitution, a cycle, a concatenation
/// of mismatched kinds (Lightbend's WrongType) and its own resolution bounds
/// all as a `ResolveError`, told apart by the start of the message.
fn category(e: &HoconError) -> Option<&'static str> {
    match e {
        HoconError::Parse(_) => Some("parse"),
        HoconError::NotResolved(_) => Some("NotResolved"),
        HoconError::Resolve(r) => {
            let m = r.message.as_str();
            if m.starts_with("could not resolve substitution: ${") {
                Some("ResolveError")
            } else if m.starts_with("circular substitution: ") {
                Some("CycleError")
            } else if m.starts_with("value concatenation requires same-kind operands") {
                Some("TypeError")
            } else if m.starts_with("substitution cycle too complex to resolve: ")
                || m.starts_with("resolved value too large: ")
            {
                // rs.hocon's own bounds on a resolve: its resolution-limit
                // class, though they do not fire where the model's §10.3
                // limits do.
                Some("ResolutionLimit")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A scalar as JSON writes it.
fn scalar(raw: &str, t: &ScalarType) -> J {
    match t {
        ScalarType::Number => J::Num(num_text(raw)),
        ScalarType::Boolean => J::Bool(raw == "true"),
        ScalarType::Null => J::Null,
        _ => J::Str(raw.to_string()),
    }
}

/// A resolved value as JSON, keys in order and as written (the strict `value`).
fn plain(v: &HoconValue) -> J {
    match v {
        HoconValue::Object(m) => J::Obj(m.iter().map(|(k, e)| (k.clone(), plain(e))).collect()),
        HoconValue::Array(items) => J::Arr(items.iter().map(plain).collect()),
        HoconValue::Scalar(s) => scalar(&s.raw, &s.value_type),
        other => J::obj(&[("$other", J::Str(format!("{other:?}")))]),
    }
}

/// rs.hocon's kept form of `v` in the corpora's encoding (README
/// "keptForm"): a substitution kept unresolved is `{"$subst": "${a.b}"}`
/// (`"${?a.b}"` when optional), and a key that starts with `$` gets one more.
/// rs.hocon keeps one entry per key, so it never writes `$stack` or `$merge`;
/// it keeps a concatenation kept unresolved as one placeholder without its
/// pieces, written `{"$other": "concatenation, pieces not kept"}`.
fn kept_form(v: &HoconValue) -> J {
    match v {
        HoconValue::Object(m) => J::Obj(
            m.iter()
                .map(|(k, e)| {
                    let key = if k.starts_with('$') {
                        format!("${k}")
                    } else {
                        k.clone()
                    };
                    (key, kept_form(e))
                })
                .collect(),
        ),
        HoconValue::Array(items) => J::Arr(items.iter().map(kept_form).collect()),
        HoconValue::Scalar(s) => scalar(&s.raw, &s.value_type),
        HoconValue::Placeholder(p) => match p.substitution() {
            Some((path, optional)) => J::obj(&[(
                "$subst",
                J::Str(format!("${{{}{path}}}", if optional { "?" } else { "" })),
            )]),
            None => J::obj(&[("$other", J::Str("concatenation, pieces not kept".into()))]),
        },
        other => J::obj(&[("$other", J::Str(format!("{other:?}")))]),
    }
}

/// The written-out weight of rs.hocon's kept form by the corpora's rule
/// (README "keptWeight", resolution-model §10.3): a scalar 1 + ⌊UTF-8 bytes
/// of its text / 16⌋, a list 1 + its items, an object 1 + its fields, a kept
/// substitution 1. rs.hocon has no §10.3 weigher of its own, and keeps no
/// pieces of a kept concatenation (weighed 1 here) and no §5.5 wrapper, so
/// there its weight differs.
fn kept_weight(v: &HoconValue) -> i64 {
    match v {
        HoconValue::Object(m) => 1 + m.values().map(kept_weight).sum::<i64>(),
        HoconValue::Array(items) => 1 + items.iter().map(kept_weight).sum::<i64>(),
        HoconValue::Scalar(s) => 1 + (s.raw.len() / 16) as i64,
        _ => 1,
    }
}

/// The root of `cfg` as one object value.
fn root(cfg: &Config) -> HoconValue {
    let mut m = indexmap::IndexMap::new();
    for k in cfg.keys() {
        // `get` reads a path: a key that is not a plain word is quoted.
        let plain_key = !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let path = if plain_key {
            k.to_string()
        } else {
            serde_json::to_string(k).unwrap()
        };
        let v = cfg
            .get(&path)
            .unwrap_or_else(|| panic!("top-level key {k:?} not found by its own name"));
        m.insert(k.to_string(), v.clone());
    }
    HoconValue::Object(m)
}

/// The getter probe (docs/fixture-conventions.md "Getter assertions"), the
/// string getter first.
fn getter(cfg: &Config, path: &str) -> Result<J, String> {
    let s = match cfg.get_string(path) {
        Ok(s) => s,
        Err(e) if e.is_not_resolved() => {
            return Ok(J::obj(&[("error", J::Str("NotResolved".into()))]))
        }
        Err(e) if e.message == "key not found" => return Ok(J::obj(&[("missing", J::Bool(true))])),
        Err(e) if e.message.starts_with("expected ") => {
            return Ok(J::obj(&[("error", J::Str("TypeError".into()))]))
        }
        Err(e) => return Err(e.to_string()),
    };
    match cfg.get(path) {
        Some(HoconValue::Scalar(sv)) if sv.raw == s => {
            Ok(J::obj(&[("value", scalar(&sv.raw, &sv.value_type))]))
        }
        other => Err(format!(
            "get_string read {s:?}, the value there is {other:?}"
        )),
    }
}

// ── checks ───────────────────────────────────────────────────────────────

/// How a check failed: what a known gap names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// A panic, or a check without a kind: never a gap's.
    Other,
    /// A value was expected and the resolve failed.
    StepError,
    /// An error was expected and the resolve gave a value.
    ErrorExpected,
    /// The error has another category.
    ErrorCategory,
    /// The strict value differs.
    Json,
    /// isResolved differs.
    IsResolved,
    /// A getter gives another result.
    Getter,
    /// The kept form differs.
    KeptForm,
    /// Its weight differs.
    KeptWeight,
    /// A mode ran past its budget.
    Timeout,
}

#[derive(Debug, Clone)]
struct Failure {
    kind: Kind,
    detail: String,
}

fn mode_failures(mode: &str, want: &J, document: &str) -> Vec<Failure> {
    let mut out = vec![];
    let fail = |out: &mut Vec<Failure>, kind: Kind, detail: String| {
        out.push(Failure {
            kind,
            detail: format!("{mode} {detail}"),
        })
    };
    let compare = |out: &mut Vec<Failure>, kind: Kind, what: &str, w: &J, g: &J| {
        if show(w) != show(g) {
            fail(
                out,
                kind,
                format!("{what}: want {}, got {}", clip(&show(w)), clip(&show(g))),
            );
        }
    };
    let au = mode == "allowUnresolved";
    let got = hocon::parse_string_with_options(
        document,
        ParseOptions::defaults().with_resolve_substitutions(false),
    )
    .and_then(|c| {
        c.resolve(
            ResolveOptions::defaults()
                .with_use_system_environment(false)
                .with_allow_unresolved(au),
        )
    });
    let outcome = want.get("outcome").and_then(J::str);
    let cfg = match got {
        Err(e) => {
            let got = category(&e);
            let want_cat = want.get("category").and_then(J::str);
            if outcome == Some("value") {
                fail(
                    &mut out,
                    Kind::StepError,
                    format!(
                        "outcome: want a value, got {got:?} ({})",
                        clip(&e.to_string())
                    ),
                );
            } else if got != want_cat {
                fail(
                    &mut out,
                    Kind::ErrorCategory,
                    format!(
                        "category: want {want_cat:?}, got {got:?} ({})",
                        clip(&e.to_string())
                    ),
                );
            }
            return out;
        }
        Ok(cfg) => cfg,
    };
    if outcome == Some("error") {
        fail(
            &mut out,
            Kind::ErrorExpected,
            format!(
                "outcome: want {:?}, got a value",
                want.get("category").and_then(J::str)
            ),
        );
        return out;
    }
    let r = root(&cfg);
    if !au {
        compare(
            &mut out,
            Kind::Json,
            "value",
            want.get("value").unwrap(),
            &plain(&r),
        );
        return out;
    }
    compare(
        &mut out,
        Kind::IsResolved,
        "isResolved",
        want.get("isResolved").unwrap(),
        &J::Bool(cfg.is_resolved()),
    );
    if let Some(J::Obj(getters)) = want.get("getters") {
        for (path, g) in getters {
            let got = getter(&cfg, path).unwrap_or_else(|e| J::Str(format!("error: {e}")));
            compare(&mut out, Kind::Getter, &format!("getter {path}"), g, &got);
        }
    }
    compare(
        &mut out,
        Kind::KeptForm,
        "keptForm",
        want.get("keptForm").unwrap(),
        &kept_form(&r),
    );
    compare(
        &mut out,
        Kind::KeptWeight,
        "keptWeight",
        want.get("keptWeight").unwrap(),
        &J::Num(kept_weight(&r).to_string()),
    );
    out
}

type ModeRun = fn(&str, &J, &str) -> Vec<Failure>;

/// Both modes of a record, each on a thread of its own within `budget`: a
/// mode still running at the budget fails and is left behind; a panic is a
/// failure of no gap's kind.
fn record_failures(rec: &Record, budget: Duration, run: ModeRun) -> Vec<Failure> {
    let mut out = vec![];
    for mode in MODES {
        let want = if *mode == "strict" {
            rec.strict.clone()
        } else {
            rec.allow_unresolved.clone()
        };
        let document = rec.document.clone();
        let (tx, rx) = mpsc::channel();
        let m = mode.to_string();
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || {
                let r =
                    std::panic::catch_unwind(|| run(&m, &want, &document)).unwrap_or_else(|p| {
                        let msg = p
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default();
                        vec![Failure {
                            kind: Kind::Other,
                            detail: format!("{m}: panic: {msg}"),
                        }]
                    });
                let _ = tx.send(r);
            })
            .expect("spawn a mode thread");
        match rx.recv_timeout(budget) {
            Ok(f) => out.extend(f),
            Err(mpsc::RecvTimeoutError::Timeout) => out.push(Failure {
                kind: Kind::Timeout,
                detail: format!("{mode}: still running after {budget:?}"),
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => out.push(Failure {
                kind: Kind::Other,
                detail: format!("{mode}: the mode thread ended without a result"),
            }),
        }
    }
    out
}

// ── known gaps ───────────────────────────────────────────────────────────

/// A family's gap: every kind its failing records fail with, how many fail,
/// and a digest of which records fail with which kinds ([`failing_digest`]),
/// so any record that starts or stops failing, or fails with another set of
/// kinds, fails the run, even where the count stays the same. `not_run` gaps
/// the whole family without running it (too slow for CI before the port).
///
/// A family whose records o3co/xx.hocon#188 changes pins its failing records
/// in both states, each named: `failing` and `digest` on xx main's records
/// ([`PRE_XX188`]), `xx188` on #188's ([`XX188_STATE`]). Either passes and
/// nothing else does, and every such family of a run must be in the same
/// state. Once #188 merges, its numbers move into `failing` and `digest`, and
/// `xx188` goes.
struct FamilyGap {
    family: &'static str,
    kinds: &'static [Kind],
    failing: usize,
    digest: &'static str,
    xx188: Option<(usize, &'static str)>,
    not_run: bool,
    reason: &'static str,
}

/// xx main's records of a family o3co/xx.hocon#188 changes.
const PRE_XX188: &str = "pre-step-(b) records (xx.hocon#188 not merged)";

/// The same family's records as o3co/xx.hocon#188 (window step (b), E23
/// rule 1) publishes them: 496 records in 10 sibling-set families change
/// their expected outcome.
const XX188_STATE: &str = "step-(b) records (xx.hocon#188, E23 rule 1)";

/// Records gapped one by one (a family whose failures are mixed), with
/// exactly their kinds; a record gap wins over its family's gap.
const RECORD_GAPS: &[(&str, &[Kind], &str)] = &[];

/// The failures of a family rs.hocon runs.
const PORT_GAP: &str =
    "pending the o3co/xx.hocon#67 window port (docs/resolution-model.md): rs.hocon resolves \
     these documents with its own resolver, not the reference model's";

/// The port checklist of o3co/xx.hocon#67 for rs.hocon, by family.
const FAMILY_GAPS: &[FamilyGap] = &[
    port(
        "concat-join-set/armed",
        &[
            Kind::ErrorExpected,
            Kind::Json,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        724,
        "d3aa6e2759289f0d",
    ),
    port(
        "concat-join-set/duplicate",
        &[
            Kind::ErrorExpected,
            Kind::Json,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        772,
        "600bcbcb49c3f636",
    ),
    port(
        "concat-join-set/flagged",
        &[
            Kind::ErrorExpected,
            Kind::Json,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        988,
        "9943efbc24c0ed3f",
    ),
    port(
        "concat-join-set/kept",
        &[
            Kind::ErrorExpected,
            Kind::ErrorCategory,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        816,
        "f041909e6b70b976",
    ),
    port("concat-join-set/lookback", ALL, 804, "c805297384d80b09"),
    port(
        "concat-join-set/precedence",
        &[
            Kind::ErrorExpected,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        568,
        "677c3602af840d23",
    ),
    port(
        "concat-join-set/restriction",
        &[
            Kind::StepError,
            Kind::ErrorExpected,
            Kind::Json,
            Kind::IsResolved,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        773,
        "ef1b7cf9d721d574",
    ),
    port(
        "concat-join-set/rule0",
        &[
            Kind::ErrorExpected,
            Kind::Json,
            Kind::Getter,
            Kind::KeptForm,
            Kind::KeptWeight,
        ],
        589,
        "8583517b7deb9e52",
    ),
    port_xx188(
        "sibling-set/i1-lazy-merge",
        ALL,
        (378, "8a015872d9b3d7eb"),
        (362, "6ca3c0acee878fa7"),
    ),
    port_xx188(
        "sibling-set/i10-deep-path",
        ALL,
        (363, "bd192521d10c7bb9"),
        (359, "ef3c4c53b49bc2b6"),
    ),
    port_xx188(
        "sibling-set/i2-restricted-overlay",
        ALL,
        (379, "78c923e2bbbdd37a"),
        (379, "e779d315f1275005"),
    ),
    port("sibling-set/i3-look-back", ALL, 288, "94e908c77c03c003"),
    port_xx188(
        "sibling-set/i4-memo-journal",
        ALL,
        (319, "56ef5d87b11b5fa2"),
        (315, "5ac7d4d238f66727"),
    ),
    port_xx188(
        "sibling-set/i5-patch",
        ALL,
        (372, "ff7cc6d8a5115c9d"),
        (372, "b03ecaca639420a1"),
    ),
    port_xx188(
        "sibling-set/i6-overlay-keys",
        ALL,
        (406, "a7215c96bd69d250"),
        (399, "007f314fd87a83c6"),
    ),
    port_xx188(
        "sibling-set/i7-carries",
        ALL,
        (304, "9d8fe47d70cb0fae"),
        (298, "78d342a57199b587"),
    ),
    port("sibling-set/i8-parse-writes", ALL, 194, "bbaab37c4756bcfa"),
    port_xx188(
        "sibling-set/i9-self-fold",
        ALL,
        (320, "9adc87862181947d"),
        (320, "5eb62481c807dc2a"),
    ),
    port_xx188(
        "sibling-set/j10-document-list",
        ALL,
        (726, "e21def2fbc45b3cb"),
        (725, "422535e3d48d1729"),
    ),
    port_xx188(
        "sibling-set/ts249",
        ALL,
        (3771, "b84c3ba6611e0c10"),
        (3778, "4a2037a083d521c9"),
    ),
];

const ALL: &[Kind] = &[
    Kind::StepError,
    Kind::ErrorExpected,
    Kind::ErrorCategory,
    Kind::Json,
    Kind::IsResolved,
    Kind::Getter,
    Kind::KeptForm,
    Kind::KeptWeight,
];

const fn port(
    family: &'static str,
    kinds: &'static [Kind],
    failing: usize,
    digest: &'static str,
) -> FamilyGap {
    FamilyGap {
        family,
        kinds,
        failing,
        digest,
        xx188: None,
        not_run: false,
        reason: PORT_GAP,
    }
}

/// [`port`] for a family o3co/xx.hocon#188 changes: its failing records
/// pinned on xx main's records and on #188's, each (count, digest).
const fn port_xx188(
    family: &'static str,
    kinds: &'static [Kind],
    pre: (usize, &'static str),
    xx188: (usize, &'static str),
) -> FamilyGap {
    FamilyGap {
        xx188: Some(xx188),
        ..port(family, kinds, pre.0, pre.1)
    }
}

fn kind_names(kinds: &BTreeSet<Kind>) -> String {
    kinds
        .iter()
        .map(|k| format!("{k:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn show_failures(fs: &[Failure]) -> String {
    let mut s = String::new();
    for f in fs {
        let _ = write!(s, "\n    {:?}: {}", f.kind, f.detail);
    }
    s
}

fn kinds_of(fs: &[Failure]) -> BTreeSet<Kind> {
    fs.iter().map(|f| f.kind).collect()
}

/// A family's failing records, each written "name: kinds", sorted.
fn failing_lines(recs: &[Record], results: &[Vec<Failure>]) -> Vec<String> {
    let mut lines: Vec<String> = recs
        .iter()
        .zip(results)
        .filter(|(_, fs)| !fs.is_empty())
        .map(|(r, fs)| format!("{}: {}", r.name, kind_names(&kinds_of(fs))))
        .collect();
    lines.sort();
    lines
}

/// A digest (64-bit FNV-1a, hex) of [`failing_lines`].
fn failing_digest(recs: &[Record], results: &[Vec<Failure>]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in failing_lines(recs, results).join("\n").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A record gap's verdict: `None` when the record fails with exactly its kinds.
fn record_gap_verdict(name: &str, kinds: &[Kind], reason: &str, fs: &[Failure]) -> Option<String> {
    if fs.is_empty() {
        return Some(format!(
            "{name}: listed as a known gap but passes — remove the entry ({reason})"
        ));
    }
    let want: BTreeSet<Kind> = kinds.iter().copied().collect();
    let got = kinds_of(fs);
    (want != got).then(|| {
        format!(
            "{name}: known gap lists {}, the record fails with {} ({reason}){}",
            kind_names(&want),
            kind_names(&got),
            show_failures(fs)
        )
    })
}

/// A family's results against its gaps: no problem when every record passes
/// or fails exactly as a gap says. For a family pinned in two states, also
/// the state its failing records match.
fn family_problems(
    family: &str,
    gap: Option<&FamilyGap>,
    record_gaps: &[(&str, &[Kind], &str)],
    recs: &[Record],
    results: &[Vec<Failure>],
) -> (Vec<String>, Option<&'static str>) {
    let mut out = vec![];
    let mut gapped_recs = vec![];
    let mut gapped_results = vec![];
    let mut seen = BTreeSet::new();
    for (rec, fs) in recs.iter().zip(results) {
        if let Some((_, kinds, reason)) = record_gaps.iter().find(|(n, _, _)| *n == rec.name) {
            out.extend(record_gap_verdict(&rec.name, kinds, reason, fs));
            continue;
        }
        gapped_recs.push(rec.clone());
        gapped_results.push(fs.clone());
        if fs.is_empty() {
            continue;
        }
        match gap {
            None => out.push(format!("{}: failed checks:{}", rec.name, show_failures(fs))),
            Some(g) => {
                for k in kinds_of(fs) {
                    seen.insert(k);
                    if !g.kinds.contains(&k) {
                        out.push(format!(
                            "{}: fails with {k:?}, which the family's known gap does not list ({}){}",
                            rec.name,
                            g.reason,
                            show_failures(fs)
                        ));
                    }
                }
            }
        }
    }
    let Some(g) = gap else { return (out, None) };
    let failing = gapped_results.iter().filter(|fs| !fs.is_empty()).count();
    if failing == 0 {
        out.push(format!(
            "{family}: listed as a known gap but every record passes — remove the entry ({})",
            g.reason
        ));
        return (out, None);
    }
    let digest = failing_digest(&gapped_recs, &gapped_results);
    let mut state = None;
    match g.xx188 {
        None => {
            if failing != g.failing {
                out.push(format!(
                    "{family}: known gap says {} records fail, {failing} do — update the count ({})",
                    g.failing, g.reason
                ));
            }
            if digest != g.digest {
                out.push(format!(
                    "{family}: the failing records changed (digest {}, now {digest}, {failing} records): a record started or stopped \
                     failing, or fails with other kinds — update the entry ({}); they are now:\n{}",
                    g.digest,
                    g.reason,
                    failing_lines(&gapped_recs, &gapped_results).join("\n")
                ));
            }
        }
        Some((xx188_failing, xx188_digest)) => {
            let pinned = [
                (PRE_XX188, g.failing, g.digest),
                (XX188_STATE, xx188_failing, xx188_digest),
            ];
            match pinned.iter().find(|(_, n, d)| *n == failing && *d == digest) {
                Some((name, _, _)) => state = Some(*name),
                None => out.push(format!(
                    "{family}: the failing records ({failing}, digest {digest}) are in neither pinned state \
                     ({PRE_XX188}: {}, digest {}; {XX188_STATE}: {xx188_failing}, digest {xx188_digest}): \
                     a record started or stopped failing, or fails with other kinds — update the entry ({}); \
                     they are now:\n{}",
                    g.failing,
                    g.digest,
                    g.reason,
                    failing_lines(&gapped_recs, &gapped_results).join("\n")
                )),
            }
        }
    }
    for k in g.kinds {
        if !seen.contains(k) {
            out.push(format!("{family}: the known gap lists {k:?}, which no record fails with any more — remove it ({})", g.reason));
        }
    }
    (out, state)
}

/// A problem when the families pinned in two states ([`FamilyGap::xx188`])
/// are not all in the same one: each state is one xx.hocon tree, so a mix is
/// neither.
fn mixed_states(states: &[(String, &'static str)]) -> Option<String> {
    let mut by_state: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (family, state) in states {
        by_state.entry(state).or_default().push(family);
    }
    (by_state.len() > 1).then(|| {
        let each: Vec<String> = by_state
            .iter()
            .map(|(state, families)| format!("{state}: {}", families.join(", ")))
            .collect();
        format!(
            "the families o3co/xx.hocon#188 changes are in different states, which no xx.hocon tree has: {}",
            each.join("; ")
        )
    })
}

// ── the corpus ───────────────────────────────────────────────────────────

#[test]
fn model_corpora() {
    let root = corpora_dir();
    let mut sets: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{} is missing ({e}): run `make testdata`", root.display()))
        .map(|e| e.expect("read_dir entry"))
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    sets.sort();
    let known: Vec<&str> = RECORD_FIELDS.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        sets,
        known,
        "{} holds other sets than the runner knows",
        root.display()
    );

    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut families = BTreeSet::new();
    let mut problems = vec![];
    let mut tally = vec![];
    let mut states = vec![];
    for set in &known {
        let dir = root.join(set);
        let shards = set_shards(&dir).unwrap_or_else(|e| panic!("{e}"));
        for shard in shards {
            let recs = shard_records(set, &dir, &shard).unwrap_or_else(|e| panic!("{e}"));
            let family = format!("{set}/{}", shard.trim_end_matches(".jsonl"));
            for r in &recs {
                if let Some(prev) = names.insert(r.name.clone(), family.clone()) {
                    panic!(
                        "record {} is in {prev} and {family}: a gap names one record",
                        r.name
                    );
                }
            }
            let gap = FAMILY_GAPS.iter().find(|g| g.family == family);
            families.insert(family.clone());
            if let Some(g) = gap.filter(|g| g.not_run) {
                eprintln!(
                    "KNOWN GAP, NOT RUN {family}: {} records ({})",
                    recs.len(),
                    g.reason
                );
                tally.push(format!("{family}: {} records, not run", recs.len()));
                continue;
            }
            let results: Vec<Vec<Failure>> = recs
                .iter()
                .map(|r| record_failures(r, BUDGET, mode_failures))
                .collect();
            let failing = results.iter().filter(|f| !f.is_empty()).count();
            eprintln!("{family}: {} records, {failing} fail", recs.len());
            tally.push(format!("{family}: {} records, {failing} fail", recs.len()));
            let (p, state) = family_problems(&family, gap, RECORD_GAPS, &recs, &results);
            problems.extend(p);
            if let Some(state) = state {
                eprintln!("{family}: failing records match the {state}");
                states.push((family.clone(), state));
            }
        }
    }
    for (name, _, _) in RECORD_GAPS {
        if !names.contains_key(*name) {
            problems.push(format!(
                "known gap {name} names no published record — fix or remove the entry"
            ));
        }
    }
    for g in FAMILY_GAPS {
        if !families.contains(g.family) {
            problems.push(format!(
                "known gap {} names no published family — fix or remove the entry",
                g.family
            ));
        }
        if g.kinds.is_empty() || g.kinds.contains(&Kind::Other) {
            problems.push(format!(
                "known gap {}: lists no kind, or Other — fix the entry",
                g.family
            ));
        }
    }
    problems.extend(mixed_states(&states));
    eprintln!("model corpora:\n  {}", tally.join("\n  "));
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

// ── the runner's guards, on synthetic sets ───────────────────────────────

fn test_record(extra: &str) -> String {
    format!(
        r#"{{"name": "f_0001", "family": "f", "document": "a = 1\n", {extra}"strict": {{"outcome": "value", "value": {{"a": 1}}}}, "allowUnresolved": {{"outcome": "value", "isResolved": true, "getters": {{"a": {{"value": 1}}}}, "keptForm": {{"a": 1}}, "keptWeight": 2}}}}"#
    )
}

fn rec(line: &str) -> Record {
    read_record("concat-join-set", "f", line).unwrap_or_else(|(_, p)| panic!("{p:?}"))
}

#[test]
fn model_corpora_guards_sets_and_records() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    assert!(set_shards(&d.join("absent"))
        .unwrap_err()
        .contains("is missing"));
    assert!(set_shards(d)
        .unwrap_err()
        .contains("has no <family>.jsonl shard"));
    std::fs::write(d.join("f.jsonl"), test_record("") + "\n").unwrap();
    std::fs::write(d.join("README.md"), "(2 families: f, g)\n").unwrap();
    assert!(set_shards(d)
        .unwrap_err()
        .contains("README says 2 families, the directory has 1 shards"));
    std::fs::write(d.join("README.md"), "no count\n").unwrap();
    assert!(set_shards(d)
        .unwrap_err()
        .contains("does not say how many families"));
    std::fs::write(d.join("README.md"), "(1 families: f)\n").unwrap();
    assert_eq!(set_shards(d).unwrap(), vec!["f.jsonl".to_string()]);
    std::fs::write(d.join("f.jsonl"), "").unwrap();
    assert!(shard_records("concat-join-set", d, "f.jsonl")
        .unwrap_err()
        .contains("is empty"));
    let second = test_record(r#""extra": 1, "#).replace("f_0001", "f_0002");
    std::fs::write(d.join("f.jsonl"), test_record("") + "\n" + &second + "\n").unwrap();
    assert!(shard_records("concat-join-set", d, "f.jsonl")
        .unwrap_err()
        .contains(r#"f.jsonl line 2 (f_0002): unknown field "extra""#));

    let problems = |set: &str, line: &str| {
        read_record(set, "f", line)
            .err()
            .map(|(_, p)| p.join("; "))
            .unwrap_or_default()
    };
    assert_eq!(problems("concat-join-set", &test_record("")), "");
    assert!(
        problems("concat-join-set", &test_record(r#""lbStatus": {}, "#))
            .contains(r#"unknown field "lbStatus""#)
    );
    assert!(problems("sibling-set", &test_record("")).contains(r#"missing field "lbStatus""#));
    assert!(problems(
        "concat-join-set",
        &test_record("").replace(
            r#""outcome": "value", "value": {"a": 1}"#,
            r#""outcome": "error", "category": "Other""#
        )
    )
    .contains(r#"strict: unknown category "Other""#));
    assert!(problems(
        "concat-join-set",
        &test_record("").replace(r#""family": "f""#, r#""family": "g""#)
    )
    .contains(r#"family "g" is not its shard's (f)"#));
    assert!(problems("concat-join-set", r#"{"a": 1, "a": 2}"#).contains(r#"duplicate key "a""#));
    assert!(problems("concat-join-set", "[]").contains("not a JSON object"));
    assert!(problems("concat-join-set", "{").contains("not JSON"));
    assert!(problems("other-set", &test_record("")).contains("unknown set other-set"));
}

/// A synthetic family-gap case: the gap, the results, the problem wanted.
type FamilyCase = (Option<FamilyGap>, Vec<Vec<Failure>>, &'static str);

#[test]
fn model_corpora_guards_checks_and_gaps() {
    let kinds = |fs: &[Failure]| kind_names(&kinds_of(fs));
    assert!(record_failures(&rec(&test_record("")), BUDGET, mode_failures).is_empty());
    // Key order is compared: {"b", "a"} is not {"a", "b"}.
    let off = rec(&test_record("")
        .replace(r#"a = 1\n"#, r#"b = 2\na = 1\n"#)
        .replace(r#""value": {"a": 1}"#, r#""value": {"a": 1, "b": 2}"#));
    assert_eq!(
        kinds(&record_failures(&off, BUDGET, mode_failures)),
        "Json, KeptForm, KeptWeight"
    );
    let unres = rec(&test_record("").replace(r#"a = 1\n"#, r#"a = ${b}\n"#));
    assert_eq!(
        kinds(&record_failures(&unres, BUDGET, mode_failures)),
        "StepError, IsResolved, Getter, KeptForm"
    );

    // The kept form and its weight as the corpora encode them (an object 1 +
    // its fields, a list 1 + its items, a scalar 1 + 16-byte runs of its text): a kept substitution is
    // {"$subst": "${b}"} (optional "${?b}" is kept only where the model keeps
    // it), a kept concatenation (rs.hocon keeps no pieces) is "$other", and
    // a key starting with "$" gets one more.
    let kept = |doc: &str| {
        let cfg = hocon::parse_string_with_options(
            doc,
            ParseOptions::defaults().with_resolve_substitutions(false),
        )
        .and_then(|c| {
            c.resolve(
                ResolveOptions::defaults()
                    .with_use_system_environment(false)
                    .with_allow_unresolved(true),
            )
        })
        .unwrap();
        (
            show(&kept_form(&root(&cfg))),
            kept_weight(&root(&cfg)),
            show(&plain(&root(&cfg))),
        )
    };
    assert_eq!(kept("a = ${b}\n").0, r#"{"a":{"$subst":"${b}"}}"#);
    assert_eq!(kept("a = ${b}\n").1, 2);
    assert_eq!(
        kept("a = ${b} x\n").0,
        r#"{"a":{"$other":"concatenation, pieces not kept"}}"#
    );
    assert_eq!(kept("\"$k\" = 1\n\"x.y\" = 2\n").0, r#"{"$$k":1,"x.y":2}"#);
    assert_eq!(kept("\"$k\" = 1\n\"x.y\" = 2\n").2, r#"{"$k":1,"x.y":2}"#);
    assert_eq!(
        kept("a = [1, \"0123456789abcdef\"]\n").1,
        1 + (1 + 1 + (1 + 16 / 16))
    );

    // A mode past the budget fails the record; a panic is of no gap's kind.
    fn stuck(_: &str, _: &J, _: &str) -> Vec<Failure> {
        std::thread::sleep(Duration::from_millis(200));
        vec![]
    }
    fn panics(_: &str, _: &J, _: &str) -> Vec<Failure> {
        panic!("boom")
    }
    let fs = record_failures(&rec(&test_record("")), Duration::from_millis(1), stuck);
    assert_eq!(
        fs.iter().map(|f| f.kind).collect::<Vec<_>>(),
        vec![Kind::Timeout, Kind::Timeout]
    );
    let fs = record_failures(&rec(&test_record("")), BUDGET, panics);
    assert_eq!(
        fs.iter().map(|f| f.kind).collect::<Vec<_>>(),
        vec![Kind::Other, Kind::Other]
    );

    // A record gap: exactly its kinds.
    let json = || {
        vec![Failure {
            kind: Kind::Json,
            detail: "d".into(),
        }]
    };
    assert!(record_gap_verdict("r", &[Kind::Json], "x", &[])
        .unwrap()
        .contains("listed as a known gap but passes"));
    assert!(record_gap_verdict("r", &[Kind::Json], "x", &json()).is_none());
    let mut two = json();
    two.push(Failure {
        kind: Kind::Getter,
        detail: "d".into(),
    });
    assert!(record_gap_verdict("r", &[Kind::Json], "x", &two)
        .unwrap()
        .contains("the record fails with Json, Getter"));

    // A family gap: the failing records (count and digest) and every listed kind are pinned.
    let recs = vec![
        rec(&test_record("")),
        rec(&test_record("").replace("f_0001", "f_0002")),
    ];
    let failed = vec![json(), vec![]];
    let digest: &'static str = Box::leak(failing_digest(&recs, &failed).into_boxed_str());
    let gap = |kinds: &'static [Kind]| FamilyGap {
        family: "f",
        kinds,
        failing: 1,
        digest,
        xx188: None,
        not_run: false,
        reason: "synthetic",
    };
    assert_eq!(
        family_problems("f", Some(&gap(&[Kind::Json])), &[], &recs, &failed),
        (vec![], None)
    );
    let cases: Vec<FamilyCase> = vec![
        (None, failed.clone(), "f_0001: failed checks:"),
        (
            Some(gap(&[Kind::Json])),
            vec![vec![], vec![]],
            "listed as a known gap but every record passes",
        ),
        (
            Some(gap(&[Kind::Json])),
            vec![json(), json()],
            "known gap says 1 records fail, 2 do",
        ),
        (
            Some(gap(&[Kind::Json])),
            vec![vec![], json()],
            "the failing records changed",
        ),
        (
            Some(gap(&[Kind::Json, Kind::Getter])),
            vec![two.clone(), vec![]],
            "the failing records changed",
        ),
        (
            Some(gap(&[Kind::Json])),
            vec![two.clone(), vec![]],
            "fails with Getter, which the family's known gap does not list",
        ),
        (
            Some(gap(&[Kind::Json, Kind::Getter])),
            failed.clone(),
            "lists Getter, which no record fails with any more",
        ),
    ];
    for (g, results, want) in cases {
        let p = family_problems("f", g.as_ref(), &[], &recs, &results)
            .0
            .join("\n");
        assert!(p.contains(want), "problems = {p:?}, want {want:?}");
    }
    let p = family_problems("f", None, &[("f_0002", &[Kind::Json], "x")], &recs, &failed).0;
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(p[1].contains("f_0002: listed as a known gap but passes"));

    // A family o3co/xx.hocon#188 changes: its failing records pinned in both
    // states, each named; either passes and nothing else does.
    let other = vec![vec![], json()];
    let other_digest: &'static str = Box::leak(failing_digest(&recs, &other).into_boxed_str());
    let two_states = FamilyGap {
        xx188: Some((1, other_digest)),
        ..gap(&[Kind::Json])
    };
    assert_eq!(
        family_problems("f", Some(&two_states), &[], &recs, &failed),
        (vec![], Some(PRE_XX188))
    );
    assert_eq!(
        family_problems("f", Some(&two_states), &[], &recs, &other),
        (vec![], Some(XX188_STATE))
    );
    for results in [vec![json(), json()], vec![two.clone(), vec![]]] {
        let (p, state) = family_problems("f", Some(&two_states), &[], &recs, &results);
        assert_eq!(state, None);
        assert!(
            p.iter().any(|p| p.contains("are in neither pinned state")),
            "problems = {p:?}"
        );
    }
    let (p, state) = family_problems("f", Some(&two_states), &[], &recs, &[vec![], vec![]]);
    assert_eq!(state, None);
    assert!(p[0].contains("listed as a known gap but every record passes"));
    // Every such family of a run in the same state.
    let fam = |f: &str, s| (f.to_string(), s);
    assert_eq!(
        mixed_states(&[fam("a", PRE_XX188), fam("b", PRE_XX188)]),
        None
    );
    assert_eq!(mixed_states(&[fam("a", XX188_STATE)]), None);
    assert!(mixed_states(&[fam("a", PRE_XX188), fam("b", XX188_STATE)])
        .unwrap()
        .contains("are in different states"));
}
