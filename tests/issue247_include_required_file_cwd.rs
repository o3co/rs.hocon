//! `file(...)` names a file in the current directory, also inside `required(...)`
//! (rs.hocon#247). One test only: it changes the process's current directory.

#[test]
fn required_file_is_looked_up_in_the_current_directory() {
    let dir = std::env::temp_dir().join(format!("rs-issue247-{}", std::process::id()));
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(dir.join("x.conf"), "a = cwd\n").unwrap();
    std::fs::write(sub.join("x.conf"), "a = sibling\n").unwrap();
    std::fs::write(sub.join("only-sibling.conf"), "a = sibling\n").unwrap();
    let before = std::env::current_dir().unwrap();
    std::env::set_current_dir(&dir).unwrap();
    let load = |src: &str| {
        std::fs::write(sub.join("main.conf"), src).unwrap();
        hocon::parse_file(sub.join("main.conf")).map(|c| c.get_string("a").unwrap())
    };
    let got: Vec<_> = [
        r#"include "x.conf""#,
        r#"include required("x.conf")"#,
        r#"include file("x.conf")"#,
        r#"include required(file("x.conf"))"#,
        r#"include required( file("x.conf") )"#,
        r#"include required (file("x.conf"))"#,
    ]
    .map(|src| (src, load(src)))
    .into();
    let missing = load(r#"include required(file("only-sibling.conf"))"#);
    std::env::set_current_dir(before).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    for (src, a) in got {
        let want = if src.contains("file(") {
            "cwd"
        } else {
            "sibling"
        };
        assert_eq!(a.unwrap(), want, "{src}");
    }
    assert!(missing.is_err(), "{missing:?}");
}
