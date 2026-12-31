//! Where an include ends: each `(` is closed, and a newline, `,`, `}` or the end
//! of the document follows (o3co/xx.hocon#129). Lightbend 1.4.10 agrees on every
//! row except the `package(...)` ones, which it does not have.

fn load(name: &str, src: &str) -> Result<hocon::Config, hocon::HoconError> {
    let dir = std::env::temp_dir().join(format!("rs-include-end-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("x.conf"), "a = 1\n").unwrap();
    std::fs::write(dir.join("main.conf"), src).unwrap();
    let out = hocon::parse_file(dir.join("main.conf"));
    let _ = std::fs::remove_dir_all(&dir);
    out
}

#[test]
fn unfinished_include_is_a_parse_error() {
    for src in [
        r#"include required("x.conf""#,
        "include required(\"x.conf\"\nb = 2",
        r#"include required(file("x.conf")"#,
        "include file(\"x.conf\"\nb = 2",
        r#"o { include required("x.conf" }"#,
        r#"include required("x.conf"))"#,
        "include file(\"x.conf\"))\nb = 2",
        r#"include required("x.conf") )"#,
        r#"include required("x.conf")x"#,
        r#"include "x.conf" b = 2"#,
        r#"include "x.conf"b = 2"#,
        r#"{ include "x.conf" b = 2 }"#,
        r#"include "x.conf" include "x.conf""#,
        r#"include required("x.conf") b = 2"#,
        r#"include file("x.conf") b = 2"#,
        r#"include required(file("x.conf")) b = 2"#,
        r#"include file "x.conf""#,
        r#"include file(("x.conf"))"#,
        r#"include file())("x.conf""#,
    ] {
        let got = load("bad", src);
        assert!(
            matches!(got, Err(hocon::HoconError::Parse(_))),
            "{src:?}: {got:?}"
        );
    }
}

#[test]
fn the_error_is_where_the_include_should_have_ended() {
    for (src, line, col) in [
        ("include required(\"x.conf\"\nb = 2", 1, 26),
        (r#"include required("x.conf"))"#, 1, 27),
        (r#"include "x.conf" b = 2"#, 1, 18),
        ("include\nfile(\"x.conf\")x", 2, 14),
    ] {
        match load("position", src) {
            Err(hocon::HoconError::Parse(e)) => assert_eq!((e.line, e.col), (line, col), "{src:?}"),
            other => panic!("{src:?}: {other:?}"),
        }
    }
}

#[cfg(feature = "include-package")]
#[test]
fn unfinished_package_include_is_a_parse_error() {
    for src in [
        r#"include package("p", "x.conf""#,
        r#"include package("p", "x.conf"))"#,
        r#"include package("p", "x.conf") b = 2"#,
        r#"include required(package("p", "x.conf")"#,
        r#"include required(package("p", "x.conf")) b = 2"#,
    ] {
        let got = load("package", src);
        assert!(
            matches!(got, Err(hocon::HoconError::Parse(_))),
            "{src:?}: {got:?}"
        );
    }
}

#[test]
fn finished_include_loads() {
    for (src, want) in [
        (r#"include "x.conf", b = 2"#, r#"{"a":1,"b":2}"#),
        ("include \"x.conf\"\nb = 2", r#"{"a":1,"b":2}"#),
        ("include \"x.conf\" # c\nb = 2", r#"{"a":1,"b":2}"#),
        (r#"{ include "x.conf" }"#, r#"{"a":1}"#),
        (r#"o { include "x.conf" }"#, r#"{"o":{"a":1}}"#),
        (r#"include required( "x.conf" )"#, r#"{"a":1}"#),
        (r#"include file("missing.conf"), b = 2"#, r#"{"b":2}"#),
        ("include file(\"missing.conf\")\nb = 2", r#"{"b":2}"#),
    ] {
        let cfg = load("ok", src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        let got: serde_json::Value =
            serde_json::from_str(&hocon::_render_json_for_test(&cfg)).unwrap();
        let want: serde_json::Value = serde_json::from_str(want).unwrap();
        assert_eq!(got, want, "{src:?}");
    }
}

#[test]
fn required_file_include_loads() {
    let path = std::env::temp_dir().join(format!("rs-include-end-{}.conf", std::process::id()));
    std::fs::write(&path, "a = 1\n").unwrap();
    let quoted = serde_json::to_string(path.to_str().unwrap()).unwrap();
    for src in [
        format!("include required(file({quoted}))"),
        format!("include required(file({quoted})), b = 2"),
    ] {
        let got = load("required-file", &src).map(|cfg| cfg.get_i64("a").unwrap());
        assert_eq!(got.ok(), Some(1), "{src:?}");
    }
    let _ = std::fs::remove_file(&path);
}
