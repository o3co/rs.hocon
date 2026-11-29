// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! U+0085 (NEL) is not HOCON whitespace (xx.hocon#168), as in Lightbend: it
//! is an ordinary character of an unquoted run, so it is kept, not trimmed.
//! A whole-number float lexeme with surrounding whitespace is not an i64.

use hocon::parse as parse_string;

const NEL: char = '\u{0085}';

#[test]
fn nel_at_end_of_unquoted_value_is_kept() {
    let cfg = parse_string(&format!("a = x{NEL}")).unwrap();
    assert_eq!(cfg.get_string("a").unwrap(), format!("x{NEL}"));
}

#[test]
fn nel_at_end_of_key_is_kept() {
    let cfg = parse_string(&format!("a{NEL} = 1")).unwrap();
    assert_eq!(cfg.keys(), vec![format!("a{NEL}").as_str()]);
    assert!(!cfg.has("a"));
}

#[test]
fn nel_list_item_is_a_string() {
    let cfg = parse_string(&format!("a = [{NEL}]")).unwrap();
    let list = cfg.get_list("a").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].as_str(), Some(NEL.to_string().as_str()));
}

#[test]
fn nel_after_number_makes_a_string() {
    let cfg = parse_string(&format!("a = 1{NEL}")).unwrap();
    assert_eq!(cfg.get_string("a").unwrap(), format!("1{NEL}"));
    assert!(cfg.get_i64("a").is_err());
}

#[test]
fn nel_between_substitutions_is_kept() {
    let cfg = parse_string(&format!("a = 1\nb = ${{a}}{NEL}${{a}}")).unwrap();
    assert_eq!(cfg.get_string("b").unwrap(), format!("1{NEL}1"));
}

/// A whole-number float string is an i64 only without surrounding whitespace,
/// like a plain integer string: `"1.0<NEL>"`, `"1.0<NBSP>"` and `"1.0<U+2028>"`
/// are WrongType (`expected i64`), as in Lightbend and the other impls.
#[test]
fn whole_float_with_surrounding_whitespace_is_not_i64() {
    for ws in ['\u{0085}', '\u{00A0}', '\u{2028}'] {
        let cfg = parse_string(&format!("a = \"1.0{ws}\"")).unwrap();
        let err = cfg.get_i64("a").unwrap_err();
        assert_eq!(err.message, "expected i64", "U+{:04X}", ws as u32);
        assert_eq!(cfg.get("a").unwrap().as_i64(), None, "U+{:04X}", ws as u32);
    }
    let cfg = parse_string("a = \"1.0\"\nb = 1.0").unwrap();
    assert_eq!(cfg.get_i64("a").unwrap(), 1);
    assert_eq!(cfg.get_i64("b").unwrap(), 1);
}
