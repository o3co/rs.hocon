//! A path as one dotted key, the way errors and `${…}` names print it.

use crate::lexer::is_hocon_whitespace;

/// `a.b.c`, a segment that needs it quoted (`a."b.c"`).
pub(crate) fn path_key<S: AsRef<str>>(path: &[S]) -> String {
    path.iter()
        .map(|s| {
            let s = s.as_ref();
            if s.is_empty()
                || s.contains('.')
                || s.contains('"')
                || s.contains('\\')
                || s.contains(is_hocon_whitespace)
                || s.contains('[')
                || s.contains(']')
            {
                format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                s.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}
