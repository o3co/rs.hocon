// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! U+0085 (NEL) is not HOCON whitespace (xx.hocon#168), as in Lightbend: it
//! is an ordinary character of an unquoted run, so it is kept, not trimmed.
//! A whole-number float string read as an i64 is trimmed of code points
//! <= U+0020 only, as Lightbend's `Double.parseDouble` trims.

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

/// A whole-number float string read as an i64 is trimmed of code points
/// <= U+0020 only, as Lightbend's `Double.parseDouble` trims: `"1.0 "` is 1,
/// while `"1.0<NEL>"`, `"1.0<NBSP>"` and `"1.0<U+2028>"` are WrongType
/// (`expected i64`).
#[test]
fn whole_float_trims_only_up_to_u0020() {
    // HOCON escapes: a raw tab may not appear inside quotes.
    for text in ["1.0 ", " 1.0", "1.0\\t", "\\t1.0 ", "1.0\\n", "\\u001f1.0"] {
        let cfg = parse_string(&format!("a = \"{text}\"")).unwrap();
        assert_eq!(cfg.get_i64("a").unwrap(), 1, "{text:?}");
        assert_eq!(cfg.get("a").unwrap().as_i64(), Some(1), "{text:?}");
        #[cfg(feature = "serde")]
        assert_eq!(cfg.get_as::<i64>("a").unwrap(), 1, "{text:?}");
    }
    for ws in ['\u{0085}', '\u{00A0}', '\u{2028}'] {
        for text in [format!("1.0{ws}"), format!("{ws}1.0")] {
            let cfg = parse_string(&format!("a = \"{text}\"")).unwrap();
            let err = cfg.get_i64("a").unwrap_err();
            assert_eq!(err.message, "expected i64", "{text:?}");
            assert_eq!(cfg.get("a").unwrap().as_i64(), None, "{text:?}");
            #[cfg(feature = "serde")]
            assert!(cfg.get_as::<i64>("a").is_err(), "{text:?}");
        }
    }
    let cfg = parse_string("a = \"1.0\"\nb = 1.0").unwrap();
    assert_eq!(cfg.get_i64("a").unwrap(), 1);
    assert_eq!(cfg.get_i64("b").unwrap(), 1);
    #[cfg(feature = "serde")]
    assert_eq!(cfg.get_as::<i64>("a").unwrap(), 1);
}

/// A substitution token's text quotes a path segment that contains HOCON
/// whitespace, and only then: NEL is not whitespace.
#[test]
fn tokenize_quotes_a_subst_segment_with_hocon_whitespace() {
    let subst = |src: &str| {
        hocon::tokenize(src)
            .unwrap()
            .into_iter()
            .find(|t| t.kind == hocon::TokenKind::Substitution)
            .unwrap()
            .value
    };
    assert_eq!(subst("${\"a\u{A0}b\"}"), "\"a\u{A0}b\"");
    assert_eq!(subst("${\"\u{FEFF}a\"}"), "\"\u{FEFF}a\"");
    assert_eq!(subst("${\"a b\".c}"), "\"a b\".c");
    assert_eq!(subst(&format!("${{\"a{NEL}\"}}")), format!("a{NEL}"));
    // A C0 control is escaped in the quoted form, so the text lexes back to
    // the same path: U+001C is whitespace, a tab too.
    for src in ["${a\u{1C}b}", "${\"a\\tb\"}"] {
        let text = subst(src);
        assert!(!text.chars().any(|c| (c as u32) < 0x20), "{text:?}");
        assert_eq!(subst(&format!("${{{text}}}")), text, "{src:?}");
    }
    assert_eq!(subst("${a\u{1C}b}"), "\"a\\u001cb\"");
}

/// A segment that would not lex back unquoted is quoted, whatever it holds;
/// one that would stays unquoted. Each text lexes back to the same segments.
#[test]
fn tokenize_subst_text_lexes_back_to_the_same_path() {
    let token = |src: &str| {
        hocon::tokenize(src)
            .unwrap()
            .into_iter()
            .find(|t| t.kind == hocon::TokenKind::Substitution)
            .unwrap()
    };
    let segments = |t: &hocon::Token| {
        t.subst
            .as_ref()
            .unwrap()
            .segments
            .iter()
            .map(|s| s.text.clone())
            .collect::<Vec<_>>()
    };
    for (src, want) in [
        (format!("${{\"?{NEL}\"}}"), format!("\"?{NEL}\"")),
        (format!("${{\"a#{NEL}\"}}"), format!("\"a#{NEL}\"")),
        ("${\"a:b\"}".to_owned(), "\"a:b\"".to_owned()),
        ("${\"-a\"}".to_owned(), "\"-a\"".to_owned()),
        ("${\"\"}".to_owned(), "\"\"".to_owned()),
        ("${-1.x}".to_owned(), "-1.x".to_owned()),
        ("${a-b.c_d}".to_owned(), "a-b.c_d".to_owned()),
        (format!("${{a{NEL}}}"), format!("a{NEL}")),
        ("${\"-\u{663}\"}".to_owned(), "\"-\u{663}\"".to_owned()),
        ("${a\u{1}b}".to_owned(), "a\u{1}b".to_owned()),
        ("${\"a$b\"}".to_owned(), "\"a$b\"".to_owned()),
        ("${\"a[0]\"}".to_owned(), "\"a[0]\"".to_owned()),
        ("${123}".to_owned(), "123".to_owned()),
    ] {
        let first = token(&src);
        assert_eq!(first.value, want, "{src:?}");
        let again = token(&format!("${{{}}}", first.value));
        assert_eq!(segments(&again), segments(&first), "{src:?}");
    }
}
