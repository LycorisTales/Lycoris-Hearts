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

/// `_CbWaitSelect2` USA2F1EB0..2F1F48: the cursor moves from the repeat word
/// (SelectionCursorMove 2F08E8), then Circle and Cross are tested on the
/// new-press word, all in one Run.
#[test]
fn a_direction_and_a_button_of_one_run_both_act() {
    use crate::pad::{CIRCLE, CROSS, DOWN};
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    // The session's one input for Down + Cross is at most one of the two.
    let step = runtime.run_with_pad(1.0, None, (CROSS | DOWN, DOWN), None, None);
    assert!(matches!(
        step,
        Some(BalloonStep::Closed {
            outcome: BalloonOutcome::Confirmed,
            answer: 2,
            ..
        })
    ));

    // Circle and Cross together on a cancellable choice: Circle zeroes the
    // timer first, so the answer is the cancel's 0.
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3 | CANCEL_FLAG, 0);
    for _ in 0..20 {
        runtime.run(1.0, None, None);
    }
    let step = runtime.run_with_pad(
        1.0,
        Some(WindowInput::Confirm),
        (CROSS | CIRCLE, CROSS | CIRCLE),
        None,
        None,
    );
    assert!(matches!(
        step,
        Some(BalloonStep::Closed {
            outcome: BalloonOutcome::Cancelled,
            answer: 0,
            ..
        })
    ));

    // While the open clock runs the words are not read (2F1E88..2F1EAC).
    let mut runtime = BalloonRuntime::new();
    open_balloon(&mut runtime, 3, 0);
    let step = runtime.run_with_pad(1.0, None, (CROSS | DOWN, DOWN), None, None);
    assert_eq!(step, Some(BalloonStep::Waiting));
    assert_eq!(cursor_of(&runtime), 0);
}

/// The jitter draws retail's one `Random()` stream; the balloon's copy lives
/// only between `set_random_state` and `copy_random_state_to`. A later copy
/// without a new install must not write an old word back.
#[test]
fn the_returned_stream_leaves_no_private_copy() {
    let mut runtime = BalloonRuntime::new();
    let mut shared = crate::rng::EngineRandom::from_seed(17);
    runtime.set_random_state(&shared);
    runtime.copy_random_state_to(&mut shared);
    assert!(runtime.random.is_none());
    shared.draw();
    let advanced = shared.state();
    runtime.copy_random_state_to(&mut shared);
    assert_eq!(shared.state(), advanced);
}
