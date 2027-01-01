//! A dotted key nests as deep as the braces it stands for, and counts towards
//! the document nesting limit in the same way (rs.hocon#205).

const LIMIT: usize = 128;

fn dotted(segments: usize) -> String {
    vec!["a"; segments].join(".")
}

fn assert_too_deep(input: &str) {
    match hocon::parse(input) {
        Err(hocon::HoconError::Parse(e)) => {
            assert!(e.message.contains("nests deeper than 128"), "{e}")
        }
        Err(e) => panic!("expected the nesting error, got {e}"),
        Ok(_) => panic!("expected the nesting error, got a config"),
    }
}

#[test]
fn a_dotted_key_loads_up_to_the_limit() {
    // The root object is the first level, and holds the first segment.
    let key = dotted(LIMIT);
    let config = hocon::parse(&format!("{key} = 1")).unwrap();
    assert_eq!(config.get_i64(&key).unwrap(), 1);

    let braces = format!("{}a = 1{}", "a {".repeat(LIMIT - 1), "}".repeat(LIMIT - 1));
    assert_eq!(hocon::parse(&braces).unwrap().get_i64(&key).unwrap(), 1);
}

#[test]
fn a_dotted_key_past_the_limit_is_an_error() {
    assert_too_deep(&format!("{} = 1", dotted(LIMIT + 1)));
    assert_too_deep(&format!("{} = 1", dotted(3000)));
    assert_too_deep(&format!("{} += 1", dotted(3000)));
    assert_too_deep(&format!("{} {{ b = 1 }}", dotted(3000)));
}

#[test]
fn dotted_keys_and_braces_add_up() {
    // An object and the key inside it take one level per segment.
    let half = dotted(LIMIT / 2);
    assert!(hocon::parse(&format!("{half} = {{ {half} = 1 }}")).is_ok());
    assert_too_deep(&format!("{half} = {{ a.{half} = 1 }}"));
    assert_too_deep(&format!("a.{half} = {{ {half} = 1 }}"));
}

#[test]
fn append_counts_the_array_it_makes() {
    // The root object, the array `+=` makes, and the objects in it.
    let nested = |n: usize| format!("a += {}1{}", "{a = ".repeat(n), "}".repeat(n));
    assert!(hocon::parse(&nested(LIMIT - 2)).is_ok());
    assert_too_deep(&nested(LIMIT - 1));
}

#[test]
fn many_deep_keys_side_by_side_do_not_add_up() {
    let input: String = (0..50)
        .map(|i| format!("k{i}.{} = {i}\n", dotted(100)))
        .collect();
    let config = hocon::parse(&input).unwrap();
    assert_eq!(config.get_i64(&format!("k49.{}", dotted(100))).unwrap(), 49);
}

#[test]
fn a_long_path_in_a_substitution_or_getter_does_not_abort() {
    let path = dotted(3000);
    let config = hocon::parse(&format!("a = 1\nb = ${{?{path}}}")).unwrap();
    assert!(!config.has("b"));
    assert!(!config.has(&path));
}
