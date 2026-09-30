use super::*;

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE"]
fn source_window_art_loads() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE is required"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let frame = WindowFramePage::load(source.as_ref());
    eprintln!("frame: {:?}", frame.as_ref().map(|page| &page.summary));
    let camp = crate::item_window_draw::CampCardPage::load(source.as_ref(), build);
    eprintln!("camp: {:?}", camp.as_ref().map(|page| &page.summary));
    let frame = frame?;
    camp?;
    eprintln!(
        "body primitives: {:?}",
        frame.frame.evaluate(0.0, [0, 0]).primitives
    );
    let mut window = lycoris_engine::message::window::MessageBoxWindow::default();
    window.attach_text(
        lycoris_engine::message::window::BoxTextBlock {
            width: 260,
            lines: 1,
            first_line_height: 26,
        },
        lycoris_engine::message::window::BoxTextBlock {
            width: 104,
            lines: 2,
            first_line_height: 26,
        },
    );
    window.send(lycoris_engine::message::window::message::OPEN);
    for _ in 0..24 {
        window.run(1.0, None, &mut Vec::new());
    }
    let mut items = Vec::new();
    let mut images = Vec::new();
    let drawn = draw_window_frame(&mut items, &mut images, &frame, &window.publish())?;
    assert!(drawn >= 2, "body and choice decoration must draw");
    assert!(
        items
            .iter()
            .any(|item| item.corners.iter().any(|colour| colour >> 24 != 0))
    );
    assert!(
        images
            .iter()
            .any(|image| image.pixels.iter().any(|pixel| pixel[3] != 0))
    );
    eprintln!("window drew {drawn} quads with {} images", images.len());
    Ok(())
}

#[test]
fn message_box_uses_its_own_local_tiles_alongside_dialogue_and_choices() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::message::{FixedPitch, MessagePacket, window};
    use std::sync::Arc;

    let mut font_bytes = Vec::from(*b"Kods");
    font_bytes.extend_from_slice(&1_u32.to_le_bytes());
    font_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut colours = [0x8080_8080; font::CLUT_ENTRIES];
    // Repeating every eight entries survives the stored CLUT's lane swap.
    for (index, colour) in colours.iter_mut().enumerate() {
        match index % 8 {
            1 => *colour = 0x8000_00ff,
            2 => *colour = 0x8000_ff00,
            _ => {}
        }
    }
    let font = Font::parse(&font_bytes, GameBuild::Japan, &font::Limits::default())?
        .with_clut(font::Clut::from_words(colours), None);
    let tiles = |fill| -> io::Result<Arc<font::TilePage>> {
        Ok(Arc::new(font::TilePage::new(
            0,
            0,
            font::TileOrigin::MessageLocalBlock,
            &[fill; font::TILE_BYTES],
            &font::Limits::default(),
        )?))
    };
    let dialogue_tiles = tiles(0x11)?;
    let window_tiles = tiles(0x22)?;
    let mut packet = Vec::new();
    packet.extend_from_slice(&1_u32.to_le_bytes());
    packet.extend_from_slice(&0_u32.to_le_bytes());
    packet.extend_from_slice(&0x8010_u16.to_le_bytes());
    packet.extend_from_slice(&0_u16.to_le_bytes());
    let dimensions = window::box_text_dimensions(GameBuild::Japan);
    let style = PageStyle {
        speed: 0,
        dimensions: Dimensions {
            width: dimensions[0],
            height: dimensions[1],
        },
        ..PageStyle::default()
    };
    let page = MessagePacket::parse(0, &packet, style, MAX_TOKENS)?.simple_page_with_style(
        [0, 0],
        style,
        &FixedPitch,
    );
    let mut window = window::MessageBoxWindow::default();
    window.send(window::message::OPEN);
    for _ in 0..24 {
        window.run(1.0, None, &mut Vec::new());
    }
    let mut snapshot = tests::published_snapshot(style, 1);
    snapshot.name_window = None;
    snapshot.cursor = None;
    snapshot.revealed = 1;
    snapshot.balloon.live = Some(lycoris_engine::message::balloon::LiveBalloonSnapshot {
        kind: lycoris_engine::message::BalloonKind::Cursor,
        dispatch: 0x22,
        record_offset: 0,
        count: 1,
        cancel_allowed: false,
        cursor: 0,
        timer: f32::MAX,
        elapsed: 0.0,
        open_clock: 0.0,
        waits_forever: true,
        accepting_input: true,
        mirror: 0,
        halfwords: 0,
        frame_refused: None,
        frames: Vec::new(),
        decorations: Vec::new(),
        points: Vec::new(),
        cursor_position: [0.0; 2],
        cursor_animation_elapsed: 0.0,
    });
    let mut choice_page = page.clone();
    window::translate_page(&mut choice_page, [100, 0]);
    snapshot.balloon_options = vec![choice_page];
    let published_window = window.publish();
    let box_x = 200.0 + f64::from(published_window.offset()[0]);
    let mut box_page = page.clone();
    window::translate_page(&mut box_page, [200, 0]);
    snapshot.windows.message_box = Some(published_window);
    snapshot.windows.message_box_text = vec![box_page];
    snapshot.windows.message_box_local_tiles = Some(window_tiles);
    let composed = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            local_tiles: Some(&dialogue_tiles),
            ..Default::default()
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert_eq!(composed.runs.len(), 3);
    assert!(
        composed
            .runs
            .iter()
            .all(|run| run.quads == 1 && run.missing.is_empty())
    );
    assert_eq!(composed.items.len(), 3);
    for (x, expected, producer) in [
        (0.0, [255, 0, 0], "dialogue"),
        (100.0, [255, 0, 0], "choice"),
        (box_x, [0, 255, 0], "message box"),
    ] {
        let item = composed
            .items
            .iter()
            .find(|item| item.rect[0] == x)
            .ok_or_else(|| other(format!("missing {producer} glyph")))?;
        assert_eq!(&item.rect[2..], &[26.0, 26.0]);
        let texture = item
            .texture
            .as_ref()
            .ok_or_else(|| other("missing glyph texture"))?;
        let image = composed
            .images
            .iter()
            .find(|image| image.key == texture.key)
            .ok_or_else(|| other("missing glyph image"))?;
        let colour = image
            .pixels
            .iter()
            .copied()
            .find(|pixel| pixel[3] != 0)
            .ok_or_else(|| other("empty glyph image"))?;
        assert_eq!(
            colour[..3],
            expected,
            "{producer} must use its own RMF's glyph block"
        );
    }
    Ok(())
}

#[test]
fn local_glyph_atlas_accepts_large_bounded_spans_and_rejects_absent_tiles() -> io::Result<()> {
    let mut font_bytes = Vec::from(*b"Kods");
    font_bytes.extend_from_slice(&1_u32.to_le_bytes());
    font_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    let font = Font::parse(
        &font_bytes,
        lycoris_core::GameBuild::Japan,
        &font::Limits::default(),
    )?
    .with_clut(
        font::Clut::from_words([0x8080_8080; font::CLUT_ENTRIES]),
        None,
    );
    let local = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &vec![0x11; 701 * font::TILE_BYTES],
        &font::Limits::default(),
    )?;
    let slot = |index| BankedSlot {
        slot: font::GlyphSlot {
            source: 2,
            page: 0,
            half: 0,
            index,
        },
        bank: font::MESSAGE_BOX_BANK,
    };
    let (_, images) = build_atlases(&font, Some(&local), &[slot(0), slot(700)], 0, None)?;
    assert_eq!(images.len(), 1);
    assert!(images[0].dimensions[0] <= 512 && images[0].dimensions[1] <= 2048);
    let error = build_atlases(&font, Some(&local), &[slot(701)], 0, None)
        .err()
        .ok_or_else(|| other("an absent source tile must fail"))?;
    assert!(error.to_string().contains("live_message_atlas_source"));
    Ok(())
}
