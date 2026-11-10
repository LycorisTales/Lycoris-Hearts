use super::{tests::usa_font, *};
use lycoris_engine::message::{NameWindow, PageStyle};

/// The fallback session: no obi package, so the band is
/// [`overlay::obi_fallback_bars`].
fn assets(font: Font) -> OverlayAssets {
    OverlayAssets {
        font,
        pause: None,
        battle_in: None,
        #[cfg(feature = "step2-debug")]
        debug_font: None,
        roster: None,
        plate: None,
        cursor: None,
        balloon: None,
        window_frame: None,
        item_card: None,
        camp_menu: None,
        camp_items: None,
        battle_tactics: None,
        battle_results: None,
        link_camp: None,
        warp_window: None,
        clock_window: None,
        friend_dictionary: None,
        map_name_packets: None,
        obi: None,
        build: lycoris_core::GameBuild::Usa,
        message_font: lycoris_render::font_glyphs::MessageFont::GameGlyphs,
        glyph_font: None,
        message_font_cut: None,
        cell_scale: [
            lycoris_render::font_glyphs::DEFAULT_CELL_SCALE,
            lycoris_render::font_glyphs::DEFAULT_CELL_SCALE
                * lycoris_render::font_glyphs::CELL_ASPECT,
        ],
        cell_format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
        message_font_status: String::new(),
        notes: Vec::new(),
    }
}

fn assets_with_obi(font: Font) -> io::Result<Option<OverlayAssets>> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let resource = OverlayAssets::load_obi(source.as_ref())?;
    Ok(Some(OverlayAssets {
        obi: Some(resource),
        ..assets(font)
    }))
}

fn closed(style: PageStyle) -> lycoris_engine::message::MessageSnapshot {
    lycoris_engine::message::MessageSnapshot {
        tick: 0,
        file_slot: -1,
        packet: 0,
        text_slot: -1,
        text_pool_words: Vec::new(),
        page: None,
        revealed: 0,
        total: 0,
        signal: 0,
        wait_remaining: 0.0,
        wait_flags: 0,
        skip_lock: 0,
        waiting: false,
        cursor: None,
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window: None,
        box_extent: [0, 0],
        ended: false,
        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    }
}

fn raised(style: PageStyle, ramp: f32) -> lycoris_engine::message::MessageSnapshot {
    let mut snapshot = closed(style);
    let mut obi = lycoris_engine::message::ObiWindow::default();
    obi.start();
    obi.send(lycoris_engine::message::obi::message::RAISE);
    obi.send(lycoris_engine::message::obi::message::SET_HEIGHT);
    let mut published = obi.publish();
    published.ramp = ramp;
    published.state = if ramp >= lycoris_engine::message::OBI_RAMP_FULL {
        lycoris_engine::message::obi::state::UP
    } else {
        lycoris_engine::message::obi::state::RAISING
    };
    snapshot.obi = published;
    snapshot
}

#[test]
fn the_band_is_submitted_under_the_fades_and_the_dialogue() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_obi(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let out = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(out.obi_bands, 4);
    assert_eq!(out.fades, 1);
    let priorities: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert_eq!(
        priorities,
        vec![
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::COLOUR_FADE
        ]
    );
    Ok(())
}

#[test]
fn a_closed_window_still_composites_every_published_fade() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = closed(style);
    let out = compose_presented(
        &assets(font),
        &snapshot,
        None,
        None,
        &[Some([0x4000_0000; 4]), None, Some([0x2010_0000; 4])],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.window_open);
    assert_eq!(out.fades, 2, "two slots published a ColorFade frame");
    assert_eq!(out.items.len(), 2, "and nothing else is drawn");
    assert!(out.glyphs == 0 && out.images.is_empty());
    assert!(
        out.items
            .iter()
            .all(|item| item.priority == overlay::priority::COLOUR_FADE)
    );
    Ok(())
}

#[test]
fn an_open_window_draws_its_page_under_the_plate_and_over_the_fade() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, 0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00,
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = lycoris_engine::message::layout::layout_page(
        &tokens,
        style,
        [0, 0],
        &SpacingTable::new(&font),
    );
    let mut snapshot = closed(style);
    snapshot.file_slot = 2;
    snapshot.packet = 3;
    snapshot.text_slot = 2;
    snapshot.page = Some(0);
    snapshot.revealed = page.drawn;
    snapshot.total = page.drawn;
    snapshot.name_window = Some(NameWindow {
        mode: 1,
        window: 6,
        y: 118,
        message: 0,
        speaker: Some(0),
        name: None,
        flipped: false,
    });
    let overlay = assets(font);
    let out = compose_presented(
        &overlay,
        &snapshot,
        Some(&page),
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(out.window_open);
    assert_eq!(out.fades, 1);
    assert_eq!(out.glyphs, page.drawn, "every revealed glyph became a quad");
    assert_eq!(out.items.len(), out.glyphs + out.fades);
    // Submission order: descending priority, so the dialogue text is above
    // the fade and the fade is last in the list.
    let priorities: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert!(priorities.windows(2).all(|pair| pair[0] >= pair[1]));
    assert_eq!(
        priorities.last().copied(),
        Some(overlay::priority::COLOUR_FADE)
    );
    assert!(!out.images.is_empty(), "the glyph atlas is published");
    // No roster name is available here, so the plate's own text is absent
    // and the plate page is named rather than substituted.
    assert!(
        out.diagnostics
            .iter()
            .any(|line| line.contains("name-plate-background-page-unresolved")),
        "{:?}",
        out.diagnostics
    );
    // The command's copy of the speaker's live personal+0x2C is the plate
    // text (Rachel after ForConeria's switch), without any roster lookup.
    let mut rachel = [0; 16];
    for (target, code) in rachel
        .iter_mut()
        .zip([0x7182, 0x8182, 0x8382, 0x8882, 0x8582, 0x8c82])
    {
        *target = overlay.font.glyph_for_shift_jis(code).unwrap();
    }
    snapshot.name_window.as_mut().unwrap().name = Some(rachel);
    let out = compose_presented(
        &overlay,
        &snapshot,
        Some(&page),
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(
        out.glyphs,
        page.drawn + 6,
        "the six-glyph live name is drawn"
    );
    Ok(())
}

/// USA _CbEnd 2F3110 releases the page (2F3198..2F31DC) and sets +0x28
/// (2F31FC); CTalk::Process keeps the talk open until its bars are down
/// (2EB460..2EB4A8). That open, ended, pageless talk is normal; an open talk
/// that has not ended and has no page is not.
#[test]
fn an_ended_talk_waiting_for_its_bars_is_not_a_missing_page() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let overlay = assets(font);
    let absent = |out: &PresentedOverlay| {
        out.diagnostics
            .iter()
            .any(|line| line.contains("[overlay.published-page-absent]"))
    };
    let mut snapshot = closed(style);
    snapshot.file_slot = 2;
    snapshot.text_slot = 2;
    snapshot.ended = true;
    let out = compose_presented(
        &overlay,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(out.window_open);
    assert!(!absent(&out), "{:?}", out.diagnostics);
    snapshot.ended = false;
    let out = compose_presented(
        &overlay,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(absent(&out), "{:?}", out.diagnostics);
    Ok(())
}

#[test]
fn the_live_page_channel_answers_by_tick_and_epoch_and_stays_bounded() {
    let channel = LiveOverlayChannel::new();
    for tick in 0..(LIVE_PAGE_HISTORY as u64 + 32) {
        channel.publish(LivePage {
            epoch: 4,
            tick,
            page: None,
            name_character: Some(280),
            name_packet: None,
            local_tiles: None,
        });
    }
    assert_eq!(channel.retained(), LIVE_PAGE_HISTORY);
    let newest = LIVE_PAGE_HISTORY as u64 + 31;
    assert!(channel.page_at(4, newest).is_some());
    assert!(
        channel.page_at(5, newest).is_none(),
        "another epoch's tick is never answered"
    );
    assert!(channel.page_at(4, 0).is_none(), "the oldest was dropped");
}
