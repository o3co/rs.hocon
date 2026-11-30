//! The resolver: phase 1 builds a document's tree (includes expanded, every
//! assignment kept), phase 2 resolves it. The resolution model itself
//! (xx.hocon `docs/resolution-model.md`) lives in [`window`], behind these
//! functions.

// The resolver before the window port: no longer called, removed by the
// last commit of the port.
#[allow(dead_code)]
mod fold_self_ref;
pub(crate) mod include_loader;
#[allow(dead_code)]
mod structure_builder;
#[allow(dead_code)]
mod substitution_resolver;
pub mod types;
#[allow(dead_code)]
mod utils;
mod window;

use crate::error::{HoconError, ParseError};
use crate::parser::AstNode;
use crate::value::HoconValue;
use indexmap::IndexMap;

pub use types::ResolverValue;
pub use types::{InternalResolveOptions, ResObj};

// ---- Public entry points ----

/// A parsed document not resolved yet: every assignment of every key, kept
/// (xx.hocon resolution-model §2). Not part of the stable API.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct Tree(pub(crate) window::Tree);

/// Parse-and-resolve: phase 1 and phase 2 at once.
pub fn resolve(ast: AstNode, opts: &InternalResolveOptions) -> Result<HoconValue, HoconError> {
    let tree = build_tree(ast, opts)?;
    Ok(HoconValue::Object(resolve_tree(&tree, opts)?))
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

/// Phase 2: resolve a tree; the root object's fields. Under
/// `allow_unresolved`, a value kept unresolved is a placeholder.
pub fn resolve_tree(
    tree: &Tree,
    opts: &InternalResolveOptions,
) -> Result<IndexMap<String, HoconValue>, HoconError> {
    window::resolve(&tree.0, opts)
}

/// Whether the tree, as the getters see it before resolving, holds a value
/// that is not resolved.
pub fn contains_placeholders(tree: &Tree) -> bool {
    contains_placeholders_in_hocon_map(&pending_view(tree))
}

/// §8.3 `withFallback` on two trees.
pub(crate) fn with_fallback_tree(receiver: &Tree, fallback: &Tree) -> Tree {
    Tree(window::with_fallback(&receiver.0, &fallback.0))
}

/// A resolved object's values as a tree.
pub(crate) fn tree_from_values(m: &IndexMap<String, HoconValue>) -> Tree {
    Tree(window::tree_from_values(m))
}

/// A tree as public values, each value not resolved yet a placeholder.
pub(crate) fn pending_view(tree: &Tree) -> IndexMap<String, HoconValue> {
    window::pending_view(&tree.0)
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

/// Binary merge primitive for E12 WithFallback on unresolved trees.
/// Receiver's keys win; on non-Obj collision, fallback's value is stored as
/// `prior_values[key]` for cross-layer self-reference lookback in phase 2.
/// Both-Obj collisions recurse (deep merge). Fallback-only keys are included.
///
/// The caller (Config::with_fallback in T8) is responsible for the
/// composition-barrier semantic (HOCON.md L1485): once a non-object value
/// has won at a path across WithFallback chain iterations, subsequent
/// fallback objects at that path must not contribute. merge_unresolved
/// itself is a binary primitive and does not track barriers across calls.
pub fn merge_unresolved(receiver: ResObj, fallback: ResObj) -> ResObj {
    use types::ResolverValue;
    // Seed result with fallback (so fallback-only keys exist).
    let mut result = fallback;
    // Extract receiver fields and priors.
    let mut recv_fields = receiver.fields;
    let mut recv_priors = receiver.prior_values;

    // Apply receiver: receiver keys win.
    for (k, rv) in recv_fields.drain(..) {
        if let Some(existing) = result.fields.get(&k) {
            // Both Obj → recurse, UNLESS there is a composition barrier.
            // Composition barrier (HOCON.md L1485): if receiver's prior_values[k]
            // is a non-Obj value, a scalar has already won at this path in the
            // receiver-side chain. Subsequent fallback objects MUST NOT be merged —
            // treat the collision as non-Obj (receiver object wins; fallback object
            // is discarded into prior rather than merged).
            let has_barrier = recv_priors
                .get(&k)
                .map(|p| !matches!(p, ResolverValue::Obj(_)))
                .unwrap_or(false);

            if let (ResolverValue::Obj(_), ResolverValue::Obj(_)) = (&rv, existing) {
                if !has_barrier {
                    let rec_obj = match rv {
                        ResolverValue::Obj(o) => o,
                        _ => unreachable!(),
                    };
                    let fb_obj = match result.fields.shift_remove(&k).unwrap() {
                        ResolverValue::Obj(o) => o,
                        _ => unreachable!(),
                    };
                    result.fields.insert(
                        k.clone(),
                        ResolverValue::Obj(merge_unresolved(rec_obj, fb_obj)),
                    );
                    // Carry receiver's own prior for this key if it had one.
                    if let Some(rp) = recv_priors.shift_remove(&k) {
                        result.prior_values.insert(k, rp);
                    }
                    continue;
                }
                // Barrier: both are Obj, but receiver's prior is non-Obj.
                // Receiver's Obj wins; fallback Obj is NOT merged.
                let prior = result.fields.insert(k.clone(), rv).unwrap();
                save_fallback_prior(&mut result, &k, prior);
            } else {
                // Non-obj collision: receiver wins; capture existing (fallback's value) as prior.
                let prior = result.fields.insert(k.clone(), rv).unwrap(); // replace, get old
                                                                          // prior = the fallback value we just displaced
                save_fallback_prior(&mut result, &k, prior);
            }
        } else {
            result.fields.insert(k.clone(), rv);
        }
        // Carry receiver's own prior for this key (receiver history wins).
        if let Some(rp) = recv_priors.shift_remove(&k) {
            result.prior_values.insert(k, rp);
        }
    }
    result
}

/// Record a displaced fallback value as `result.prior_values[k]` (or_insert
/// semantics — only when no prior is already recorded), folded self-ref-free
/// first. go.hocon#134: after the `+=` desugar a fallback's `+=` value is a
/// `${?k} [...]` self-ref concat; recording it raw makes the receiver's `${?k}`
/// follow a prior that still contains `${?k}`, so the chain never bottoms out
/// (the fallback's element is dropped — `items += "r"`.with_fallback(`items +=
/// "f"`) yields `["r"]` instead of `["f","r"]`; ts.hocon stack-overflows on the
/// same input). Folding to a knownAbsent bottom (no old prior) makes the fallback
/// resolve to its own base so the receiver accumulates onto it. Mirrors the fold
/// discipline `deep_merge_res_obj_into` already applies on the include path.
fn save_fallback_prior(result: &mut types::ResObj, k: &str, prior: types::ResolverValue) {
    if result.prior_values.contains_key(k) {
        return;
    }
    if let Some(folded) = fold_self_ref::fold_or_skip_prior(&prior, k, None) {
        result.prior_values.insert(k.to_string(), folded);
    }
}

/// Returns true if `obj` or any nested ResObj contains prior_values entries.
/// Used by `Config::new_from_res_obj` to determine whether to keep the
/// unresolved_tree for composition-barrier tracking across future with_fallback calls.
#[allow(dead_code)]
pub(crate) fn res_obj_has_priors(obj: &ResObj) -> bool {
    if !obj.prior_values.is_empty() {
        return true;
    }
    obj.fields.values().any(|v| match v {
        types::ResolverValue::Obj(inner) => res_obj_has_priors(inner),
        _ => false,
    })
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
        resolve(ast, &InternalResolveOptions::new(env.clone())).unwrap()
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
        let v = resolve_str("path = \"/usr\"\npath = ${path}:/extra");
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
