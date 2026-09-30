use super::*;

/// The game's own name tables, from the disc `LYCORIS_GAME_PATH` points at.
/// `None` when no source is configured, so a name test skips rather than
/// asserting against invented data.
pub(crate) fn disc_names() -> Option<std::sync::Arc<lycoris_session_assets::item_names::GameNames>>
{
    let path = std::path::PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
    if !path.exists() {
        return None;
    }
    let source = lycoris_formats::source::open_source(&path, 512 * 1024 * 1024).ok()?;
    lycoris_session_assets::item_names::GameNames::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
    )
    .ok()
    .map(std::sync::Arc::new)
}

/// The provider names the same items the profile page shows for Jack,
/// Ganz and Junzaburo at the game start.
#[test]
fn the_pages_item_rows_are_the_games_own_names() {
    let Some(names) = disc_names() else {
        return;
    };
    let presets = PresetProfiles {
        names: Some(names),
        ..Default::default()
    };
    assert_eq!(presets.item_label(81), "Iron Edge");
    assert_eq!(presets.item_label(338), "Handmade Tunic");
    assert_eq!(presets.item_label(584), "Skill Upper");
    assert_eq!(presets.item_label(586), "Luck Bracelet");
    assert_eq!(presets.item_label(823), "Herb Extract");
    assert_eq!(presets.item_label(282), "Winner Ruling");
    assert_eq!(
        presets
            .names
            .as_ref()
            .and_then(|names| names.enemy_name(1001)),
        Some("Smilodon♂")
    );
    // The empty slot and an item the table does not name keep the old
    // wording, which is what the debug-ui tooltip always shows.
    assert_eq!(presets.item_label(0), "Empty");
    assert_eq!(presets.item_kind_and_number(81), "Item 81");
}

#[test]
fn names_that_escape_the_directory_are_refused() {
    assert!(validate_name("fresh").is_ok());
    assert!(validate_name("").is_err());
    assert!(validate_name("../evil").is_err());
    assert!(validate_name("a/b").is_err());
    assert!(validate_name("trailing ").is_err());
}

/// The refusal is written for the player: "Level is set by the game". The
/// accessor that makes it read-only is still there, but only where a
/// developer asked for it.
#[test]
fn a_read_only_field_is_refused_in_plain_words() {
    let mut profile = GameProfile::default();
    match set_stat(&mut profile, 1, "level", Some(5)) {
        Err(error) => {
            assert!(error.starts_with("Level is set by the game"), "{error}");
            assert_eq!(
                error.contains("character parameter 012"),
                crate::shell::DEBUG_UI,
                "provenance belongs to debug-ui only: {error}"
            );
        }
        Ok(()) => panic!("Level has no character parameter store arm and must be refused"),
    }
    assert!(profile.characters.is_empty());
}

/// Nothing a release build prints may carry an address, an accessor name or
/// a hex offset. The field table is where those would leak in, so it is
/// checked directly rather than by reading the widgets.
#[test]
fn every_field_has_a_plain_name_with_no_engine_words_in_it() {
    for field in PERSONAL_FIELDS {
        let display = field.display;
        assert!(!display.is_empty(), "{}", field.key);
        assert!(
            !display.contains("0x") && !display.contains('+'),
            "{}: {display} carries an address",
            field.key
        );
        assert!(
            !display.contains("character parameter") && !display.contains("character data"),
            "{}: {display} names engine code",
            field.key
        );
        assert_eq!(
            field.is_named(),
            !display.starts_with("Unnamed"),
            "{}: {display}",
            field.key
        );
    }
    // Every group a field claims must be one the page can print.
    for field in PERSONAL_FIELDS {
        assert!(FieldGroup::ALL.contains(&field.group), "{}", field.key);
    }
}

#[test]
fn the_grouped_rows_cover_every_field_exactly_once() {
    let profile = GameProfile::default();
    let grouped = stat_rows_grouped(&profile, 1);
    let total: usize = grouped.iter().map(|(_, rows)| rows.len()).sum();
    assert_eq!(total, PERSONAL_FIELDS.len());
    let mut seen: Vec<&str> = grouped
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|row| row.field.key))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), PERSONAL_FIELDS.len());
}

/// The name comes out of the record the session holds, at the same `+0x2C`
/// the dialogue name plate reads, so a page and a name plate agree.
#[test]
fn a_roster_name_is_decoded_from_the_records_own_glyph_words() {
    let Some(table) = glyph_table() else {
        println!("skipped: the embedded English glyph table did not parse");
        return;
    };
    // Find the glyph words for "Jack" in the reviewed table, then plant
    // them where the roster keeps a name.
    let mut words = Vec::new();
    for wanted in ["J", "a", "c", "k"] {
        let Some(word) = (1..u16::MAX).find(|word| table.get(*word) == Some(wanted)) else {
            println!("skipped: the glyph table has no `{wanted}`");
            return;
        };
        words.push(word);
    }
    let mut bytes = [0u8; lycoris_engine::personal::PERSONAL_BYTES];
    for (index, word) in words.iter().enumerate() {
        let at = ROSTER_NAME_OFFSET + index * 2;
        bytes[at..at + 2].copy_from_slice(&word.to_le_bytes());
    }
    let record = match PersonalData::from_bytes(&bytes) {
        Ok(record) => record,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(character_name_from_record(&record).as_deref(), Some("Jack"));
    let empty = PersonalData::cleared();
    assert_eq!(character_name_from_record(&empty), None);
}

#[test]
fn the_page_never_prints_a_bare_number_for_a_person_a_flag_or_a_value() {
    assert_eq!(character_label(None, 92), "Character 92");
    assert_eq!(party_slot_label(None, 0), "Nobody");
    assert_eq!(flag_label(4736), "Flag 4736");
    assert_eq!(
        flag_label(220),
        "Flag 220 — In battle",
        "a flag the evidence names is named"
    );
    assert_eq!(global_value_label(17), "Last item result (17)");
    assert_eq!(global_value_label(200), "Value 200");
    assert_eq!(item_label(None, 0), "Empty");
    assert_eq!(item_label(None, 81), "Item 81");
    assert_eq!(world_clock_label(0), "Day 0, 00:00");
    // 8,424,000 ticks is the state a new game starts at.
    assert_eq!(world_clock_label(8_424_000), "Day 1, 15:00");
}

/// One identity per source, made of characters a file name accepts.
#[test]
fn the_game_start_cache_is_keyed_by_the_source_it_came_from() {
    let one = source_identity("Usa", "revision-a");
    let two = source_identity("Usa", "revision-b");
    let three = source_identity("Japan", "revision-a");
    assert_ne!(one, two);
    assert_ne!(one, three);
    assert_eq!(one, source_identity("Usa", "revision-a"));
    assert_eq!(one.len(), 16);
    assert!(one.chars().all(|c| c.is_ascii_alphanumeric()));
    assert!(cached_game_start_path("../escape").is_none());
}

#[test]
fn resetting_a_character_restores_the_game_starts_own_entry() {
    let mut start = GameProfile::default();
    assert!(set_stat(&mut start, 92, "money", Some(100)).is_ok());
    let mut edited = start.clone();
    assert!(set_stat(&mut edited, 92, "money", Some(9_999)).is_ok());
    assert!(reset_character_to_game_start(&mut edited, 92, Some(&start)));
    assert_eq!(edited, start);
    // With no Game start document the statements are dropped instead, and
    // the base state — the same game start — applies.
    assert!(reset_character_to_game_start(&mut edited, 92, None));
    assert!(edited.characters.is_empty());
}

#[test]
fn the_debug_preset_is_offered_only_by_a_debug_ui_build() {
    assert!(Preset::GameStart.shown());
    assert!(Preset::Blank.shown());
    assert_eq!(Preset::Debug.shown(), crate::shell::DEBUG_UI);
    assert_eq!(Preset::GameStart.display(), "Game start (fresh)");
    for preset in Preset::ALL {
        assert!(!preset.explanation().is_empty());
        assert!(!preset.display().contains("r1"));
    }
}

#[test]
fn a_stat_outside_the_engine_clamp_is_refused() {
    let mut profile = GameProfile::default();
    assert!(set_stat(&mut profile, 1, "money", Some(100_000_000)).is_err());
    assert!(set_stat(&mut profile, 1, "money", Some(99_999_999)).is_ok());
    assert_eq!(
        profile
            .characters
            .get(&1)
            .and_then(|c| c.fields.get("money")),
        Some(&99_999_999)
    );
}

#[test]
fn the_flag_array_stops_at_8192() {
    let mut profile = GameProfile::default();
    assert!(set_flag(&mut profile, 8191, Some(true)).is_ok());
    assert!(set_flag(&mut profile, 8192, Some(true)).is_err());
    assert_eq!(set_flag_range(&mut profile, 1750, 1759, Some(true)), Ok(10));
    assert_eq!(profile.flags.len(), 11);
}

#[test]
fn a_flag_page_pairs_the_base_state_with_the_profile() {
    let mut base = lycoris_engine::flags::EventFlags::from_words([0; 256]);
    base.set(100, true);
    let mut profile = GameProfile::default();
    let _ = set_flag(&mut profile, 101, Some(true));
    let page = flag_page(&profile, &base, 99, 4);
    assert_eq!(page.len(), 4);
    assert!(!page[0].effective());
    assert!(page[1].effective() && page[1].stated.is_none());
    assert!(page[2].effective() && page[2].stated == Some(true));
}
