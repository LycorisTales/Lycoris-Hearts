use lycoris_mods::manifest::{Language, parse};

#[test]
fn valid_manifest_parses_every_key() -> Result<(), Box<dyn std::error::Error>> {
    let m = parse(
        "\u{feff}format = 1\nid = \"jack-remix-model\"\nname = \"Jack\"\nversion = \"1.0\"\n\
         author = \"someone\"\ndescription = \"d\"\nrequires = [\"other\"]\n\n\
         [[replace]]\ntarget = \"1207#0.1/1\"\nfile = \"./models//jack.bin\"\n\
         keep_pack_variants = true\nlanguage = \"both\"\n\n\
         [[replace]]\ntarget = \"1207#0.2\"\nfile = \"b.bin\"\n",
    )?;
    assert_eq!(m.format, 1);
    assert_eq!(m.id, "jack-remix-model");
    assert_eq!(m.author.as_deref(), Some("someone"));
    assert_eq!(m.requires, ["other"]);
    assert_eq!(m.replaces.len(), 2);
    assert_eq!(m.replaces[0].file, "models/jack.bin");
    assert!(m.replaces[0].keep_pack_variants);
    assert_eq!(m.replaces[0].language, Some(Language::Both));
    assert!(!m.replaces[1].keep_pack_variants);
    assert!(m.warnings.is_empty());
    Ok(())
}

#[test]
fn missing_keys_are_named() {
    let Err(e) = parse("name = \"x\"\nversion = \"1\"\n") else {
        panic!("missing id accepted");
    };
    assert_eq!(e.key.as_deref(), Some("id"));
    let Err(e) = parse(
        "id = \"x\"\nname = \"x\"\nversion = \"1\"\n[[replace]]\nfile = \"a\"\n[[replace]]\ntarget = \"1\"\n",
    ) else {
        panic!("missing target accepted");
    };
    assert_eq!((e.key.as_deref(), e.replace), (Some("target"), Some(0)));
    assert!(e.to_string().contains("[[replace]] #1"));
}

#[test]
fn format_numbers_are_checked() {
    let Err(e) = parse("format = 2\nid = \"x\"\nname = \"x\"\nversion = \"1\"\n") else {
        panic!("format 2 accepted");
    };
    assert_eq!(e.key.as_deref(), Some("format"));
    assert!(e.to_string().contains("newer"));
    assert!(parse("format = 0\nid = \"x\"\nname = \"x\"\nversion = \"1\"\n").is_err());
    assert!(parse("format = \"1\"\nid = \"x\"\nname = \"x\"\nversion = \"1\"\n").is_err());
}

#[test]
fn unknown_keys_become_warnings() -> Result<(), Box<dyn std::error::Error>> {
    let m = parse(
        "id = \"x\"\nname = \"x\"\nversion = \"1\"\ncolour = 3\n[[patch]]\nfield = \"a\"\n\
         [[replace]]\ntarget = \"1\"\nfile = \"a\"\nspeed = 2\n",
    )?;
    assert_eq!(m.warnings.len(), 3, "{:?}", m.warnings);
    assert!(m.warnings.iter().any(|w| w.contains("colour")));
    assert!(
        m.warnings
            .iter()
            .any(|w| w.contains("[[replace]] #1") && w.contains("speed"))
    );
    Ok(())
}

#[test]
fn bad_paths_and_ids_are_refused() {
    for file in [
        "../a.bin",
        "a/../../b",
        "/abs.bin",
        "C:/x.bin",
        "a\\b.bin",
        "",
        "./",
    ] {
        let text = format!(
            "id = \"x\"\nname = \"x\"\nversion = \"1\"\n[[replace]]\ntarget = \"1\"\nfile = \"{}\"\n",
            file.replace('\\', "\\\\")
        );
        let Err(e) = parse(&text) else {
            panic!("path {file:?} accepted");
        };
        assert_eq!(e.key.as_deref(), Some("file"), "{file:?}: {e}");
    }
    for id in ["Upper", "a b", "", ".."] {
        assert!(
            parse(&format!("id = \"{id}\"\nname = \"x\"\nversion = \"1\"\n")).is_err(),
            "{id:?}"
        );
    }
    assert!(parse("id = \"x\"\nname = \"x\"\nversion = 1.0\n").is_err());
    assert!(parse("id = \"x\"\nname = \"x\"\nversion = \"1\"\n[[replace]]\ntarget = \"1\"\nfile = \"a\"\nlanguage = \"french\"\n").is_err());
    assert!(
        parse(
            "id = \"x\"\nname = \"x\"\nversion = \"1\"\n[replace]\ntarget = \"1\"\nfile = \"a\"\n"
        )
        .is_err()
    );
    assert!(parse("not toml at all = = =").is_err());
}
