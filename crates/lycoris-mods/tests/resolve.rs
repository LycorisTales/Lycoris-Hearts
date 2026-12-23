mod common;
use common::{TempDir, TestResult, manifest};
use lycoris_mods::{discover::discover, resolve::resolve};
use std::collections::BTreeSet;

fn off(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn switches_duplicates_and_requires() -> TestResult {
    let dir = TempDir::new("resolve-requires")?;
    dir.write("1-base/mod.toml", manifest("base", &[], &[]).as_bytes())?;
    dir.write("2-mid/mod.toml", manifest("mid", &["base"], &[]).as_bytes())?;
    dir.write("3-top/mod.toml", manifest("top", &["mid"], &[]).as_bytes())?;
    dir.write("4-dup/mod.toml", manifest("base", &[], &[]).as_bytes())?;
    dir.write(
        "5-lonely/mod.toml",
        manifest("lonely", &["absent"], &[]).as_bytes(),
    )?;
    dir.write("6-off/mod.toml", manifest("off", &[], &[]).as_bytes())?;

    let all_on = resolve(discover(dir.path()), &off(&["off"]));
    let active: Vec<&str> = all_on
        .mods
        .iter()
        .filter(|m| m.active)
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(active, ["base", "mid", "top"]);
    assert!(
        all_on.mods[3]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("already used by `1-base`"))
    );
    assert!(
        all_on.mods[4]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("not in the mods folder"))
    );
    assert!(!all_on.mods[5].enabled && !all_on.mods[5].active);

    // Switching off the base carries down the chain.
    let base_off = resolve(discover(dir.path()), &off(&["base", "off"]));
    assert!(base_off.mods.iter().all(|m| !m.active));
    assert!(
        base_off.mods[1]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("switched off"))
    );
    assert!(
        base_off.mods[2]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("`mid`"))
    );
    assert_ne!(all_on.fingerprint, base_off.fingerprint);
    assert!(!all_on.summary().is_empty());
    Ok(())
}

#[test]
fn same_target_clash_later_wins_and_overlaps_keep_both() -> TestResult {
    let dir = TempDir::new("resolve-clash")?;
    dir.write(
        "a/mod.toml",
        manifest(
            "a",
            &[],
            &[("1207#0.1/1", "x.bin"), ("1207#0.2/1", "x.bin")],
        )
        .as_bytes(),
    )?;
    dir.write("a/x.bin", b"from a")?;
    dir.write(
        "b/mod.toml",
        manifest("b", &[], &[("1207#0.01/1", "y.bin"), ("1207#0.2", "y.bin")]).as_bytes(),
    )?;
    dir.write("b/y.bin", b"from b")?;

    let r = resolve(discover(dir.path()), &BTreeSet::new());
    let ops: Vec<(usize, &str)> = r
        .operations
        .iter()
        .map(|o| (o.mod_index, o.target.as_str()))
        .collect();
    assert_eq!(
        ops,
        [(0, "1207#0.2/1"), (1, "1207#0.01/1"), (1, "1207#0.2")]
    );
    assert_eq!(
        &*r.operations[1].piece().ok_or("no piece")?.bytes()?,
        b"from b"
    );
    assert_eq!(r.clashes.len(), 1);
    assert_eq!((r.clashes[0].winner, r.clashes[0].loser), (1, 0));
    assert_eq!(r.overlaps.len(), 1);
    assert!(r.overlaps[0].later_is_parent);
    assert!(!r.is_empty());
    Ok(())
}

#[test]
fn bad_targets_and_missing_files_are_skipped() -> TestResult {
    let dir = TempDir::new("resolve-skip")?;
    let replaces = [
        ("1207#0.1/1:0", "x.bin"),
        ("characters/nobody/model-1/package", "x.bin"),
        ("1207#0.1/1", "missing.bin"),
        ("1207#0", "x.bin"),
        ("12x", "x.bin"),
        ("1207#0.1/1~0", "x.bin"),
    ];
    dir.write("m/mod.toml", manifest("m", &[], &replaces).as_bytes())?;
    dir.write("m/x.bin", b"x")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    assert_eq!(r.operations.len(), 1);
    assert_eq!(r.operations[0].target, "1207#0.1/1~0");
    let reasons: Vec<&str> = r.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert_eq!(reasons.len(), 5, "{reasons:?}");
    assert!(reasons[0].contains("chain segment"));
    assert!(reasons[1].contains("nobody"));
    assert!(reasons[2].contains("missing.bin"));
    assert!(reasons[3].contains("kind region"));
    assert!(reasons[4].contains("not a valid address"));
    assert!(r.mods[0].active, "skipped pieces do not switch the mod off");
    Ok(())
}

#[test]
fn fingerprint_follows_content() -> TestResult {
    let dir = TempDir::new("resolve-fingerprint")?;
    dir.write(
        "m/mod.toml",
        manifest("m", &[], &[("1207", "x.bin")]).as_bytes(),
    )?;
    dir.write("m/x.bin", b"one")?;
    let first = resolve(discover(dir.path()), &BTreeSet::new());
    let again = resolve(discover(dir.path()), &BTreeSet::new());
    assert_eq!(first.fingerprint, again.fingerprint);
    let hash = first.mods[0].content_hash;
    let package_hash = discover(dir.path())[0]
        .package
        .as_ref()
        .map_err(|e| e.clone())?
        .content_hash()?;
    assert_eq!(
        hash,
        Some(package_hash),
        "resolver and package agree on the content hash"
    );

    // A whole file counts by its size and time: a new size always shows.
    dir.write("m/x.bin", b"three")?;
    let changed = resolve(discover(dir.path()), &BTreeSet::new());
    assert_ne!(first.fingerprint, changed.fingerprint);

    let none = resolve(Vec::new(), &BTreeSet::new());
    let switched_off = resolve(discover(dir.path()), &off(&["m"]));
    assert!(none.is_empty() && switched_off.is_empty());
    assert_eq!(none.fingerprint, switched_off.fingerprint);
    Ok(())
}

#[test]
fn patches_clash_per_field() -> TestResult {
    use lycoris_mods::resolve::{Change, ModTarget};
    let dir = TempDir::new("resolve-patch")?;
    let head = |id: &str| format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1\"\n");
    dir.write(
        "a/mod.toml",
        format!(
            "{}\n[[patch]]\ntarget = \"item:5\"\nfield = \"model\"\nvalue = 1\n\n\
             [[patch]]\ntarget = \"item:5\"\nfield = \"kind\"\nvalue = 2\n\n\
             [[add]]\ntarget = \"sound:3/99000001\"\nfile = \"a.seqw\"\nlanguage = \"english\"\n",
            head("a")
        )
        .as_bytes(),
    )?;
    dir.write("a/a.seqw", b"a")?;
    dir.write(
        "b/mod.toml",
        format!(
            "{}\n[[patch]]\ntarget = \"item:5\"\nfield = \"model\"\nvalue = 9\n\n\
             [[add]]\ntarget = \"sound:3/99000001\"\nfile = \"b.seqw\"\nlanguage = \"japanese\"\n\n\
             [[patch]]\ntarget = \"1207#0.1\"\nfield = \"model\"\nvalue = 1\n\n\
             [[replace]]\ntarget = \"item:5\"\nfile = \"x.bin\"\n\n\
             [[add]]\ntarget = \"sound:3/99000002\"\nfile = \"b.seqw\"\n",
            head("b")
        )
        .as_bytes(),
    )?;
    dir.write("b/b.seqw", b"b")?;
    dir.write("b/x.bin", b"x")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    // a's model patch loses to b's; a's kind patch stays; the same new alias
    // in two languages is two clips.
    assert_eq!(r.clashes.len(), 1, "{:?}", r.clashes);
    assert_eq!((r.clashes[0].winner, r.clashes[0].loser), (1, 0));
    assert_eq!(r.operations.len(), 4, "{:?}", r.operations);
    assert!(r.operations.iter().any(|o| o.what == ModTarget::Item(5)
        && matches!(&o.change, Change::Patch(edit) if edit.part() == "field kind")));
    assert_eq!(
        r.operations
            .iter()
            .filter(|o| matches!(o.change, Change::Add(_)))
            .count(),
        2
    );
    // Skipped: a field patch on a non-item target, a [[replace]] of one item
    // record, and a new voice clip without a language.
    let reasons: Vec<&str> = r.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert!(
        reasons.iter().any(|r| r.contains("item record (item:")),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r.contains("[[patch]]")),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r.contains("needs language")),
        "{reasons:?}"
    );
    Ok(())
}

#[test]
fn friendly_names_are_the_same_targets_as_their_addresses() -> TestResult {
    let dir = TempDir::new("resolve-friendly")?;
    dir.write(
        "a/mod.toml",
        manifest("a", &[], &[("characters/jack/model-1/package", "x.bin")]).as_bytes(),
    )?;
    dir.write("a/x.bin", b"a")?;
    dir.write(
        "b/mod.toml",
        manifest("b", &[], &[("1207#0.1/1", "x.bin")]).as_bytes(),
    )?;
    dir.write("b/x.bin", b"b")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    // The same target written two ways is one target: the later mod wins.
    assert_eq!(r.clashes.len(), 1, "{:?}", r.clashes);
    assert_eq!(r.operations.len(), 1);
    assert_eq!(r.operations[0].mod_index, 1);
    Ok(())
}

#[test]
fn pieces_for_different_releases_do_not_clash() -> TestResult {
    let dir = TempDir::new("resolve-release")?;
    dir.write(
        "m/mod.toml",
        "id = \"m\"\nname = \"m\"\nversion = \"1\"\n\n\
         [[replace]]\ntarget = \"189@35\"\nfile = \"usa.bin\"\nrelease = \"usa\"\n\n\
         [[replace]]\ntarget = \"189@35\"\nfile = \"japan.bin\"\nrelease = \"japan\"\n"
            .as_bytes(),
    )?;
    dir.write("m/usa.bin", b"u")?;
    dir.write("m/japan.bin", b"j")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    assert!(r.clashes.is_empty(), "{:?}", r.clashes);
    assert_eq!(r.operations.len(), 2);
    Ok(())
}

#[test]
fn a_mod_for_another_release_is_not_used_and_is_not_a_problem() -> TestResult {
    use lycoris_mods::{manifest::Release, resolve::resolve_for_release};
    let dir = TempDir::new("resolve-mod-release")?;
    dir.write(
        "a-remix/mod.toml",
        "id = \"remix\"\nname = \"R\"\nversion = \"1\"\nrelease = \"usa\"\n".as_bytes(),
    )?;
    dir.write(
        "b-addon/mod.toml",
        manifest("addon", &["remix"], &[]).as_bytes(),
    )?;
    // Unchecked (no disc known) and on the USA disc: both apply.
    for r in [
        resolve(discover(dir.path()), &BTreeSet::new()),
        resolve_for_release(discover(dir.path()), &BTreeSet::new(), Some(Release::Usa)),
    ] {
        assert!(r.mods.iter().all(|m| m.active), "{:?}", r.mods);
        assert_eq!(r.mods[0].release, Some(Release::Usa));
    }
    // On the Japanese disc (or one that is neither): not used, with the
    // release as the reason, and only the mod needing it is a problem.
    for disc in [Some(Release::Japan), None] {
        let r = resolve_for_release(discover(dir.path()), &BTreeSet::new(), disc);
        assert!(!r.mods[0].active);
        assert_eq!(r.mods[0].reason.as_deref(), Some("for the USA release"));
        assert!(!r.mods[1].active);
        assert!(
            r.mods[1]
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("for the USA release")),
            "{:?}",
            r.mods[1].reason
        );
        let owners: Vec<Option<usize>> = r.skipped.iter().map(|s| s.mod_index).collect();
        assert_eq!(owners, [Some(1)], "{:?}", r.skipped);
    }
    // Switched off stays "switched off".
    let r = resolve_for_release(discover(dir.path()), &off(&["remix"]), Some(Release::Japan));
    assert_eq!(r.mods[0].reason.as_deref(), Some("switched off"));
    Ok(())
}

#[test]
fn additions_apply_before_what_lies_inside_them() -> TestResult {
    use lycoris_mods::resolve::{Change, ModTarget};
    let dir = TempDir::new("resolve-add-order")?;
    dir.write(
        "m/mod.toml",
        "id = \"m\"\nname = \"m\"\nversion = \"1\"\n\n\
         [[replace]]\ntarget = \"186@900/1~0\"\nfile = \"script.bin\"\n\n\
         [[replace]]\ntarget = \"186@500/1~0\"\nfile = \"script.bin\"\n\n\
         [[add]]\ntarget = \"1207#0.45\"\nfile = \"model.bin\"\n\n\
         [[add]]\ntarget = \"186@900\"\nfile = \"event.bin\"\n\n\
         [[add]]\ntarget = \"1207#1.45\"\nfile = \"field.bin\"\n\n\
         [[add]]\ntarget = \"1317#3.1\"\nfile = \"field.bin\"\nalias = 0x40\n\n\
         [[add]]\ntarget = \"191@510\"\nfile = \"event.bin\"\n\n\
         [[add]]\ntarget = \"186@500/20~0\"\nfile = \"script.bin\"\n\n\
         [[add]]\ntarget = \"186@500/20~0/0\"\nfile = \"script.bin\"\n\n\
         [[add]]\ntarget = \"45\"\nfile = \"event.bin\"\n"
            .as_bytes(),
    )?;
    for file in ["script.bin", "model.bin", "event.bin", "field.bin"] {
        dir.write(&format!("m/{file}"), file.as_bytes())?;
    }
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    let order: Vec<&str> = r.operations.iter().map(|o| o.target.as_str()).collect();
    assert_eq!(
        order,
        [
            "186@500/1~0",
            "186@900",
            "1207#1.45",
            "1317#3.1",
            "191@510",
            "186@500/20~0",
            "186@500/20~0/0",
            "1207#0.45",
            "186@900/1~0",
        ]
    );
    assert!(matches!(r.operations[7].change, Change::AddModel { .. }));
    assert_eq!(r.operations[3].alias, Some(0x40));
    // A whole disc file is replaced, not added.
    let skipped: Vec<&str> = r
        .skipped
        .iter()
        .filter_map(|s| s.target.as_deref())
        .collect();
    assert_eq!(skipped, ["45"], "{:?}", r.skipped);
    assert!(
        r.operations
            .iter()
            .all(|o| matches!(o.what, ModTarget::Disc(_)))
    );
    Ok(())
}

#[test]
fn sources_are_compiled_or_kept_as_text_and_items_come_after_replacements() -> TestResult {
    use lycoris_mods::resolve::{Change, ModTarget};
    use lycoris_mods::sources::SourceKind;
    let dir = TempDir::new("resolve-sources")?;
    dir.write(
        "m/mod.toml",
        "id = \"m\"\nname = \"m\"\nversion = \"1\"\nitems = \"items.toml\"\n\n\
         [[patch]]\ntarget = \"item:3\"\nfield = \"model\"\nvalue = 5\n\n\
         [[replace]]\ntarget = \"186@500/13~0/0\"\nfile = \"events/500/13/script.evds\"\n\n\
         [[replace]]\ntarget = \"204@60\"\nfile = \"messages/204-60.txt\"\n\n\
         [[replace]]\ntarget = \"builtin/ui/settings-text\"\nfile = \"settings.txt\"\n\n\
         [[replace]]\ntarget = \"23\"\nfile = \"other.items.toml\"\n\n\
         [[add]]\ntarget = \"186@500/20~0/1\"\nfile = \"new.txt\"\n\n\
         [[add]]\ntarget = \"186@500/21~0/0\"\nfile = \"broken.evds\"\n\n\
         [[add]]\ntarget = \"186@500/22\"\nfile = \"broken.evds\"\n"
            .as_bytes(),
    )?;
    dir.write("m/events/500/13/script.evds", b"any text: compiled at load")?;
    dir.write("m/messages/204-60.txt", "{page}Bio".as_bytes())?;
    dir.write("m/settings.txt", b"[ui]\nkey = \"x\"\n")?;
    dir.write("m/other.items.toml", b"")?;
    dir.write("m/new.txt", b"text")?;
    dir.write("m/broken.evds", b"this is not a script\n")?;
    dir.write("m/items.toml", b"[[item]]\nnumber = 3\nname = \"Stick\"\n")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    let order: Vec<&str> = r.operations.iter().map(|o| o.target.as_str()).collect();
    assert_eq!(
        order,
        [
            "186@500/13~0/0",
            "204@60",
            "builtin/ui/settings-text",
            "items (items.toml, disc file 23)",
            "items (items.toml, disc file 24)",
            "item:3",
        ],
        "{:?}",
        r.skipped
    );
    assert!(matches!(
        &r.operations[0].change,
        Change::Source { kind: SourceKind::Script, text } if text.starts_with("any text")
    ));
    assert!(matches!(
        &r.operations[1].change,
        Change::Source {
            kind: SourceKind::Messages,
            ..
        }
    ));
    // A built-in takes its file as it is.
    assert!(matches!(r.operations[2].change, Change::Replace(_)));
    assert!(matches!(
        (&r.operations[3].what, &r.operations[3].change),
        (ModTarget::Disc(_), Change::Items { names: false, .. })
    ));
    assert!(matches!(
        r.operations[4].change,
        Change::Items { names: true, .. }
    ));
    // Skipped, each with its reason: an items file in a [[replace]], a
    // message text as a new member, and a script that does not compile.
    let skipped: Vec<(&str, &str)> = r
        .skipped
        .iter()
        .map(|s| (s.target.as_deref().unwrap_or(""), s.reason.as_str()))
        .collect();
    assert_eq!(skipped.len(), 4, "{skipped:?}");
    assert!(skipped[0].1.contains("`items`"), "{skipped:?}");
    assert!(skipped[1].1.contains("message text"), "{skipped:?}");
    assert!(skipped[2].1.contains("broken.evds"), "{skipped:?}");
    assert!(skipped[3].1.contains("~0/0"), "{skipped:?}");
    // A broken items.toml is skipped too; the rest of the mod applies.
    dir.write("m/items.toml", b"[[item]]\nnumber = \"three\"\n")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    assert!(
        r.skipped
            .iter()
            .any(|s| s.target.as_deref() == Some("items (items.toml)")),
        "{:?}",
        r.skipped
    );
    assert!(r.mods[0].active);
    Ok(())
}

#[test]
fn settings_and_sources_count_in_the_content_hash() -> TestResult {
    let dir = TempDir::new("resolve-settings")?;
    dir.write(
        "m/mod.toml",
        "id = \"m\"\nname = \"m\"\nversion = \"1\"\nfeatures = [\"global-friend-exp\"]\n\
         items = \"items.toml\"\n\n[global-friend-exp]\npercent = 25\n\n\
         [[add]]\ntarget = \"186@900\"\nfile = \"event.bin\"\n"
            .as_bytes(),
    )?;
    dir.write("m/items.toml", b"[[item]]\nnumber = 3\n")?;
    dir.write("m/event.bin", b"event")?;
    let first = resolve(discover(dir.path()), &BTreeSet::new());
    assert_eq!(first.mods[0].settings["global-friend-exp"]["percent"], 25);
    let package_hash = discover(dir.path())[0]
        .package
        .as_ref()
        .map_err(|e| e.clone())?
        .content_hash()?;
    assert_eq!(first.mods[0].content_hash, Some(package_hash));
    let named = discover(dir.path())[0]
        .package
        .as_ref()
        .map_err(|e| e.clone())?
        .named_files()?;
    assert_eq!(named, ["event.bin", "items.toml"]);
    dir.write("m/items.toml", b"[[item]]\nnumber = 4\n")?;
    let changed = resolve(discover(dir.path()), &BTreeSet::new());
    assert_ne!(first.fingerprint, changed.fingerprint);
    dir.write("m/event.bin", b"other")?;
    let again = resolve(discover(dir.path()), &BTreeSet::new());
    assert_ne!(changed.fingerprint, again.fingerprint);
    Ok(())
}

#[test]
fn an_added_equipment_model_is_an_add_of_a_new_number() -> TestResult {
    use lycoris_mods::resolve::{Change, ModTarget};
    let dir = TempDir::new("resolve-equipment")?;
    dir.write(
        "a/mod.toml",
        b"id = \"a\"\nname = \"a\"\nversion = \"1\"\n\n\
          [[add]]\ntarget = \"equipment:3187\"\nfile = \"key.kod\"\n\n\
          [[add]]\ntarget = \"equipment:3186\"\nfile = \"key.kod\"\n\n\
          [[replace]]\ntarget = \"equipment:3188\"\nfile = \"key.kod\"\n",
    )?;
    dir.write("a/key.kod", b"Kods")?;
    let r = resolve(discover(dir.path()), &BTreeSet::new());
    assert_eq!(r.operations.len(), 1, "{:?}", r.operations);
    assert!(
        r.operations[0].what == ModTarget::Equipment(3187)
            && matches!(r.operations[0].change, Change::Add(_))
    );
    // The disc's own band is not added to, and a model is not replaced.
    let reasons: Vec<&str> = r.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("not an added equipment number")),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r.contains("is an [[add]]")),
        "{reasons:?}"
    );
    Ok(())
}
