use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::message::{
    WindowDispatch, WindowInput, WindowRuntime,
    window::{self, MessageBoxParam, MessageBoxWindow, box_kind, box_stage, message},
    window_manager::RefusalReason,
};
use std::io;

fn command(argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0x1b,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

#[test]
fn the_box_needs_twenty_two_runs_before_it_reads_the_pad() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    window.send(message::OPEN);
    let mut runs = 0;
    while !window.accepting_input() {
        window.run(1.0, None, &mut se);
        runs += 1;
        assert!(runs < 64, "the stage machine must converge");
    }
    assert_eq!(runs, 22);
    assert_eq!(window.stage, box_stage::ACTIVE);
}

#[test]
fn message_box_cursor_uses_usa_six_frame_slide_and_keeps_cancel_geometry() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::CHOICE_CANCELABLE,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    window.rows = 4;
    window.send(message::OPEN);
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    let origin = window.layout().decoration_origin;
    window.run(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.cursor, 1);
    assert_eq!(window.layout().decoration_origin, origin);
    se.clear();
    for offset in [0, 2, 7, 14, 21, 26] {
        window.run(1.0, Some(WindowInput::Cancel), &mut se);
        assert_eq!(
            window.layout().decoration_origin,
            [origin[0], origin[1] + offset]
        );
        assert!(se.is_empty(), "movement still owns the input");
    }
    assert!(
        window.accepting_input(),
        "native controller releases at its six-frame endpoint"
    );
    window.run(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(window.stage, box_stage::CLOSING);
    assert_eq!(window.cursor, 255);
    assert_eq!(
        window.layout().decoration_origin,
        [origin[0], origin[1] + 28]
    );
    assert_eq!(se.len(), 1);
    assert_eq!((se[0].bank, se[0].id), (0, 2));
    assert!(
        window
            .cursor_orbit
            .segments()
            .any(|segment| segment.from != segment.to)
    );
}

#[test]
fn the_501_1_poll_reads_minus_one_before_the_window_exists() -> io::Result<()> {
    let decoded = WindowDispatch::decode(&command(0, &[0x0005_0014]), (1, 0))?;
    assert_eq!((decoded.window, decoded.message), (20, 5));
    let mut manager = WindowRuntime::default();
    manager.result = 0;
    for send in decoded.sends() {
        manager.send(0, decoded.window, send.message, None);
    }
    assert_eq!(manager.result, -1);

    manager.set_overlay_running(window::Overlay::Field, true);
    manager.send(1, 20, message::START, None);
    manager.send(1, 20, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, -1);
    manager.send(1, 20, message::OPEN, None);
    manager.send(1, 20, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "0x00344790");
    // The overlay gate is still unowned, and it is the only refusal a class
    // with a manager program records.
    let reasons: Vec<RefusalReason> = manager.refusals().iter().map(|row| row.reason).collect();
    assert!(reasons.is_empty());
    Ok(())
}

#[test]
fn the_808_1_box_sizes_itself_from_its_own_text() {
    let main = window::BoxTextBlock {
        width: 461,
        lines: 2,
        first_line_height: 44,
    };
    let options = window::BoxTextBlock {
        width: 46,
        lines: 2,
        first_line_height: 44,
    };
    let layout = window::message_box_layout(
        main,
        options,
        1,
        false,
        window::BOX_EMBLEM_SIZE,
        window::BOX_DECORATION_SIZE,
        0,
    );
    // 28 * 2 + 4 per block, +12 between them.
    assert_eq!(main.height(), 60);
    assert_eq!(options.height(), 60);
    assert_eq!(layout.text_height, 132);
    // The option block carries the decoration's 44 units, and the wider of the
    // two blocks is the column.
    assert_eq!(layout.column_width, 461);
    // 461 + 32 + 64 + 32 across; max(132, 128) + 32 down.
    assert_eq!(layout.frame, [589, 164]);
    // 24 from the frame's left edge, plus half the emblem.
    assert_eq!(layout.emblem_offset, [24 + 32 - 294, 0]);
    // `+0x79 == 1` is the first emblem of the strip, so no slide.
    assert_eq!(layout.emblem_u_shift, 0);
    assert!(!layout.frame_alternate_clut);
    // 16 inside the frame, then past the emblem and 16 again.
    assert_eq!(layout.text_origin, [16 - 294 + 64 + 16, -66 + 44]);
    // The option block is centred in the column and starts past the decoration.
    assert_eq!(layout.option_origin[0], -198 + ((461 - 90) >> 1) + 44);
    assert_eq!(layout.option_origin[1], -66 + 60 + 44 + 12);
    assert_eq!(
        layout.cursor_anchor,
        [
            layout.decoration_origin[0] + 19,
            layout.decoration_origin[1] + 19
        ]
    );
}

#[test]
fn a_plain_one_line_box_has_no_option_gap() {
    // USA 2FEB64: +0x7A != 2 skips the option list and the + 12 at 2FF1C0.
    let main = window::BoxTextBlock {
        width: 200,
        lines: 1,
        first_line_height: 44,
    };
    let options = window::BoxTextBlock::default();
    let layout =
        window::message_box_layout(main, options, 0, false, window::BOX_EMBLEM_SIZE, [0, 0], 0);
    // 28 + 4 down and nothing under it; 200 + 32 across, 32 + 32 down.
    assert_eq!(layout.text_height, 32);
    assert_eq!(layout.frame, [232, 64]);
    assert_eq!(layout.text_origin, [16 - 116, -16 + 44]);
    // The emblem's 128 sets the frame, and the line stays centred on its own 32.
    let layout =
        window::message_box_layout(main, options, 1, false, window::BOX_EMBLEM_SIZE, [0, 0], 0);
    assert_eq!(layout.frame, [200 + 32 + 64 + 32, 160]);
    assert_eq!(layout.text_origin[1], -16 + 44);
}
