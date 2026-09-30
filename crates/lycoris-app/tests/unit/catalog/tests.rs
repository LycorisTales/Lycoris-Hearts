use super::*;

fn row() -> ModelRow {
    ModelRow {
        entity: 1074,
        disk: 1585,
        slot: 1,
        address: "1585#0.1/1~0".into(),
        stored_bytes: 1024,
        classification: lycoris_formats::catalog::classify(DiskIndex(1585), GameBuild::Usa),
        named_by_item_table: false,
        name: None,
        structure: Some(ModelStructure {
            decoded_bytes: 2048,
            segments: 9,
            tags: [("FPS".to_owned(), 3), ("FSS".to_owned(), 1)]
                .into_iter()
                .collect(),
            face_data: None,
        }),
        error: None,
    }
}

#[test]
fn search_by_address_id_and_segment_counts() {
    let row = row();
    assert!(row.matches(""));
    assert!(row.matches("1585"));
    assert!(row.matches("#0.1"));
    assert!(row.matches("segments:9"));
    assert!(row.matches("fps:3"));
    assert!(row.matches("fps:* fss:1"));
    assert!(!row.matches("fps:4"));
    assert!(!row.matches("9999"));
}

/// The row carries the engine's own category and the id inside it; the
/// browser groups on this and never on a name.
/// A named row shows the game's own name and keeps the loader's number,
/// and the browser's search box finds it by that name.
#[test]
fn a_named_row_shows_the_games_own_name_beside_the_number() {
    let mut row = row();
    assert_eq!(row.name_label(), "Character 74");
    row.name = Some("Smilodon\u{2642}".to_owned());
    assert_eq!(row.name_label(), "Smilodon\u{2642}  ·  Character 74");
    assert!(row.label().starts_with("Smilodon\u{2642}  ·  Character 74"));
    assert!(row.matches("smilodon"));
    assert!(row.matches("74"));
    assert!(!row.matches("colossalizard"));
}

/// The Models browser's names are the game's own: the character roster for
/// group 0 and the enemy roster for group 1. Needs `LYCORIS_GAME_PATH`.
#[test]
fn the_models_browser_names_come_from_the_games_own_rosters() {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        return;
    };
    if !path.exists() {
        return;
    }
    let Ok(source) = lycoris_formats::source::open_source(&path, 512 * 1024 * 1024) else {
        return;
    };
    let Ok(names) =
        lycoris_session_assets::item_names::GameNames::load(source.as_ref(), GameBuild::Usa)
    else {
        return;
    };
    assert_eq!(entity_name(&names, 1), Some("Jack"));
    assert_eq!(entity_name(&names, 92), Some("Junzaburo"));
    assert_eq!(entity_name(&names, 1001), Some("Smilodon\u{2642}"));
    assert_eq!(entity_name(&names, 1085), Some("RoboStar"));
    // Objects, weapons and effects have no name table and keep the number.
    assert_eq!(entity_name(&names, 2001), None);
    assert_eq!(entity_name(&names, 3001), None);
}

#[test]
fn rows_carry_the_engine_category_and_its_own_id() {
    let row = row();
    assert_eq!(row.category(), Category::Character);
    // Disk 1585 is group 1: id = 1585 - 1511 = 74.
    assert_eq!(row.category_id(), Some(74));
    assert_eq!(row.category_label(), "Character 74");
    assert!(row.label().starts_with("Character 74"));
    assert!(row.matches("74"));
    assert!(row.classification.evidence.contains("entity file lookup"));
    // No face data read yet: nothing is confirmed and nothing conflicts.
    assert!(row.confirmations().is_empty());
    assert!(!row.has_conflict());
}

#[test]
fn an_entry_address_drops_its_traversal_steps() {
    assert_eq!(entry_of("1585#0.1/1~0"), "1585#0.1");
    assert_eq!(entry_of("1585#0.1"), "1585#0.1");
}

#[test]
fn unscanned_rows_never_match_a_structural_term() {
    let mut row = row();
    row.structure = None;
    assert!(row.matches("1585"));
    assert!(!row.matches("segments:9"));
}

#[test]
fn tag_names_keep_unknown_bytes_visible() {
    assert_eq!(tag_name(*b"FPS\0"), "FPS");
    assert_eq!(tag_name(*b"RLF2"), "RLF2");
    assert_eq!(tag_name([0x01, b'A', 0, 0]), ".A");
}

#[test]
fn whole_slot_containers_are_named_and_chains_are_walked() {
    let mut collision = b"RTA\0".to_vec();
    collision.extend_from_slice(&[0xff; 16]);
    assert_eq!(detect_formats(&collision), (vec!["RTA".to_owned()], None));
    let mut chain = b"FPS\0".to_vec();
    chain.extend_from_slice(&[0; 12]);
    assert_eq!(detect_formats(&chain), (vec!["FPS".to_owned()], None));
    let (formats, note) = detect_formats(&[0x01, 0x02, 0x03]);
    assert!(formats.is_empty());
    assert!(note.is_some_and(|note| note.contains("no recognised container")));
}

#[test]
fn map_rows_filter_on_named_formats_only_after_a_scan() {
    let mut row = MapRow {
        map: 754,
        disk: 960,
        stored_bytes: 10,
        present_slots: [true; 9],
        slots: None,
        error: None,
    };
    assert!(row.matches("754"));
    assert!(!row.matches("rlf2"));
    row.slots = Some(vec![SlotFacts {
        slot: 3,
        decoded_bytes: 4,
        formats: vec!["RLF2".into(), "DNAL".into()],
        note: None,
    }]);
    assert!(row.matches("rlf2"));
    assert_eq!(row.named_formats(), vec!["RLF2", "DNAL"]);
    assert!(!row.matches("seqw"));
}
