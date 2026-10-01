use super::{tests::usa_font, *};
use lycoris_engine::message::{NameWindow, PageStyle};

/// The fallback session: no obi package, so the band is
/// [`overlay::obi_fallback_bars`].
fn assets(font: Font) -> OverlayAssets {
    OverlayAssets {
        font,
        pause: None,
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

fn assets_with_window_frame(font: Font) -> io::Result<Option<OverlayAssets>> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let resource = WindowFramePage::load(source.as_ref())?;
    Ok(Some(OverlayAssets {
        window_frame: Some(resource),
        ..assets(font)
    }))
}

#[test]
fn the_widescreen_squeeze_reaches_the_window_frame() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_window_frame(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let mut window = lycoris_engine::message::window::MessageBoxWindow::new(
        lycoris_engine::message::window::MessageBoxParam::defaults(),
    );
    window.send(lycoris_engine::message::window::message::OPEN);
    let mut se = Vec::new();
    for _ in 0..24 {
        window.run(1.0, None, &mut se);
    }
    let mut snapshot = closed(style);
    snapshot.windows.message_box = Some(window.publish());
    let fade = [None, None, None];
    let narrow = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &fade,
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &fade,
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert!(
        narrow.window_frame_quads > 0,
        "the frame drew nothing to compare"
    );
    assert_eq!(narrow.window_frame_quads, wide.window_frame_quads);
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert!((scale - 1.0).abs() > f64::EPSILON, "16:9 does squeeze");
    for (narrow, wide) in narrow.items.iter().zip(&wide.items) {
        assert!(
            (wide.rect[0] - narrow.rect[0] * scale).abs() < 1e-9,
            "x {} against {} * {scale}",
            wide.rect[0],
            narrow.rect[0]
        );
        assert!((wide.rect[2] - narrow.rect[2] * scale).abs() < 1e-9);
        assert_eq!(narrow.rect[1], wide.rect[1], "y is untouched");
        assert_eq!(narrow.rect[3], wide.rect[3]);
    }
    Ok(())
}

#[test]
fn map_name_plate_receives_widescreen_projection() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let path = super::tests::game_source_path()
        .ok_or_else(|| io::Error::other("a game source is required after loading the font"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|e| io::Error::other(e.to_string()))?;
    let mut assets = assets(font);
    assets.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
    )?);
    let mut window = lycoris_engine::message::window_camp::MapNameWindow::default();
    window.show(754, true, true);
    for _ in 0..32 {
        window.process(1.0);
    }
    let mut snapshot = closed(PageStyle::default());
    snapshot.windows.map_name = window.snapshot();
    let narrow = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert_eq!(wide.item_card_quads, 1);
    let a = narrow
        .items
        .last()
        .ok_or_else(|| io::Error::other("narrow map-name plate missing"))?;
    let b = wide
        .items
        .last()
        .ok_or_else(|| io::Error::other("wide map-name plate missing"))?;
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert_eq!(
        b.rect,
        [a.rect[0] * scale, a.rect[1], a.rect[2] * scale, a.rect[3]]
    );
    assert!(
        b.rect[0] + b.rect[2] < 320.0,
        "native right edge remains on screen"
    );
    Ok(())
}

fn closed(style: PageStyle) -> lycoris_engine::message::MessageSnapshot {
    lycoris_engine::message::MessageSnapshot {
        tick: 0,
        file_slot: -1,
        packet: 0,
        text_slot: -1,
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
fn the_band_is_one_fourteenth_of_the_picture_at_full_raise() {
    use lycoris_render::overlay as ov;
    let full = ov::obi_band_rows(8.0);
    assert!((full - 32.0 * 13.0 / 14.0).abs() < 1e-9, "{full}");
    assert!((full - 29.714_285_714_285_715).abs() < 1e-9, "{full}");
    assert_eq!(ov::obi_band_rows(0.0), 0.0);
    // 8 of the 40 units of travel are spent outside the window.
    assert_eq!(ov::obi_band_rows(1.0), 0.0);
    assert!(ov::obi_band_rows(1.6) < 1e-6, "1.6 of 8 is the sill");
    assert!((ov::obi_band_rows(4.0) - 12.0 * 13.0 / 14.0).abs() < 1e-9);
    assert!((ov::obi_band_rows(6.0) - 22.0 * 13.0 / 14.0).abs() < 1e-9);
    // The band in the console's own 224-line field.
    let lines = full * 224.0 / f64::from(ov::AA_SIZE[1]);
    assert!((lines - 16.0).abs() < 1e-9, "{lines}");
    // Plane units are the same band through the 480/416 plane mapping, and
    // one fourteenth of the plane.
    let plane = ov::obi_band_plane_height(8.0);
    assert!(
        (plane - f64::from(ov::PLANE_HEIGHT) / 14.0).abs() < 1e-9,
        "{plane}"
    );
}

/// A raised obi composites the **package's own four quads** under every
/// engine producer, with no window open and no assets beyond the font and
/// the obi package.
#[test]
fn a_raised_obi_composites_the_package_quads_with_no_dialogue_window() -> io::Result<()> {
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
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.window_open, "the band is a window, not a dialogue");
    assert!(out.obi_mesh, "the package was read, so the mesh is drawn");
    // Two bars of two quads each.
    assert_eq!(out.obi_bands, 4);
    assert_eq!(out.items.len(), 4);
    // The material is published once for the pass to sample.
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.images[0].key, OBI_TEXTURE_KEY);
    assert_eq!(out.images[0].dimensions, [256, 128]);
    let height = lycoris_render::overlay::obi_band_plane_height(8.0);
    let half = f64::from(lycoris_render::overlay::PLANE_HEIGHT) / 2.0;
    let half_width = f64::from(lycoris_render::overlay::PLANE_WIDTH) / 2.0;
    let mut top = f64::MIN;
    let mut bottom = f64::MAX;
    for item in &out.items {
        assert_eq!(item.kind, overlay::OverlayKind::ObiBand);
        assert_eq!(item.priority, overlay::priority::OBI_BAND);
        assert_eq!(item.space, overlay::Space::Plane);
        // Every quad is half the bar and the pair overhangs the plane, so
        // the band is full width whatever the presentation aspect.
        assert!(item.rect[2] >= half_width, "{:?}", item.rect);
        // MODULATE against the package's own material.
        assert_eq!(item.scale, overlay::ColourScale::Modulate128);
        assert!(
            item.texture
                .is_some_and(|texture| texture.key == OBI_TEXTURE_KEY)
        );
        // It is a gradient, not a fill: exactly two of the four corners are
        // black and two are the material's full value.
        assert!(!item.flat(), "the console's band is not a flat fill");
        let mut sorted = item.corners;
        sorted.sort_unstable();
        assert_eq!(sorted, [0x8000_0000, 0x8000_0000, 0x8080_8080, 0x8080_8080]);
        if item.rect[1] < 0.0 {
            top = top.max(item.rect[1] + item.rect[3]);
        } else {
            bottom = bottom.min(item.rect[1]);
        }
    }
    // Both bands reach exactly `obi_band_plane_height` into the picture.
    assert!((top + half - height).abs() < 1e-3, "top {top}");
    assert!((half - bottom - height).abs() < 1e-3, "bottom {bottom}");
    Ok(())
}

/// Without the package the band is the named stand-in, and the picture says
/// which handler it stood in for.
#[test]
fn an_unreadable_package_falls_back_to_the_named_stand_in() -> io::Result<()> {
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
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let out = compose_presented(
        &assets(font),
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.obi_mesh);
    assert_eq!(out.obi_bands, 2, "two flat rectangles, not four quads");
    assert!(out.images.is_empty());
    let height = lycoris_render::overlay::obi_band_plane_height(8.0);
    let half = f64::from(lycoris_render::overlay::PLANE_HEIGHT) / 2.0;
    let width = f64::from(lycoris_render::overlay::PLANE_WIDTH);
    for item in &out.items {
        assert_eq!(item.kind, overlay::OverlayKind::ObiBand);
        assert_eq!(item.rect[0], -width / 2.0);
        assert_eq!(item.rect[2], width);
        assert!((item.rect[3] - height).abs() < 1e-9);
        assert_eq!(item.corners, [OBI_BAND_COLOUR; 4]);
        assert!(item.flat(), "the stand-in is a fill and says so");
        assert!(
            item.note
                .is_some_and(|note| note.contains("flat rectangle"))
        );
    }
    assert_eq!(out.items[0].rect[1], -half);
    assert!((out.items[1].rect[1] - (half - height)).abs() < 1e-9);
    assert!(
        out.diagnostics
            .iter()
            .any(|line| line.contains("overlay.obi-package-absent")
                && line.contains("two flat rectangles"))
    );
    Ok(())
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
fn the_widescreen_squeeze_does_not_narrow_the_band() -> io::Result<()> {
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
    let four_three = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert_eq!(four_three.items.len(), wide.items.len());
    for (narrow, wide) in four_three.items.iter().zip(&wide.items) {
        assert_eq!(narrow.rect, wide.rect);
    }
    Ok(())
}

/// A band still inside the bars' own travel draws nothing and says so, and
/// a lowered one is silent.
#[test]
fn a_band_below_the_camera_window_draws_nothing_and_names_itself() -> io::Result<()> {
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
    let early = compose_presented(
        &assets,
        &raised(style, 1.0),
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(early.obi_bands, 0);
    assert!(early.items.is_empty());
    assert!(
        early
            .diagnostics
            .iter()
            .any(|line| line.contains("overlay.obi-below-window"))
    );
    let down = compose_presented(
        &assets,
        &closed(style),
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(down.obi_bands, 0);
    assert!(down.diagnostics.is_empty());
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
    });
    let out = compose_presented(
        &assets(font),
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
    Ok(())
}

#[test]
fn widescreen_squeezes_the_message_and_leaves_the_fade_alone() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, 0x6c, 0x00];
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
    snapshot.revealed = page.drawn;
    snapshot.total = page.drawn;
    let assets = assets(font);
    let fade = [Some([0x4000_0000; 4]), None, None];
    let narrow = compose_presented(
        &assets,
        &snapshot,
        Some(&page),
        None,
        &fade,
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        Some(&page),
        None,
        &fade,
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert!((scale - 1.0).abs() > f64::EPSILON, "16:9 does squeeze");
    for (narrow, wide) in narrow.items.iter().zip(&wide.items) {
        if narrow.priority == overlay::priority::COLOUR_FADE {
            assert_eq!(narrow.rect, wide.rect, "fade reads no config bit");
        } else {
            assert!((wide.rect[0] - narrow.rect[0] * scale).abs() < 1e-9);
            assert!((wide.rect[2] - narrow.rect[2] * scale).abs() < 1e-9);
            assert_eq!(narrow.rect[1], wide.rect[1], "y is untouched");
        }
    }
    Ok(())
}

/// The savestate the coordinator identifies as TalkPacket 3, Adele's
/// "Jack Russell!" — extracted beside the other console-comparison inputs.
fn savestate_five() -> io::Result<Option<Vec<u8>>> {
    super::tests::state_five()
}

fn published_from_live(
    memory: &[u8],
    font: &Font,
) -> io::Result<Option<(lycoris_engine::message::MessageSnapshot, LaidPage, Vec<u16>)>> {
    use lycoris_engine::message::live::LiveLimits;
    let image = EeMemory::new(memory)?;
    let state = LiveMessageState::read(&image, &LiveLimits::default())?;
    let (Some(talk), Some(rmf)) = (state.talk, state.rmf.as_ref()) else {
        return Ok(None);
    };
    let Some(data) = state
        .drawing_slots()
        .find(|data| data.cursor != 0 && data.owner == talk.address)
    else {
        return Ok(None);
    };
    let index = usize::try_from(talk.packet).map_err(io::Error::other)?;
    let Some(bytes) = rmf.packet(index) else {
        return Ok(None);
    };
    let style = PageStyle {
        colour: data.colour,
        shadow: data.shadow,
        dimensions: Dimensions {
            width: data.dimensions[0],
            height: data.dimensions[1],
        },
        speed: u32::from(data.speed),
        font_page: data.font_page,
    };
    let packet = MessagePacket::parse(index, bytes, style, MAX_TOKENS)?;
    let cursor = state.cursor_offset(data);
    let page_index = match cursor {
        Some(cursor) => packet
            .pages
            .iter()
            .rposition(|page| page.offset < cursor)
            .unwrap_or(0),
        None => 0,
    };
    let origin = [i32::from(data.origin[0]), i32::from(data.origin[1])];
    let Some(page) = packet.layout(page_index, origin, &SpacingTable::new(font)) else {
        return Ok(None);
    };
    let revealed = match packet.pages.get(page_index) {
        Some(spec) => revealed_before(
            packet.tokens.get(spec.tokens.clone()).unwrap_or_default(),
            cursor,
        ),
        None => page.drawn,
    };
    let spec = packet.pages.get(page_index);
    let character = spec
        .and_then(|spec| spec.records.speaker_selector)
        .and_then(|selector| packet.speaker(selector))
        .map(|(_, entry)| u32::from(entry.character));
    let name = character
        .and_then(|character| lycoris_engine::message::live::roster_name(&image, character))
        .unwrap_or_default();
    let name_window = state
        .name_windows
        .iter()
        .find(|window| window.drawing())
        .and_then(|window| {
            spec.and_then(|spec| spec.records.name_mode).map(|mode| {
                lycoris_engine::message::NameWindow {
                    mode,
                    window: 0,
                    // `compose` uses the primitive's own `+0x180` where the
                    // page's `0E 4E` record and it disagree; the published
                    // path has only the primitive-free half, so the same
                    // value is taken here and the difference is the one the
                    // test names.
                    y: i16::try_from(window.position[1]).unwrap_or_default(),
                    message: 0,
                    speaker: None,
                }
            })
        });
    let snapshot = lycoris_engine::message::MessageSnapshot {
        tick: 0,
        file_slot: talk.file_slot,
        packet: u16::try_from(talk.packet).unwrap_or_default(),
        text_slot: talk.text_slot,
        page: Some(page_index),
        revealed,
        total: page.drawn,
        signal: talk.signal,
        wait_remaining: talk.wait_remaining,
        wait_flags: talk.wait_flags,
        skip_lock: talk.skip_lock,
        waiting: talk.wait_remaining > 0.0,
        cursor: None,
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window,
        box_extent: page.extent,
        ended: false,

        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    };
    Ok(Some((snapshot, page, name)))
}

#[test]
fn savestate_5_publishes_the_dialogue_quads_it_recorded() -> io::Result<()> {
    let (Some(font), Some(memory)) = (usa_font()?, savestate_five()?) else {
        return Ok(());
    };
    let placement = overlay::Placement::draw_target([576, 416])?;
    let recorded = compose(&memory, &font, &placement, [0, 0], FIRST_MESSAGE_SEQUENCE)?;
    let Some((snapshot, page, name)) = published_from_live(&memory, &font)? else {
        println!("skipped: savestate 5 carries no live drawing slot");
        return Ok(());
    };
    let published = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            name: &name,
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: None,
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        FIRST_MESSAGE_SEQUENCE,
        None,
    )?;
    let dialogue =
        |overlay: &LiveMessageOverlay| -> Vec<([f64; 4], [u32; 4], Option<overlay::TextureRef>)> {
            overlay
                .items
                .iter()
                // `TALK_CURSOR` shares the dialogue line's priority 50, and
                // the recorded path evaluates the cursor's PAF sequence while
                // the published path names it — so the comparison is over the
                // **glyph** cells, which is the run this test is about.
                .filter(|item| {
                    item.priority == overlay::priority::DIALOGUE_TEXT
                        && item.kind == overlay::OverlayKind::Glyph
                })
                .map(|item| (item.rect, item.corners, item.texture))
                .collect()
        };
    let (before, after) = (dialogue(&recorded), dialogue(&published));
    assert!(
        !before.is_empty(),
        "savestate 5 is the TalkPacket 3 state and must record a dialogue line"
    );
    assert_eq!(
        before.len(),
        after.len(),
        "the two paths reveal the same number of glyphs"
    );
    assert_eq!(
        before, after,
        "every dialogue quad's plane rectangle, corner colours and atlas window agree"
    );
    // The runs agree on what was laid out, not only on where.
    let run = |overlay: &LiveMessageOverlay| {
        overlay
            .runs
            .iter()
            .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
            .map(|run| (run.revealed, run.total, run.text.clone(), run.quads))
    };
    assert_eq!(run(&recorded), run(&published));
    assert_eq!(
        run(&recorded).map(|(_, _, text, _)| text).as_deref(),
        Some("Jack Russell!"),
        "savestate 5 is the TalkPacket 3 state the reference README names"
    );
    // The **reported** origin is the last named difference: `compose` prints
    // `_MES_DATA+0x08`/`+0x0A`, the origin it laid the page at, while
    // `compose_published` is handed an already-laid page and the snapshot
    // carries no origin field, so its run reports the layout origin `[0, 0]`
    // it passed for the name plate. Nothing drawn depends on it — every quad
    // above already agrees — and it is asserted here so a later change that
    // made the two agree, or disagree differently, is a test failure rather
    // than a silent drift.
    let origin = |overlay: &LiveMessageOverlay| {
        overlay
            .runs
            .iter()
            .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
            .map(|run| run.origin)
    };
    assert_eq!(origin(&recorded), Some([-78, 190]));
    assert_eq!(origin(&published), Some([0, 0]));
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
