//! `//` outside quotes starts a comment inside `${...}` too, so nothing closes the
//! substitution (o3co/xx.hocon#200). Every row is Lightbend 1.4.10's.

#[test]
fn a_comment_start_in_a_substitution_is_a_parse_error() {
    for body in [
        "x//y",
        "?x//y",
        "?x // y",
        "//x",
        "?//x",
        "? //x",
        "x//",
        "?x.//y",
        "?x. //y",
        "?x.y//",
        "?\"x\"//y",
        "?x//\"y\"",
        "?x///y",
        "?1//2",
        "?x[]//",
        "?x//[]",
        "?x//y\n",
    ] {
        let got = hocon::parse(&format!("a = ${{{body}}}"));
        assert!(
            matches!(got, Err(hocon::HoconError::Parse(_))),
            "${{{body}}}: {got:?}"
        );
    }
}

#[test]
fn slashes_that_start_no_comment_are_part_of_the_path() {
    let doc = "\"x//y\" = 2\n\"x/y\" = 3\n\"x/ /y\" = 4\n";
    for (body, want) in [
        ("?\"x//y\"", 2),
        ("?x/\"/\"y", 2),
        ("?x\"/\"/y", 2),
        ("?x/y", 3),
        ("?x/ /y", 4),
    ] {
        let c = hocon::parse(&format!("{doc}a = ${{{body}}}")).unwrap();
        assert_eq!(c.get_i64("a").unwrap(), want, "${{{body}}}");
    }
}
