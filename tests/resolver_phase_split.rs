// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

use hocon::resolver::{build_tree, contains_placeholders, resolve_tree, InternalResolveOptions};
use hocon::{lexer::tokenize, parser::parse_tokens};
use std::collections::HashMap;

fn base_opts() -> InternalResolveOptions {
    InternalResolveOptions::new(HashMap::new())
}

#[test]
fn build_tree_leaves_substitution_placeholders() {
    let tokens = tokenize("a = ${b}\nb = 1").unwrap();
    let ast = parse_tokens(&tokens).unwrap();
    let tree = build_tree(ast, &base_opts()).unwrap();
    assert!(
        contains_placeholders(&tree),
        "expected a substitution placeholder for a after phase 1"
    );
}

#[test]
fn resolve_tree_resolves_placeholders() {
    let tokens = tokenize("a = ${b}\nb = 1").unwrap();
    let ast = parse_tokens(&tokens).unwrap();
    let tree = build_tree(ast, &base_opts()).unwrap();
    let obj = resolve_tree(&tree, &base_opts()).unwrap().fields;
    use hocon::value::{HoconValue, ScalarValue};
    assert_eq!(
        obj.get("a"),
        Some(&HoconValue::Scalar(ScalarValue::number("1".into()))),
        "expected a=1 after phase 2"
    );
}

#[test]
fn resolve_tree_allow_unresolved_does_not_error() {
    let tokens = tokenize("a = ${missing}").unwrap();
    let ast = parse_tokens(&tokens).unwrap();
    let tree = build_tree(ast, &base_opts()).unwrap();
    assert!(
        contains_placeholders(&tree),
        "expected placeholder in unresolved tree"
    );
    let opts = InternalResolveOptions {
        allow_unresolved: true,
        ..base_opts()
    };
    // With allow_unresolved, resolve_tree must succeed (not Err).
    resolve_tree(&tree, &opts).expect("allow_unresolved must not return Err");
}

#[test]
fn contains_placeholders_false_for_a_concrete_document() {
    let tokens = tokenize("a = 1\nb { c = [2] }").unwrap();
    let ast = parse_tokens(&tokens).unwrap();
    let tree = build_tree(ast, &base_opts()).unwrap();
    assert!(
        !contains_placeholders(&tree),
        "a substitution-free document must not contain placeholders"
    );
}
