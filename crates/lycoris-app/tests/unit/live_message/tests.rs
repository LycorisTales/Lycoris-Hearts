use super::*;
use lycoris_engine::message::{FixedPitch, layout};
use lycoris_formats::font::GlyphSlot;
use lycoris_render::overlay::{PlaneRect, TextureRef};

#[test]
fn a_full_atlas_cache_drops_the_least_recently_used_runs_only() {
    let key = |first| AtlasCacheKey {
        tiles: [0; 32],
        page: 0,
        half: 0,
        bank: 0,
        first,
        count: 1,
        palette: [[0; 4]; font::BANK_ENTRIES],
        source: AtlasSource::GameRun { fields: true },
    };
    let image = OverlayImage {
        key: TextureKey { id: 1, revision: 1 },
        dimensions: [10, 10],
        pixels: vec![[0; 4]; 100].into(),
        sdf: None,
    };
    let mut cache = AtlasCache::default();
    for first in 0..4 {
        cache.insert(key(first), &image, 400);
    }
    // The first run is asked for again, so the second is the oldest.
    assert!(cache.get(&key(0)).is_some());
    cache.insert(key(4), &image, 400);
    assert!(cache.get(&key(0)).is_some(), "a run in use stays");
    assert!(cache.get(&key(4)).is_some());
    assert!(cache.get(&key(1)).is_none(), "the oldest run goes");
    assert!(cache.texels <= 400);
}

#[test]
fn a_synthetic_page_places_glyphs_on_create_sprts_own_boxes() -> io::Result<()> {
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, // 04 20 absolute (-78, 190)
        0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00, // four glyphs
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &FixedPitch);
    assert_eq!(page.drawn, 4);
    assert_eq!(
        lycoris_engine::message::glyph_box(style.dimensions),
        [22, 44]
    );
    for (index, placed) in page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .enumerate()
    {
        let rect = text_layout::glyph_rect(placed);
        assert_eq!(
            rect,
            PlaneRect {
                x: -78 + 22 * index as i32,
                y: 190 - 44,
                width: 22,
                height: 44,
            },
            "glyph {index}"
        );
    }

    let line = page
        .lines
        .first()
        .ok_or_else(|| io::Error::other("no line"))?;
    assert_eq!(line.width, 88);
    assert_eq!(line.centre_x(), -44);
    // Only the tokens before the cursor are revealed, and both a glyph and
    // an `01` space count.
    assert_eq!(revealed_before(&tokens, Some(10)), 2);
    assert_eq!(revealed_before(&tokens, None), 4);
    Ok(())
}

#[test]
fn the_runs_are_in_the_engines_submission_order() {
    let rect = PlaneRect {
        x: 0,
        y: 0,
        width: 22,
        height: 44,
    };
    let texture = TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.0, 0.0, 1.0, 1.0],
    };
    let mut items = vec![
        overlay::glyph_quad_at(
            rect,
            0x8080_8080,
            texture,
            overlay::priority::TALK_CURSOR,
            5,
        ),
        overlay::glyph_quad_at(rect, 0x8080_8080, texture, NAME_TEXT_PRIORITY, 1),
        overlay::fade_quad([0x5500_0000; 4], 9),
        overlay::glyph_quad_at(
            rect,
            0x8080_8080,
            texture,
            overlay::priority::TALK_CURSOR,
            4,
        ),
        overlay::glyph_quad_at(rect, 0x8080_8080, texture, NAME_TEXT_PRIORITY, 0),
    ];
    overlay::submission_order(&mut items);
    let order: Vec<(u16, u32)> = items
        .iter()
        .map(|item| (item.priority, item.sequence))
        .collect();
    assert_eq!(
        order,
        vec![(95, 0), (95, 1), (50, 4), (50, 5), (10, 9)],
        "descending priority, creation index within one"
    );
    // Every glyph is flat, so the whole list can be finished by the integer
    // oracle; none of them is gouraud.
    assert!(items.iter().all(overlay::OverlayItem::flat));
}

/// A glyph whose page the frame did not upload is reported, never drawn
/// with a substituted cell.
#[test]
fn an_unuploaded_page_is_reported_rather_than_substituted() -> io::Result<()> {
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let page = layout::layout_page(&tokens, PageStyle::default(), [0, 0], &FixedPitch);
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &AtlasSet::default(), page.drawn, &mut missing)?;
    assert!(quads.is_empty());
    assert_eq!(missing.len(), 2);
    // Both name their routed slot, which is `font::glyph_page_slot`'s.
    assert_eq!(
        missing.first().and_then(|(_, slot)| *slot),
        font::glyph_page_slot(0x006c, 1)
    );
    Ok(())
}

// ------------------------------------------------- live sprite sequences

// ------------------------------------------------------- the name plate

pub(super) fn game_source_path() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from);
    if path.is_none() {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
    }
    path
}

pub(super) fn usa_font() -> io::Result<Option<Font>> {
    let Some(path) = game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )
    .map(Some)
}

#[test]
fn the_two_clut_banks_are_two_atlases_and_bank_one_is_unchanged() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let slot = GlyphSlot {
        source: 0,
        page: font::DIALOGUE_FONT_PAGE,
        half: 0,
        index: 0x20,
    };
    let build = |bank: usize| {
        build_atlases(
            &font,
            None,
            &[BankedSlot { slot, bank }],
            ATLAS_FIRST_KEY,
            None,
        )
    };
    let (dialogue_set, dialogue_images) = build(font::DIALOGUE_BANK)?;
    let (box_set, box_images) = build(font::MESSAGE_BOX_BANK)?;
    assert_eq!(dialogue_set.pages().len(), 1);
    assert_eq!(box_set.pages().len(), 1);
    let dialogue_page = dialogue_set
        .pages()
        .first()
        .ok_or_else(|| other("no atlas"))?;
    let box_page = box_set.pages().first().ok_or_else(|| other("no atlas"))?;
    assert_eq!(dialogue_page.bank, font::DIALOGUE_BANK);
    assert_eq!(box_page.bank, font::MESSAGE_BOX_BANK);

    // (1) The bank-1 atlas is the call this path has always made.
    let tiles = font
        .page(font::DIALOGUE_FONT_PAGE, 0)
        .ok_or_else(|| other("no page 1 half 0"))?;
    let clut = font.clut().ok_or_else(|| other("no CLUT"))?;
    let reference = overlay::font_page_atlas(
        tiles,
        clut,
        font::DIALOGUE_BANK,
        slot.index,
        1,
        ATLAS_COLUMNS,
        dialogue_page.key,
    )?;
    let built = dialogue_images.first().ok_or_else(|| other("no image"))?;
    assert_eq!(built.key, reference.key);
    assert_eq!(built.dimensions, reference.dimensions);
    assert_eq!(built.pixels, reference.pixels);
    assert_eq!(bank_tag(font::DIALOGUE_BANK), 0);

    // (2) Bank 2 is a different image under a different revision.
    let boxed = box_images.first().ok_or_else(|| other("no image"))?;
    assert_ne!(boxed.key.revision, dialogue_page.key.revision);
    assert_ne!(boxed.pixels, built.pixels);

    // (3) Both at once: two atlases, each slot resolving to its own.
    let (both, images) = build_atlases(
        &font,
        None,
        &[
            BankedSlot {
                slot,
                bank: font::DIALOGUE_BANK,
            },
            BankedSlot {
                slot,
                bank: font::MESSAGE_BOX_BANK,
            },
        ],
        ATLAS_FIRST_KEY,
        None,
    )?;
    assert_eq!(both.pages().len(), 2);
    assert_eq!(images.len(), 2);
    // The second atlas is named by its texels, never by the next label's
    // key (`ATLAS_FIRST_KEY + 1` belongs to whichever label comes next).
    assert_eq!(images[0].key.id, ATLAS_FIRST_KEY);
    assert_ne!(images[1].key.id, ATLAS_FIRST_KEY + 1);
    assert_eq!(images[1].key.id >> 48, 0xF9A7);
    let found = |bank: usize| both.find_in_bank(slot, bank).map(|atlas| atlas.key);
    assert_eq!(found(font::DIALOGUE_BANK), Some(dialogue_page.key));
    assert_ne!(found(font::MESSAGE_BOX_BANK), found(font::DIALOGUE_BANK));
    assert_eq!(found(font::CLUT_BANKS), None);
    // The default lookup is still the dialogue's.
    assert_eq!(
        both.find(slot).map(|atlas| atlas.key),
        found(font::DIALOGUE_BANK)
    );
    // (4) A redraw reuses the built atlases: same keys, the same pixels.
    let (again, again_images) = build_atlases(
        &font,
        None,
        &[
            BankedSlot {
                slot,
                bank: font::DIALOGUE_BANK,
            },
            BankedSlot {
                slot,
                bank: font::MESSAGE_BOX_BANK,
            },
        ],
        ATLAS_FIRST_KEY,
        None,
    )?;
    assert_eq!(again, both);
    for (first, second) in images.iter().zip(&again_images) {
        assert_eq!(first.key, second.key);
        assert!(std::sync::Arc::ptr_eq(&first.pixels, &second.pixels));
    }
    Ok(())
}

/// A snapshot with a live window, built field by field: `MessageSnapshot`
/// has no `Default`, and every field here is one `TalkRuntime::snapshot`
/// publishes.
pub(super) fn published_snapshot(
    style: PageStyle,
    total: usize,
) -> lycoris_engine::message::MessageSnapshot {
    use lycoris_engine::message::{MessageSnapshot, NameWindow};
    MessageSnapshot {
        tick: 7,
        file_slot: 2,
        packet: 3,
        text_slot: 2,
        text_pool_words: Vec::new(),
        page: Some(0),
        revealed: 3,
        total,
        signal: 0,
        wait_remaining: 60.0,
        wait_flags: 1,
        skip_lock: 0,
        waiting: true,
        cursor: Some(23.0),
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window: Some(NameWindow {
            mode: 1,
            window: 6,
            y: 118,
            message: 0,
            speaker: Some(0),
            name: None,
            flipped: false,
        }),
        box_extent: [0, 0],
        ended: false,
        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    }
}

/// The published path lays the same two runs out of a `MessageSnapshot`,
/// with no savestate anywhere, and reports the producers whose texels live
/// in GS VRAM.
#[test]
fn the_published_snapshot_lays_out_the_same_runs() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, // 04 20 absolute (-78, 190)
        0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00,
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let snapshot = published_snapshot(style, page.drawn);
    // Five roster glyph ids; the plate lays them out the same way.
    let name = [0x006c_u16, 0x007d, 0x007f, 0x0087, 0x0090];
    let out = compose_published(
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
        0,
        None,
    )?;
    assert_eq!(out.runs.len(), 2, "the dialogue line and the plate's name");
    let dialogue = out
        .runs
        .iter()
        .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
        .ok_or_else(|| other("no dialogue run"))?;
    assert_eq!(dialogue.revealed, 3, "the snapshot's own revealed count");
    assert_eq!(dialogue.quads, 3, "only revealed glyphs become quads");
    let plate = out
        .runs
        .iter()
        .find(|run| run.priority == NAME_TEXT_PRIORITY)
        .ok_or_else(|| other("no name run"))?;

    assert_eq!(
        name_plate_rect(118, false),
        PlaneRect {
            x: NAME_PLATE_X,
            y: 118,
            width: NAME_PLATE_WIDTH,
            height: 30,
        }
    );
    assert_eq!(
        name_plate_rect(118, true).x,
        NAME_PLATE_X_MIRRORED - NAME_PLATE_WIDTH,
        "a mirrored plate subtracts its width"
    );
    assert_eq!(plate.origin, [-280, 156]);
    assert_eq!(plate.quads, 5);
    // Items come back in the engine's own order and every one of them is
    // answerable by the integer oracle.
    assert_eq!(out.items.len(), 8);
    assert!(out.items.iter().all(overlay::OverlayItem::oracle_ready));
    let order: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert!(order.windows(2).all(|pair| pair[0] >= pair[1]));
    // The producers whose texels are in GS VRAM are named, not drawn.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.name-plate-background-page-unresolved"),
        "{:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.talk-cursor-page-unresolved"),
        "{:?}",
        out.diagnostics
    );
    // With a page resolved, the plate's background is composited from the
    // same `Init` literals the savestate path reads.
    let texture = TextureRef {
        key: TextureKey {
            id: PAGE_FIRST_KEY,
            revision: 1,
        },
        uv: [0.0, 193.0 / 256.0, 256.0 / 512.0, 223.0 / 256.0],
    };
    let with_page = compose_published(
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
    let background = with_page.items.first().ok_or_else(|| other("no items"))?;
    assert_eq!(background.priority, overlay::priority::NAME_PLATE);
    assert_eq!(background.rect, [-300.0, 118.0, 256.0, 30.0]);
    // A snapshot with no window open contributes nothing at all.
    let mut closed = published_snapshot(style, page.drawn);
    closed.file_slot = -1;
    let empty = compose_published(
        &closed,
        None,
        &PublishedNamePlate::default(),
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(empty.items.is_empty());
    assert!(empty.runs.is_empty());
    Ok(())
}

fn one_glyph_simple_packet(word: u16) -> Vec<u8> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&1u32.to_le_bytes());
    packet.extend_from_slice(&0u32.to_le_bytes());
    packet.extend_from_slice(&word.to_le_bytes());
    packet.extend_from_slice(&0u16.to_le_bytes());
    packet
}

#[test]
fn anonymous_modes_replace_roster_and_rmf_text_with_three_question_marks() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let raw = one_glyph_simple_packet(0x006C);
    let authored_name = [0x006C, 0x007D, 0x007F, 0x0087, 0x0090];
    for mode in [5u16, 6] {
        let mut snapshot = published_snapshot(PageStyle::default(), 0);
        snapshot.page = None;
        snapshot.name_window = snapshot.name_window.map(|mut window| {
            window.mode = mode;
            window.message = 0;
            window
        });
        let out = compose_published(
            &snapshot,
            None,
            &PublishedNamePlate {
                name: &authored_name,
                simple_packet: Some(&raw),
                local_tiles: None,
                mirrored: false,
                texture: None,
            },
            None,
            None,
            &font,
            ATLAS_FIRST_KEY,
            0,
            None,
        )?;
        let run = out
            .runs
            .iter()
            .find(|run| run.priority == NAME_TEXT_PRIORITY)
            .ok_or_else(|| other("anonymous name produced no run"))?;
        assert_eq!(run.quads, 3);
        assert_eq!(run.text, "???");
        for glyph in out
            .items
            .iter()
            .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        {
            assert_eq!(glyph.corners, [NAME_TEXT_COLOUR; 4]);
        }
        assert!(
            out.diagnostics
                .iter()
                .any(|entry| { entry.code == "overlay.name-text-shadow-not-composited" })
        );
    }
    Ok(())
}

#[test]
fn frame_out_and_field_window_requests_do_not_draw_a_character_plate() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let texture = TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.0, 0.0, 1.0, 1.0],
    };
    let mut frame_out = published_snapshot(PageStyle::default(), 0);
    frame_out.page = None;
    frame_out.name_window = frame_out.name_window.map(|mut window| {
        window.mode = 0;
        window
    });
    let out = compose_published(
        &frame_out,
        None,
        &PublishedNamePlate {
            name: &[0x006C],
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
    assert!(out.items.is_empty());
    assert!(out.runs.is_empty());

    let mut field = frame_out;
    field.name_window = field.name_window.map(|mut window| {
        window.mode = 9;
        window.window = 5;
        window.y = i16::MIN;
        window
    });
    let out = compose_published(
        &field,
        None,
        &PublishedNamePlate {
            name: &[0x006C],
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
    // Window 5's plate is the map-name window's,
    // drawn from `WindowsSnapshot::map_name`, not by the talk's compositor.
    assert!(out.items.is_empty());
    assert!(
        !out.diagnostics
            .iter()
            .any(|entry| entry.code == "overlay.field-name-window-layout-unresolved")
    );
    Ok(())
}

#[test]
fn a_standalone_message_box_does_not_draw_the_closed_dialogues_name_plate() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle::default();
    let tokens = walk_tokens(&[0x6c, 0x00], 0, MAX_TOKENS)?;
    let box_page = lycoris_engine::message::layout::layout_page(
        &tokens,
        style,
        [0, 0],
        &SpacingTable::new(&font),
    );
    let mut snapshot = published_snapshot(style, 0);
    snapshot.file_slot = -1;
    snapshot.text_slot = -1;
    snapshot.page = None;
    snapshot.cursor = None;
    let mut box_window = lycoris_engine::message::window::MessageBoxWindow::default();
    let _ = box_window.send(lycoris_engine::message::window::message::OPEN);
    let mut sounds = Vec::new();
    let _ = box_window.run(1.0, None, &mut sounds);
    snapshot.windows.message_box = Some(box_window.publish());
    snapshot.windows.message_box_text.push(box_page);

    let out = compose_published(
        &snapshot,
        None,
        &PublishedNamePlate {
            name: &[0x006c],
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(TextureRef {
                key: TextureKey { id: 1, revision: 1 },
                uv: [0.0, 0.0, 1.0, 1.0],
            }),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(out.runs.iter().any(|run| run.source == "message box text"));
    assert!(
        out.runs
            .iter()
            .all(|run| run.priority != NAME_TEXT_PRIORITY)
    );
    assert!(
        out.items
            .iter()
            .all(|item| item.priority != overlay::priority::NAME_PLATE)
    );
    Ok(())
}

/// Message text reads the process-wide table, the same parse a fresh read
/// of the embedded document gives.
#[test]
fn the_shared_glyph_table_reads_like_a_fresh_parse() {
    let shared = crate::profile_model::glyph_table();
    let fresh = lycoris_formats::rmf::english_glyph_table();
    assert_eq!(shared.is_some(), fresh.is_ok());
    let (Some(shared), Ok(fresh)) = (shared, fresh) else {
        return;
    };
    assert_eq!(shared.len(), fresh.len());
    assert_eq!(shared.provenance(), fresh.provenance());
    assert_eq!(shared.build_coverage(), fresh.build_coverage());
    assert_eq!(shared.source_sha256(), fresh.source_sha256());
    for word in 0..=u16::MAX {
        assert_eq!(shared.get(word), fresh.get(word), "glyph {word:#06X}");
    }
}
