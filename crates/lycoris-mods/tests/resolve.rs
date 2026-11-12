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
