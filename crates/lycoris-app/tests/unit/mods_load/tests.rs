use super::*;

fn set(mods: &[(&str, &str)], fingerprint: Option<&str>) -> ModSet {
    ModSet {
        mods: mods
            .iter()
            .map(|(key, version)| ModRecord {
                key: (*key).to_owned(),
                version: (*version).to_owned(),
            })
            .collect(),
        fingerprint: fingerprint.map(str::to_owned),
    }
}

#[test]
fn same_mod_set_loads() {
    let mods = set(&[("x", "1.0")], Some("ab"));
    assert_eq!(mod_set_difference(&mods, &mods.clone()), None);
    assert_eq!(
        mod_set_difference(&ModSet::default(), &ModSet::default()),
        None
    );
}

#[test]
fn different_mod_set_names_both_sides() {
    let saved = set(&[("X", "1.0"), ("Y", "")], Some("ab"));
    assert_eq!(
        mod_set_difference(&saved, &ModSet::default()).as_deref(),
        Some("This state was saved with mods X 1.0, Y; now active: none.")
    );
    assert_eq!(
        mod_set_difference(&ModSet::default(), &saved).as_deref(),
        Some("This state was saved with no mods; now active: X 1.0, Y.")
    );
}

#[test]
fn changed_mod_files_are_named() {
    let saved = set(&[("X", "1.0")], Some("ab"));
    let active = set(&[("X", "1.0")], Some("cd"));
    let message = mod_set_difference(&saved, &active).unwrap_or_default();
    assert!(
        message.contains("X 1.0") && message.contains("changed"),
        "{message}"
    );
}

#[test]
fn sidecar_round_trips_and_names_missing_mods() {
    let mods = set(&[("a mod", "1.0"), ("b", "")], None).mods;
    let parsed = parse_sidecar(&sidecar_text(&mods));
    assert_eq!(parsed, mods);
    let active = set(&[("b", "2")], None).mods;
    let none_safe = BTreeSet::new();
    let missing = missing_mods(&parsed, &active, &none_safe);
    assert_eq!(missing, ["a mod 1.0", "b (now 2)"]);
    assert_eq!(
        missing_warning(3, &missing).as_deref(),
        Some(
            "Slot 3 was saved with mods that are not active now: a mod 1.0, b (now 2). Loading it anyway."
        )
    );
    assert_eq!(
        missing_warning(3, &missing_mods(&parsed, &mods, &none_safe)),
        None
    );
    // A recorded mod now marked save-safe is not missing.
    let safe = BTreeSet::from(["a mod".to_owned()]);
    assert_eq!(missing_mods(&parsed, &active, &safe), ["b (now 2)"]);
}

#[test]
fn sidecar_sits_beside_the_slot() {
    assert_eq!(
        sidecar_path(Path::new("saves/eng/slot-03.lycorissave")),
        Path::new("saves/eng/slot-03.mods.txt")
    );
}
