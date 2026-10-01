use super::*;
use lycoris_engine::{
    debug_menu::{DebugMenuItem, DebugMenuPage, DebugMenuRow},
    world::clock::TimeParts,
};
use lycoris_formats::fis::{AlphaScale, RgbaImage};

fn source() -> io::Result<Option<Box<dyn AssetSource>>> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set an explicit game source for the original debug font");
        return Ok(None);
    };
    if !path.exists() {
        eprintln!("skipped: original game source not available for debug atlas check");
        return Ok(None);
    }
    lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
        .map(Some)
}

#[test]
fn small_ascii_uses_native_uvs_modulate_alpha_and_linear_filter() -> io::Result<()> {
    let rgba = RgbaImage {
        dimensions: [256, 256],
        pixels: vec![[128, 128, 128, 128]; 256 * 256],
        alpha: AlphaScale::GsStored,
    };
    let font = DebugFont {
        image: OverlayImage::new(ASCII_KEY, &rgba)?,
    };
    let mut items = Vec::new();
    font.ascii(&mut items, 80, 24, "!", WHITE, true);
    assert_eq!(items.len(), 2);
    let text = &items[1];
    assert_eq!(
        text.texture.unwrap().uv,
        [0.5 / 256.0, 0.25 / 256.0, 4.5 / 256.0, 16.25 / 256.0]
    );
    assert_eq!(text.corners, [WHITE; 4]);
    assert_eq!(text.rect[0], -240.0);
    assert!(matches!(
        text.kind,
        OverlayKind::ScriptSprite {
            tfx: 0,
            tcc: 1,
            filter: 3,
            alpha_fix: None,
            ..
        }
    ));
    assert_eq!(items[0].corners, [0x8010_1010; 4]);
    let mut spaced = Vec::new();
    font.ascii(&mut spaced, 80, 24, " !", WHITE, false);
    assert_eq!(spaced.len(), 1);
    assert!((spaced[0].rect[0] - text.rect[0] - 35.0 / 9.0).abs() < 1e-9);
    Ok(())
}

#[test]
fn original_source_menu_has_label_and_value_cursors_with_distinct_native_widths() -> io::Result<()>
{
    let Some(source) = source()? else {
        return Ok(());
    };
    let font = Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &font::Limits::default(),
    )?;
    let ascii = DebugFont::load(source.as_ref())?;
    assert_eq!(ascii.image.dimensions, [256, 80]);
    assert!(ascii.image.pixels.iter().any(|p| p[3] > 0));
    let word = font.glyph_for_shift_jis(sjis_ascii(b'A').unwrap()).unwrap();
    let slot = font::glyph_page_slot(word, 1).unwrap();
    for (dimension, space) in [(0x0a00, 7), (0x0800, 6)] {
        let mut glyphs = Vec::new();
        game_text(&font, &mut glyphs, "A A", 0, 0, [dimension, 0x0e00], NORMAL);
        assert_eq!(glyphs.len(), 2);
        assert_eq!(
            glyphs[1].rect.x - glyphs[0].rect.x,
            font.advance(dimension, slot.page, slot.half, slot.index) as i32 + space
        );
    }
    let mut named = Vec::new();
    place_words(
        &font,
        &mut named,
        [
            GameTextCell::Glyph(slot),
            GameTextCell::Space(20),
            GameTextCell::Glyph(slot),
        ]
        .into_iter(),
        0,
        0,
        [0x0a00, 0x0e00],
        NORMAL,
    );
    assert_eq!(
        named[1].rect.x - named[0].rect.x,
        font.advance(0x0a00, slot.page, slot.half, slot.index) as i32 + 20
    );
    for item in [DebugMenuItem::EventFlags, DebugMenuItem::EventValues] {
        let codes = item.label_shift_jis().unwrap();
        let mut glyphs = Vec::new();
        game_text_codes(
            &font,
            &mut glyphs,
            codes.iter().copied(),
            -280,
            -168,
            [0x0a00, 0x0e00],
            NORMAL,
        );
        assert_eq!(
            glyphs.len(),
            codes.len(),
            "original font must render every glyph in {}",
            item.label()
        );
    }
    let page = DebugMenuPage {
        page: 1,
        pages: 2,
        row: 1,
        cursor_row: 1,
        editing_number: false,
        digits: 3,
        rows: vec![
            DebugMenuRow {
                item: DebugMenuItem::ProcessingStatus,
                value: "ON".into(),
            },
            DebugMenuRow {
                item: DebugMenuItem::ChangeMap,
                value: "006".into(),
            },
            DebugMenuRow {
                item: DebugMenuItem::HeroSpeed,
                value: String::new(),
            },
        ],
    };
    let mut frame = DebugMenuFrame {
        page: Some(page),
        ..DebugMenuFrame::default()
    };
    let (items, images) = compose(&font, Some(&ascii), &frame, DisplayMode::FourThree)?;
    assert!(images.iter().any(|i| i.key == ASCII_KEY));
    assert!(items.iter().any(|i| i.kind == OverlayKind::Glyph));
    let border = items.iter().find(|i| i.priority == 56).unwrap();
    assert_eq!(border.rect, [-280.0, -168.0, 400.0, 1.0]);
    frame.page.as_mut().unwrap().editing_number = true;
    let (items, _) = compose(&font, Some(&ascii), &frame, DisplayMode::FourThree)?;
    let border = items.iter().find(|i| i.priority == 56).unwrap();
    assert_eq!(border.rect, [120.0, -168.0, 48.0, 1.0]);
    Ok(())
}

#[test]
fn processing_only_attached_talk_has_native_packet_field_and_no_background() -> io::Result<()> {
    let rgba = RgbaImage {
        dimensions: [256, 256],
        pixels: vec![[128, 128, 128, 128]; 256 * 256],
        alpha: AlphaScale::GsStored,
    };
    let font = DebugFont {
        image: OverlayImage::new(ASCII_KEY, &rgba)?,
    };
    let mut status = DebugProcessingStatus {
        map: Some(754),
        map_location: Some(1072),
        event_file: Some(800),
        event_script: Some(5),
        talk_packet: None,
        field_step: None,
        time: TimeParts {
            day: 1,
            hour: 15,
            minute: 7,
            second: 13,
            frame: 0,
        },
    };
    let mut without = Vec::new();
    processing(&font, &mut without, &status);
    assert!(without.iter().all(|i| i.priority == 1));
    status.talk_packet = Some(12);
    let mut with = Vec::new();
    processing(&font, &mut with, &status);
    assert!(with.len() > without.len());
    status.talk_packet = None;
    status.field_step = Some((3, 307));
    let mut field_step = Vec::new();
    processing(&font, &mut field_step, &status);
    let mut expected = Vec::new();
    font.ascii(&mut expected, 496, 104, "FieldStep(3,307)", WHITE, true);
    for item in &expected {
        assert!(field_step.iter().any(|actual| actual.rect == item.rect
            && actual.texture == item.texture
            && actual.corners == item.corners));
    }
    // Repeated sequence IDs cause the real compositor to reject the entire
    // overlay, including the pause sign composed alongside this text.
    for mut items in [without, with, field_step] {
        lycoris_render::overlay::submission_order(&mut items);
        for pair in items.windows(2) {
            assert!(
                pair[0].priority > pair[1].priority
                    || (pair[0].priority == pair[1].priority
                        && pair[0].sequence < pair[1].sequence),
                "processing text must remain drawable alongside other overlays"
            );
        }
    }
    Ok(())
}

#[test]
fn signed_editor_rectangles_preserve_source_color_and_native_priority() {
    let mut items = Vec::new();
    for rect in [
        PlaneRect {
            x: -160,
            y: -132,
            width: -80,
            height: 28,
        },
        PlaneRect {
            x: -160,
            y: -104,
            width: -80,
            height: -28,
        },
    ] {
        items.clear();
        rectangle(
            &mut items,
            rect,
            DisplayMode::FourThree,
            0x80804020,
            56,
            true,
        );
        assert_eq!(
            items.iter().map(|item| item.rect).collect::<Vec<_>>(),
            [
                [-240.0, -132.0, 80.0, 1.0],
                [-240.0, -104.0, 80.0, 1.0],
                [-240.0, -132.0, 1.0, 28.0],
                [-160.0, -132.0, 1.0, 28.0],
            ],
            "all four edges must retain the native signed endpoints"
        );
        assert!(
            items
                .iter()
                .all(|item| item.priority == 56 && item.corners == [0x80804020; 4])
        );
    }
    items.clear();
    rectangle(
        &mut items,
        PlaneRect {
            x: -144,
            y: -100,
            width: 12,
            height: 12,
        },
        DisplayMode::FourThree,
        0x80606060,
        56,
        false,
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].rect, [-144.0, -100.0, 12.0, 12.0]);
    assert_eq!(items[0].corners, [0x80606060; 4]);
}
