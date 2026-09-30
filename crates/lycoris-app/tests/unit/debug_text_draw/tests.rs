use super::*;
use lycoris_engine::debug_text::{Layout, Output};

/// The English source's own font archive, or `None` without game data.
fn usa_font() -> Option<Font> {
    let mut root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for _ in 0..2 {
        root.pop();
    }
    let path = match std::env::var_os("LYCORIS_GAME_SOURCE") {
        Some(value) => std::path::PathBuf::from(value),
        None => root.join("game_data/usa"),
    };
    if !path.exists() {
        println!("skipped: no game source; set LYCORIS_GAME_SOURCE");
        return None;
    }
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .ok()?;
    let build = lycoris_formats::build::identify(source.as_ref())
        .ok()?
        .build;
    Font::load(source.as_ref(), build, &font::Limits::default()).ok()
}

fn chooser_state() -> DebugTextState {
    const ROWS: [(i16, u32, &str); 7] = [
        (-80, 0x8000_8080, "82bb82cc82dc82dc"),
        (-40, 0x8080_8080, "82c482c382ad82e8"),
        (0, 0x8080_8080, "838d837b8358815b8363"),
        (40, 0x8080_8080, "836e836e834c834d"),
        (80, 0x8080_8080, "83418375835c838a8385815b8367"),
        (120, 0x8080_8080, "83668382839383818343838b"),
        (160, 0x8080_8080, "83948340838a83418393836783818343838b"),
    ];
    let mut state = DebugTextState::default();
    for (y, colour, hex) in ROWS {
        state.layout(Layout {
            x: -160,
            y,
            colour,
            priority: 0,
        });
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .filter_map(|byte| u8::from_str_radix(&hex[byte * 2..byte * 2 + 2], 16).ok())
            .collect();
        state.output(1, &Output::Literal { bytes }, None);
    }
    state
}

#[test]
fn the_chooser_draws_at_the_consoles_own_boxes() -> io::Result<()> {
    let Some(font) = usa_font() else {
        return Ok(());
    };
    let state = chooser_state();
    let drawn = compose_debug_text(
        &font,
        None,
        &state,
        DEBUG_TEXT_FIRST_SEQUENCE,
        DisplayMode::FourThree,
    )?;
    assert!(drawn.diagnostics.is_empty(), "{:?}", drawn.diagnostics);
    assert_eq!(drawn.spaces, 0, "no row carries 81 40 or an unknown pair");

    let expected: [(i16, u32, Vec<i32>); 7] = [
        (-80, 0x8000_8080, vec![-160, -130, -100, -70]),
        (-40, 0x8080_8080, vec![-160, -130, -100, -75]),
        (0, 0x8080_8080, vec![-160, -133, -103, -73, -43]),
        (40, 0x8080_8080, vec![-160, -130, -100, -70]),
        (80, 0x8080_8080, vec![-160, -131, -101, -73, -47, -18, 12]),
        (120, 0x8080_8080, vec![-160, -130, -100, -70, -42, -15]),
        (
            160,
            0x8080_8080,
            vec![-160, -130, -102, -76, -47, -17, 12, 40, 67],
        ),
    ];
    let total: usize = expected.iter().map(|(_, _, xs)| xs.len()).sum();
    assert_eq!(drawn.glyphs, total, "39 glyph quads for the seven rows");
    assert_eq!(drawn.items.len(), total);
    assert!(!drawn.images.is_empty(), "the glyph atlas is uploaded");

    let mut item = drawn.items.iter();
    for (y, colour, xs) in expected {
        for x in xs {
            let quad = item.next().ok_or_else(|| other("a quad is missing"))?;
            assert_eq!(quad.kind, overlay::OverlayKind::Glyph);

            assert_eq!(quad.priority, 0);
            assert_eq!(quad.corners, [colour; 4], "message state+0x00 per sprite");
            // `(x, y - 32)`..`(x + 32, y)`: the 32x32 box the prologue's
            // 4096 makes, with the `04 20` y as the baseline.
            assert_eq!(
                quad.rect,
                [f64::from(x), f64::from(i32::from(y) - 32), 32.0, 32.0],
                "row {y}, glyph at x {x}"
            );
            assert!(quad.texture.is_some(), "every glyph samples the atlas");
        }
    }
    Ok(())
}

/// A single byte below `0x81` is `SetError(712)`, not a Latin glyph.
#[test]
fn a_narrow_byte_is_reported_and_not_substituted() -> io::Result<()> {
    let Some(font) = usa_font() else {
        return Ok(());
    };
    let mut state = DebugTextState::default();
    state.layout(Layout {
        x: 0,
        y: 0,
        colour: 0x8080_8080,
        priority: 0,
    });
    state.output(
        1,
        &Output::Literal {
            bytes: b"AB".to_vec(),
        },
        None,
    );
    let drawn = compose_debug_text(
        &font,
        None,
        &state,
        DEBUG_TEXT_FIRST_SEQUENCE,
        DisplayMode::FourThree,
    )?;
    assert_eq!(drawn.glyphs, 0);
    // One report per distinct byte, each naming the instruction.
    assert_eq!(drawn.diagnostics.len(), 2);
    assert!(
        drawn
            .diagnostics
            .iter()
            .all(|line| line.contains("error(712)"))
    );
    Ok(())
}

/// Sub-mode 1 draws, because `NumberToWideText` produced Shift-JIS pairs.
#[test]
fn a_printed_number_resolves_through_the_font_tables() -> io::Result<()> {
    let Some(font) = usa_font() else {
        return Ok(());
    };
    let mut state = DebugTextState::default();
    state.layout(Layout {
        x: -160,
        y: 0,
        colour: 0x8080_8080,
        priority: 0,
    });
    state.output(
        1,
        &Output::Number {
            value_id: 17,
            digits: 4,
        },
        Some(2000),
    );
    let drawn = compose_debug_text(
        &font,
        None,
        &state,
        DEBUG_TEXT_FIRST_SEQUENCE,
        DisplayMode::FourThree,
    )?;
    assert!(drawn.diagnostics.is_empty(), "{:?}", drawn.diagnostics);
    assert_eq!(drawn.glyphs, 4, "2000 is four full-width digits");
    assert_eq!(drawn.spaces, 0);
    Ok(())
}
