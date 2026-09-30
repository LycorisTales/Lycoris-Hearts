use super::*;

#[test]
fn the_campwindat_names_five_of_the_six_objects() {
    assert_eq!(CARD_CAMPWINDAT.len(), 5);
    let named: Vec<u8> = CARD_CAMPWINDAT.iter().map(|(object, _)| *object).collect();
    assert_eq!(named, vec![1, 2, 3, 5, 6], "0x003EC1E0");
    assert!(
        !named.contains(&OBJECT_ICON),
        "GetObject(4) takes CreateObject(1) at 0x0034EBFC"
    );

    assert_eq!(
        CARD_CAMPWINDAT
            .iter()
            .find(|(object, _)| *object == OBJECT_NUMBER)
            .map(|(_, kind)| *kind),
        Some(5)
    );
    for object in [OBJECT_NAME, OBJECT_CAPTION] {
        assert_eq!(
            CARD_CAMPWINDAT
                .iter()
                .find(|(named, _)| *named == object)
                .map(|(_, kind)| *kind),
            Some(4),
            "object {object} is a camp msg object"
        );
    }
}

#[test]
fn the_row_is_centred_on_the_plate_and_ordered_icon_caption_name() {
    // The card's own numbers: PAF member 180 primitive 1 is 256 wide at
    // scale 1.85 and sits at x -792 before the entry slide.
    let layout = row_layout(-232, 473, 32, 96, 128);
    assert_eq!(layout.row_width, 32 + 96 + 128);
    // The pen is a running float truncated at each store: (473 - 256) /
    // 2 - 232 = -123.5, then +32 and +96. `cvt.w.s` rounds toward zero,
    // so the three answers are -123, -91 and 4 — not -123, -91, 5.
    assert_eq!(layout.icon_x, -123);
    assert_eq!(layout.caption_x, -91);
    assert_eq!(layout.name_x, 4);
    assert_eq!(layout.icon_dy, -4, "0x003C9724");
    // The row's own centre is the plate's centre, to the one unit the two
    // `cvt.w.s` truncations can differ by.
    let row_centre = layout.icon_x + layout.row_width / 2;
    assert!((row_centre - (-232 + 473 / 2)).abs() <= 1, "{row_centre}");
}

#[test]
fn the_icon_group_comes_from_the_items_own_kind() {
    let mut record = [0u8; ITEM_RECORD_STRIDE];
    record[ITEM_KIND_OFFSET] = 0x10; // kind 1
    record[ITEM_GROUP_KIND1_OFFSET] = 0x0b; // & 7 = 3
    assert_eq!(icon_group(&record), 3);
    assert_eq!(icon_palette(3), 3);
    record[ITEM_KIND_OFFSET] = 0x20; // kind 2
    record[ITEM_GROUP_KIND2_OFFSET] = 0x2f; // (>> 4) & 7 = 2
    assert_eq!(icon_group(&record), 2);
    record[ITEM_KIND_OFFSET] = 0x90; // kind 9: neither arm
    assert_eq!(icon_group(&record), 0);
    // Group 5 is past PaletteData's four rows, so s0 stays 0.
    assert_eq!(icon_palette(5), 0, "0x00353410");
    assert_eq!(icon_palette(0), 0);
}

/// `(icon & 0xF) * 32`, `(icon >> 4) * 32` — a 16-wide grid of 32x32
/// tiles.
#[test]
fn the_icon_tile_is_a_thirty_two_pixel_cell_of_a_sixteen_wide_grid() {
    assert_eq!(icon_source_uv(0), [0, 0]);
    assert_eq!(icon_source_uv(32), [0, 64], "Trainee's Wear, item 339");
    assert_eq!(
        icon_source_uv(93),
        [416, 160],
        "Royal Knight Charter, item 8"
    );
    assert_eq!(
        icon_source_uv(100),
        [128, 192],
        "Stone of Miracles, item 944"
    );
}

/// The two PAF members `Init` names, and the sound.
#[test]
fn the_card_names_its_two_paf_members_and_one_sound() {
    assert_eq!(CARD_SETUP_PAF, 180, "0x003C9B1C");
    assert_eq!(CARD_ENTRY_PAF, 182, "0x003C9B48");
    assert_eq!((SE_BANK, SE_ID), (0, 6), "play item get sound");
    assert_eq!(CAPTION_MESSAGE_DATA, 7, "get message data number");
    assert_eq!(CAPTION_PACKET, 23, "0x003C9A64");
}

#[test]
fn japanese_reward_row_places_name_between_icon_and_caption() {
    let english = row_layout_for_build(lycoris_core::GameBuild::Usa, -200, 400, 32, 80, 120);
    let japanese = row_layout_for_build(lycoris_core::GameBuild::Japan, -200, 400, 32, 80, 120);
    assert_eq!(english.icon_x, japanese.icon_x);
    assert_eq!(english.row_width, japanese.row_width);
    assert_eq!(japanese.name_x, japanese.icon_x + 32);
    assert_eq!(japanese.caption_x, japanese.name_x + 120);
    assert_eq!(japanese.caption_x + 80, english.name_x + 120);
}
