//! Whitespace next to a dot inside `${...}` is part of the path element it
//! touches, as in a key; only what follows the `${` and precedes the `}` is not
//! (o3co/xx.hocon#199). Every row is Lightbend 1.4.10's.

const DOC: &str = "a = {b = 1, \" b\" = 2, \"b \" = 3, \" -b\" = 4, \" \" = {b = 5}, \" b c\" = 6}\n\"a \" = {b = 7, \" b\" = 8}\n\"a\\t\" = {b = 9}\n\"a\\u00a0\" = {b = 10}\n";

#[test]
fn whitespace_next_to_a_dot_is_part_of_the_element() {
    for (body, want) in [
        ("a. b", 2),
        ("a .b", 7),
        ("a . b", 8),
        ("\"a\". b", 2),
        ("a. \"b\"", 2),
        ("\"a\" .b", 7),
        (" a.b ", 1),
        (" a . b ", 8),
        ("a\t.b", 9),
        ("a\u{a0}.b", 10),
        ("a. -b", 4),
        ("a. .b", 5),
        ("a. b c", 6),
        ("a. b []", 2),
        ("a . b[]", 8),
    ] {
        let c = hocon::parse(&format!("{DOC}r = ${{{body}}}")).unwrap();
        assert_eq!(c.get_i64("r").unwrap(), want, "${{{body}}}");
    }
    for body in ["a  .b", "a. b.c", "a. . b"] {
        let c = hocon::parse(&format!("{DOC}r = ${{?{body}}}")).unwrap();
        assert!(!c.has("r"), "${{?{body}}}");
    }
}

#[test]
fn a_dot_still_needs_an_element_on_both_sides() {
    for body in ["a. ", "a .", " .a", ". a", "a . ", "a. []", "a.. b"] {
        let got = hocon::parse(&format!("{DOC}r = ${{?{body}}}"));
        assert!(
            matches!(got, Err(hocon::HoconError::Parse(_))),
            "${{?{body}}}: {got:?}"
        );
    }
}

#[test]
fn a_key_and_a_reference_written_the_same_way_meet() {
    for path in ["a . b", "a .b", "a. b", "\"a\" . b", "a b . c d", "a\t.b"] {
        let c = hocon::parse(&format!("{path} = 1\nr = ${{{path}}}")).unwrap();
        assert_eq!(c.get_i64("r").unwrap(), 1, "{path:?}");
    }
}
