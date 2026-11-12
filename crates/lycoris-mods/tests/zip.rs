mod common;
use common::{Member, TempDir, TestResult, build_zip};
use lycoris_mods::package::{ModPackage, crc32};

const MANIFEST: &[u8] = b"id = \"z\"\nname = \"Z\"\nversion = \"1\"\n[[replace]]\ntarget = \"1207\"\nfile = \"data/a.bin\"\n";

#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

#[test]
fn stored_and_deflated_members_read_back() -> TestResult {
    let dir = TempDir::new("zip-read")?;
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 7) as u8).collect();
    let zip = build_zip(&[
        Member::stored("mod.toml", MANIFEST),
        Member::deflated("data/a.bin", &big),
        Member::stored("data/b.bin", b"stored"),
    ])?;
    let path = dir.write("m.zip", &zip)?;
    let package = ModPackage::open(&path)?;
    assert_eq!(package.read("data/a.bin")?, big);
    assert_eq!(package.read("data/b.bin")?, b"stored");
    assert!(package.contains("data/a.bin"));
    assert!(!package.contains("DATA/a.bin"), "names are case-sensitive");
    assert_eq!(package.files()?, ["data/a.bin", "data/b.bin", "mod.toml"]);
    assert_eq!(package.manifest()?.id, "z");
    Ok(())
}

#[test]
fn manifest_in_the_single_top_folder() -> TestResult {
    let dir = TempDir::new("zip-nested")?;
    let zip = build_zip(&[
        Member::stored("__MACOSX/._mod.toml", b"junk"),
        Member::stored("pack/mod.toml", MANIFEST),
        Member::deflated("pack/data/a.bin", b"abc"),
    ])?;
    let package = ModPackage::open(&dir.write("n.zip", &zip)?)?;
    assert_eq!(package.read("data/a.bin")?, b"abc");
    assert_eq!(package.files()?, ["data/a.bin", "mod.toml"]);

    let two_tops = build_zip(&[
        Member::stored("a/mod.toml", MANIFEST),
        Member::stored("b/x.bin", b"x"),
    ])?;
    let Err(e) = ModPackage::open(&dir.write("two.zip", &two_tops)?) else {
        panic!("two top-level folders accepted");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    Ok(())
}

#[test]
fn bad_crc_is_refused_on_read() -> TestResult {
    let dir = TempDir::new("zip-crc")?;
    let mut bad = Member::deflated("data/a.bin", b"payload");
    bad.bad_crc = true;
    let zip = build_zip(&[Member::stored("mod.toml", MANIFEST), bad])?;
    let package = ModPackage::open(&dir.write("c.zip", &zip)?)?;
    let Err(e) = package.read("data/a.bin") else {
        panic!("bad CRC accepted");
    };
    assert!(e.to_string().contains("CRC"), "{e}");
    Ok(())
}

#[test]
fn unsafe_names_refuse_the_archive() -> TestResult {
    let dir = TempDir::new("zip-dotdot")?;
    for name in ["../evil.bin", "/abs.bin", "a\\..\\b"] {
        let zip = build_zip(&[
            Member::stored("mod.toml", MANIFEST),
            Member::stored(name, b"x"),
        ])?;
        let Err(e) = ModPackage::open(&dir.write("d.zip", &zip)?) else {
            panic!("{name:?} accepted");
        };
        assert!(e.to_string().contains("unsafe"), "{name:?}: {e}");
    }
    let not_zip = dir.write("e.zip", b"definitely not a zip file at all, really")?;
    assert!(ModPackage::open(&not_zip).is_err());
    Ok(())
}

#[test]
fn folder_and_zip_hash_alike() -> TestResult {
    let dir = TempDir::new("zip-hash")?;
    dir.write("f/mod.toml", MANIFEST)?;
    dir.write("f/data/a.bin", b"abc")?;
    dir.write("f/readme.txt", b"not hashed")?;
    let zip = build_zip(&[
        Member::stored("mod.toml", MANIFEST),
        Member::deflated("data/a.bin", b"abc"),
    ])?;
    let folder = ModPackage::open(&dir.path().join("f"))?;
    let zipped = ModPackage::open(&dir.write("f.zip", &zip)?)?;
    assert_eq!(folder.content_hash()?, zipped.content_hash()?);
    assert!(
        !folder.contains("Data/a.bin"),
        "folder names are case-sensitive too"
    );
    dir.write("f/data/a.bin", b"abd")?;
    assert_ne!(folder.content_hash()?, zipped.content_hash()?);
    Ok(())
}
