use super::{tests::usa_font, *};
use lycoris_engine::message::layout;
use lycoris_render::overlay::TextureRef;

/// The USA release, opened the way `OverlayAssets::load_with_font` opens it.
fn usa_source() -> io::Result<
    Option<(
        Box<dyn lycoris_formats::source::AssetSource>,
        lycoris_core::GameBuild,
    )>,
> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    Ok(Some((source, build)))
}

/// The published composition draws the name in the console's colour and the
/// plate in the console's ramp, whatever the dialogue's own style is.
#[test]
fn the_published_runs_take_the_right_colour_each() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let mut snapshot = super::tests::published_snapshot(style, page.drawn);
    snapshot.revealed = page.drawn;
    let name = [0x006c_u16, 0x007d, 0x007f, 0x0087, 0x0090];
    let texture = TextureRef {
        key: TextureKey {
            id: PAGE_FIRST_KEY,
            revision: 1,
        },
        uv: [0.0, 193.0 / 256.0, 256.0 / 512.0, 223.0 / 256.0],
    };
    let out = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            name: &name,
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(texture),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    let plate = out
        .items
        .iter()
        .find(|item| item.priority == overlay::priority::NAME_PLATE)
        .ok_or_else(|| other("no plate background"))?;
    assert_eq!(plate.corners, NAME_PLATE_CORNERS);
    let names: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        .collect();
    assert_eq!(names.len(), 5);
    for item in names {
        assert_eq!(item.corners, [NAME_TEXT_COLOUR; 4]);
    }
    let lines: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == overlay::priority::DIALOGUE_TEXT)
        .collect();
    assert_eq!(lines.len(), 3);
    for item in lines {
        assert_eq!(
            item.corners, [style.colour; 4],
            "the dialogue line keeps its own message state+0x00"
        );
    }
    // The name run's shadow pass is stated, never silently dropped.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.name-text-shadow-not-composited"),
        "{:?}",
        out.diagnostics
    );
    Ok(())
}

/// `PutText`'s shadow pass: a glyph reached with a non-zero `[mes+0x04]` gets
/// its own tile again at (+3, +3), one priority behind and in that colour,
/// created just before the glyph; a zero word or font page 0 draws none.
#[test]
fn a_non_zero_shadow_word_draws_the_shadow_sprite_first() {
    let quad = text_layout::GlyphQuad {
        rect: overlay::PlaneRect {
            x: -10,
            y: 20,
            width: 22,
            height: 44,
        },
        slot: GlyphSlot {
            source: 0,
            page: 1,
            half: 0,
            index: 0x5A,
        },
        word: 0x006A,
        colour: 0x80DD_864D,
        shadow: 0x4025_25DE,
        font_page: 1,
        texture: TextureRef {
            key: TextureKey { id: 1, revision: 0 },
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        draw_index: 0,
    };
    let unshadowed = text_layout::GlyphQuad { shadow: 0, ..quad };
    let page_zero = text_layout::GlyphQuad {
        font_page: 0,
        ..quad
    };
    let mut items = Vec::new();
    let mut sequence = 7;
    push_glyph_items(
        &mut items,
        &[quad, unshadowed, page_zero],
        50,
        true,
        &mut sequence,
    );
    assert_eq!(sequence, 11);
    let drawn: Vec<_> = items
        .iter()
        .map(|item| {
            (
                item.priority,
                item.sequence,
                item.corners[0],
                item.rect[0],
                item.rect[1],
            )
        })
        .collect();
    assert_eq!(
        drawn,
        [
            (51, 7, 0x4025_25DE, -7.0, 23.0),
            (50, 8, 0x80DD_864D, -10.0, 20.0),
            (50, 9, 0x80DD_864D, -10.0, 20.0),
            (50, 10, 0x80DD_864D, -10.0, 20.0),
        ]
    );
    // The name text's shadow belongs to the name window; it is not drawn here.
    let mut items = Vec::new();
    push_glyph_items(&mut items, &[quad], 95, false, &mut sequence);
    assert_eq!(items.len(), 1);
}

// ------------------------------------------------------- the talk cursor

/// A published snapshot with the cursor raised draws it, on top of the
/// dialogue line the two share priority 50 with.
#[test]
fn the_published_cursor_lands_on_top_of_the_dialogue_line() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some((source, build)) = usa_source()? else {
        return Ok(());
    };
    let cursor = CursorPage::load(source.as_ref(), build)?;
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let mut snapshot = super::tests::published_snapshot(style, page.drawn);
    snapshot.revealed = page.drawn;
    snapshot.name_window = None;
    let out = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate::default(),
        Some(&cursor),
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.talk-cursor-page-unresolved"),
        "the cursor is drawn, so it is not named: {:?}",
        out.diagnostics
    );
    let fifty: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == overlay::priority::TALK_CURSOR)
        .collect();
    assert_eq!(fifty.len(), 4, "three revealed glyphs and the indicator");
    let last = fifty.last().ok_or_else(|| other("no priority-50 item"))?;
    assert_eq!(
        last.kind,
        overlay::OverlayKind::Quad,
        "cursor animation creates its helper after put text, so the indicator is emitted last and lands on top"
    );
    assert_eq!(last.rect, [288.0, 200.0, 24.0, 24.0]);
    // A window with no dwell raises no cursor at all.
    snapshot.cursor = None;
    let quiet = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate::default(),
        Some(&cursor),
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        quiet
            .items
            .iter()
            .all(|item| item.kind == overlay::OverlayKind::Glyph),
        "no dwell, no indicator"
    );
    Ok(())
}

// ------------------------------------------- the balloon and the bust-up
