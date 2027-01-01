//! What a path inside ${...} may be made of (o3co/xx.hocon#204): an unquoted element
//! may start with `-`, as in a key, and `"""` opens a triple-quoted string, as
//! anywhere else. Every row is Lightbend 1.4.10's.

use std::collections::HashMap;

const HYPHEN: &[(&str, &str)] = &[
    ("-b = 1", "-b"),
    ("- = 1", "-"),
    ("--b = 1", "--b"),
    ("a.-b = 1", "a.-b"),
    ("a.-b = 1", "?a.-b"),
    ("-b.c = 1", "-b.c"),
    ("-.b = 1", "-.b"),
    ("a.- = 1", "a.-"),
    ("\"- b\" = 1", "- b"),
    ("-b = 1", "-\"b\""),
    ("-b = 1", "\"-b\""),
    ("-/b = 1", "-/b"),
    ("-1b = 1", "-1b"),
];

const TRIPLE_QUOTED: &[(&str, &str)] = &[
    ("q = 1", "\"\"\"q\"\"\""),
    ("\"q\\\"\\\"\" = 1", "?\"\"\"q\"\"\"\"\""),
    ("\"\\\"\" = 1", "\"\"\"\"\"\"\""),
    ("\"\" = 1", "\"\"\"\"\"\""),
    ("\"a\\\\nb\" = 1", "\"\"\"a\\nb\"\"\""),
    ("\"a\\nb\" = 1", "\"\"\"a\nb\"\"\""),
    ("\"a\\r\\nb\" = 1", "\"\"\"a\r\nb\"\"\""),
    ("\"a\\tb\" = 1", "\"\"\"a\tb\"\"\""),
    ("\"a.b\" = 1", "\"\"\"a.b\"\"\""),
    ("a.b.c = 1", "a.\"\"\"b\"\"\".c"),
    ("ab = 1", "\"\"\"a\"\"\"b"),
    ("ab = 1", "a\"\"\"b\"\"\""),
    ("\"a b\" = 1", "\"\"\"a\"\"\" \"\"\"b\"\"\""),
    ("ab = 1", "\"a\"\"\"\"b\"\"\""),
    ("ab = 1", "\"a\"\"b\""),
    ("\"}\" = 1", "\"\"\"}\"\"\""),
    ("\"x//y\" = 1", "\"\"\"x//y\"\"\""),
    ("\"${a}\" = 1", "\"\"\"${a}\"\"\""),
];

#[test]
fn a_path_finds_the_key_it_is_written_as() {
    for (doc, body) in HYPHEN.iter().chain(TRIPLE_QUOTED) {
        let text = format!("{doc}\nr = ${{{body}}}");
        let c = hocon::parse_with_env(&text, &HashMap::new())
            .unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(c.get_i64("r").unwrap(), 1, "{text:?}");
    }
}

#[test]
fn a_string_that_does_not_end_or_a_missing_element_is_a_parse_error() {
    for body in [
        "?\"\"\"\"",
        "?\"\"\"a\"",
        "?\"\"\"a\"\"",
        "?\"\"\"a",
        "?\"\"\"a\"\"\"\"b\"",
        "?\"\"\"a\"\"\"\n",
        "?\n\"\"\"a\"\"\"",
        "?\"\"\"a\"\"\"//b",
        "?-//b",
        "?-.",
        "?-..b",
        "?-b.",
    ] {
        let got = hocon::parse(&format!("r = ${{{body}}}"));
        assert!(
            matches!(got, Err(hocon::HoconError::Parse(_))),
            "${{{body:?}}}: {got:?}"
        );
    }
}

#[test]
fn a_position_after_a_newline_in_a_triple_quoted_string_is_on_its_own_line() {
    for (doc, at) in [
        ("r = ${\"\"\"a\nb\"\"\".?}", (2, 6)),
        ("r = ${\"\"\"a\nb\"\"\"}\n}", (3, 1)),
    ] {
        match hocon::parse(doc) {
            Err(hocon::HoconError::Parse(e)) => assert_eq!((e.line, e.col), at, "{doc:?}"),
            got => panic!("{doc:?}: {got:?}"),
        }
    }
}
