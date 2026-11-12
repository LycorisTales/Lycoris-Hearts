mod common;
use common::{Member, TempDir, TestResult, build_zip, manifest};
use lycoris_mods::discover::discover;

#[test]
fn missing_folder_is_empty() {
    assert!(discover(&std::env::temp_dir().join("lycoris-mods-test-no-such-folder")).is_empty());
}

#[test]
fn order_nesting_and_errors() -> TestResult {
    let dir = TempDir::new("discover")?;
    dir.write("b-mod/mod.toml", manifest("b", &[], &[]).as_bytes())?;
    dir.write("A-mod/inner/mod.toml", manifest("a", &[], &[]).as_bytes())?;
    dir.write("A-mod/.DS_Store", b"junk")?;
    dir.write("not-a-mod/readme.txt", b"no manifest")?;
    dir.write("notes.txt", b"ignored")?;
    dir.write(".hidden/mod.toml", manifest("h", &[], &[]).as_bytes())?;
    let zip = build_zip(&[Member::stored(
        "mod.toml",
        manifest("c", &[], &[]).as_bytes(),
    )])?;
    dir.write("a-mod.ZIP", &zip)?;
    dir.write("broken.zip", b"not a zip")?;
    dir.write("bad-toml/mod.toml", b"id = ")?;

    let found = discover(dir.path());
    let names: Vec<&str> = found.iter().map(|f| f.file_name.as_str()).collect();
    assert_eq!(
        names,
        ["A-mod", "a-mod.ZIP", "b-mod", "bad-toml", "broken.zip"]
    );
    let id = |i: usize| found[i].manifest.as_ref().map(|m| m.id.clone());
    assert_eq!(id(0), Ok("a".to_owned()));
    assert_eq!(id(1), Ok("c".to_owned()));
    assert_eq!(id(2), Ok("b".to_owned()));
    assert!(found[3].package.is_ok() && found[3].manifest.is_err());
    assert!(found[4].package.is_err() && found[4].manifest.is_err());
    Ok(())
}

#[test]
fn case_only_differences_fall_back_to_byte_order() {
    use lycoris_mods::discover::compare_names;
    use std::cmp::Ordering;
    assert_eq!(compare_names("Mod", "mod"), Ordering::Less);
    assert_eq!(compare_names("alpha", "Beta"), Ordering::Less);
    assert_eq!(compare_names("z", "Z"), Ordering::Greater);
}
