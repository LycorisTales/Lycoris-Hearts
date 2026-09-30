use super::*;
use crate::message::WindowInput;

fn cursor_of(runtime: &BalloonRuntime) -> i32 {
    runtime.live().map_or(-1, |balloon| balloon.cursor)
}

fn open_balloon(runtime: &mut BalloonRuntime, raw: u8, timeout: u16) {
    runtime.open(
        BalloonKind::Balloon,
        0,
        0,
        timeout,
        raw,
        Vec::new(),
        &[0x00, 0x00],
        0,
        0,
    );
}

#[test]
fn the_frame_count_gate_is_two_to_four() {
    for count in 0u8..8 {
        let mut runtime = BalloonRuntime::new();
        open_balloon(&mut runtime, count, 60);
        let Some(live) = runtime.live() else {
            unreachable!("open always leaves a live balloon");
        };
        if (2..=4).contains(&count) {
            assert_eq!(live.frames.len(), usize::from(count));
            assert_eq!(live.decorations.len(), 2);
            assert!(live.frame_refused.is_none());
        } else {
            assert!(live.frames.is_empty());
            assert_eq!(live.frame_refused, Some(count));
        }
    }
}

#[test]
fn the_balloon_sequences_advance_every_run() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3, 0);
    let Some(live) = runtime.live() else {
        unreachable!("open always leaves a live balloon");
    };
    let before: Vec<f32> = live.frames.iter().map(|f| f.sequence.clock).collect();
    assert_eq!(
        before,
        vec![0.0, OPTION_STAGGER_FRAMES, 2.0 * OPTION_STAGGER_FRAMES],
        "CreateBalloon's own stagger"
    );
    for _ in 0..7 {
        runtime.run(1.0, None, None);
    }
    let Some(live) = runtime.live() else {
        unreachable!("a balloon with no timeout stays open");
    };
    for (index, frame) in live.frames.iter().enumerate() {
        assert_eq!(
            frame.sequence.clock,
            before[index] + 7.0,
            "bubble {index} advanced seven frames"
        );
    }
    for (index, decoration) in live.decorations.iter().enumerate() {
        assert_eq!(
            decoration.sequence.clock,
            DECORATION_STAGGER_FRAMES * index as f32 + 7.0,
            "decoration {index}"
        );
    }
}

#[test]
fn selection_arrow_uses_native_inset_and_four_run_motion() {
    let mut runtime = BalloonRuntime::new();
    runtime.open(
        BalloonKind::Cursor,
        0,
        0,
        0,
        2,
        vec![[100, 40], [100, 80]],
        &[],
        0,
        0,
    );
    assert_eq!(
        runtime.publish().live.map(|live| live.cursor_position),
        Some([80.0, 40.0])
    );
    runtime.run(1.0, Some(WindowInput::Down), None);
    for y in [50.0, 60.0, 70.0, 80.0] {
        runtime.run(0.25, None, None);
        assert_eq!(
            runtime.publish().live.map(|live| live.cursor_position),
            Some([80.0, y])
        );
    }
}

#[test]
fn the_cursor_wraps() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3, 0);
    // Past the open animation first.
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    runtime.run(1.0, Some(WindowInput::Up), None);
    assert_eq!(cursor_of(&runtime), 2);
    runtime.run(1.0, Some(WindowInput::Down), None);
    assert_eq!(cursor_of(&runtime), 0);
    runtime.run(1.0, Some(WindowInput::Down), None);
    runtime.run(1.0, Some(WindowInput::Down), None);
    runtime.run(1.0, Some(WindowInput::Down), None);
    assert_eq!(cursor_of(&runtime), 0);
}

/// Cross answers `cursor + 1`; the script reads that word.
#[test]
fn confirm_answers_the_row_plus_one() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    runtime.run(1.0, Some(WindowInput::Down), None);
    let step = runtime.run(1.0, Some(WindowInput::Confirm), None);
    assert!(matches!(
        step,
        Some(BalloonStep::Closed {
            outcome: BalloonOutcome::Confirmed,
            answer: 2,
            ..
        })
    ));
    assert_eq!(runtime.answer(), 2);
    assert!(!runtime.is_live());
}

#[test]
fn the_open_animation_swallows_the_edge_word() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 0);
    for _ in 0..18 {
        let step = runtime.run(1.0, Some(WindowInput::Confirm), None);
        assert_eq!(step, Some(BalloonStep::Waiting));
    }
    let step = runtime.run(1.0, Some(WindowInput::Confirm), None);
    assert!(matches!(step, Some(BalloonStep::Closed { .. })));
}

/// A zero timeout word is `0xFFFF` is `FLT_MAX`.
#[test]
fn a_zero_timeout_waits_forever() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 0);
    assert!(runtime.live().is_some_and(Balloon::waits_forever));
    for _ in 0..600 {
        assert_eq!(runtime.run(1.0, None, None), Some(BalloonStep::Waiting));
    }
}

/// A real timeout expires and answers zero, with no SE.
#[test]
fn a_timeout_answers_zero() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 30);
    let mut closed = None;
    for _ in 0..64 {
        if let Some(BalloonStep::Closed {
            outcome, answer, ..
        }) = runtime.run(1.0, None, None)
        {
            closed = Some((outcome, answer));
            break;
        }
    }
    assert_eq!(closed, Some((BalloonOutcome::TimedOut, 0)));
    let mut se = Vec::new();
    runtime.take_se(&mut se);
    assert!(se.iter().all(|entry| entry.reason == BalloonSeReason::Move));
}

#[test]
fn cancel_is_gated_on_bit_seven() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    assert_eq!(
        runtime.run(1.0, Some(WindowInput::Cancel), None),
        Some(BalloonStep::Waiting)
    );

    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2 | CANCEL_FLAG, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    assert!(matches!(
        runtime.run(1.0, Some(WindowInput::Cancel), None),
        Some(BalloonStep::Closed {
            outcome: BalloonOutcome::Cancelled,
            answer: 0,
            ..
        })
    ));
}

/// `window_auto_confirm` presses only after the open animation.
#[test]
fn auto_confirm_pays_the_open_animation() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 0);
    let mut runs = 0u32;
    loop {
        runs += 1;
        if let Some(BalloonStep::Closed { .. }) = runtime.run(1.0, None, Some(0)) {
            break;
        }
        assert!(runs < 64, "auto-confirm never fired");
    }
    assert!(
        runs >= 19,
        "closed after {runs} Runs, before the 18-frame open"
    );
    assert_eq!(runtime.auto_confirms, 1);
}

/// The option walk cuts at each opcode-0 record and measures the halfwords
/// `_MES_DATA+0x34` skips.
#[test]
fn the_option_walk_cuts_at_each_terminator() {
    // "AB" 00, "C" 00 — glyph words 0x0011 and 0x0012, then a 2-byte 00.
    let stream: Vec<u8> = vec![
        0x11, 0x00, 0x12, 0x00, 0x00, 0x00, // option 0
        0x13, 0x00, 0x00, 0x00, // option 1
        0x14, 0x00,
    ];
    let (options, end) = read_options(&stream, 0, 2);
    assert_eq!(options, vec![0..4, 6..8]);
    assert_eq!(end, 10);
    assert_eq!(end / 2, 5);
}

/// A record with operands is skipped by its own declared size.
#[test]
fn the_option_walk_skips_records_by_their_size() {
    // 0F 25 (a `0F x5` sentence, 2 + 2*2 = 6 bytes) then a glyph, then 00.
    let stream: Vec<u8> = vec![0x0F, 0x25, 0, 0, 0, 0, 0x11, 0x00, 0x00, 0x00];
    let (options, end) = read_options(&stream, 0, 1);
    assert_eq!(options, vec![0..8]);
    assert_eq!(end, 10);
}

#[test]
fn the_point_table_mirrors_about_minus_two_fifty_six() {
    let Some(plain) = balloon_position(2, 0, 0, 0) else {
        unreachable!("count 2 has a style-0 row");
    };
    assert_eq!(plain, [201 - 320, 86 - 240]);
    let Some(mirrored) = balloon_position(2, 0, 0, 1) else {
        unreachable!("count 2 has a style-0 row");
    };
    assert_eq!(mirrored[0], -256i16.wrapping_sub(plain[0]));
    assert_eq!(mirrored[1], plain[1]);
    // Styles 1 and 2 negate instead.
    let Some(style_one) = balloon_position(3, 1, 1, 1) else {
        unreachable!("count 3 has a style-1 row");
    };
    assert_eq!(style_one[0], -(200 - 320));
}

#[test]
fn every_accepted_count_has_a_row() {
    for count in MIN_BALLOON_OPTIONS..=MAX_BALLOON_OPTIONS {
        for style in 0..3u8 {
            for index in 0..count {
                assert!(
                    balloon_position(count, index, style, 0).is_some(),
                    "count {count} style {style} index {index}"
                );
            }
        }
    }
}

const OPTION_516_2_ROW_1: [u8; 54] = [
    0x6F, 0x00, 0x81, 0x00, 0x81, 0x00, 0x90, 0x00, 0x01, 0x00, 0x6E, 0x00, 0x7D, 0x00, 0x8E, 0x00,
    0x87, 0x00, 0x8F, 0x00, 0x01, 0x00, 0x7D, 0x00, 0x90, 0x00, 0x0A, 0x00, 0x04, 0x20, 0xB1, 0xFF,
    0x60, 0x00, 0x90, 0x00, 0x84, 0x00, 0x81, 0x00, 0x01, 0x00, 0x7F, 0x00, 0x7D, 0x00, 0x8F, 0x00,
    0x90, 0x00, 0x88, 0x00, 0x81, 0x00,
];

#[test]
fn the_option_copy_drops_the_authored_position_and_appends_the_newline_record() {
    let copied = copy_option(&OPTION_516_2_ROW_1, &(0..OPTION_516_2_ROW_1.len()));
    assert_eq!(copied.newlines, 1, "one 0A record");
    assert_eq!(copied.proper_nouns, 0);
    assert_eq!(
        copied.dropped,
        vec![(28, 0x04, 0x20)],
        "the authored absolute position is skipped by its declared size"
    );
    let newline = copied
        .bytes
        .windows(2)
        .position(|pair| pair == [0x0A, 0x00])
        .unwrap_or(usize::MAX);
    assert_ne!(newline, usize::MAX, "the newline itself is copied");
    assert_eq!(
        &copied.bytes[newline + 2..newline + 8],
        &NEWLINE_SUFFIX,
        "0x0037EED0 follows every copied newline"
    );
    assert!(
        !copied
            .bytes
            .windows(6)
            .any(|record| record == [0x04, 0x20, 0xB1, 0xFF, 0x60, 0x00]),
        "the packet's own 04 20 never reaches TextOut"
    );
    assert_eq!(
        &copied.bytes[copied.bytes.len() - 2..],
        &OPTION_TERMINATOR,
        "WriteCommand(dst, 0, 0, 0, 0) at 0x00315948"
    );
}

#[test]
fn a_copied_two_line_option_keeps_its_lines_under_one_another() {
    use crate::message::layout::{Dimensions, FixedPitch, PageStyle, layout_page, line_height};
    let copied = copy_option(&OPTION_516_2_ROW_1, &(0..OPTION_516_2_ROW_1.len()));
    let Ok(tokens) = crate::message::tokens::walk_tokens(&copied.bytes, 0, 256) else {
        unreachable!("the copy is well formed");
    };
    let style = PageStyle {
        colour: UNSELECTED_TEXT_COLOUR,
        ..PageStyle::default()
    };
    let laid = layout_page(&tokens, style, [0, 0], &FixedPitch);
    assert_eq!(laid.lines.len(), 2, "one newline, two lines");
    assert_eq!(laid.lines[0].x, 0, "the first line starts at the origin");
    assert_eq!(
        laid.lines[1].x, 0,
        "0A returns the pen to mes+0x18 and 04 21 adds nothing to x"
    );
    let pitch = laid.lines[1].y - laid.lines[0].y;
    let step = line_height(Dimensions::DIALOGUE_2005);
    assert_eq!(step, 44, "(mes+0x12 << 5) >> 12 for the dialogue template");
    assert_eq!(pitch, step - 20, "44 from the 0A, -20 from 0x0037EED0");
    assert_eq!(pitch, 24);

    assert_eq!(option_text_height(&laid, 0), 68);
    assert_eq!(laid.extent[1], 88, "LaidPage::extent stays the row product");
}

/// A single-line option reports one step, so the two options of a
/// two-row balloon are centred 24 units further apart than the anchors.
#[test]
fn a_single_line_option_reports_one_line_step() {
    use crate::message::layout::{FixedPitch, PageStyle, layout_page};
    let bytes: Vec<u8> = vec![0x68, 0x00, 0x8B, 0x00, 0x88, 0x00, 0x00, 0x00];
    let copied = copy_option(&bytes, &(0..bytes.len()));
    let Ok(tokens) = crate::message::tokens::walk_tokens(&copied.bytes, 0, 64) else {
        unreachable!("the copy is well formed");
    };
    let laid = layout_page(&tokens, PageStyle::default(), [0, 0], &FixedPitch);
    assert_eq!(laid.lines.len(), 1);
    assert_eq!(option_text_height(&laid, 0), 44);
}

#[test]
fn recolour_page_moves_every_glyph_to_the_cursor_colour() {
    use crate::message::layout::{FixedPitch, PageStyle, layout_page};
    let bytes: Vec<u8> = vec![0x68, 0x00, 0x8B, 0x00, 0x00, 0x00];
    let copied = copy_option(&bytes, &(0..bytes.len()));
    let Ok(tokens) = crate::message::tokens::walk_tokens(&copied.bytes, 0, 64) else {
        unreachable!("the copy is well formed");
    };
    let style = PageStyle {
        colour: SELECTED_TEXT_COLOUR,
        ..PageStyle::default()
    };
    let mut laid = layout_page(&tokens, style, [0, 0], &FixedPitch);
    assert!(
        laid.lines
            .iter()
            .flat_map(|line| line.glyphs.iter())
            .all(|glyph| glyph.colour == SELECTED_TEXT_COLOUR)
    );
    recolour_page(&mut laid, UNSELECTED_TEXT_COLOUR);
    assert!(
        laid.lines
            .iter()
            .flat_map(|line| line.glyphs.iter())
            .all(|glyph| glyph.colour == UNSELECTED_TEXT_COLOUR)
    );
    assert_eq!(laid.style.colour, UNSELECTED_TEXT_COLOUR);
}

#[test]
fn the_text_colour_follows_the_cursor_row() {
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 2, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    let colours = |runtime: &BalloonRuntime| {
        runtime
            .live()
            .map(|balloon| {
                balloon
                    .frames
                    .iter()
                    .map(|frame| (frame.text_colour, frame.sequence.colour))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    assert_eq!(
        colours(&runtime),
        vec![
            (SELECTED_TEXT_COLOUR, Some(SELECTED_FRAME_COLOUR)),
            (UNSELECTED_TEXT_COLOUR, Some(UNSELECTED_FRAME_COLOUR)),
        ]
    );
    runtime.run(1.0, Some(WindowInput::Down), None);
    assert_eq!(cursor_of(&runtime), 1);
    assert_eq!(
        colours(&runtime),
        vec![
            (UNSELECTED_TEXT_COLOUR, Some(UNSELECTED_FRAME_COLOUR)),
            (SELECTED_TEXT_COLOUR, Some(SELECTED_FRAME_COLOUR)),
        ],
        "the text and its bubble move together"
    );
}
