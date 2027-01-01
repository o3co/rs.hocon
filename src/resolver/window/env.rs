//! The environment lookup of §7.2 step 3.

use std::collections::HashMap;

pub(crate) enum EnvValue {
    String(String),
    List(Vec<String>),
}

/// What `env` holds for a substitution: its full path, then, if it was
/// written in an included file (`prefix_len`), its path as written there.
/// With a `[]` suffix (S13c), NAME_0, NAME_1, … as a list; the first name
/// whose _0 is set wins entirely.
pub(crate) fn lookup(
    env: &HashMap<String, String>,
    path: &[String],
    prefix_len: usize,
    list_suffix: bool,
) -> Option<EnvValue> {
    let mut names = vec![path.join(".")];
    if prefix_len > 0 {
        names.push(path[prefix_len..].join("."));
    }
    if !list_suffix {
        let value = names.iter().find_map(|n| env.get(n))?;
        return Some(EnvValue::String(value.clone()));
    }
    let base = names.iter().find(|n| env.contains_key(&format!("{n}_0")))?;
    let items = (0..).map_while(|i| env.get(&format!("{base}_{i}")).cloned());
    Some(EnvValue::List(items.collect()))
}
