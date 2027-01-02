//! What can go wrong inside the window module, in its own words. The public
//! error types (`HoconError` and its parts) are built from these in one
//! place, [`Error::into_hocon`], at the module's boundary.

use crate::depth::MAX_VALUE_DEPTH;
use crate::error::{HoconError, NotResolvedError, ParseError, ResolveError, ResolveErrorKind};

/// An error of the window module. `key` is a path as one dotted key
/// ([`super::key::path_key`]); `at` is a (line, column) position.
#[derive(Debug)]
pub(crate) enum Error {
    /// A re-entry no member of the cycle caught (§6.3): the closing
    /// substitution `${key}`.
    Cycle { key: String, at: (usize, usize) },
    /// A required `${key}` with nothing found anywhere (§7.2 step 4), or a
    /// found target that resolved to nothing; `detail` is an addition to the
    /// message (empty for none).
    Undefined {
        key: String,
        detail: String,
        at: (usize, usize),
    },
    /// A value kept unresolved (§8.2) may hold or hide `path`, the full
    /// requested path (J7), or an unresolved merge with an object on top is
    /// next to a list in the concatenation at `path`.
    NotResolved { path: String },
    /// Two pieces of a concatenation that do not join (§1.3 rule 4).
    ConcatType {
        left: &'static str,
        right: &'static str,
        at: (usize, usize),
    },
    /// The value of `${key}` nests more levels than [`MAX_VALUE_DEPTH`].
    ValueTooDeep { key: String, at: (usize, usize) },
    /// A limit after a cycle break was passed (§10.3); `detail` names the
    /// limit and where, `key` is that substitution's or field's path.
    Limit {
        detail: String,
        key: String,
        at: (usize, usize),
    },
    /// The value is too large (§10.4); `detail` names the limit, `key` the
    /// field it was passed at, empty for the whole result.
    TooLarge {
        detail: String,
        key: String,
        at: (usize, usize),
    },
    /// `+=` inside a list value (§2.3).
    AppendInList { at: (usize, usize) },
    /// An include with substitutions inside a list value (§2.3).
    IncludeInList { at: (usize, usize) },
    /// The document's root is not an object.
    RootNotObject,
    /// An include where a value is expected (the parser never makes one).
    IncludeAsValue { at: (usize, usize) },
    /// An error of a collaborator outside the module (the include loader,
    /// the parser of an included file), passed on as it is.
    Outside(HoconError),
}

impl From<ResolveError> for Error {
    /// The include loader's errors.
    fn from(e: ResolveError) -> Error {
        Error::Outside(HoconError::Resolve(e))
    }
}

fn resolve_error(message: String, path: String, at: (usize, usize)) -> HoconError {
    HoconError::Resolve(ResolveError {
        kind: ResolveErrorKind::Other,
        message,
        path,
        line: at.0,
        col: at.1,
    })
}

impl Error {
    /// The public error.
    pub(crate) fn into_hocon(self) -> HoconError {
        match self {
            Error::Cycle { key, at } => resolve_error(
                format!("circular substitution: ${{{key}}} is part of a cycle"),
                key,
                at,
            ),
            Error::Undefined { key, detail, at } => {
                let mut message = format!("could not resolve substitution: ${{{key}}}");
                if !detail.is_empty() {
                    message.push(' ');
                    message.push_str(&detail);
                }
                resolve_error(message, key, at)
            }
            Error::NotResolved { path } => HoconError::NotResolved(NotResolvedError { path }),
            Error::ConcatType { left, right, at } => HoconError::Resolve(
                ResolveError::concat_type_mismatch(left, right, at.0, at.1),
            ),
            Error::ValueTooDeep { key, at } => resolve_error(
                format!(
                    "resolved value nested too deeply: more than {MAX_VALUE_DEPTH} levels of objects and lists"
                ),
                key,
                at,
            ),
            Error::Limit { detail, key, at } => HoconError::Resolve(ResolveError {
                kind: ResolveErrorKind::ResolutionLimit,
                // The start is pinned by §10.3.
                message: format!("resolution limit exceeded after a cycle break: {detail}"),
                path: key,
                line: at.0,
                col: at.1,
            }),
            Error::TooLarge { detail, key, at } => HoconError::Resolve(ResolveError {
                kind: ResolveErrorKind::ResolutionLimit,
                // The start is pinned by §10.4.
                message: format!("resolved value too large: {detail}"),
                path: key,
                line: at.0,
                col: at.1,
            }),
            Error::AppendInList { at } => HoconError::Parse(ParseError {
                message: "'+=' is not supported inside a list value (Lightbend: += does not \
                          work nested inside a list)"
                    .into(),
                line: at.0,
                col: at.1,
            }),
            Error::IncludeInList { at } => HoconError::Parse(ParseError {
                message: "an include with substitutions is not supported inside a list value"
                    .into(),
                line: at.0,
                col: at.1,
            }),
            Error::RootNotObject => {
                resolve_error("root AST must be an object".into(), String::new(), (0, 0))
            }
            Error::IncludeAsValue { at } => resolve_error(
                "internal: an include is not a value".into(),
                String::new(),
                at,
            ),
            Error::Outside(e) => e,
        }
    }
}
