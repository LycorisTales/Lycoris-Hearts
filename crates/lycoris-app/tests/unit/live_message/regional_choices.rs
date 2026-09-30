use super::*;
use lycoris_engine::message::{layout, window};

/// Source textures and font metrics; synthetic content avoids requiring a
/// specific event, map, or copied packet to exercise every selection row.
#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE and LYCORIS_APP_TEST_OUTPUT"]
fn source_choice_underline_tracks_each_regional_row() -> io::Result<()> {
    let source_path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| other("LYCORIS_GAME_SOURCE required"))?;
    let output = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| other("LYCORIS_APP_TEST_OUTPUT required"))?;
    std::fs::create_dir_all(&output)?;
    let assets = OverlayAssets::load_with_font(&source_path, &MessageFontRequest::default())?;
    let dimensions = window::box_text_dimensions(assets.build);
    let style = PageStyle {
        dimensions: Dimensions {
            width: dimensions[0],
            height: dimensions[1],
        },
        colour: window::BOX_TEXT_COLOUR,
        shadow: 0,
        speed: 0,
        font_page: 1,
    };
    let words: Vec<u16> = (0x0010..0x0800)
        .filter(|word| {
            word & 0xff >= 0x10
                && assets
                    .font
                    .glyph_tile(*word, 1)
                    .is_some_and(|(_, tile)| tile.iter().any(|byte| *byte != 0))
        })
        .take(8)
        .collect();
    assert_eq!(words.len(), 8, "source font needs eight visible glyphs");
    let make_page = |rows| -> io::Result<LaidPage> {
        let mut bytes = Vec::new();
        for row in 0..rows {
            if row != 0 {
                bytes.extend_from_slice(&[0x0A, 0]);
            }
            for word in &words {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        let tokens = walk_tokens(&bytes, 0, MAX_TOKENS)?;
        let mut page = layout::layout_page(
            &tokens,
            style,
            window::box_text_origin(assets.build),
            &layout::SpacingTable::new(&assets.font),
        );
        if assets.build != lycoris_core::GameBuild::Japan {
            window::repitch_lines(&mut page);
        }
        Ok(page)
    };
    let mut main = make_page(1)?;
    let mut options = make_page(3)?;
    let block = |page: &LaidPage| window::BoxTextBlock {
        width: page.extent[0],
        lines: page.lines.len() as u32,
        first_line_height: layout::line_height(page.lines[0].dimensions),
    };
    let (main_block, option_block) = (block(&main), block(&options));
    let metrics = window::BoxTextMetrics::for_build(
        assets.build,
        main_block,
        option_block,
        [main.extent[1], options.extent[1]],
    );
    let mut window = window::MessageBoxWindow::new(window::MessageBoxParam {
        kind: window::box_kind::CHOICE_CANCELABLE,
        field_15: 0,
        ..window::MessageBoxParam::defaults()
    });
    window.attach_text_with_metrics(main_block, option_block, metrics);
    let layout = window.layout();
    window::translate_page(&mut main, layout.text_origin);
    window::translate_page(&mut options, layout.option_origin);
    window.send(window::message::OPEN);
    for _ in 0..30 {
        window.run(1.0, None, &mut Vec::new());
    }
    let pages = assets
        .window_frame
        .as_ref()
        .ok_or_else(|| other("missing source window art"))?;
    eprintln!(
        "{:?} list primitives: {:?}",
        assets.build,
        pages.list.evaluate(0.0, [0, 0]).primitives
    );
    let mut reports = Vec::new();
    for row in 0..3usize {
        if row != 0 {
            window.run(1.0, Some(window::WindowInput::Down), &mut Vec::new());
            for _ in 0..14 {
                window.run(1.0, None, &mut Vec::new());
            }
        }
        let mut snapshot = lycoris_engine::message::talk::TalkRuntime::default().snapshot(0);
        snapshot.windows.message_box = Some(window.publish());
        snapshot.windows.message_box_text = vec![main.clone(), options.clone()];
        let composed = compose_presented_with_name_asset(
            &assets,
            &snapshot,
            None,
            PublishedNameAsset::default(),
            &[None, None, None],
            lycoris_render::view::DisplayMode::FourThree,
        )?;
        let underline = composed
            .items
            .iter()
            .find(|item| item.sequence == WINDOW_FRAME_FIRST_SEQUENCE + 65)
            .ok_or_else(|| other("underline primitive absent"))?;
        let glyph = &options.lines[row].glyphs[0];
        let baseline = f64::from(glyph.y);
        eprintln!(
            "row {row} underline {:?}, glyph baseline {baseline}",
            underline.rect
        );
        if assets.build == lycoris_core::GameBuild::Japan {
            assert!(
                underline.rect[1] + underline.rect[3] >= baseline,
                "underline must reach the selected Japanese text's baseline"
            );
        }
        assert!(
            underline.rect[1] < baseline + f64::from(metrics.line_pitch),
            "underline belongs to the selected row"
        );
        assert_eq!(
            composed.glyphs, 32,
            "all source glyphs must draw: {:?}",
            composed.diagnostics
        );
        crate::window_visual_verification::compose(&composed.items, &composed.images)?
            .save(&output.join(format!("{:?}-choice-row-{row}.png", assets.build)))?;
        reports.push(
            serde_json::json!({"row":row,"baseline":baseline,"underline":underline.rect,
            "decoration":window.layout().decoration_origin,"quads":composed.items.len()}),
        );
    }
    std::fs::write(
        output.join(format!("{:?}-choices.json", assets.build)),
        serde_json::to_vec_pretty(&reports)?,
    )?;
    Ok(())
}
