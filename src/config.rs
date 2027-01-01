use crate::error::{ConfigError, NotResolvedError};
use crate::numeric_array::numeric_object_to_array;
use crate::resolver::Marks;
use crate::units::{read_bytes, read_duration, read_period, UnitError};
use crate::value::{HoconValue, Kept, ScalarType};
use indexmap::IndexMap;
use std::path::PathBuf;

pub use crate::units::Period;

/// A parsed HOCON configuration object.
///
/// `Config` wraps an ordered map of top-level keys to [`HoconValue`]s and
/// provides typed getters that accept dot-separated paths
/// (e.g., `"server.host"`).
///
/// After E12, `Config` may be *resolved* (no substitution placeholders remain)
/// or *unresolved* (placeholders remain; call [`Config::resolve`] before
/// accessing values that touch a placeholder). Check with [`Config::is_resolved`].
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) root: IndexMap<String, HoconValue>,
    /// Whether the tree contains no substitution placeholders.
    pub(crate) resolved: bool,
    /// Base directory for resolving relative include paths on re-resolution.
    pub(crate) parse_base_dir: Option<PathBuf>,
    /// User-visible source name carried for error messages (from ParseOptions).
    pub(crate) origin_description: Option<String>,
    /// The document tree this Config was parsed into, every assignment kept
    /// (resolution-model §2): what `resolve`, `resolve_with` and
    /// `with_fallback` work on. None for a Config built from values.
    pub(crate) tree: Option<crate::resolver::Tree>,
    /// After a `resolve_with` that left something unresolved: the keys the
    /// receiver defines. `tree` holds the source's as well, for the
    /// substitutions still to come; a later resolve leaves them out again.
    pub(crate) receiver_keys: Option<crate::resolver::KeyShape>,
    /// As long as `tree` holds a source's values (see `receiver_keys`): the
    /// same document without them. Which objects ignore fallbacks is read from
    /// it, since a source's value never makes one do so.
    pub(crate) receiver: Option<crate::resolver::Tree>,
    /// What `root`'s values cannot show but a later merge needs (an object
    /// that ignores fallbacks, unquoted whitespace).
    pub(crate) marks: Marks,
}

// A Config may be shared across threads: the document tree it keeps is plain
// owned data (the resolver's Rc-based values live only inside one resolve).
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Config>();
};

impl PartialEq for Config {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.resolved == other.resolved
            && self.parse_base_dir == other.parse_base_dir
            && self.origin_description == other.origin_description
    }
}

impl Config {
    /// Create a `Config` from a pre-built ordered map of key-value pairs.
    /// Marks the config as resolved (no substitution placeholders).
    pub fn new(root: IndexMap<String, HoconValue>) -> Self {
        Self {
            root,
            resolved: true,
            parse_base_dir: None,
            origin_description: None,
            tree: None,
            receiver_keys: None,
            receiver: None,
            marks: Marks::default(),
        }
    }

    /// Create a fully-resolved `Config` with optional metadata.
    pub(crate) fn new_with_meta(
        root: IndexMap<String, HoconValue>,
        origin_description: Option<String>,
    ) -> Self {
        Self {
            root,
            resolved: true,
            parse_base_dir: None,
            origin_description,
            tree: None,
            receiver_keys: None,
            receiver: None,
            marks: Marks::default(),
        }
    }

    /// Create a fully-resolved `Config` from a resolve result.
    pub(crate) fn new_resolved(r: crate::resolver::Resolved) -> Self {
        Self {
            marks: r.marks,
            ..Self::new(r.fields)
        }
    }

    /// Create a `Config` from a document tree not resolved yet. `resolved`
    /// is derived from the tree's content, so a deferred parse of a
    /// substitution-free document still reports `is_resolved() = true`.
    pub(crate) fn new_from_tree(
        tree: crate::resolver::Tree,
        parse_base_dir: Option<PathBuf>,
        origin_description: Option<String>,
    ) -> Self {
        let crate::resolver::Resolved {
            fields: root,
            marks,
        } = crate::resolver::pending_view(&tree);
        let resolved = !crate::resolver::contains_placeholders_in_hocon_map(&root);
        Self {
            root,
            resolved,
            parse_base_dir,
            origin_description,
            tree: Some(tree),
            receiver_keys: None,
            receiver: None,
            marks,
        }
    }

    /// This Config's tree: its own, or one built from its values.
    fn tree_or_values(&self) -> crate::resolver::Tree {
        match &self.tree {
            Some(t) => t.clone(),
            None => crate::resolver::tree_from_values(&self.root, &self.marks),
        }
    }

    fn internal_opts(
        &self,
        opts: &crate::options::ResolveOptions,
    ) -> crate::resolver::InternalResolveOptions {
        let env: std::collections::HashMap<String, String> = if opts.use_system_environment {
            crate::sysenv::vars().collect()
        } else {
            std::collections::HashMap::new()
        };
        crate::resolver::InternalResolveOptions::new(env)
            .with_base_dir_opt(self.parse_base_dir.clone())
            .with_allow_unresolved(opts.allow_unresolved)
            .with_use_system_environment(opts.use_system_environment)
    }

    /// Returns `true` if the config's value tree contains no unresolved
    /// substitution placeholders. Whole-config granularity per E12 decision 11.
    pub fn is_resolved(&self) -> bool {
        if self.resolved {
            return true;
        }
        !crate::resolver::contains_placeholders_in_hocon_map(&self.root)
    }

    /// The user-visible source name associated with this config, if any.
    pub fn origin_description(&self) -> Option<&str> {
        self.origin_description.as_deref()
    }

    /// Perform substitution resolution, producing a fully resolved `Config`.
    ///
    /// Idempotent on already-resolved Configs. On unresolved Configs, resolves
    /// the document tree kept since the parse (every assignment of every key,
    /// so a look-back sees a key's earlier values), or one built from the
    /// values.
    ///
    /// With `opts.use_system_environment` (the default), the process
    /// environment is consulted for `${VAR}`. Entries whose name or value is
    /// not valid UTF-8 are skipped rather than converted lossily, so such a
    /// variable resolves as if it were unset.
    pub fn resolve(
        &self,
        opts: crate::options::ResolveOptions,
    ) -> Result<Config, crate::error::HoconError> {
        if self.is_resolved() {
            return Ok(Config {
                root: self.root.clone(),
                resolved: true,
                parse_base_dir: self.parse_base_dir.clone(),
                origin_description: self.origin_description.clone(),
                tree: self.tree.clone(),
                receiver_keys: self.receiver_keys.clone(),
                receiver: self.receiver.clone(),
                marks: self.marks.clone(),
            });
        }

        let tree = self.tree_or_values();
        let crate::resolver::Resolved { mut fields, marks } =
            crate::resolver::resolve_tree(&tree, &self.internal_opts(&opts))?;
        let marks = match &self.receiver {
            Some(r) => crate::resolver::marks_of_receiver(&marks, r),
            None => marks,
        };
        if let Some(keys) = &self.receiver_keys {
            keep_receiver_keys(&mut fields, keys);
        }
        let resolved = !crate::resolver::contains_placeholders_in_hocon_map(&fields);
        Ok(Config {
            root: fields,
            resolved,
            parse_base_dir: self.parse_base_dir.clone(),
            origin_description: self.origin_description.clone(),
            // Still unresolved (allow_unresolved): the tree resolves again
            // once the missing values are there.
            tree: if resolved { None } else { Some(tree) },
            receiver_keys: if resolved {
                None
            } else {
                self.receiver_keys.clone()
            },
            receiver: if resolved {
                None
            } else {
                self.receiver.clone()
            },
            marks,
        })
    }

    /// Resolve substitutions using `source` for lookup; source keys NOT in result.
    ///
    /// Differs from `self.with_fallback(source).resolve(opts)` which DOES
    /// include source keys in the result.
    ///
    /// Precondition: `source.is_resolved()` must be `true`. If not,
    /// returns `Err(HoconError::NotResolved(...))` immediately (E12 decision 10).
    ///
    /// The filter is RECURSIVE: only paths in receiver's pre-merge shape are
    /// kept. A key whose last assignment in the receiver is an object keeps
    /// only the keys written there; a key whose last assignment is anything
    /// else (a substitution, a concatenation) keeps its whole resolved value.
    ///
    /// With `opts.use_system_environment` (the default), the process
    /// environment is consulted for `${VAR}`. Entries whose name or value is
    /// not valid UTF-8 are skipped rather than converted lossily, so such a
    /// variable resolves as if it were unset.
    pub fn resolve_with(
        &self,
        source: &Config,
        opts: crate::options::ResolveOptions,
    ) -> Result<Config, crate::error::HoconError> {
        use crate::error::HoconError;
        if !source.is_resolved() {
            return Err(HoconError::NotResolved(NotResolvedError {
                path: "<source>".into(),
            }));
        }

        if self.is_resolved() {
            return Ok(Config {
                root: self.root.clone(),
                resolved: true,
                parse_base_dir: self.parse_base_dir.clone(),
                origin_description: self.origin_description.clone(),
                tree: self.tree.clone(),
                receiver_keys: self.receiver_keys.clone(),
                receiver: self.receiver.clone(),
                marks: self.marks.clone(),
            });
        }

        let receiver = self.tree_or_values();
        let (crate::resolver::Resolved { mut fields, marks }, merged) =
            crate::resolver::resolve_trees_with(
                &receiver,
                &source.tree_or_values(),
                &self.internal_opts(&opts),
            )?;
        let without_source = self.receiver.as_ref().unwrap_or(&receiver);
        let marks = crate::resolver::marks_of_receiver(&marks, without_source);
        // Recursive filter using receiver's pre-merge shape.
        let keys = match &self.receiver_keys {
            Some(keys) => keys.clone(),
            None => crate::resolver::key_shape(&receiver),
        };
        keep_receiver_keys(&mut fields, &keys);
        let resolved = !crate::resolver::contains_placeholders_in_hocon_map(&fields);
        Ok(Config {
            root: fields,
            resolved,
            parse_base_dir: self.parse_base_dir.clone(),
            origin_description: self.origin_description.clone(),
            tree: if resolved { None } else { Some(merged) },
            receiver_keys: if resolved { None } else { Some(keys) },
            receiver: if resolved {
                None
            } else {
                Some(without_source.clone())
            },
            marks,
        })
    }

    // Walk the dot-separated path through nested objects.
    fn lookup_node(&self, path: &str) -> Option<&HoconValue> {
        let segments = split_config_path(path);
        lookup_in_map_by_segments(&self.root, &segments)
    }

    /// The value a getter reads at `path` (xx.hocon fixture-conventions
    /// "Getter assertions"; Lightbend's getters and their peek through a
    /// delayed merge): `Ok(None)` when it is missing, also below a null
    /// (Lightbend's `ConfigException.Null`); a type mismatch (`expected`)
    /// below another scalar or a list; through a value kept unresolved, the
    /// kept form is walked: an object on top of a kept stack answers a key
    /// only where that key's own stack ignores fallbacks, else it is not
    /// resolved. At the end, a kept stack with an object on top, or a kept
    /// object or list, is a type mismatch for a scalar getter; any other
    /// value kept unresolved is not resolved. Never a placeholder.
    fn getter_node(
        &self,
        path: &str,
        expected: &str,
        scalar: bool,
    ) -> Result<Option<std::borrow::Cow<'_, HoconValue>>, ConfigError> {
        use std::borrow::Cow;
        let segs = split_config_path(path);
        let mut map = &self.root;
        for (i, seg) in segs.iter().enumerate() {
            let Some(v) = map.get(seg) else {
                return Ok(None);
            };
            let last = i + 1 == segs.len();
            match v {
                HoconValue::Placeholder(p) => {
                    return kept_probe(&p.kept, &segs[i + 1..], path, expected, scalar)
                }
                _ if last => return Ok(Some(Cow::Borrowed(v))),
                HoconValue::Object(m) => map = m,
                HoconValue::Scalar(s) if s.value_type == ScalarType::Null => return Ok(None),
                _ => return Err(type_mismatch(path, expected)),
            }
        }
        Ok(None)
    }

    /// The marks of the value [`getter_node`](Self::getter_node) found at
    /// `path`.
    fn marks_at(&self, path: &str) -> Marks {
        let segs = split_config_path(path);
        let (mut map, mut marks) = (&self.root, &self.marks);
        for (i, seg) in segs.iter().enumerate() {
            marks = marks.field(seg);
            match map.get(seg) {
                Some(HoconValue::Object(m)) => map = m,
                Some(HoconValue::Placeholder(p)) => return kept_marks(&p.kept, &segs[i + 1..]),
                _ => break,
            }
        }
        marks.clone()
    }

    /// Test support for the model-corpora runner: the scalar the scalar
    /// getters read at `path`, with its type (also one read through a value
    /// kept unresolved). Not part of the API.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn _scalar_for_test(&self, path: &str) -> Option<crate::value::ScalarValue> {
        match self.getter_node(path, "a scalar", true).ok()??.into_owned() {
            HoconValue::Scalar(s) => Some(s),
            _ => None,
        }
    }

    /// Return the raw [`HoconValue`] at the given dot-separated path,
    /// or `None` if the path does not exist.
    pub fn get(&self, path: &str) -> Option<&HoconValue> {
        self.lookup_node(path)
    }

    /// Return the value at `path` as a `String`.
    ///
    /// Returns the raw string for any non-null scalar (string, number,
    /// boolean). Returns [`ConfigError`] if the path is missing, the value
    /// is an Object or Array, or the value is `null` (spec L1252: null →
    /// any non-null type is an error).
    pub fn get_string(&self, path: &str) -> Result<String, ConfigError> {
        match self.getter_node(path, "String", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Scalar(sv)) => {
                if sv.value_type == ScalarType::Null {
                    return Err(type_mismatch(path, "String"));
                }
                Ok(sv.raw.clone())
            }
            _ => Err(type_mismatch(path, "String")),
        }
    }

    /// Return the value at `path` as an `i64`.
    ///
    /// Whole-number floats and numeric strings are coerced automatically.
    /// Returns [`ConfigError`] if the path is missing or the value cannot be
    /// represented as `i64`.
    pub fn get_i64(&self, path: &str) -> Result<i64, ConfigError> {
        match self.getter_node(path, "i64", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Scalar(sv)) => {
                // Direct i64 parse, else exact whole-number float/exponent
                // coercion from the raw text (xx.hocon#56: never via f64).
                sv.raw
                    .parse::<i64>()
                    .ok()
                    .or_else(|| crate::value::whole_float_to_i64(&sv.raw))
                    .ok_or_else(|| type_mismatch(path, "i64"))
            }
            _ => Err(type_mismatch(path, "i64")),
        }
    }

    /// Return the value at `path` as an `f64`.
    ///
    /// Integers and numeric strings are coerced automatically.
    /// Returns [`ConfigError`] if the path is missing or the value cannot be
    /// represented as `f64`.
    pub fn get_f64(&self, path: &str) -> Result<f64, ConfigError> {
        match self.getter_node(path, "f64", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Scalar(sv)) => sv
                .raw
                .parse::<f64>()
                .map_err(|_| type_mismatch(path, "f64")),
            _ => Err(type_mismatch(path, "f64")),
        }
    }

    /// Return the value at `path` as a `bool`.
    ///
    /// String values `"true"`, `"yes"`, `"on"` (case-insensitive) coerce to
    /// `true`; `"false"`, `"no"`, `"off"` coerce to `false`.
    /// Returns [`ConfigError`] if the path is missing or the value is not boolean-like.
    pub fn get_bool(&self, path: &str) -> Result<bool, ConfigError> {
        match self.getter_node(path, "bool", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Scalar(sv)) => match sv.raw.to_lowercase().as_str() {
                "true" | "yes" | "on" => Ok(true),
                "false" | "no" | "off" => Ok(false),
                _ => Err(type_mismatch(path, "bool")),
            },
            _ => Err(type_mismatch(path, "bool")),
        }
    }

    /// Return the sub-object at `path` as a new [`Config`].
    ///
    /// Returns [`ConfigError`] if the path is missing or the value is not an object.
    pub fn get_config(&self, path: &str) -> Result<Config, ConfigError> {
        match self.getter_node(path, "Object", false)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Object(map)) => Ok(Config {
                marks: self.marks_at(path),
                ..Config::new(map.clone())
            }),
            _ => Err(type_mismatch(path, "Object")),
        }
    }

    /// Return the array at `path` as a `Vec<HoconValue>`.
    ///
    /// Returns [`ConfigError`] if the path is missing or the value is not an array.
    ///
    /// Numerically-indexed objects (S15) are converted to an array on demand:
    /// `{"0":"a","1":"b"}` returns `["a","b"]`. Empty objects and objects with
    /// no integer keys are NOT converted — they return a type-mismatch error.
    pub fn get_list(&self, path: &str) -> Result<Vec<HoconValue>, ConfigError> {
        match self.getter_node(path, "Array", false)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            Some(HoconValue::Array(items)) => Ok(items.clone()),
            Some(v @ HoconValue::Object(_)) => {
                // S15: attempt numeric-keyed object → array conversion.
                // Returns None for empty objects (S15.4) and objects with no
                // eligible integer keys (S15.12 / na12). In those cases fall
                // through to the type-mismatch error.
                numeric_object_to_array(v).ok_or_else(|| type_mismatch(path, "Array"))
            }
            _ => Err(type_mismatch(path, "Array")),
        }
    }

    /// Like [`get_string`](Self::get_string) but returns `None` instead of an error.
    pub fn get_string_option(&self, path: &str) -> Option<String> {
        self.get_string(path).ok()
    }

    /// Like [`get_i64`](Self::get_i64) but returns `None` instead of an error.
    pub fn get_i64_option(&self, path: &str) -> Option<i64> {
        self.get_i64(path).ok()
    }

    /// Like [`get_f64`](Self::get_f64) but returns `None` instead of an error.
    pub fn get_f64_option(&self, path: &str) -> Option<f64> {
        self.get_f64(path).ok()
    }

    /// Like [`get_bool`](Self::get_bool) but returns `None` instead of an error.
    pub fn get_bool_option(&self, path: &str) -> Option<bool> {
        self.get_bool(path).ok()
    }

    /// Like [`get_config`](Self::get_config) but returns `None` instead of an error.
    pub fn get_config_option(&self, path: &str) -> Option<Config> {
        self.get_config(path).ok()
    }

    /// Like [`get_list`](Self::get_list) but returns `None` instead of an error.
    pub fn get_list_option(&self, path: &str) -> Option<Vec<HoconValue>> {
        self.get_list(path).ok()
    }

    /// Return the value at `path` as a [`Duration`](std::time::Duration).
    ///
    /// Accepts HOCON duration strings (e.g., `"30 seconds"`, `"100ms"`,
    /// `"2 hours"`). Bare integers are interpreted as milliseconds.
    ///
    /// Supported units: `ns`/`nano`/`nanos`/`nanosecond`/`nanoseconds`,
    /// `us`/`micro`/`micros`/`microsecond`/`microseconds`,
    /// `ms`/`milli`/`millis`/`millisecond`/`milliseconds`,
    /// `s`/`second`/`seconds`, `m`/`minute`/`minutes`,
    /// `h`/`hour`/`hours`, `d`/`day`/`days`. (No week unit: the Lightbend
    /// reference rejects `"1w"` — weeks exist only in the Period format.)
    ///
    /// Unit names are case-sensitive and must be lowercase (HOCON spec,
    /// S19.8): `"100 MS"` and `"100 Seconds"` are errors. This also applies
    /// to [`get_duration_option`](Self::get_duration_option).
    ///
    /// The arithmetic is exact (extra-spec E20): `"1.001s"` is exactly
    /// 1001 ms, truncated toward zero at the nanosecond. The number may use
    /// an exponent (`"1e+5ms"`, `"1.5e2s"`). A duration past what
    /// `std::time::Duration` holds is an error, however it is spelled (E21),
    /// and so is a negative duration (`std::time::Duration` is unsigned).
    pub fn get_duration(&self, path: &str) -> Result<std::time::Duration, ConfigError> {
        match self.getter_node(path, "duration", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Scalar(sv)) => {
                read_duration(&sv.raw, sv.value_type).map_err(|e| unit_error(path, &sv.raw, e))
            }
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            _ => Err(ConfigError {
                message: format!("expected duration at {}", path),
                path: path.to_string(),
            }),
        }
    }

    /// Like [`get_duration`](Self::get_duration) but returns `None` instead of an error.
    pub fn get_duration_option(&self, path: &str) -> Option<std::time::Duration> {
        self.get_duration(path).ok()
    }

    /// Return the value at `path` as a byte count (`i64`).
    ///
    /// Accepts HOCON byte-size strings (e.g., `"512 MB"`, `"1 GiB"`). A bare
    /// number is bytes.
    ///
    /// Supported units (case-sensitive, as in Lightbend):
    /// - `B`/`b`/`byte`/`bytes`;
    /// - powers of 10: `kB`, `MB`, `GB`, `TB`, `PB`, `EB`, `ZB`, `YB` and the
    ///   long forms `kilobyte(s)` … `yottabyte(s)` — `KB` is an error;
    /// - powers of 2: `Ki`/`KiB` … `Yi`/`YiB`, the long forms
    ///   `kibibyte(s)` … `yobibyte(s)`, and the single letters
    ///   `K`, `M`, `G`, `T`, `P`, `E`, `Z`, `Y` (either case, java `-Xmx` style).
    ///
    /// Fractional values (e.g. `0.5M`) and exponents (`1e3kB`, `2E2KiB`) are
    /// computed exactly and truncated toward zero (extra-spec E20). Negative
    /// sizes and sizes past `i64` are errors.
    pub fn get_bytes(&self, path: &str) -> Result<i64, ConfigError> {
        let v = self.getter_node(path, "byte size", true)?;
        let v = v.as_deref().ok_or_else(|| ConfigError {
            message: format!("path not found: {}", path),
            path: path.to_string(),
        })?;
        match v {
            HoconValue::Scalar(sv) => {
                read_bytes(&sv.raw, sv.value_type).map_err(|e| unit_error(path, &sv.raw, e))
            }
            HoconValue::Placeholder(_) => Err(not_resolved(path)),
            _ => Err(ConfigError {
                message: format!("expected byte size at {}", path),
                path: path.to_string(),
            }),
        }
    }

    /// Like [`get_bytes`](Self::get_bytes) but returns `None` instead of an error.
    pub fn get_bytes_option(&self, path: &str) -> Option<i64> {
        self.get_bytes(path).ok()
    }

    /// Return the value at `path` as a calendar [`Period`].
    ///
    /// Accepts HOCON period strings (e.g. `"7d"`, `"2w"`, `"3m"`, `"1y"`) or a bare
    /// integer string, which is taken as days per HOCON.md L1321.
    ///
    /// Supported units: `d`/`day`/`days` (default), `w`/`week`/`weeks` (× 7 days),
    /// `m`/`mo`/`month`/`months`, `y`/`year`/`years`.
    ///
    /// Negative values are permitted (matches Lightbend behaviour).
    pub fn get_period(&self, path: &str) -> Result<Period, ConfigError> {
        match self.getter_node(path, "period", true)?.as_deref() {
            None => Err(missing(path)),
            Some(HoconValue::Scalar(sv)) => {
                read_period(&sv.raw, sv.value_type).map_err(|e| unit_error(path, &sv.raw, e))
            }
            Some(HoconValue::Placeholder(_)) => Err(not_resolved(path)),
            _ => Err(ConfigError {
                message: format!("expected period at {}", path),
                path: path.to_string(),
            }),
        }
    }

    /// Like [`get_period`](Self::get_period) but returns `None` instead of an error.
    pub fn get_period_option(&self, path: &str) -> Option<Period> {
        self.get_period(path).ok()
    }

    /// Return `true` if a value exists at the given dot-separated path.
    pub fn has(&self, path: &str) -> bool {
        self.lookup_node(path).is_some()
    }

    /// Return the top-level keys in insertion order.
    pub fn keys(&self) -> Vec<&str> {
        self.root.keys().map(|s| s.as_str()).collect()
    }

    /// Merge this config with a fallback. Keys present in `self` win;
    /// missing keys are filled from `fallback`. Nested objects are deep-merged.
    ///
    /// ```rust
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let app = hocon::parse(r#"server.port = 9090"#)?;
    /// let defaults = hocon::parse(r#"server { host = "0.0.0.0", port = 8080 }"#)?;
    /// let merged = app.with_fallback(&defaults);
    ///
    /// assert_eq!(merged.get_i64("server.port")?, 9090);       // app wins
    /// assert_eq!(merged.get_string("server.host")?, "0.0.0.0"); // filled from defaults
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Accepts both resolved and unresolved operands (E12 decision 5).
    /// The receiver's assignments go on top of the fallback's, key by key
    /// (resolution-model §8.3), so a look-back in the receiver sees the
    /// fallback's value. Result is resolved iff the merged tree contains no
    /// placeholders.
    pub fn with_fallback(&self, fallback: &Config) -> Config {
        use crate::resolver::{marks_of_receiver, with_fallback_tree};
        let (tree, below) = (self.tree_or_values(), fallback.tree_or_values());
        let mut merged = Config::new_from_tree(
            with_fallback_tree(&tree, &below),
            self.parse_base_dir.clone(),
            self.origin_description.clone(),
        );
        if self.receiver.is_some() || fallback.receiver.is_some() {
            let receiver = with_fallback_tree(
                self.receiver.as_ref().unwrap_or(&tree),
                fallback.receiver.as_ref().unwrap_or(&below),
            );
            merged.marks = marks_of_receiver(&merged.marks, &receiver);
            merged.receiver = Some(receiver);
        }
        merged
    }
}

/// Split a HOCON config path into segments, respecting quoted keys.
/// e.g. `server."web.api".port` → `["server", "web.api", "port"]`
/// Empty segments are preserved: `a..b` → `["a", "", "b"]`.
/// Quoted segments process escape sequences (e.g. `\"` → `"`).
fn split_config_path(path: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '"' {
            // Quoted segment — collect until closing quote, processing escapes
            i += 1; // skip opening quote
            let mut seg = String::new();
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    seg.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                seg.push(chars[i]);
                i += 1;
            }
            if !closed {
                return vec![path.to_string()]; // treat as literal if unterminated
            }
            segments.push(seg);
            // skip optional '.' separator
            if i < chars.len() && chars[i] == '.' {
                i += 1;
            }
        } else {
            // Unquoted segment — collect until '.' or '"'
            // Always push the segment (even empty) to preserve consecutive-dot semantics.
            let start = i;
            while i < chars.len() && chars[i] != '.' && chars[i] != '"' {
                i += 1;
            }
            segments.push(chars[start..i].iter().collect());
            // skip optional '.' separator
            if i < chars.len() && chars[i] == '.' {
                i += 1;
            }
        }
    }
    // A trailing dot means there is a final empty segment
    if path.ends_with('.') {
        segments.push(String::new());
    }
    segments
}

/// [`Config::getter_node`] from a value kept unresolved: `st` is its kept
/// stack, top first, and `segs` the rest of the path.
fn kept_probe(
    st: &[Kept],
    segs: &[String],
    path: &str,
    expected: &str,
    scalar: bool,
) -> Result<Option<std::borrow::Cow<'static, HoconValue>>, ConfigError> {
    let mut st = st;
    for seg in segs {
        let Kept::Obj { fields, .. } = &st[0] else {
            if st.len() == 1 {
                match &st[0] {
                    Kept::Scalar { value, .. } if value.value_type == ScalarType::Null => {
                        return Ok(None)
                    }
                    Kept::Scalar { .. } | Kept::List(_) => {
                        return Err(type_mismatch(path, expected))
                    }
                    _ => {}
                }
            }
            return Err(not_resolved(path));
        };
        let f = fields.get(seg);
        if st.len() > 1 {
            // The top object of a kept stack: Lightbend's peek.
            match f {
                Some(f) if f.last().is_some_and(Kept::ignores_fallbacks) => {}
                _ => return Err(not_resolved(path)),
            }
        }
        match f {
            Some(f) => st = f,
            None => return Ok(None),
        }
    }
    if st.len() > 1 {
        if scalar && matches!(st[0], Kept::Obj { .. }) {
            return Err(type_mismatch(path, expected));
        }
        return Err(not_resolved(path));
    }
    match &st[0] {
        Kept::Scalar { value: s, .. } => {
            Ok(Some(std::borrow::Cow::Owned(HoconValue::Scalar(s.clone()))))
        }
        Kept::Obj { .. } | Kept::List(_) if scalar => Err(type_mismatch(path, expected)),
        // A list or an object that is resolved as a whole is read like any
        // value, also when the peek reached it (collection getters, get_as).
        x if x.is_resolved() => Ok(Some(std::borrow::Cow::Owned(
            crate::resolver::resolved_kept(x).0,
        ))),
        _ => Err(not_resolved(path)),
    }
}

/// The marks of the value [`kept_probe`] found.
fn kept_marks(mut st: &[Kept], segs: &[String]) -> Marks {
    for seg in segs {
        match &st[0] {
            Kept::Obj { fields, .. } if fields.contains_key(seg) => st = &fields[seg],
            _ => return Marks::default(),
        }
    }
    crate::resolver::resolved_kept(&st[0]).1
}

fn lookup_in_map_by_segments<'a>(
    map: &'a IndexMap<String, HoconValue>,
    segments: &[String],
) -> Option<&'a HoconValue> {
    if segments.is_empty() {
        return None;
    }
    let key = &segments[0];
    let rest = &segments[1..];
    let value = map.get(key)?;
    if rest.is_empty() {
        Some(value)
    } else {
        match value {
            HoconValue::Object(inner) => lookup_in_map_by_segments(inner, rest),
            _ => None,
        }
    }
}

#[cfg(feature = "serde")]
impl Config {
    /// Deserialize this config into any type implementing [`serde::Deserialize`].
    ///
    /// Requires the `serde` feature. HOCON-aware coercion (e.g., string-to-number)
    /// is applied during deserialization.
    pub fn deserialize<T: ::serde::de::DeserializeOwned>(
        &self,
    ) -> Result<T, crate::serde::DeserializeError> {
        let value = HoconValue::Object(self.root.clone());
        crate::serde::from_value(&value)
    }

    /// Deserialize the value at `path` into any type implementing
    /// [`serde::Deserialize`].
    ///
    /// Unlike [`Config::get_config`] + [`Config::deserialize`] (object subtrees
    /// only), this accepts **any** node at `path` — object, array, or scalar —
    /// so e.g. `get_as::<Vec<T>>("servers")` deserializes a list directly.
    ///
    /// Requires the `serde` feature. HOCON-aware coercion is applied. Errors:
    /// missing path, an unresolved substitution at/under `path`
    /// (`ConfigError::is_not_resolved()` is then `true`), or a deserialization
    /// failure (type mismatch etc.).
    pub fn get_as<T: ::serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ConfigError> {
        let node = self
            .getter_node(path, "a value", false)?
            .ok_or_else(|| missing(path))?;
        let node = &*node;
        if value_contains_placeholder(node) {
            return Err(not_resolved(path));
        }
        crate::serde::from_value(node).map_err(|e| {
            // Re-render the lookup path in the same form as the decode path,
            // so a key such as `"servers[0]"` is not misread as an index.
            let prefix = split_config_path(path)
                .iter()
                .map(|k| crate::render_hocon::render_path_key(k))
                .collect::<Vec<_>>()
                .join(".");
            ConfigError {
                message: e.message,
                path: crate::serde::join_path(&prefix, &e.path),
            }
        })
    }
}

fn missing(path: &str) -> ConfigError {
    ConfigError {
        message: "key not found".to_string(),
        path: path.to_string(),
    }
}

/// The getters' wording for a unit value they cannot read:
/// `invalid duration at <path>: <raw>`. A number scalar that is not a byte
/// count has always been reported without the raw text.
fn unit_error(path: &str, raw: &str, e: UnitError) -> ConfigError {
    let message = match e {
        UnitError::ExpectedBytes => format!("{} at {}", e, path),
        _ => format!("{} at {}: {}", e, path, raw),
    };
    ConfigError {
        message,
        path: path.to_string(),
    }
}

fn type_mismatch(path: &str, expected: &str) -> ConfigError {
    ConfigError {
        message: format!("expected {}", expected),
        path: path.to_string(),
    }
}

fn not_resolved(path: &str) -> ConfigError {
    ConfigError {
        message: "value is not resolved (call Config::resolve() before accessing values)"
            .to_string(),
        path: path.to_string(),
    }
}

/// Whether `value` is, or transitively contains, an unresolved substitution
/// placeholder. Used by `get_as` to map such cases to `not_resolved` (so
/// `ConfigError::is_not_resolved()` holds) before attempting deserialization.
#[cfg(feature = "serde")]
fn value_contains_placeholder(value: &HoconValue) -> bool {
    match value {
        HoconValue::Placeholder(_) => true,
        HoconValue::Object(map) => map.values().any(value_contains_placeholder),
        HoconValue::Array(items) => items.iter().any(value_contains_placeholder),
        HoconValue::Scalar(_) => false,
    }
}

/// Keep only the keys the receiver defines (`shape`), at every level where its
/// value is an object, also inside a value kept unresolved (the getters read
/// through it).
fn keep_receiver_keys(
    resolved: &mut IndexMap<String, HoconValue>,
    shape: &crate::resolver::KeyShape,
) {
    resolved.retain(|k, v| match (shape.0.get(k), v) {
        (None, _) => false,
        (Some(Some(inner)), HoconValue::Object(fields)) => {
            keep_receiver_keys(fields, inner);
            true
        }
        (Some(Some(inner)), HoconValue::Placeholder(p)) => {
            keep_receiver_keys_in_kept(&mut p.kept, inner);
            true
        }
        _ => true,
    });
}

/// [`keep_receiver_keys`] in the objects of a kept stack.
fn keep_receiver_keys_in_kept(kept: &mut [Kept], shape: &crate::resolver::KeyShape) {
    for k in kept {
        if let Kept::Obj { fields, .. } = k {
            fields.retain(|k, st| match shape.0.get(k) {
                None => false,
                Some(inner) => {
                    if let Some(inner) = inner {
                        keep_receiver_keys_in_kept(st, inner);
                    }
                    true
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{HoconValue, ScalarValue};
    use indexmap::IndexMap;

    fn make_config(entries: Vec<(&str, HoconValue)>) -> Config {
        let mut map = IndexMap::new();
        for (k, v) in entries {
            map.insert(k.to_string(), v);
        }
        Config::new(map)
    }

    fn sv(s: &str) -> HoconValue {
        HoconValue::Scalar(ScalarValue::string(s.into()))
    }
    fn iv(n: i64) -> HoconValue {
        HoconValue::Scalar(ScalarValue::number(n.to_string()))
    }
    fn fv(n: f64) -> HoconValue {
        HoconValue::Scalar(ScalarValue::number(n.to_string()))
    }
    fn bv(b: bool) -> HoconValue {
        HoconValue::Scalar(ScalarValue::boolean(b))
    }

    #[test]
    fn get_returns_value_at_path() {
        let c = make_config(vec![("host", sv("localhost"))]);
        assert!(c.get("host").is_some());
    }

    #[test]
    fn get_returns_none_for_missing() {
        let c = make_config(vec![]);
        assert!(c.get("missing").is_none());
    }

    #[test]
    fn get_string_returns_string() {
        let c = make_config(vec![("host", sv("localhost"))]);
        assert_eq!(c.get_string("host").unwrap(), "localhost");
    }

    #[test]
    fn get_string_coerces_int() {
        let c = make_config(vec![("port", iv(8080))]);
        assert_eq!(c.get_string("port").unwrap(), "8080");
    }

    #[test]
    fn get_string_coerces_float() {
        let c = make_config(vec![("ratio", fv(2.72))]);
        // f64::to_string may produce "2.72" or similar; just check it parses back
        let s = c.get_string("ratio").unwrap();
        let v: f64 = s.parse().unwrap();
        assert!((v - 2.72).abs() < 1e-10);
    }

    #[test]
    fn get_string_coerces_bool() {
        let c = make_config(vec![("flag", bv(true))]);
        assert_eq!(c.get_string("flag").unwrap(), "true");
    }

    #[test]
    fn get_string_error_on_null() {
        // Spec L1252: null → any non-null type is an error.
        let c = make_config(vec![("v", HoconValue::Scalar(ScalarValue::null()))]);
        assert!(c.get_string("v").is_err());
    }

    #[test]
    fn get_string_error_on_object() {
        let mut inner = IndexMap::new();
        inner.insert("x".into(), iv(1));
        let c = make_config(vec![("obj", HoconValue::Object(inner))]);
        assert!(c.get_string("obj").is_err());
    }

    #[test]
    fn get_i64_returns_number() {
        let c = make_config(vec![("port", iv(8080))]);
        assert_eq!(c.get_i64("port").unwrap(), 8080);
    }

    #[test]
    fn get_i64_coerces_numeric_string() {
        let c = make_config(vec![("port", sv("9999"))]);
        assert_eq!(c.get_i64("port").unwrap(), 9999);
    }

    #[test]
    fn get_i64_error_on_non_numeric() {
        let c = make_config(vec![("host", sv("localhost"))]);
        assert!(c.get_i64("host").is_err());
    }

    #[test]
    fn get_i64_error_on_overflow() {
        // "1e20" parses as f64 but overflows i64 range
        let c = make_config(vec![("big", sv("1e20"))]);
        assert!(c.get_i64("big").is_err());
    }

    #[test]
    fn get_i64_error_on_i64_max_plus_one() {
        // 9223372036854775808 == i64::MAX + 1, parses as f64 but must not saturate
        let c = make_config(vec![("big", sv("9223372036854775808"))]);
        assert!(c.get_i64("big").is_err());
    }

    #[test]
    fn get_f64_returns_float() {
        let c = make_config(vec![("rate", fv(2.72))]);
        assert!((c.get_f64("rate").unwrap() - 2.72).abs() < f64::EPSILON);
    }

    #[test]
    fn get_f64_coerces_numeric_string() {
        let c = make_config(vec![("rate", sv("2.72"))]);
        assert!((c.get_f64("rate").unwrap() - 2.72).abs() < f64::EPSILON);
    }

    #[test]
    fn get_bool_returns_bool() {
        let c = make_config(vec![("debug", bv(true))]);
        assert!(c.get_bool("debug").unwrap());
    }

    #[test]
    fn get_bool_coerces_string_true() {
        let c = make_config(vec![("debug", sv("true"))]);
        assert!(c.get_bool("debug").unwrap());
    }

    #[test]
    fn get_bool_coerces_string_false() {
        let c = make_config(vec![("debug", sv("false"))]);
        assert!(!c.get_bool("debug").unwrap());
    }

    #[test]
    fn get_bool_coerces_yes_no_on_off() {
        let c1 = make_config(vec![("v", sv("yes"))]);
        assert!(c1.get_bool("v").unwrap());
        let c2 = make_config(vec![("v", sv("no"))]);
        assert!(!c2.get_bool("v").unwrap());
        let c3 = make_config(vec![("v", sv("on"))]);
        assert!(c3.get_bool("v").unwrap());
        let c4 = make_config(vec![("v", sv("off"))]);
        assert!(!c4.get_bool("v").unwrap());
    }

    #[test]
    fn get_bool_is_case_insensitive() {
        let c = make_config(vec![("v", sv("TRUE"))]);
        assert!(c.get_bool("v").unwrap());
        let c2 = make_config(vec![("v", sv("Off"))]);
        assert!(!c2.get_bool("v").unwrap());
    }

    #[test]
    fn get_bool_error_on_non_boolean() {
        let c = make_config(vec![("v", sv("maybe"))]);
        assert!(c.get_bool("v").is_err());
    }

    #[test]
    fn has_returns_true_for_existing() {
        let c = make_config(vec![("host", sv("localhost"))]);
        assert!(c.has("host"));
    }

    #[test]
    fn has_returns_false_for_missing() {
        let c = make_config(vec![]);
        assert!(!c.has("missing"));
    }

    #[test]
    fn keys_returns_in_order() {
        let c = make_config(vec![("b", iv(2)), ("a", iv(1))]);
        assert_eq!(c.keys(), vec!["b", "a"]);
    }

    #[test]
    fn get_nested_dot_path() {
        let mut inner = IndexMap::new();
        inner.insert("host".into(), sv("localhost"));
        let c = make_config(vec![("server", HoconValue::Object(inner))]);
        assert_eq!(c.get_string("server.host").unwrap(), "localhost");
    }

    #[test]
    fn get_config_returns_sub_config() {
        let mut inner = IndexMap::new();
        inner.insert("host".into(), sv("localhost"));
        let c = make_config(vec![("server", HoconValue::Object(inner))]);
        let sub = c.get_config("server").unwrap();
        assert_eq!(sub.get_string("host").unwrap(), "localhost");
    }

    #[test]
    fn get_list_returns_array() {
        let items = vec![iv(1), iv(2), iv(3)];
        let c = make_config(vec![("list", HoconValue::Array(items))]);
        let list = c.get_list("list").unwrap();
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn with_fallback_receiver_wins() {
        let c1 = make_config(vec![("host", sv("prod"))]);
        let c2 = make_config(vec![("host", sv("dev")), ("port", iv(8080))]);
        let merged = c1.with_fallback(&c2);
        assert_eq!(merged.get_string("host").unwrap(), "prod");
        assert_eq!(merged.get_i64("port").unwrap(), 8080);
    }

    #[test]
    fn option_variants_return_none_on_missing() {
        let c = make_config(vec![]);
        assert!(c.get_string_option("x").is_none());
        assert!(c.get_i64_option("x").is_none());
        assert!(c.get_f64_option("x").is_none());
        assert!(c.get_bool_option("x").is_none());
    }

    #[test]
    fn get_duration_nanoseconds() {
        let c = make_config(vec![("t", sv("100 ns"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_nanos(100)
        );
    }

    #[test]
    fn get_duration_milliseconds() {
        let c = make_config(vec![("t", sv("500 ms"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_millis(500)
        );
    }

    #[test]
    fn get_duration_seconds() {
        let c = make_config(vec![("t", sv("30 seconds"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(30)
        );
    }

    #[test]
    fn get_duration_minutes() {
        let c = make_config(vec![("t", sv("5 m"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(300)
        );
    }

    #[test]
    fn get_duration_hours() {
        let c = make_config(vec![("t", sv("2 hours"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(7200)
        );
    }

    #[test]
    fn get_duration_days() {
        let c = make_config(vec![("t", sv("1 d"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(86400)
        );
    }

    #[test]
    fn get_duration_fractional() {
        let c = make_config(vec![("t", sv("1.5 hours"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(5400)
        );
    }

    #[test]
    fn get_duration_no_space() {
        let c = make_config(vec![("t", sv("100ms"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_millis(100)
        );
    }

    #[test]
    fn get_duration_singular_unit() {
        let c = make_config(vec![("t", sv("1 second"))]);
        assert_eq!(
            c.get_duration("t").unwrap(),
            std::time::Duration::from_secs(1)
        );
    }

    #[test]
    fn get_duration_error_invalid_unit() {
        let c = make_config(vec![("t", sv("100 foos"))]);
        assert!(c.get_duration("t").is_err());
    }

    #[test]
    fn get_duration_option_missing() {
        let c = make_config(vec![]);
        assert!(c.get_duration_option("t").is_none());
    }

    #[test]
    fn get_bytes_plain() {
        let c = make_config(vec![("s", sv("100 B"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 100);
    }

    #[test]
    fn get_bytes_kilobytes() {
        let c = make_config(vec![("s", sv("10 kB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 10_000);
    }

    #[test]
    fn get_bytes_kibibytes() {
        let c = make_config(vec![("s", sv("1 KiB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1_024);
    }

    #[test]
    fn get_bytes_megabytes() {
        let c = make_config(vec![("s", sv("5 MB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 5_000_000);
    }

    #[test]
    fn get_bytes_mebibytes() {
        let c = make_config(vec![("s", sv("1 MiB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1_048_576);
    }

    #[test]
    fn get_bytes_gigabytes() {
        let c = make_config(vec![("s", sv("2 GB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 2_000_000_000);
    }

    #[test]
    fn get_bytes_gibibytes() {
        let c = make_config(vec![("s", sv("1 GiB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1_073_741_824);
    }

    #[test]
    fn get_bytes_terabytes() {
        let c = make_config(vec![("s", sv("1 TB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1_000_000_000_000);
    }

    #[test]
    fn get_bytes_tebibytes() {
        let c = make_config(vec![("s", sv("1 TiB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1_099_511_627_776);
    }

    #[test]
    fn get_bytes_no_space() {
        let c = make_config(vec![("s", sv("512MB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 512_000_000);
    }

    #[test]
    fn get_bytes_long_unit() {
        let c = make_config(vec![("s", sv("2 megabytes"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 2_000_000);
    }

    #[test]
    fn get_bytes_error_invalid_unit() {
        let c = make_config(vec![("s", sv("100 XB"))]);
        assert!(c.get_bytes("s").is_err());
    }

    #[test]
    fn get_bytes_option_missing() {
        let c = make_config(vec![]);
        assert!(c.get_bytes_option("s").is_none());
    }

    #[test]
    fn get_bytes_fractional_rounds() {
        // 1.5 KiB = 1536 bytes exactly; rounding should not change it
        let c = make_config(vec![("s", sv("1.5 KiB"))]);
        assert_eq!(c.get_bytes("s").unwrap(), 1536);
    }

    #[test]
    fn unit_error_getter_wording() {
        let c = make_config(vec![
            ("a", sv("5 parsecs")),
            ("b", HoconValue::Scalar(ScalarValue::number("1 kB".into()))),
        ]);
        assert_eq!(
            c.get_duration("a").unwrap_err().message,
            "invalid duration at a: 5 parsecs"
        );
        assert_eq!(
            c.get_bytes("b").unwrap_err().message,
            "expected byte size at b"
        );
    }

    #[test]
    fn get_duration_number_at_2_pow_64_seconds_errors() {
        use std::collections::HashMap;
        // 2^64 s in milliseconds: previously panicked in Duration::from_secs_f64.
        let cfg = crate::parse_with_env("d = 18446744073709551616000", &HashMap::new()).unwrap();
        let err = cfg.get_duration("d").unwrap_err();
        assert_eq!(
            err.message,
            "duration too large at d: 18446744073709551616000"
        );
    }

    #[test]
    fn get_duration_number_just_below_2_pow_64_seconds_succeeds() {
        use std::collections::HashMap;
        // 2^64 − 2048 s (the f64 just below 2^64) still converts.
        let cfg = crate::parse_with_env("d = 18446744073709549568000", &HashMap::new()).unwrap();
        assert_eq!(
            cfg.get_duration("d").unwrap(),
            std::time::Duration::from_secs(18_446_744_073_709_549_568)
        );
    }

    #[test]
    fn get_bytes_negative_accessor_rejects() {
        use std::collections::HashMap;
        let cfg = crate::parse_with_env(r#"b = "-1""#, &HashMap::new()).unwrap();
        assert!(
            cfg.get_bytes("b").is_err(),
            "ub04: negative byte size must error at accessor (string path)"
        );
    }
    #[test]
    fn get_bytes_negative_bare_number_rejects() {
        use std::collections::HashMap;
        // b = -1 (unquoted number scalar) — previously bypassed the guard and returned Ok(-1).
        let cfg = crate::parse_with_env(r#"b = -1"#, &HashMap::new()).unwrap();
        assert!(
            cfg.get_bytes("b").is_err(),
            "ub04-bare: bare numeric -1 must error at accessor (both paths must hit guard)"
        );
    }
    #[test]
    fn get_bytes_option_negative_bare_number_is_none() {
        use std::collections::HashMap;
        let cfg = crate::parse_with_env(r#"b = -1"#, &HashMap::new()).unwrap();
        assert!(
            cfg.get_bytes_option("b").is_none(),
            "ub04-bare-option: get_bytes_option must return None for bare numeric -1"
        );
    }

    #[test]
    fn split_config_path_consecutive_dots_preserve_empty() {
        let segs = split_config_path("a..b");
        assert_eq!(segs, vec!["a", "", "b"]);
    }

    #[test]
    fn split_config_path_trailing_dot_empty_segment() {
        let segs = split_config_path("a.b.");
        assert_eq!(segs, vec!["a", "b", ""]);
    }

    #[test]
    fn split_config_path_quoted_escape() {
        // "a\"b" as a path key should produce the key: a"b
        let segs = split_config_path(r#""a\"b""#);
        assert_eq!(segs, vec!["a\"b"]);
    }

    #[test]
    fn split_config_path_quoted_with_dot() {
        let segs = split_config_path(r#"server."web.api".port"#);
        assert_eq!(segs, vec!["server", "web.api", "port"]);
    }
}
