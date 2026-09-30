use super::*;
use lycoris_formats::source::open_source;
use std::path::PathBuf;

fn game_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .filter(|path| path.exists())
}

fn names() -> Option<GameNames> {
    let path = game_path()?;
    let source = open_source(&path, 512 * 1024 * 1024).ok()?;
    GameNames::load(source.as_ref(), GameBuild::Usa).ok()
}

#[test]
fn the_item_name_table_is_disc_file_24_and_the_roster_pair_18_and_19() {
    assert_eq!(parameter_disk(ITEM_NAME_KIND), Some(DiskIndex(24)));
    assert_eq!(parameter_disk(ROSTER_KIND), Some(DiskIndex(18)));
    assert_eq!(parameter_disk(ENEMY_KIND), Some(DiskIndex(19)));
    assert_eq!(parameter_disk(8), None);
}

#[test]
fn the_japanese_release_narrows_every_name_record() {
    assert_eq!(item_layout(GameBuild::Usa).stride, 42);
    assert_eq!(item_layout(GameBuild::Usa).words, 21);
    assert_eq!(item_layout(GameBuild::Japan).stride, 32);
    assert_eq!(item_layout(GameBuild::Japan).words, 16);
    assert_eq!(roster_layout(GameBuild::Usa).stride, 0x23c);
    assert_eq!(roster_layout(GameBuild::Usa).words, 16);
    assert_eq!(roster_layout(GameBuild::Japan).stride, 0x22c);
    assert_eq!(roster_layout(GameBuild::Japan).words, 8);
    assert_eq!(enemy_layout(GameBuild::Usa).stride, 108);
    assert_eq!(enemy_layout(GameBuild::Japan).stride, 92);
    for build in [GameBuild::Usa, GameBuild::Japan, GameBuild::Debug] {
        assert_eq!(roster_layout(build).offset, 0x2c);
        assert_eq!(enemy_layout(build).offset, 0x2c);
        assert_eq!(item_layout(build).offset, 0);
    }
}

#[test]
fn the_usa_disc_names_the_items_the_game_shows() {
    let Some(names) = names() else {
        return;
    };
    assert_eq!(names.item_count(), ITEM_COUNT);
    // Jack's four worn rows and one carried row at the game start, and
    assert_eq!(names.item_name(81), Some("Iron Edge"));
    assert_eq!(names.item_name(338), Some("Handmade Tunic"));
    assert_eq!(names.item_name(584), Some("Skill Upper"));
    assert_eq!(names.item_name(586), Some("Luck Bracelet"));
    assert_eq!(names.item_name(823), Some("Herb Extract"));
    assert_eq!(names.item_name(282), Some("Winner Ruling"));
    // Ganz's rows.
    assert_eq!(names.item_name(202), Some("Glory Sword"));
    assert_eq!(names.item_name(340), Some("Glory Armor"));
    assert_eq!(names.item_name(618), Some("Lion Crest"));
    assert_eq!(names.item_name(867), Some("Analysis Ball"));
    // Item 0 is the empty slot and the table does not name it.
    assert_eq!(names.item_name(0), None);
    assert_eq!(names.item_name(u32::from(u16::MAX)), None);
}

#[test]
fn the_items_cevitemgetwindow_is_shown_with_have_the_names_the_card_prints() {
    let Some(names) = names() else {
        return;
    };
    assert_eq!(names.item_name(0x027a), Some("Power Stone"));
    assert_eq!(names.item_name(0x03b0), Some("Stone of Miracles"));
}

#[test]
fn the_usa_disc_names_the_characters_the_profile_page_names() {
    let Some(names) = names() else {
        return;
    };
    assert_eq!(names.character_count(), 305);
    assert_eq!(names.character_name(1), Some("Jack"));
    assert_eq!(names.character_name(2), Some("Ganz"));
    assert_eq!(names.character_name(92), Some("Junzaburo"));
    assert_eq!(names.character_name(280), Some("Adele"));
    let named = (0..305)
        .filter(|id| names.character_name(*id).is_some())
        .count();
    assert_eq!(named, 292);
}

#[test]
fn the_usa_disc_names_the_enemies_by_the_band_setcharaname_uses() {
    let Some(names) = names() else {
        return;
    };
    assert_eq!(names.enemy_row_count(), 206);
    assert_eq!(names.enemy_name(1001), Some("Smilodon♂"));
    assert_eq!(names.enemy_name(1002), Some("Smilodon♀"));
    assert_eq!(names.enemy_name(1003), Some("Colossalizard"));
    assert_eq!(names.enemy_name(1085), Some("RoboStar"));
    assert_eq!(names.enemy_name(1170), Some("Shrine Knight"));
    // The variant nibble picks one row of a repeated id; all three
    // Smilodon♂ rows carry the same name.
    assert_eq!(
        names.enemy_variant(1001, Some(2)).and_then(Name::text),
        Some("Smilodon♂")
    );
    assert_eq!(names.enemy_variant(1001, Some(9)), None);
    // Outside the band the enemy table is not consulted at all.
    assert_eq!(names.enemy_name(1000), None);
    assert_eq!(names.enemy_name(ENEMY_ID_END), None);
    assert_eq!(names.enemy_name(1), None);
}

#[test]
fn a_record_with_no_name_has_no_name_here_either() {
    let usa = item_layout(GameBuild::Usa);
    let record = [0u8; 42];
    assert_eq!(decode_name(&record, usa, None), None);
    // An unmapped glyph refuses the whole name rather than half-decoding.
    let table = GlyphTable::from_entries("test", [(0x41u16, "A".to_owned())]);
    let mut record = [0u8; 42];
    record[0] = 0x41;
    record[2] = 0xff;
    record[3] = 0x3f;
    assert_eq!(decode_name(&record, usa, Some(&table)), None);
    let mut only = [0u8; 42];
    only[0] = 0x41;
    assert_eq!(
        decode_name(&only, usa, Some(&table)),
        Some(Name::Text("A".to_owned()))
    );
}

#[test]
fn a_japanese_layout_keeps_the_words_rather_than_guessing_characters() {
    let mut record = [0u8; 32];
    record[0] = 0x11;
    record[1] = 0x40;
    let decoded = decode_name(&record, item_layout(GameBuild::Japan), None);
    assert_eq!(decoded, Some(Name::ShiftJis(vec![0x4011])));
    assert_eq!(decoded.as_ref().and_then(Name::text), None);
}
