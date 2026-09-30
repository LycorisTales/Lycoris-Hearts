use lycoris_engine::message::{Dimensions, FixedPitch, LaidPage, MessagePacket, PageStyle};
use lycoris_render::overlay::{
    self, Aspect, OverlayKind, Placement, PlaneRect, TextureKey, TextureRef,
};
use lycoris_render::text_layout::{
    self, AtlasSet, DialogueFurniture, PageAtlas, TALK_CURSOR_KEYFRAMES,
};
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ------------------------------------------------------------- a test page --

fn sentence(glyphs: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x25, 0x00, 0x00];
    out.extend_from_slice(&glyphs.to_le_bytes());
    out
}
fn position(x: i16, y: i16) -> Vec<u8> {
    let mut out = vec![0x04, 0x20];
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out
}
fn dimensions(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0x03, 0x20];
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out
}
fn colour(word: u32) -> Vec<u8> {
    let mut out = vec![0x02, 0x20];
    out.extend_from_slice(&word.to_le_bytes());
    out
}

/// Four glyphs of font page 1 half 0 at the dialogue dimensions, plus one `01`
/// space, positioned at the plane origin's left.
fn laid_page() -> io::Result<LaidPage> {
    let mut stream = Vec::new();
    stream.extend_from_slice(&sentence(4));
    stream.extend_from_slice(&dimensions(0x0B33, 0x1666));
    stream.extend_from_slice(&colour(0x805F_696A));
    stream.extend_from_slice(&position(-44, 190));
    for word in [0x0010u16, 0x0011, 0x0012] {
        stream.extend_from_slice(&word.to_le_bytes());
    }
    stream.extend_from_slice(&[0x01, 0x00]); // the `01` space built-in
    stream.extend_from_slice(&0x0013u16.to_le_bytes());
    stream.extend_from_slice(&[0x00, 0x00]);

    let mut raw = Vec::new();
    raw.extend_from_slice(&4u32.to_le_bytes());
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw.extend_from_slice(&stream);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 1 << 16)?;
    packet
        .layout(0, [0, 0], &FixedPitch)
        .ok_or_else(|| invalid("the fixture page did not lay out"))
}

fn atlas() -> AtlasSet {
    AtlasSet::new(vec![PageAtlas {
        page: 1,
        half: 0,
        bank: lycoris_formats::font::DIALOGUE_BANK,
        key: TextureKey { id: 7, revision: 1 },
        columns: 16,
        rows: 2,
        first: 0,
    }])
}

// ------------------------------------------------------------ glyph  quads --

#[test]
fn a_glyph_quad_is_the_create_sprt_box_and_a_whole_cell() -> io::Result<()> {
    let page = laid_page()?;
    let atlases = atlas();
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &atlases, usize::MAX, &mut missing)?;
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(quads.len(), 4, "the `01` space emits no sprite");
    assert_eq!(page.drawn, 5, "but it is still a drawn token");

    // 22 x 44 at 0x0B33 / 0x1666, and the `04 20` y is the baseline.
    assert_eq!(
        quads[0].rect,
        PlaneRect {
            x: -44,
            y: 190 - 44,
            width: 22,
            height: 44,
        }
    );
    // Fixed pitch advances 22 per token, and the space between glyph 2 and 3
    // costs its own advance without a quad.
    assert_eq!(quads[1].rect.x, -44 + 22);
    assert_eq!(quads[2].rect.x, -44 + 44);
    assert_eq!(quads[3].rect.x, -44 + 88, "the space kept its column");

    // Whole-cell UVs on a 16 x 2 atlas: cell 0 is [0, 0]..[1/16, 1/2].
    assert_eq!(quads[0].texture.uv, [0.0, 0.0, 1.0 / 16.0, 0.5]);
    assert_eq!(quads[0].texture.key.id, 7);
    assert_eq!(quads[0].slot.page, 1);
    assert_eq!(quads[0].slot.half, 0);
    assert_eq!(quads[0].slot.index, 0, "(0x10 - 0x10) + 240 * 0");
    assert_eq!(quads[3].slot.index, 3);
    assert_eq!(quads[0].colour, 0x805F_696A, "mes+0x00 rides the vertex");
    Ok(())
}

/// The reveal is a prefix of the drawn tokens, and a `01` space consumes one
/// step without adding a quad.
#[test]
fn the_reveal_limit_selects_a_prefix_of_the_drawn_tokens() -> io::Result<()> {
    let page = laid_page()?;
    let atlases = atlas();
    let counts: Vec<usize> = (0..=5)
        .map(|revealed| {
            let mut missing = Vec::new();
            text_layout::page_quads(&page, &atlases, revealed, &mut missing)
                .map(|quads| quads.len())
                .unwrap_or(usize::MAX)
        })
        .collect();
    assert_eq!(counts, vec![0, 1, 2, 3, 3, 4], "step 4 is the space");
    Ok(())
}

/// A page this frame did not upload is reported, never substituted.
#[test]
fn an_unuploaded_page_is_reported_rather_than_drawn() -> io::Result<()> {
    let page = laid_page()?;
    let atlases = AtlasSet::default();
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &atlases, usize::MAX, &mut missing)?;
    assert!(quads.is_empty());
    assert_eq!(missing.len(), 4);
    assert!(missing.iter().all(|(_, slot)| slot.is_some()));
    Ok(())
}

#[test]
fn a_file_local_glyph_routes_to_page_zero_half_zero() -> io::Result<()> {
    let mut stream = Vec::new();
    stream.extend_from_slice(&sentence(1));
    stream.extend_from_slice(&dimensions(0x0B33, 0x1666));
    stream.extend_from_slice(&position(0, 0));
    stream.extend_from_slice(&0x8010u16.to_le_bytes());
    stream.extend_from_slice(&[0x00, 0x00]);
    let mut raw = Vec::new();
    raw.extend_from_slice(&1u32.to_le_bytes());
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw.extend_from_slice(&stream);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 1 << 16)?;
    let page = packet
        .layout(0, [0, 0], &FixedPitch)
        .ok_or_else(|| invalid("no page"))?;
    let atlases = AtlasSet::new(vec![PageAtlas {
        page: 0,
        half: 0,
        bank: lycoris_formats::font::DIALOGUE_BANK,
        key: TextureKey { id: 1, revision: 1 },
        columns: 4,
        rows: 3,
        first: 0,
    }]);
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &atlases, usize::MAX, &mut missing)?;
    assert!(missing.is_empty());
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].slot.source, 2);
    assert_eq!((quads[0].slot.page, quads[0].slot.half), (0, 0));
    assert_eq!(quads[0].slot.index, 0);
    Ok(())
}

// ------------------------------------------------------------- talk cursor --

/// PAF slot 3 alias 2: seven blocks stepping 2 units up every 5 frames over a
/// 30-frame loop, exactly as the `500_13.mp4` frame table shows.
#[test]
fn the_talk_cursor_steps_two_units_every_five_frames() -> io::Result<()> {
    let offsets: Vec<i32> = (0..30)
        .map(|frame| text_layout::talk_cursor_offset(frame as f32))
        .collect();
    assert_eq!(&offsets[0..5], &[0, 0, 0, 0, 0]);
    assert_eq!(&offsets[5..10], &[-2; 5]);
    assert_eq!(&offsets[25..29], &[-10; 4]);
    assert_eq!(offsets[29], -12, "the t = 29 block holds one frame");
    assert_eq!(
        text_layout::talk_cursor_offset(30.0),
        0,
        "the sequence restarts at 30"
    );
    assert_eq!(text_layout::talk_cursor_offset(35.0), -2);
    assert_eq!(TALK_CURSOR_KEYFRAMES.len(), 7);
    Ok(())
}

/// A 24x24 sprite at (300, 220) with origin (12, 12) occupies x 608..632 and y 448..472 in 640x480
/// output.
#[test]
fn the_talk_cursor_lands_where_the_savestate_puts_it() -> io::Result<()> {
    let rect = text_layout::talk_cursor_rect(0.0);
    assert_eq!(
        rect,
        PlaneRect {
            x: 288,
            y: 208,
            width: 24,
            height: 24
        }
    );
    let placement = Placement::new([640, 480], Aspect::NARROW)?;
    let pixels = placement.plane_rect(rect);

    for (value, want) in [
        (pixels.x0, 608.0),
        (pixels.y0, 448.0),
        (pixels.x1, 632.0),
        (pixels.y1, 472.0),
    ] {
        assert!(
            (value - want).abs() < 1.0 / 32.0,
            "{value} is not {want} within a GS subtexel"
        );
    }
    // The savestate caught the marker at the top of its bob, sprite y 208.
    let top = text_layout::talk_cursor_rect(29.0);
    assert_eq!(top.y, 208 - 12);
    Ok(())
}

/// `talk_cursor_uv` refuses a page too small to hold the tile at (472, 128)
/// rather than clamping it.
#[test]
fn the_cursor_uv_window_is_the_tile_in_two_d_page_zero() -> io::Result<()> {
    let uv = text_layout::talk_cursor_uv([512, 256])?;
    assert_eq!(
        uv,
        [472.0 / 512.0, 128.0 / 256.0, 496.0 / 512.0, 152.0 / 256.0]
    );
    assert!(text_layout::talk_cursor_uv([512, 128]).is_err());
    assert!(text_layout::talk_cursor_uv([0, 0]).is_err());
    Ok(())
}

// ----------------------------------------------------------------- ordering --

#[test]
fn the_dialogue_group_is_in_the_engines_submission_order() -> io::Result<()> {
    let page = laid_page()?;
    let atlases = atlas();
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &atlases, usize::MAX, &mut missing)?;
    let cursor_texture = TextureRef {
        key: TextureKey { id: 9, revision: 1 },
        uv: text_layout::talk_cursor_uv([512, 256])?,
    };
    let furniture = DialogueFurniture {
        message_box: Some((
            PlaneRect {
                x: -280,
                y: 150,
                width: 560,
                height: 120,
            },
            0x8080_8080,
            None,
        )),
        portrait: None,
        talk_cursor: Some((0.0, cursor_texture)),
    };
    let items = text_layout::dialogue_items(&quads, &furniture, 0);
    assert_eq!(items.len(), quads.len() + 2);
    assert_eq!(items[0].kind, OverlayKind::MessageBox);
    assert_eq!(items[0].priority, overlay::priority::TALK_BALLOON);
    assert_eq!(items[1].kind, OverlayKind::Glyph);
    assert_eq!(items[1].priority, overlay::priority::DIALOGUE_TEXT);
    let last = items
        .last()
        .ok_or_else(|| invalid("the dialogue group is empty"))?;
    assert_eq!(
        last.priority,
        overlay::priority::TALK_CURSOR,
        "the cursor shares 50 with the text"
    );
    assert_eq!(last.kind, OverlayKind::Quad);
    assert!(
        last.sequence > items[1].sequence,
        "the tie-break puts the cursor after the text"
    );
    // The ordering is exactly what `submission_order` produces, so
    // `OverlayPass::composite` cannot refuse it.
    let mut copy = items.clone();
    overlay::submission_order(&mut copy);
    assert_eq!(copy, items);
    Ok(())
}

#[test]
fn a_portrait_item_carries_its_gap() -> io::Result<()> {
    let furniture = DialogueFurniture {
        portrait: Some((
            PlaneRect {
                x: -300,
                y: -200,
                width: 200,
                height: 300,
            },
            0x8080_8080,
            TextureRef {
                key: TextureKey { id: 3, revision: 1 },
                uv: [0.0, 0.0, 1.0, 1.0],
            },
        )),
        ..DialogueFurniture::default()
    };
    let items = text_layout::dialogue_items(&[], &furniture, 0);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, OverlayKind::Portrait);
    assert!(
        items[0]
            .note
            .is_some_and(|note| note.contains("not decoded")),
        "the portrait must declare its undecoded submission"
    );
    Ok(())
}

// --------------------------------------------------------------- real font --

/// With the disc's own tiles, a page's quads address real cells: the atlas is
/// `font_page_atlas`'s, and the UVs land on texel edges.
#[test]
fn real_font_tiles_pack_into_an_atlas_the_quads_address() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        println!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let (Some(page1), Some(clut)) = (font.page(1, 0), font.clut()) else {
        println!("skipped: this source has no page 1 half 0 or no CLUT");
        return Ok(());
    };
    let key = TextureKey { id: 1, revision: 1 };
    let columns = 16u32;
    let count = 32usize;
    let image = overlay::font_page_atlas(
        page1,
        clut,
        lycoris_formats::font::DIALOGUE_BANK,
        0,
        count,
        columns,
        key,
    )?;
    assert_eq!(image.dimensions, [16 * 32, 2 * 32]);
    let atlases = AtlasSet::new(vec![PageAtlas {
        page: 1,
        half: 0,
        bank: lycoris_formats::font::DIALOGUE_BANK,
        key,
        columns,
        rows: 2,
        first: 0,
    }]);
    let page = laid_page()?;
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &atlases, usize::MAX, &mut missing)?;
    assert!(missing.is_empty());
    assert_eq!(quads.len(), 4);
    for quad in &quads {
        assert!(quad.slot.index < count, "a quad addressed an unpacked cell");
        // Texel edges: every UV is a whole texel of the packed atlas.
        for (index, value) in quad.texture.uv.iter().enumerate() {
            let extent = if index % 2 == 0 {
                image.dimensions[0]
            } else {
                image.dimensions[1]
            };
            let texel = value * extent as f32;
            assert_eq!(texel, texel.round(), "UV {value} is not on a texel edge");
        }
    }
    assert_eq!(Dimensions::DIALOGUE_2005.box_size(), [22, 44]);
    Ok(())
}
