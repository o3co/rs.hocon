//! The document nesting limit holds for the document its includes make
//! together, and for the YAML adapter (rs.hocon#251).

use std::fs;
use std::path::Path;

const LIMIT: usize = 128;

/// `body` inside `levels` objects named `a`, the root not counted.
fn nest(levels: usize, body: &str) -> String {
    format!("{}{body}{}", "a {".repeat(levels), "}".repeat(levels))
}

fn load(dir: &Path) -> Result<hocon::Config, hocon::HoconError> {
    hocon::parse_file(dir.join("main.conf"))
}

fn assert_too_deep<T>(r: Result<T, hocon::HoconError>, file: &str) {
    match r {
        Err(hocon::HoconError::Resolve(e)) => {
            assert!(e.message.contains("nests deeper than 128"), "{e}");
            assert!(e.path.ends_with(file), "{e}");
        }
        Err(e) => panic!("expected the nesting error, got {e}"),
        Ok(_) => panic!("expected the nesting error, got a config"),
    }
}

#[test]
fn an_included_file_counts_on_from_its_site() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    let path = |n: usize| vec!["a"; n].join(".");

    // The root and 100 objects hold the included keys; its root adds none.
    write("main.conf", &nest(100, r#"include "b.conf""#));
    write("b.conf", &nest(LIMIT - 101, "x = 1"));
    let config = load(dir.path()).unwrap();
    assert_eq!(
        config.get_i64(&format!("{}.x", path(LIMIT - 1))).unwrap(),
        1
    );
    write("b.conf", &nest(LIMIT - 100, "x = 1"));
    assert_too_deep(load(dir.path()), "b.conf");

    // A braced root, a dotted key and a list count the same way.
    write("b.conf", &format!("{{{}}}", nest(LIMIT - 101, "x = 1")));
    assert!(load(dir.path()).is_ok());
    write("b.conf", &format!("{} = 1", path(LIMIT - 100)));
    assert!(load(dir.path()).is_ok());
    write("b.conf", &format!("{} = 1", path(LIMIT - 99)));
    assert_too_deep(load(dir.path()), "b.conf");
    let lists = |n: usize| {
        format!(
            "l = {}{{ include \"b.conf\" }}{}",
            "[".repeat(n),
            "]".repeat(n)
        )
    };
    write("main.conf", &lists(LIMIT - 2));
    write("b.conf", "x = 1");
    assert!(load(dir.path()).is_ok());
    write("b.conf", "x { y = 1 }");
    assert_too_deep(load(dir.path()), "b.conf");

    // At the root an include adds nothing.
    write("main.conf", r#"include "b.conf""#);
    write("b.conf", &nest(LIMIT - 1, "x = 1"));
    assert!(load(dir.path()).is_ok());
    write("b.conf", &nest(LIMIT, "x = 1"));
    assert_too_deep(load(dir.path()), "b.conf");
}

#[test]
fn a_properties_file_counts_on_from_its_site() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    write("main.conf", &nest(100, r#"include "b.properties""#));
    let key = |n: usize| vec!["k"; n].join(".");
    write("b.properties", &format!("x=1\n{}=1\n", key(LIMIT - 100)));
    assert!(load(dir.path()).is_ok());
    write("b.properties", &format!("x=1\n{}=1\n", key(LIMIT - 99)));
    assert_too_deep(load(dir.path()), "b.properties");
}

#[cfg(feature = "include-package")]
#[test]
fn a_package_counts_on_from_its_site() {
    let parse = |levels: usize| {
        hocon::Parser::new()
            .register_package("p", "b.conf", nest(levels, "x = 1"))
            .parse(&nest(100, r#"include package("p", "b.conf")"#))
    };
    assert!(parse(LIMIT - 101).is_ok());
    assert!(parse(LIMIT - 100)
        .unwrap_err()
        .to_string()
        .contains("nests deeper than 128"));
}

/// The input of the issue: it aborted the process in a debug build.
#[test]
fn a_chain_of_deep_files_is_an_error_on_a_small_stack() {
    let dir = tempfile::tempdir().unwrap();
    for (name, next) in [("main", "b"), ("b", "c"), ("c", "none")] {
        let text = nest(120, &format!(r#"include "{next}.conf""#));
        fs::write(dir.path().join(format!("{name}.conf")), text).unwrap();
    }
    let root = dir.path().to_path_buf();
    small_stack(move || assert_too_deep(load(&root), "b.conf"));
}

/// Runs `f` on the 2 MiB a spawned thread gets.
fn small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .expect("the thread must not fail");
}

#[cfg(feature = "adapters-yaml")]
mod yaml {
    use super::{small_stack, LIMIT};
    use hocon::adapters::yaml;
    use yaml_rust2::Yaml;

    fn assert_too_deep(text: &str) {
        let err = yaml::parse(text, None).unwrap_err().to_string();
        assert!(err.contains("nests deeper than 128"), "{err}");
    }

    fn list(levels: usize) -> String {
        format!("a: {}1{}", "[".repeat(levels), "]".repeat(levels))
    }

    #[test]
    fn a_document_loads_up_to_the_limit() {
        // The root mapping is the first level.
        assert!(yaml::parse(&list(LIMIT - 1), None).is_ok());
        assert_too_deep(&list(LIMIT));

        let block = |levels: usize| {
            let keys: String = (0..levels)
                .map(|i| format!("{}a:\n", " ".repeat(i)))
                .collect();
            format!("{keys}{}x", " ".repeat(levels))
        };
        assert!(yaml::parse(&block(LIMIT), None).is_ok());
        assert_too_deep(&block(LIMIT + 1));
    }

    #[test]
    fn a_very_deep_document_is_an_error_on_a_small_stack() {
        small_stack(|| {
            assert_too_deep(&"- ".repeat(100_000));
            // The library's own scanner stops at 255 flow levels.
            for text in [list(100_000), format!("a: {}", "[".repeat(100_000))] {
                assert!(yaml::parse(&text, None).is_err());
            }
        });
    }

    #[test]
    fn an_alias_nests_as_deep_as_its_anchor() {
        // Each line holds the one before, one list deeper.
        let chain = |n: usize| {
            let lines: String = (1..n)
                .map(|i| format!("a{i}: &a{i} [*a{}]\n", i - 1))
                .collect();
            format!("a0: &a0 [1]\n{lines}")
        };
        assert!(yaml::parse(&chain(LIMIT - 1), None).is_ok());
        assert_too_deep(&chain(LIMIT));
        // Side by side they do not add up.
        assert!(yaml::parse(&format!("{}b: [*a99, *a99]", chain(100)), None).is_ok());
    }

    #[test]
    fn a_syntax_error_is_still_the_librarys() {
        let err = yaml::parse("a: [1, 2", None).unwrap_err().to_string();
        assert!(!err.contains("nests deeper"), "{err}");
    }

    #[test]
    fn a_tree_the_caller_decoded_is_held_to_it_too() {
        let tree = |levels: usize| {
            let list = (0..levels).fold(Yaml::Integer(1), |v, _| Yaml::Array(vec![v]));
            let mut root = yaml_rust2::yaml::Hash::new();
            root.insert(Yaml::String("a".into()), list);
            Yaml::Hash(root)
        };
        assert!(yaml::from_value(&tree(LIMIT - 1), None).is_ok());
        let err = yaml::from_value(&tree(LIMIT), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("nests deeper than 128"), "{err}");
    }

    #[test]
    fn merge_keys_count_as_the_source_nests() {
        fn merge(v: Yaml) -> Yaml {
            let mut map = yaml_rust2::yaml::Hash::new();
            map.insert(Yaml::String("<<".into()), v);
            Yaml::Hash(map)
        }
        let empty = || Yaml::Hash(yaml_rust2::yaml::Hash::new());
        let maps = |levels: usize| (1..levels).fold(empty(), |v, _| merge(v));
        // A root mapping whose merge key holds lists in lists.
        let lists = |levels: usize| merge((2..levels).fold(empty(), |v, _| Yaml::Array(vec![v])));
        for tree in [maps(LIMIT), lists(LIMIT)] {
            yaml::from_value(&tree, None).unwrap();
        }
        for tree in [maps(LIMIT + 1), lists(LIMIT + 1)] {
            let err = yaml::from_value(&tree, None).unwrap_err().to_string();
            assert!(err.contains("nests deeper than 128"), "{err}");
        }
        // The text reader counts the same levels.
        let text = |levels: usize| {
            format!(
                "{}{{}}{}",
                "{<<: ".repeat(levels - 1),
                "}".repeat(levels - 1)
            )
        };
        assert!(yaml::parse(&text(LIMIT), None).is_ok());
        assert_too_deep(&text(LIMIT + 1));
    }
}
