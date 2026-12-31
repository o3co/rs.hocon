//! Include cycles are found however the path is written (rs.hocon#192).

use std::fs;
use std::path::PathBuf;

/// A fresh directory holding `files` (path, content).
fn dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let feature = if cfg!(feature = "serde") {
        "serde"
    } else {
        "plain"
    };
    let root =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("include-cycle-{name}-{feature}"));
    let _ = fs::remove_dir_all(&root);
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    root
}

fn assert_circular(root: &std::path::Path) {
    let err = hocon::parse_file(root.join("a.conf"))
        .expect_err("a cycle must be an error")
        .to_string();
    assert!(err.contains("circular include"), "{err}");
}

#[test]
fn a_cycle_through_dot_dot_is_an_error() {
    assert_circular(&dir(
        "dotdot",
        &[
            ("a.conf", "include \"sub/b.conf\"\nk = 1"),
            ("sub/b.conf", "include \"../a.conf\"\nm = 1"),
        ],
    ));
}

#[test]
fn a_cycle_through_dot_dot_with_required_and_without_extension_is_an_error() {
    assert_circular(&dir(
        "dotdot-required",
        &[
            ("a.conf", "include required(\"sub/b.conf\")"),
            ("sub/b.conf", "include required(\"../a.conf\")"),
        ],
    ));
    assert_circular(&dir(
        "dotdot-extension",
        &[
            ("a.conf", "include \"sub/b\""),
            ("sub/b.conf", "include \"../a\""),
        ],
    ));
}

#[test]
fn the_same_file_included_twice_through_dot_dot_is_no_cycle() {
    let root = dir(
        "twice",
        &[
            ("a.conf", "include \"common.conf\"\ninclude \"sub/b.conf\""),
            ("common.conf", "k = 1"),
            ("sub/b.conf", "include \"../common.conf\"\nm = 2"),
        ],
    );
    let config = hocon::parse_file(root.join("a.conf")).unwrap();
    assert_eq!(config.get_i64("k").unwrap(), 1);
    assert_eq!(config.get_i64("m").unwrap(), 2);
}

/// `next/mid.conf` is a link to `mid.conf`, and is read while `mid.conf` is
/// being included. It includes `next/next/mid.conf`, which does not exist: the
/// chain ends, so it is no cycle.
#[cfg(unix)]
#[test]
fn a_link_to_an_including_file_is_no_cycle_by_itself() {
    let root = dir(
        "link",
        &[
            ("a.conf", "include \"mid.conf\""),
            ("mid.conf", "include \"next/mid.conf\"\nk = 1"),
            ("next/other.conf", ""),
        ],
    );
    std::os::unix::fs::symlink("../mid.conf", root.join("next/mid.conf")).unwrap();
    let config = hocon::parse_file(root.join("a.conf")).unwrap();
    assert_eq!(config.get_i64("k").unwrap(), 1);
}

#[cfg(unix)]
#[test]
fn a_cycle_through_a_linked_directory_is_an_error() {
    let root = dir("linked-dir", &[("a.conf", "include \"here/a.conf\"")]);
    std::os::unix::fs::symlink(".", root.join("here")).unwrap();
    assert_circular(&root);
}
