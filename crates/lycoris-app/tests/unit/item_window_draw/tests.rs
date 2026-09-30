use super::*;
// Foreign in-flight work-around (not this task's file): the import was
// removed from the module head for the unused-import warning it raised
// there, and this test still names the type.
use lycoris_engine::message::layout::Dimensions;

#[test]
fn authored_usa_map_names_have_text_and_visible_right_side_glyphs() -> io::Result<()> {
    use lycoris_engine::message::{
        MessagePacket,
        layout::{PageStyle, SpacingTable},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|error| io::Error::other(error.to_string()))?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let glyph_table = lycoris_formats::rmf::english_glyph_table()
        .map_err(|error| io::Error::other(error.to_string()))?;
    for (map, expected, native_span) in [
        (754, "Jack's Place", 158),
        (740, "Path of Swords and Wisdom", 352),
        (501, "Yellow Town of the Sun and Glory", 425),
        (500, "Lupus Gate Entrance", 375),
    ] {
        let raw = load_map_name_packet(source.as_ref(), GameBuild::Usa, map, 0)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let style = PageStyle::default();
        let packet = MessagePacket::parse(0, &raw, style, MAX_TOKENS)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let page = packet.simple_page_with_style([0, 0], style, &SpacingTable::new(&font));
        if map == 500 {
            assert!(page.text(&glyph_table).ends_with(expected));
        } else {
            assert_eq!(page.text(&glyph_table), expected);
        }
        // The four supplied states store +194 spans 1705,3799,4586,4047
        // GS subpixels at 14.4 * 0.749415 scale (rounding each vertex).
        assert_eq!(map_name_glyph_span(&page).1, native_span, "map {map}");
        let mut window = lycoris_engine::message::window_camp::MapNameWindow::default();
        assert!(window.show(map, true, true));
        for _ in 0..24 {
            window.process(1.0);
        }
        let snapshot = window
            .snapshot()
            .ok_or_else(|| io::Error::other("visible plate missing"))?;
        let mut items = Vec::new();
        let mut images = Vec::new();
        let count = draw_map_name_text(&mut items, &mut images, &font, &raw, &snapshot, None)
            .map_err(|error| io::Error::other(error.to_string()))?;
        assert!(count > 0);
        assert_eq!(items.len(), count * 2, "one shadow per glyph");
        assert!(!images.is_empty());

        assert_eq!(items[1].rect[1], f64::from(snapshot.y) - 6.0);
        let last = &items[items.len() - 1];
        assert_eq!(last.rect[0] + last.rect[2], f64::from(snapshot.x) - 20.0);

        assert!(
            items
                .iter()
                .all(|item| item.rect[0] > -407.0 && item.rect[0] + item.rect[2] <= 407.0)
        );
        if map == 740 {
            assert!(
                map_name_full_width(&font, &raw, 0)
                    .map_err(|error| io::Error::other(error.to_string()))?
                    > 256
            );
        }
    }
    Ok(())
}

#[test]
fn actual_party_selector_draws_member_four_on_its_selected_row() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|error| io::Error::other(error.to_string()))?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    assert!(
        page.member(law::CAMP_CURSOR_PAF).is_some(),
        "camp PAF member 4"
    );

    let mut card = law::CampCardState::new(
        13,
        law::PARTY_LIST_VARIANT,
        "party select list",
        true,
        6.0,
        0,
        0,
        1,
        0,
        [1, 2, 0, 0],
        2,
        0,
    );
    card.party_panel = Some(law::PartyPanel::Friends);
    card.party_focus = law::PartyFocus::Friends;
    card.selector_candidates[..3].copy_from_slice(&[1, 2, 3]);
    card.selector_candidate_len = 3;
    card.selected_party = [1, 2, 0, 0];

    let first_layout = lay_camp_card(&page, &font, &card)?;
    assert_eq!(
        first_layout
            .runs
            .iter()
            .find(|run| run.object == 3)
            .map(|run| run.colour),
        Some(law::PARTY_LIST_LOCKED_COLOUR),
        "IsNowJoint darkens selected candidate 1"
    );
    assert_ne!(
        first_layout
            .runs
            .iter()
            .find(|run| run.object == 5)
            .map(|run| run.colour),
        Some(law::PARTY_LIST_LOCKED_COLOUR),
        "candidate 3 is not selected"
    );

    let draw_at = |card: &law::CampCardState, layout: &CampCardLayout| {
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        let setup = animated_setup(
            &page,
            page.member(layout.art.setup_paf).unwrap(),
            layout.art.entry_paf,
            layout.art.exit_paf,
            card.clock(),
            card.exiting,
        );
        let targets = primitives(&setup);
        let target = &targets[usize::from(law::PARTY_SELECT_FIRST_TARGET + card.cursor_row) - 1];
        let position = [
            f32::from(target.position[0] + layout.slide[0]),
            f32::from(target.position[1] + layout.slide[1])
                + f32::from(target.size[1]) * target.scale[1]
                - 5.,
        ];
        let mut cursor = lycoris_engine::cursor_orbit::CampCursor::default();
        cursor.run(Some((u32::from(card.cursor_row), position)), 1.);
        cursor.run(Some((u32::from(card.cursor_row), position)), 4.);
        let quads = draw_camp_card(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            card,
            layout,
            &mut diagnostics,
            Some(&cursor),
        )?;
        assert!(quads.cursor > 0, "camp cursor line produced a quad");
        let rect = items
            .get(quads.plate)
            .ok_or_else(|| io::Error::other("cursor quad missing after plate quads"))?
            .rect;
        Ok::<_, io::Error>(rect)
    };
    let first = draw_at(&card, &first_layout)?;
    card.cursor_row = 1;
    let second_layout = lay_camp_card(&page, &font, &card)?;
    let second = draw_at(&card, &second_layout)?;
    assert_ne!(first[1], second[1], "objects 14 and 15 have distinct row y");
    Ok(())
}

/// Camp text uses its selected bank, dimensions and style.
#[test]
fn camp_text_is_bank_two_with_the_primitives_own_box_and_colour() {
    assert_eq!(camp_text_bank(), 2);
    let style = camp_text_style([0.7, 1.4]);
    assert_eq!(style.dimensions, Dimensions::DIALOGUE_2005);
    assert_eq!(style.dimensions.box_size(), [22, 44]);
    assert_eq!(style.colour, 0x8080_8080);
    assert_eq!(style.shadow, 0);
    assert_eq!(style.font_page, 1);
    assert_ne!(style.dimensions.height, 0x1000);
}

/// An explicit page byte of 1 retains the parchment/hand texture slot.
#[test]
fn camp_explicit_page_byte_retains_its_texture_slot() {
    let word = paf::TexturePage::from_word(0x0001_2C01);
    assert_eq!(word.page, Some(1));
    assert_eq!(
        word.texture_slot(CAMP_SEQUENCE_PAGE_BASE, 1),
        u16::try_from(FALLBACK_TEXTURE_SLOT).unwrap_or(1),
        "measured: see CAMP_SEQUENCE_PAGE_BASE"
    );
    // `PAGE_KEEP` leaves the helper's own slot in place.
    let keep = paf::TexturePage::from_word(0x0001_2CFF);
    assert_eq!(keep.page, None);
    assert_eq!(keep.texture_slot(CAMP_SEQUENCE_PAGE_BASE, 1), 1);
}
