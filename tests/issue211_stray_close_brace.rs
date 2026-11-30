//! A stray top-level `}` is a parse error
//! ([rs.hocon#211](https://github.com/o3co/rs.hocon/issues/211)).
//!
//! An unbraced root ends at EOF (S3.4). The root's field loop also stops at a
//! `}`, which has no open brace to match there, and nothing checked that it
//! had stopped at EOF, so everything after the `}` was silently dropped
//! (`a = 1` / `}` / `b = 2` loaded as `{"a":1}`). Lightbend rejects the
//! document: `unbalanced close brace '}' with no open brace`. A braced root
//! was already checked for trailing tokens; it stays valid.

use std::collections::HashMap;

use hocon::HoconError;

const MESSAGE: &str = "unbalanced close brace '}' with no open brace";

fn parse(src: &str) -> Result<hocon::Config, HoconError> {
    hocon::parse_with_env(src, &HashMap::new())
}

#[test]
fn an_unbraced_root_with_a_stray_close_brace_fails() {
    let cases: &[(&str, usize, usize)] = &[
        ("a = 1\n}\nb = 2\n", 2, 1),
        ("a = [1]}[2]\n", 1, 8),
        ("a = 1}\nb = 2\n", 1, 6),
        ("}\na = 1\n", 1, 1),
        ("}", 1, 1),
        ("a = 1\n}\n", 2, 1),
        ("a { b = 1 }\n}\n", 2, 1),
        ("a = 1, }, b = 2", 1, 8),
        ("# comment\na = 1 // c\n\n  }  \nb = 2", 4, 3),
        ("a = foo}bar\n", 1, 8),
        ("a = ${?x}}\nb = 2\n", 1, 10),
    ];
    for &(src, line, col) in cases {
        match parse(src) {
            Err(HoconError::Parse(e)) => {
                assert_eq!(e.message, MESSAGE, "{src:?}");
                assert_eq!((e.line, e.col), (line, col), "{src:?}");
            }
            Err(other) => panic!("{src:?}: expected a parse error, got {other}"),
            Ok(cfg) => panic!(
                "{src:?}: expected a parse error, loaded {}",
                hocon::_render_json_for_test(&cfg)
            ),
        }
    }
}

#[test]
fn balanced_documents_still_load() {
    let cases: &[(&str, &str)] = &[
        ("{ a = 1 }", r#"{"a":1}"#),
        ("{ a = 1 }\n", r#"{"a":1}"#),
        ("{\n  a = 1\n  b { c = 2 }\n}\n", r#"{"a":1,"b":{"c":2}}"#),
        ("{}", "{}"),
        ("{ a = 1 }\n{ b = 2 }", r#"{"a":1,"b":2}"#),
        ("{ a = 1 }\nb = 2", r#"{"a":1,"b":2}"#),
        (
            "a { b = 1 }\nc = { d = [1, { e = 2 }] }",
            r#"{"a":{"b":1},"c":{"d":[1,{"e":2}]}}"#,
        ),
        ("a = 1\nb = 2", r#"{"a":1,"b":2}"#),
        ("a = \"}\"\nb = 2", r#"{"a":"}","b":2}"#),
        ("a = \"\"\"x } y\"\"\"\nb = 2", r#"{"a":"x } y","b":2}"#),
        ("x = 1\na = ${x}\n# }\n// }\n", r#"{"a":1,"x":1}"#),
        ("", "{}"),
    ];
    for &(src, expected) in cases {
        let cfg = parse(src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        assert_eq!(hocon::_render_json_for_test(&cfg), expected, "{src:?}");
    }
}

#[test]
fn a_braced_root_with_a_stray_close_brace_still_fails() {
    // Already an error before this fix (a different check, a different message).
    assert!(matches!(
        parse("{ a = 1 }\n}\nb = 2"),
        Err(HoconError::Parse(_))
    ));
}

#[test]
fn an_included_file_with_a_stray_close_brace_fails() {
    // As other parse errors in includes: a ResolveError naming the file.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("inc.conf"), "x = 1\n}\ny = 2\n").unwrap();
    std::fs::write(
        dir.path().join("main.conf"),
        "include \"inc.conf\"\nz = 3\n",
    )
    .unwrap();
    match hocon::parse_file_with_env(dir.path().join("main.conf"), &HashMap::new()) {
        Err(HoconError::Resolve(e)) => {
            assert_eq!(e.message, MESSAGE);
            assert_eq!((e.line, e.col), (2, 1));
            assert!(e.path.ends_with("inc.conf"), "{}", e.path);
        }
        Err(other) => panic!("expected a ResolveError naming inc.conf, got {other}"),
        Ok(cfg) => panic!("loaded {}", hocon::_render_json_for_test(&cfg)),
    }
}
