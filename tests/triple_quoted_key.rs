//! A triple-quoted string may stand where a quoted one may outside a value: as a
//! key and as an include path (o3co/xx.hocon#207). The rows are Lightbend 1.4.10's.

use hocon::HoconError;

fn same(a: &hocon::Config, b: &hocon::Config) -> bool {
    hocon::_render_json_for_test(a) == hocon::_render_json_for_test(b)
}

/// Each document reads as the one written with `"..."`.
#[test]
fn as_a_key() {
    for (doc, quoted) in [
        ("\"\"\"a\"\"\" = 1", "\"a\" = 1"),
        ("x.\"\"\"a.b\"\"\".c = 1", "x.\"a.b\".c = 1"),
        ("\"\"\"a\"\"\" b = 1", "\"a\" b = 1"),
        ("b \"\"\"a\"\"\" = 1", "b \"a\" = 1"),
        ("\"\"\"a\"\"\" . b = 1", "\"a\" . b = 1"),
        ("x . \"\"\"a\"\"\" = 1", "x . \"a\" = 1"),
        ("\"\"\"a\nb\"\"\" = 1", "\"a\\nb\" = 1"),
        ("\"\"\"a\\nb\"\"\" = 1", "\"a\\\\nb\" = 1"),
        ("\"\"\"\"\"\" = 1", "\"\" = 1"),
        ("\"\"\"a\"\"\"\" = 1", "\"a\\\"\" = 1"),
        ("\"\"\"a\"\"\"\n{x = 1}", "\"a\"\n{x = 1}"),
        ("\"\"\"a\"\"\" += 1", "\"a\" += 1"),
        ("{\"\"\"a\"\"\":1}", "{\"a\":1}"),
        ("\"\"\"include\"\"\" = 1", "\"include\" = 1"),
        ("\"\"\"include\"\"\".a = 1", "\"include\".a = 1"),
    ] {
        let got = hocon::parse(doc).unwrap_or_else(|e| panic!("{doc:?}: {e}"));
        assert!(same(&got, &hocon::parse(quoted).unwrap()), "{doc:?}");
    }
}

#[test]
fn still_a_parse_error() {
    for doc in [
        "\"\"\"a\"\"\"",
        "\"\"\"a = 1",
        ".\"\"\"a\"\"\" = 1",
        "\"\"\"a\"\"\". = 1",
        "\"\"\"include\"\"\" \"x.conf\"",
    ] {
        let got = hocon::parse(doc);
        assert!(matches!(got, Err(HoconError::Parse(_))), "{doc:?}: {got:?}");
    }
}

#[test]
fn as_an_include_path() {
    let dir = std::env::temp_dir().join(format!("rs-triple-quoted-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("x.conf"), "a = 1\n").unwrap();
    for doc in [
        "include \"\"\"x.conf\"\"\"",
        "include\"\"\"x.conf\"\"\"",
        "include required(\"\"\"x.conf\"\"\")",
        "{ include \"\"\"x.conf\"\"\" }",
        "include \"\"\"no-such.conf\"\"\"\na = 1",
        "include file(\"\"\"no-such.conf\"\"\")\na = 1",
    ] {
        std::fs::write(dir.join("main.conf"), doc).unwrap();
        let got =
            hocon::parse_file(dir.join("main.conf")).unwrap_or_else(|e| panic!("{doc:?}: {e}"));
        assert_eq!(got.get_i64("a").unwrap(), 1, "{doc:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn as_the_arguments_of_include_package() {
    let error = |doc: &str| hocon::parse(doc).unwrap_err().to_string();
    assert_eq!(
        error(r#"include package("""p""", """x.conf""")"#),
        error(r#"include package("p", "x.conf")"#)
    );
}
