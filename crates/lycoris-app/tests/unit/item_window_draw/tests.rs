use super::*;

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

#[test]
fn camp_runs_keep_identical_local_glyph_ids_in_separate_resources() -> io::Result<()> {
    use lycoris_formats::font;
    use std::sync::Arc;
    let mut file = Vec::from(*b"Kods");
    file.extend_from_slice(&1_u32.to_le_bytes());
    file.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut colours = [0x8080_8080; font::CLUT_ENTRIES];
    for bank in 0..font::CLUT_ENTRIES / 16 {
        colours[bank * 16 + 1] = 0x8000_00ff;
        colours[bank * 16 + 2] = 0x8000_ff00;
    }
    let font = Font::parse(&file, GameBuild::Japan, &Default::default())?
        .with_clut(font::Clut::from_words(colours), None);
    let tile = |fill| -> io::Result<Arc<font::TilePage>> {
        Ok(Arc::new(font::TilePage::new(
            0,
            0,
            font::TileOrigin::MessageLocalBlock,
            &[fill; font::TILE_BYTES],
            &Default::default(),
        )?))
    };
    let red = tile(0x11)?;
    let green = tile(0x22)?;
    let page = lay_words(
        &[0x8010],
        camp_text_style([1.0, 1.0]),
        &lycoris_engine::message::layout::SpacingTable::new(&font),
    )?;
    let runs: Vec<_> = [red.clone(), green, red]
        .into_iter()
        .enumerate()
        .map(|(index, local_tiles)| CardRun {
            local_tiles: Some(local_tiles),
            object: index as u8 + 1,
            priority: 1,
            width: page.extent[0],
            page: page.clone(),
            colour: 0x8080_8080,
        })
        .collect();
    let mut images = Vec::new();
    let mut items = Vec::new();
    let mut sequence = 0;
    assert_eq!(
        draw_card_runs(
            &mut items,
            &mut images,
            &font,
            None,
            &runs,
            100,
            &mut sequence
        )?,
        3
    );
    assert_eq!(images.len(), 2, "shared attachment reuses its atlas");
    assert_ne!(images[0].key, images[1].key);
    assert_ne!(images[0].pixels[0], images[1].pixels[0]);
    assert_eq!(items[0].texture, items[2].texture);
    assert_ne!(items[0].texture, items[1].texture);
    Ok(())
}

/// A talk name routed to window 5 draws the speaker's words on the map-name
/// plate: 20 right of the anchor, each glyph behind its shadow at (+2, +2),
/// with the alphas the plate's process left after the 32nd Run.
#[test]
fn talk_routed_map_name_plate_draws_the_speakers_words() -> io::Result<()> {
    use lycoris_engine::message::window::NameDispParam;
    use lycoris_engine::message::window_camp::{MapNameSource, MapNameWindow};
    use lycoris_formats::font;
    let mut file = Vec::from(*b"Kods");
    file.extend_from_slice(&1_u32.to_le_bytes());
    file.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut colours = [0x8080_8080; font::CLUT_ENTRIES];
    for bank in 0..font::CLUT_ENTRIES / 16 {
        colours[bank * 16 + 1] = 0x8000_00ff;
    }
    let font = Font::parse(&file, GameBuild::Japan, &Default::default())?
        .with_clut(font::Clut::from_words(colours), None);
    let tiles = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &[0x11; font::TILE_BYTES],
        &Default::default(),
    )?;
    let mut name = [0u16; 16];
    name[..2].copy_from_slice(&[0x8010, 0x8010]);
    assert_eq!(map_name_words(&name), &[0x8010, 0x8010]);

    let mut window = MapNameWindow::default();
    window.live_map = 163;
    window.set_name_parameter(
        &NameDispParam {
            character: 17,
            x: i16::MIN,
            y: i16::MIN,
            name: Some(name),
            ..NameDispParam::default()
        },
        MapNameSource::Talk,
    );
    assert!(window.send(11));
    for _ in 0..32 {
        window.run();
    }
    let plate = window.snapshot().ok_or_else(|| other("a live plate"))?;
    assert_eq!((plate.x, plate.y, plate.text.simple), (-300, -208, false));

    let mut items = Vec::new();
    let mut images = Vec::new();
    let drawn = draw_map_name_run(
        &mut items,
        &mut images,
        &font,
        MapNameRun::Words(map_name_words(&name)),
        Some(&tiles),
        &plate,
        None,
    )?;
    assert_eq!(drawn, 2);
    assert_eq!(items.len(), 4, "a shadow before each glyph");
    assert_eq!(items[0].corners[0] >> 24, 51, "0.4 * 128, truncated");
    assert_eq!(
        items[1].corners[0] >> 24,
        128,
        "(128 / 24) * 24 on the EE, div.s to nearest"
    );
    assert_eq!(items[1].rect[0], -280.0, "anchor -300 + 20");
    assert_eq!(items[0].rect[0], items[1].rect[0] + 2.0);
    assert_eq!(items[0].rect[1], items[1].rect[1] + 2.0);
    // The name is measured for the plate's width as a packet would be.
    assert_eq!(
        map_name_run_full_width(&font, MapNameRun::Words(map_name_words(&name)), 0)?,
        256
    );
    Ok(())
}

/// Source-backed: `LYCORIS_GAME_PATH=<iso> cargo test -p lycoris-app shop_param -- --ignored`.
#[test]
#[ignore = "reads the game source"]
fn shop_r1_param_panel_draws_its_artwork_labels_and_numbers() -> io::Result<()> {
    use lycoris_engine::message::item_select_window::{
        ItemSelectRow, ItemSelectWindow, SHOP_TRANSITION_FRAMES, ShopParamFacts,
    };
    use lycoris_engine::message::window::WindowParam;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_core::GameBuild::Usa;
    let page = CampCardPage::load(source.as_ref(), build)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let row = ItemSelectRow {
        item: 10,
        count: 1,
        maximum_quantity: 1,
        source_slot: 0,
        kind: 1,
        price: 100,
        owned: 0,
        owned_marker: false,
        enabled: true,
        purchasable: true,
    };
    window.set_session(&[row], 1000);
    window.send(11);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.set_param_facts(Some(ShopParamFacts {
        hp: 50,
        ceiling: 100,
        attack: 20,
        defense: 15,
        attack_base: 12,
        defense_base: 15,
        raw: [7, 9],
        try_on: vec![(10, 1, 30)],
    }));
    let draw = |window: &ItemSelectWindow| -> io::Result<(usize, Vec<String>)> {
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        draw_item_select(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            &window.publish(),
            false,
            &mut diagnostics,
            None,
        )?;
        Ok((items.len(), diagnostics))
    };
    let (info_only, _) = draw(&window)?;
    window.run_with_pads(1.0, None, lycoris_engine::pad::R1, lycoris_engine::pad::R1);
    let numbers = window.publish().param_numbers().unwrap();
    // A weapon of 30 over a bare 12 beats the live 20: blue.
    assert_eq!((numbers.attack, numbers.attack_colour), (42, 0x8005_0F69));
    assert_eq!((numbers.defense, numbers.defense_colour), (15, u32::MAX));
    window.run(SHOP_TRANSITION_FRAMES, None);
    let (with_param, diagnostics) = draw(&window)?;
    assert!(window.panel_exit.is_none() && window.panel.is_some_and(|panel| panel.param));
    // The SInfo panel is gone; the param panel adds three plates, the gauge,
    // HP 50/100 and four three-digit numbers.
    assert!(
        with_param > info_only,
        "param {with_param} vs info {info_only}: {diagnostics:?}"
    );
    Ok(())
}

/// Source-backed: the page holds every PAF the shop and present windows play,
/// and the bag count draws its number.
#[test]
#[ignore = "reads the game source"]
fn shop_bag_count_and_list_scroll_pafs_load_and_draw() -> io::Result<()> {
    use lycoris_engine::message::item_select_window::{
        ItemSelectRow, ItemSelectWindow, SCROLL_PAF_IDS, SHOP_BAG_COUNT_ENTRY, SHOP_BAG_COUNT_EXIT,
        SHOP_BAG_COUNT_SETUP, SHOP_TRANSITION_FRAMES,
    };
    use lycoris_engine::message::window::WindowParam;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_core::GameBuild::Usa;
    let page = CampCardPage::load(source.as_ref(), build)?;
    for id in [
        SHOP_BAG_COUNT_SETUP,
        SHOP_BAG_COUNT_ENTRY,
        SHOP_BAG_COUNT_EXIT,
        0x168,
    ]
    .into_iter()
    .chain(SCROLL_PAF_IDS)
    {
        assert!(page.member(id).is_some(), "PAF {id} not loaded");
    }
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let row = ItemSelectRow {
        item: 10,
        count: 1,
        maximum_quantity: 1,
        source_slot: 0,
        kind: 1,
        price: 100,
        owned: 0,
        owned_marker: false,
        enabled: true,
        purchasable: true,
    };
    window.set_session(&[row], 1000);
    window.send(11);
    window.run(SHOP_TRANSITION_FRAMES, None);
    let draw = |window: &ItemSelectWindow| -> io::Result<usize> {
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        draw_item_select(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            &window.publish(),
            false,
            &mut diagnostics,
            None,
        )?;
        Ok(items.len())
    };
    let without = draw(&window)?;
    window.set_carried_count(Some(8));
    let with = draw(&window)?;
    // "8/100" at three digits: two shown digits, the slash and three more.
    assert!(
        with > without,
        "bag count drew no number: {with} vs {without}"
    );
    Ok(())
}

/// A number object's sprite state: the stored colour replaces the template's
/// RGB unless it is 0 or -1; alpha stays.
#[test]
fn number_colour_replaces_rgb_and_keeps_alpha() {
    assert_eq!(number_colour(0x8080_8080, 0x8000_0000), 0x8000_0000);
    assert_eq!(number_colour(0x4080_8080, 0x8028_2828), 0x4028_2828);
    assert_eq!(number_colour(0x8080_8080, 0), 0x8080_8080);
    assert_eq!(number_colour(0x8080_8080, u32::MAX), 0x8080_8080);
}

/// Only a sale row whose item is equipped shows the equipped badge, and a
/// disabled shop row greys its numbers.
#[test]
fn shop_rows_badge_equipped_sales_and_grey_their_numbers() {
    use lycoris_engine::message::item_select_window::ItemSelectRow;
    let row = |enabled| ItemSelectRow {
        item: 10,
        count: 1,
        maximum_quantity: 1,
        source_slot: 0,
        kind: 1,
        price: 100,
        owned: 0,
        owned_marker: false,
        enabled,
        purchasable: true,
    };
    assert!(shop_equipped_badge(9, &row(false)));
    assert!(!shop_equipped_badge(9, &row(true)));
    assert!(!shop_equipped_badge(8, &row(false)));
    assert_eq!(row_number_colour(&row(true)), 0x8000_0000);
    assert_eq!(row_number_colour(&row(false)), 0x8028_2828);
}
