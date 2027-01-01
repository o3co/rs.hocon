//! The resolver: phase 1 builds a document's tree (includes expanded, every
//! assignment kept), phase 2 resolves it. The resolution model itself
//! (xx.hocon `docs/resolution-model.md`) lives in [`window`], behind these
//! functions.

pub(crate) mod include_loader;
pub mod types;
mod window;

use crate::error::{HoconError, ParseError};
use crate::parser::AstNode;
use crate::value::{HoconValue, Kept};
use indexmap::IndexMap;

pub use types::InternalResolveOptions;
pub(crate) use window::KeyShape;
pub use window::Marks;

// ---- Public entry points ----

/// A parsed document not resolved yet: every assignment of every key, kept
/// (xx.hocon resolution-model §2). Not part of the stable API.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct Tree(pub(crate) window::Tree);

/// The root object of a resolve result: its fields, and what the public
/// values cannot show of them. Not part of the stable API.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    pub fields: IndexMap<String, HoconValue>,
    pub(crate) marks: Marks,
}

impl From<(IndexMap<String, HoconValue>, Marks)> for Resolved {
    fn from((fields, marks): (IndexMap<String, HoconValue>, Marks)) -> Self {
        Resolved { fields, marks }
    }
}

/// Parse-and-resolve: phase 1 and phase 2 at once.
pub fn resolve(ast: AstNode, opts: &InternalResolveOptions) -> Result<Resolved, HoconError> {
    let tree = build_tree(ast, opts)?;
    resolve_tree(&tree, opts)
}

/// Phase 1: the document tree (includes expanded, nothing resolved).
pub fn build_tree(ast: AstNode, opts: &InternalResolveOptions) -> Result<Tree, HoconError> {
    if !matches!(ast, AstNode::Object { .. }) {
        return Err(HoconError::Parse(ParseError {
            message: "root must be an object".into(),
            line: 1,
            col: 1,
        }));
    }
    window::build(ast, opts).map(Tree)
}

/// Phase 2: resolve a tree. Under `allow_unresolved`, a value kept unresolved
/// is a placeholder.
pub fn resolve_tree(tree: &Tree, opts: &InternalResolveOptions) -> Result<Resolved, HoconError> {
    window::resolve(&tree.0, &[&tree.0], opts).map(Resolved::from)
}

/// `resolve_with`: `receiver` on top of `source`, resolved together. Returns
/// the merged tree too. The marks are the merged tree's: see
/// [`marks_of_receiver`].
pub(crate) fn resolve_trees_with(
    receiver: &Tree,
    source: &Tree,
    opts: &InternalResolveOptions,
) -> Result<(Resolved, Tree), HoconError> {
    let merged = Tree(window::over_source(&receiver.0, &source.0));
    let (fields, marks) = window::resolve(&merged.0, &[&receiver.0, &source.0], opts)?;
    Ok((Resolved { fields, marks }, merged))
}

/// The marks of a result whose tree also held a `resolve_with` source's
/// values: `receiver` is that tree without them.
pub(crate) fn marks_of_receiver(marks: &Marks, receiver: &Tree) -> Marks {
    window::marks_of_receiver(marks, &receiver.0)
}

/// Whether the tree, as the getters see it before resolving, holds a value
/// that is not resolved.
pub fn contains_placeholders(tree: &Tree) -> bool {
    contains_placeholders_in_hocon_map(&pending_view(tree).fields)
}

/// §8.3 `withFallback` on two trees.
pub(crate) fn with_fallback_tree(receiver: &Tree, fallback: &Tree) -> Tree {
    Tree(window::with_fallback(&receiver.0, &fallback.0))
}

/// A resolved object's values, with their marks, as a tree.
pub(crate) fn tree_from_values(m: &IndexMap<String, HoconValue>, marks: &Marks) -> Tree {
    Tree(window::tree_from_values(m, marks))
}

/// A kept value that is resolved as a whole as a public value, and its marks.
pub(crate) fn resolved_kept(k: &Kept) -> (HoconValue, Marks) {
    window::resolved_kept(k)
}

/// The keys `tree` defines: what `resolve_with` keeps of a result.
pub(crate) fn key_shape(tree: &Tree) -> KeyShape {
    window::key_shape(&tree.0)
}

/// A tree as public values, each value not resolved yet a placeholder.
pub(crate) fn pending_view(tree: &Tree) -> Resolved {
    window::pending_view(&tree.0).into()
}

/// Test support: the kept form (the model corpora's encoding, JSON text) and
/// written-out weight of `tree` resolved under `opts`.
#[cfg(feature = "test-support")]
pub(crate) fn kept_for_test(
    tree: &Tree,
    opts: &InternalResolveOptions,
) -> Result<(String, i64), HoconError> {
    window::kept_for_test(&tree.0, opts)
}

/// Walk a `HoconValue` map and return `true` if any value is a placeholder.
pub(crate) fn contains_placeholders_in_hocon_map(
    map: &indexmap::IndexMap<String, crate::value::HoconValue>,
) -> bool {
    map.values().any(hocon_value_has_placeholder)
}

fn hocon_value_has_placeholder(v: &crate::value::HoconValue) -> bool {
    use crate::value::HoconValue;
    match v {
        HoconValue::Placeholder(_) => true,
        HoconValue::Object(inner) => contains_placeholders_in_hocon_map(inner),
        HoconValue::Array(items) => items.iter().any(hocon_value_has_placeholder),
        HoconValue::Scalar(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse_tokens;
    use crate::value::{HoconValue, ScalarValue};
    use indexmap::IndexMap;
    use std::collections::HashMap;

    fn resolve_str(input: &str) -> HoconValue {
        resolve_str_with_env(input, &HashMap::new())
    }

    fn resolve_str_with_env(input: &str, env: &HashMap<String, String>) -> HoconValue {
        let tokens = tokenize(input).unwrap();
        let ast = parse_tokens(&tokens).unwrap();
        let root = resolve(ast, &InternalResolveOptions::new(env.clone())).unwrap();
        HoconValue::Object(root.fields)
    }

    fn obj(v: &HoconValue) -> &IndexMap<String, HoconValue> {
        match v {
            HoconValue::Object(m) => m,
            _ => panic!("expected object"),
        }
    }

    #[test]
    fn resolves_simple_string() {
        let v = resolve_str("host = \"localhost\"");
        assert_eq!(
            obj(&v).get("host"),
            Some(&HoconValue::Scalar(ScalarValue::string("localhost".into())))
        );
    }

    #[test]
    fn resolves_number() {
        let v = resolve_str("port = 8080");
        assert_eq!(
            obj(&v).get("port"),
            Some(&HoconValue::Scalar(ScalarValue::number("8080".into())))
        );
    }

    #[test]
    fn resolves_nested_objects() {
        let v = resolve_str("server { host = \"localhost\" }");
        assert!(matches!(obj(&v).get("server"), Some(HoconValue::Object(_))));
    }

    #[test]
    fn merges_duplicate_object_keys() {
        let v = resolve_str("server { host = \"a\" }\nserver { port = 8080 }");
        if let Some(HoconValue::Object(server)) = obj(&v).get("server") {
            assert!(server.contains_key("host"));
            assert!(server.contains_key("port"));
        } else {
            panic!("expected server object");
        }
    }

    #[test]
    fn last_value_wins_for_scalars() {
        let v = resolve_str("x = 1\nx = 2");
        assert_eq!(
            obj(&v).get("x"),
            Some(&HoconValue::Scalar(ScalarValue::number("2".into())))
        );
    }

    #[test]
    fn resolves_arrays() {
        let v = resolve_str("list = [1, 2, 3]");
        if let Some(HoconValue::Array(items)) = obj(&v).get("list") {
            assert_eq!(items.len(), 3);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn handles_plus_equals_on_existing_array() {
        let v = resolve_str("list = [1, 2]\nlist += 3");
        if let Some(HoconValue::Array(items)) = obj(&v).get("list") {
            assert_eq!(items.len(), 3);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn handles_plus_equals_on_missing_key() {
        let v = resolve_str("list += 1");
        if let Some(HoconValue::Array(items)) = obj(&v).get("list") {
            assert_eq!(items.len(), 1);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn preserves_key_order() {
        let v = resolve_str("c = 3\na = 1\nb = 2");
        let keys: Vec<&String> = obj(&v).keys().collect();
        assert_eq!(keys, vec!["c", "a", "b"]);
    }

    #[test]
    fn resolves_substitution() {
        let v = resolve_str("host = \"localhost\"\nurl = ${host}");
        assert_eq!(
            obj(&v).get("url"),
            Some(&HoconValue::Scalar(ScalarValue::string("localhost".into())))
        );
    }

    #[test]
    fn resolves_nested_path_substitution() {
        let v = resolve_str("server { host = \"x\" }\nhost = ${server.host}");
        assert_eq!(
            obj(&v).get("host"),
            Some(&HoconValue::Scalar(ScalarValue::string("x".into())))
        );
    }

    #[test]
    fn resolves_optional_substitution_exists() {
        let v = resolve_str("a = 1\nb = ${?a}");
        assert_eq!(
            obj(&v).get("b"),
            Some(&HoconValue::Scalar(ScalarValue::number("1".into())))
        );
    }

    #[test]
    fn drops_field_for_optional_missing() {
        let v = resolve_str("b = ${?missing}");
        assert_eq!(obj(&v).get("b"), None);
    }

    #[test]
    fn falls_back_to_prior_value() {
        let v = resolve_str("port = 50051\nport = ${?GRPC_PORT}");
        assert_eq!(
            obj(&v).get("port"),
            Some(&HoconValue::Scalar(ScalarValue::number("50051".into())))
        );
    }

    #[test]
    fn uses_env_var_when_present() {
        let mut env = HashMap::new();
        env.insert("GRPC_PORT".into(), "9090".into());
        let v = resolve_str_with_env("port = 50051\nport = ${?GRPC_PORT}", &env);
        assert_eq!(
            obj(&v).get("port"),
            Some(&HoconValue::Scalar(ScalarValue::string("9090".into())))
        );
    }

    #[test]
    fn throws_on_unresolved_mandatory() {
        let tokens = tokenize("b = ${missing}").unwrap();
        let ast = parse_tokens(&tokens).unwrap();
        assert!(resolve(ast, &InternalResolveOptions::new(HashMap::new())).is_err());
    }

    #[test]
    fn resolves_env_var_fallback() {
        let mut env = HashMap::new();
        env.insert("MY_VAR".into(), "hello".into());
        let v = resolve_str_with_env("b = ${MY_VAR}", &env);
        assert_eq!(
            obj(&v).get("b"),
            Some(&HoconValue::Scalar(ScalarValue::string("hello".into())))
        );
    }

    #[test]
    fn resolves_self_referential_substitution() {
        let v = resolve_str("path = \"/usr\"\npath = ${path}\":/extra\"");
        if let Some(HoconValue::Scalar(sv)) = obj(&v).get("path") {
            assert!(sv.raw.contains("/usr"));
        } else {
            panic!("expected string");
        }
    }

    #[test]
    fn resolves_last_assignment_wins_for_substitution() {
        // b=${x} then b=${y} — ${b} should resolve to y's value (5), not x's ({q:10})
        let v = resolve_str("x={q:10}\ny=5\nb=${x}\nb=${y}");
        assert_eq!(
            obj(&v).get("b"),
            Some(&HoconValue::Scalar(ScalarValue::number("5".into())))
        );
    }

    #[test]
    fn resolves_string_concat_with_substitution() {
        let v = resolve_str("host = \"localhost\"\nurl = \"http://\"${host}");
        assert_eq!(
            obj(&v).get("url"),
            Some(&HoconValue::Scalar(ScalarValue::string(
                "http://localhost".into()
            )))
        );
    }

    #[test]
    fn throws_on_circular_substitution() {
        let tokens = tokenize("a = ${b}\nb = ${a}").unwrap();
        let ast = parse_tokens(&tokens).unwrap();
        assert!(resolve(ast, &InternalResolveOptions::new(HashMap::new())).is_err());
    }

    #[test]
    fn resolves_forward_reference() {
        let v = resolve_str("url = ${host}\nhost = \"localhost\"");
        assert_eq!(
            obj(&v).get("url"),
            Some(&HoconValue::Scalar(ScalarValue::string("localhost".into())))
        );
    }

    #[test]
    fn delayed_merge_object_with_substitution() {
        // a=${x} then a={c:3} should deep merge: {q:10, c:3}
        let v = resolve_str("x={q:10}\na=${x}\na={c:3}");
        let a = obj(&v).get("a").cloned().unwrap();
        match a {
            HoconValue::Object(map) => {
                assert_eq!(
                    map.get("c"),
                    Some(&HoconValue::Scalar(ScalarValue::number("3".into())))
                );
                assert_eq!(
                    map.get("q"),
                    Some(&HoconValue::Scalar(ScalarValue::number("10".into())))
                );
            }
            other => panic!("expected object, got {:?}", other),
        }
    }
}
