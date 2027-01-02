//! YAML documents as HOCON config.
//!
//! This is a HOCON library, not a YAML implementation, and the API keeps that
//! boundary. What this module owns is the decoded-tree → HOCON step, exposed
//! directly as [`from_value`]: root must be a mapping, `${...}` stays literal,
//! NaN and infinity are refused, a multi-document stream is refused, and so is
//! a document nested deeper than 128 levels, aliases followed. How YAML
//! *text* becomes a tree — whether `010` is 8 or 10, whether `no` is a boolean
//! — is the YAML library's answer, not a contract here.
//!
//! [`parse`] is a convenience front on `yaml-rust2`. A caller who needs a
//! different library, version or schema decodes the text themselves and hands
//! the tree to [`from_value`]; that is the supported way to swap parsers, and
//! it keeps the choice, and its consequences, in the caller's hands.

use std::collections::HashMap;

use indexmap::IndexMap;
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::{Yaml, YamlLoader};

use super::{config_from_object, AdapterError};
use crate::depth::{document_too_deep, MAX_DOCUMENT_DEPTH};
use crate::value::{HoconValue, ScalarValue};
use crate::Config;

/// Read YAML text with this module's default library.
pub fn parse(input: &str, origin: Option<&str>) -> Result<Config, AdapterError> {
    let text = super::strip_bom(input);
    check_depth(text)?;
    let docs =
        YamlLoader::load_from_str(text).map_err(|e| AdapterError::new(format!("yaml: {e}")))?;
    if docs.len() > 1 {
        return Err(AdapterError::new(
            "yaml: multi-document streams are not supported (spec F5.7); a config is one document",
        ));
    }
    match docs.into_iter().next() {
        // An empty document is the empty object, as an empty HOCON document is
        // (S3.1), rather than a root-type failure (spec F5.9).
        None => Ok(config_from_object(
            HoconValue::Object(IndexMap::new()),
            origin,
        )),
        Some(doc) => from_value(&doc, origin),
    }
}

/// Hold the text to [`MAX_DOCUMENT_DEPTH`] before the library loads it: the
/// loader recurses once per level, and so do copying and dropping the tree it
/// builds. The library's event reader keeps its own stack on the heap. An alias
/// nests as deep as the node it stands for, because the loader copies that node
/// there.
fn check_depth(text: &str) -> Result<(), AdapterError> {
    // The collections open around the next event: the anchor, and how deep the
    // tallest node in it so far nests.
    let mut open: Vec<(usize, usize)> = Vec::new();
    // How deep each anchored collection nests.
    let mut anchored: HashMap<usize, usize> = HashMap::new();
    let mut events = Parser::new_from_str(text);
    loop {
        // A syntax error is the loader's to report: it reads the same events.
        let Ok((event, _)) = events.next_token() else {
            return Ok(());
        };
        let levels = match event {
            Event::StreamEnd => return Ok(()),
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                open.push((anchor, 0));
                0
            }
            Event::SequenceEnd | Event::MappingEnd => {
                let (anchor, tallest) = open.pop().unwrap_or_default();
                if anchor > 0 {
                    anchored.insert(anchor, 1 + tallest);
                }
                1 + tallest
            }
            Event::Alias(anchor) => anchored.get(&anchor).copied().unwrap_or(0),
            _ => 0,
        };
        if open.len() + levels > MAX_DOCUMENT_DEPTH {
            return Err(too_deep());
        }
        if let Some((_, tallest)) = open.last_mut() {
            *tallest = (*tallest).max(levels);
        }
    }
}

fn too_deep() -> AdapterError {
    AdapterError::new(format!("yaml: {}", document_too_deep()))
}

/// Read a YAML file, using its path as the origin description.
pub fn parse_file(path: impl AsRef<std::path::Path>) -> Result<Config, AdapterError> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AdapterError::new(format!("yaml: {}: {e}", path.display())))?;
    parse(&text, Some(&path.display().to_string()))
}

/// Build a `Config` from an already-decoded YAML tree, produced by whatever
/// library and settings the caller chose. This is the tree-level boundary this
/// module owns; [`parse`] is just a default decoder in front of it.
pub fn from_value(doc: &Yaml, origin: Option<&str>) -> Result<Config, AdapterError> {
    if matches!(doc, Yaml::Null | Yaml::BadValue) {
        return Ok(config_from_object(
            HoconValue::Object(IndexMap::new()),
            origin,
        ));
    }
    let Yaml::Hash(_) = doc else {
        return Err(AdapterError::new(format!(
            "yaml: document root is {}, but a config root must be a mapping (spec F0.3)",
            describe(doc)
        )));
    };
    let value = convert(doc, "", 1)?;
    Ok(config_from_object(value, origin))
}

fn describe(v: &Yaml) -> &'static str {
    match v {
        Yaml::Array(_) => "a sequence",
        Yaml::Hash(_) => "a mapping",
        Yaml::Null => "null",
        _ => "a scalar",
    }
}

/// `level` is how deep `v` nests if it is a collection, the root being 1. A
/// tree the caller decoded has not been through [`check_depth`].
fn convert(v: &Yaml, at: &str, level: usize) -> Result<HoconValue, AdapterError> {
    if level > MAX_DOCUMENT_DEPTH && matches!(v, Yaml::Hash(_) | Yaml::Array(_)) {
        return Err(too_deep());
    }
    match v {
        Yaml::Hash(h) => {
            let mut out: IndexMap<String, HoconValue> = IndexMap::new();
            // `yaml-rust2` leaves a merge key as an ordinary `<<` entry, so
            // merging is ours to do — a `<<` leaking through as a field would
            // be a structural difference, which this spec does own (F5.2).
            // Explicit keys win over merged ones.
            let mut merged: IndexMap<String, HoconValue> = IndexMap::new();
            // The source key behind each written key, so a second one landing
            // on it can name what it collided with (F5.3).
            let mut seen: IndexMap<String, &Yaml> = IndexMap::new();
            for (k, e) in h {
                if matches!(k, Yaml::String(s) if s == "<<") {
                    collect_merge(e, at, level + 1, &mut merged)?;
                    continue;
                }
                let ks = key_string(k, at)?;
                if let Some(prev) = seen.get(&ks) {
                    // Two source keys, one object key: the integer 1 and the
                    // string "1", `~` and "null", 0x10 and "16". `yaml-rust2`
                    // keys its Hash by `Yaml`, so both are still here — writing
                    // the second would drop the first's value with nothing left
                    // to notice, so neither wins (spec F5.3).
                    return Err(collision(at, &ks, prev, k));
                }
                seen.insert(ks.clone(), k);
                let path = if at.is_empty() {
                    ks.clone()
                } else {
                    format!("{at}.{ks}")
                };
                out.insert(ks, convert(e, &path, level + 1)?);
            }
            for (k, e) in merged {
                out.entry(k).or_insert(e);
            }
            Ok(HoconValue::Object(out))
        }
        Yaml::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, e) in items.iter().enumerate() {
                out.push(convert(e, &format!("{at}[{i}]"), level + 1)?);
            }
            Ok(HoconValue::Array(out))
        }
        Yaml::String(s) => Ok(HoconValue::Scalar(ScalarValue::string(s.clone()))),
        Yaml::Boolean(b) => Ok(HoconValue::Scalar(ScalarValue::boolean(*b))),
        Yaml::Integer(i) => Ok(HoconValue::Scalar(ScalarValue::number(i.to_string()))),
        Yaml::Real(raw) => {
            // YAML spells these `.nan`, `.inf`, `-.inf`, none of which Rust's
            // f64 parser accepts, so check the text before parsing (F0.6).
            let lower = raw.to_ascii_lowercase();
            if lower.ends_with(".nan") || lower.ends_with(".inf") {
                return Err(AdapterError::new(format!(
                    "yaml: at {at}: {raw} is not representable in HOCON (spec F0.6)"
                )));
            }
            let f: f64 = raw.parse().map_err(|_| {
                AdapterError::new(format!("yaml: at {at}: {raw:?} is not a number"))
            })?;
            if f.is_nan() || f.is_infinite() {
                return Err(AdapterError::new(format!(
                    "yaml: at {at}: {raw} is not representable in HOCON (spec F0.6)"
                )));
            }
            Ok(HoconValue::Scalar(ScalarValue::number(hocon_number_text(
                raw,
            ))))
        }
        Yaml::Null => Ok(HoconValue::Scalar(ScalarValue::null())),
        Yaml::Alias(_) | Yaml::BadValue => Err(AdapterError::new(format!(
            "yaml: at {at}: unresolved node in the decoded tree"
        ))),
    }
}

/// Adds what the merge key's value `e` holds to the mapping it is in. `level` is
/// that of `e` in the source tree, as in [`convert`]: what it adds nests less
/// deep, but reading it recurses once per level of the source.
fn collect_merge(
    e: &Yaml,
    at: &str,
    level: usize,
    into: &mut IndexMap<String, HoconValue>,
) -> Result<(), AdapterError> {
    if level > MAX_DOCUMENT_DEPTH && matches!(e, Yaml::Array(_)) {
        return Err(too_deep());
    }
    match e {
        Yaml::Hash(_) => {
            if let HoconValue::Object(fields) = convert(e, at, level)? {
                for (k, v) in fields {
                    into.entry(k).or_insert(v);
                }
            }
            Ok(())
        }
        // A sequence of mappings merges left to right, earlier winning.
        Yaml::Array(items) => {
            for item in items {
                collect_merge(item, at, level + 1, into)?;
            }
            Ok(())
        }
        _ => Err(AdapterError::new(format!(
            "yaml: at {at}: a merge key must reference a mapping (spec F5.2)"
        ))),
    }
}

/// The F5.3 error for two sibling keys that give one object key.
fn collision(at: &str, ks: &str, a: &Yaml, b: &Yaml) -> AdapterError {
    let where_ = if at.is_empty() {
        format!("{ks:?}")
    } else {
        format!("{:?} at {at}", ks)
    };
    AdapterError::new(format!(
        "yaml: sibling mapping keys {} and {} both give the key {where_}; rename one of \
         them, because one of the two values would otherwise be lost. Quoting a \
         non-string key helps only where that changes the key text, as 0x10 does and 1 \
         does not (spec F5.3)",
        key_form(a),
        key_form(b)
    ))
}

/// Render a source key for the F5.3 collision error: a string is quoted, every
/// other scalar names its kind, so the integer `1` and the string `"1"` stay
/// apart in the message the way they failed to in the mapping.
fn key_form(k: &Yaml) -> String {
    match k {
        Yaml::String(s) => format!("{s:?}"),
        Yaml::Integer(i) => format!("{i} (integer)"),
        Yaml::Real(r) => format!("{r} (float)"),
        Yaml::Boolean(b) => format!("{b} (boolean)"),
        Yaml::Null => "~ (null)".to_string(),
        _ => "a collection".to_string(),
    }
}

/// Non-string scalar keys map to their string forms; a collection key is an
/// error (spec F5.3).
fn key_string(k: &Yaml, at: &str) -> Result<String, AdapterError> {
    match k {
        Yaml::String(s) => Ok(s.clone()),
        Yaml::Integer(i) => Ok(i.to_string()),
        Yaml::Real(r) => Ok(r.clone()),
        Yaml::Boolean(b) => Ok(b.to_string()),
        Yaml::Null => Ok("null".to_string()),
        _ => Err(AdapterError::new(format!(
            "yaml: at {at}: a collection key is not usable as an object key (spec F5.3)"
        ))),
    }
}

/// A YAML float's text as a HOCON number lexeme. YAML spells floats HOCON
/// does not read as numbers: a leading `+` (`+1.5`) and no integer part
/// (`.5`, `-.5`, `.5e3`). Kept as is, such a raw renders bare through
/// `render_hocon` and reads back as text or an error, so drop the `+` and
/// write the `0`. Every digit is kept, so the value does not change. `raw`
/// must already be a valid f64 literal (the caller checks it with
/// `f64::from_str`); on unchecked text this would accept forms like `+-1`.
fn hocon_number_text(raw: &str) -> String {
    let unsigned = raw.strip_prefix('+').unwrap_or(raw);
    let (sign, digits) = match unsigned.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", unsigned),
    };
    if digits.starts_with('.') {
        format!("{sign}0{digits}")
    } else {
        format!("{sign}{digits}")
    }
}
