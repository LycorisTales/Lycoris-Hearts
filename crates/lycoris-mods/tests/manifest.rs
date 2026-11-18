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
        "id = \"x\"\nname = \"x\"\nversion = \"1\"\ncolour = 3\n[[extra]]\nfield = \"a\"\n\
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

#[test]
fn patches_and_additions_parse() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_mods::manifest::{Addition, PatchEdit};
    let m = parse(
        "id = \"p\"\nname = \"P\"\nversion = \"1\"\n\n\
         [[patch]]\ntarget = \"item:41\"\nfield = \"model\"\nvalue = 31\n\n\
         [[patch]]\ntarget = \"item:41\"\nat = 12\nu16 = 300\n\n\
         [[add]]\ntarget = \"sound:3/99000001\"\nfile = \"line.seqw\"\nlanguage = \"english\"\n",
    )?;
    assert_eq!(m.patches.len(), 2);
    assert_eq!(
        m.patches[0].edit,
        PatchEdit::Field {
            field: "model".into(),
            value: 31
        }
    );
    assert_eq!(
        m.patches[1].edit,
        PatchEdit::Raw {
            at: 12,
            width: 2,
            value: 300
        }
    );
    assert_eq!(
        m.adds[0].addition,
        Addition::File {
            file: "line.seqw".into(),
            language: Some(Language::English),
            speaker: None,
            animations: None,
            battle: false,
            alias: None
        }
    );
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    for bad in [
        "[[patch]]\ntarget = \"item:1\"\nfield = \"model\"\n",
        "[[patch]]\ntarget = \"item:1\"\nat = 0\nu8 = 1\nu16 = 2\n",
        "[[patch]]\ntarget = \"item:1\"\nat = 0\n",
        "[[patch]]\ntarget = \"item:1\"\nvalue = -1\nfield = \"model\"\n",
        "[[add]]\ntarget = \"sound:3/1\"\n",
        "[[add]]\ntarget = \"sound:3/1\"\nfile = \"a\"\nlanguage = \"french\"\n",
    ] {
        let text = format!("id = \"p\"\nname = \"P\"\nversion = \"1\"\n{bad}");
        let Err(e) = parse(&text) else {
            panic!("accepted: {bad}");
        };
        assert!(
            e.to_string().starts_with("[[patch]]") || e.to_string().starts_with("[[add]]"),
            "{e}"
        );
    }
    // Events, scripts and their messages are edited in an editor and replaced
    // whole; the old keys say so.
    for event in [
        "[[patch]]\ntarget = \"186@500/13~0/1\"\nmessage = 5\ntext = \"x\"\n",
        "[[patch]]\ntarget = \"186@500/13~0/0\"\ninsert = \"at start\"\nfile = \"a\"\n",
        "[[add]]\ntarget = \"186@500/13~0/1\"\ntext = \"x\"\n",
    ] {
        let text = format!("id = \"p\"\nname = \"P\"\nversion = \"1\"\n{event}");
        let Err(e) = parse(&text) else {
            panic!("accepted: {event}");
        };
        assert!(e.to_string().contains("replace it whole"), "{e}");
    }
    Ok(())
}

#[test]
fn features_are_listed_and_unknown_ones_warn() -> Result<(), Box<dyn std::error::Error>> {
    let m = parse(
        "id = \"f\"\nname = \"F\"\nversion = \"1\"\nfeatures = [\"camp-save\", \"camp-save\", \"flying\"]\n",
    )?;
    assert_eq!(m.features, ["camp-save"]);
    assert_eq!(m.warnings.len(), 1, "{:?}", m.warnings);
    assert!(m.warnings[0].contains("flying"));
    assert!(
        parse("id = \"f\"\nname = \"F\"\nversion = \"1\"\nfeatures = \"camp-save\"\n").is_err()
    );
    Ok(())
}

#[test]
fn replacements_can_name_a_release() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_mods::manifest::Release;
    let m = parse(
        "id = \"r\"\nname = \"R\"\nversion = \"1\"\n\n\
         [[replace]]\ntarget = \"189@35\"\nfile = \"usa.bin\"\nrelease = \"usa\"\n\n\
         [[replace]]\ntarget = \"189@35\"\nfile = \"japan.bin\"\nrelease = \"japan\"\n",
    )?;
    assert_eq!(m.replaces[0].release, Some(Release::Usa));
    assert_eq!(m.replaces[1].release, Some(Release::Japan));
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    assert!(
        parse("id = \"r\"\nname = \"R\"\nversion = \"1\"\n[[replace]]\ntarget = \"1\"\nfile = \"a\"\nrelease = \"europe\"\n")
            .is_err()
    );
    Ok(())
}

#[test]
fn a_whole_mod_can_name_a_release() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_mods::manifest::Release;
    let m = parse("id = \"r\"\nname = \"R\"\nversion = \"1\"\nrelease = \"usa\"\n")?;
    assert_eq!(m.release, Some(Release::Usa));
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let none = parse("id = \"r\"\nname = \"R\"\nversion = \"1\"\n")?;
    assert_eq!(none.release, None);
    let Err(error) = parse("id = \"r\"\nname = \"R\"\nversion = \"1\"\nrelease = \"pal\"\n") else {
        panic!("accepted release = pal");
    };
    assert!(error.to_string().contains("release"), "{error}");
    Ok(())
}

#[test]
fn save_safe_is_off_unless_the_mod_says_so() -> Result<(), Box<dyn std::error::Error>> {
    let safe = parse(
        "id = \"s\"
name = \"S\"
version = \"1\"
save_safe = true
",
    )?;
    assert!(safe.save_safe);
    assert!(safe.warnings.is_empty(), "{:?}", safe.warnings);
    let unmarked = parse(
        "id = \"s\"
name = \"S\"
version = \"1\"
",
    )?;
    assert!(!unmarked.save_safe);
    let Err(error) = parse(
        "id = \"s\"
name = \"S\"
version = \"1\"
save_safe = \"yes\"
",
    ) else {
        panic!("accepted save_safe = \"yes\"");
    };
    assert!(error.to_string().contains("save_safe"), "{error}");
    Ok(())
}

#[test]
fn feature_settings_are_tables_of_whole_numbers() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_mods::manifest::{FEATURE_SETTINGS, FEATURES};
    assert!(
        FEATURES
            .iter()
            .any(|(name, _)| *name == "global-friend-exp")
    );
    assert!(
        FEATURE_SETTINGS
            .iter()
            .any(|setting| (setting.feature, setting.key) == ("global-friend-exp", "percent"))
    );
    let m = parse(
        "id = \"g\"\nname = \"G\"\nversion = \"1\"\nfeatures = [\"global-friend-exp\"]\n\n\
         [global-friend-exp]\npercent = 50\nshare = 3\n",
    )?;
    assert_eq!(m.features, ["global-friend-exp"]);
    assert_eq!(m.settings["global-friend-exp"]["percent"], 50);
    assert_eq!(m.settings["global-friend-exp"].len(), 1);
    assert_eq!(m.warnings.len(), 1, "{:?}", m.warnings);
    assert!(m.warnings[0].contains("share"), "{:?}", m.warnings);
    // Wrong types, ranges and shapes are warnings, never errors.
    for (bad, word) in [
        ("[global-friend-exp]\npercent = \"half\"\n", "whole number"),
        ("[global-friend-exp]\npercent = 2.5\n", "whole number"),
        ("[global-friend-exp]\npercent = -1\n", "outside"),
        ("global-friend-exp = 50\n", "table"),
        ("[camp-save]\npercent = 1\n", "not a setting"),
        ("[flying]\nheight = 3\n", "unknown key"),
    ] {
        let m = parse(&format!("id = \"g\"\nname = \"G\"\nversion = \"1\"\n{bad}"))?;
        assert!(m.settings.is_empty(), "{bad}: {:?}", m.settings);
        assert_eq!(m.warnings.len(), 1, "{bad}: {:?}", m.warnings);
        assert!(m.warnings[0].contains(word), "{bad}: {:?}", m.warnings);
    }
    Ok(())
}

#[test]
fn additions_take_an_alias_and_mods_name_an_items_file() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_mods::manifest::Addition;
    let m = parse(
        "id = \"a\"\nname = \"A\"\nversion = \"1\"\nitems = \"./items.toml\"\n\n\
         [[add]]\ntarget = \"1317#3.1\"\nfile = \"yuri-battle.bin\"\nalias = 0x40\n\n\
         [[add]]\ntarget = \"186@900\"\nfile = \"events/900.bin\"\n",
    )?;
    assert_eq!(m.items.as_deref(), Some("items.toml"));
    let Addition::File { alias, .. } = &m.adds[0].addition;
    assert_eq!(*alias, Some(0x40));
    let Addition::File { alias, file, .. } = &m.adds[1].addition;
    assert_eq!((*alias, file.as_str()), (None, "events/900.bin"));
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    for bad in [
        "items = \"../items.toml\"\n",
        "items = 3\n",
        "[[add]]\ntarget = \"1317#3.1\"\nfile = \"a\"\nalias = -1\n",
    ] {
        assert!(
            parse(&format!("id = \"a\"\nname = \"A\"\nversion = \"1\"\n{bad}")).is_err(),
            "{bad}"
        );
    }
    Ok(())
}
