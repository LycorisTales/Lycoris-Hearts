use super::*;
use crate::commands::DecodedCommand;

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
fn class_table_covers_the_jump_table() -> io::Result<()> {
    assert_eq!(CLASSES.len(), (PROCESS_COUNT as usize) - 2);
    assert!(class(0).is_none(), "window 0 is the default arm");
    assert!(class(11).is_none(), "window 11 is the default arm");
    for id in 0..PROCESS_COUNT {
        if id == 0 || id == 11 {
            continue;
        }
        let Some(row) = class(id) else {
            return Err(io::Error::other(format!("window {id} has no class")));
        };
        assert_eq!(row.id, id);
    }
    // The three resident classes, the ones a cutscene can reach with no
    // field or battle overlay loaded.
    let resident: Vec<u32> = CLASSES
        .iter()
        .filter(|row| row.overlay == Overlay::Resident)
        .map(|row| row.id)
        .collect();
    assert_eq!(resident, vec![6, 9, 25]);
    Ok(())
}

#[test]
fn decodes_501_1_poll() -> io::Result<()> {
    let decoded = WindowDispatch::decode(&command(0, &[0x0005_0014]), (1, 0))?;
    assert_eq!(decoded.window, 20);
    assert_eq!(decoded.message, 5);
    assert!(matches!(decoded.param, WindowParam::Plain { attach: None }));
    assert_eq!(
        decoded.sends(),
        vec![WindowSend {
            message: 5,
            with_param: false
        }]
    );
    Ok(())
}

#[test]
fn message_seven_without_argument_bit_zero_is_generic() -> io::Result<()> {
    let decoded = WindowDispatch::decode(&command(0, &[0x0007_0009]), (1, 0))?;
    assert!(matches!(decoded.param, WindowParam::Plain { attach: None }));
    assert_eq!(decoded.sends().len(), 1);
    Ok(())
}

#[test]
fn decodes_message_box_parameter() -> io::Result<()> {
    let operands = [
        0x0007_0009, // id 9, message 7
        0x0002_0011, // message data 0x11, +0x08 = 2
        0x0000_0003, // +0x0C
        0x41A0_0000, // +0x10 timeout = 20.0
        0x0102_0304, // +0x14..+0x17
        0x0005_0006, // open SE bank 6, id 5
        0x0000_FEC0, // points[0..1]
        0x0000_0000, // points[2..3]
        0x0000_0140, // points[4..5]
    ];
    let decoded = WindowDispatch::decode(&command(1, &operands), (1, 0))?;
    assert_eq!(decoded.window, 9);
    assert_eq!(decoded.message, message::SET_PARAMETER);
    assert_eq!(decoded.operands_read, 9);
    let WindowParam::MessageBox(param) = decoded.param else {
        return Err(io::Error::other("id 9 builds a message box window param"));
    };
    assert_eq!(param.message_data, 0x11);
    assert_eq!(param.timeout, 20.0);
    assert_eq!(param.kind, 2);
    assert_eq!(param.cursor, 1);
    assert_eq!(param.open_se_bank, 6);
    assert_eq!(param.open_se_id, 5);
    assert_eq!(param.points, [-320, 0, 0, 0, 320, 0]);
    assert_eq!(
        decoded.sends(),
        vec![
            WindowSend {
                message: message::START,
                with_param: false
            },
            WindowSend {
                message: message::SET_PARAMETER,
                with_param: true
            },
            WindowSend {
                message: message::OPEN,
                with_param: false
            },
        ]
    );
    Ok(())
}

#[test]
fn generic_path_attaches_for_seventeen_and_eighteen() -> io::Result<()> {
    let training = WindowDispatch::decode(&command(0, &[0x0001_0011]), (1, 0))?;
    assert!(matches!(
        training.param,
        WindowParam::Plain {
            attach: Some(PlainAttach::TrainingMapMessages)
        }
    ));
    let warp = WindowDispatch::decode(&command(0, &[0x0001_0012]), (1, 0))?;
    assert!(matches!(
        warp.param,
        WindowParam::Plain {
            attach: Some(PlainAttach::WarpCharacterActData)
        }
    ));
    // Any other id, or any other message, attaches nothing.
    let other = WindowDispatch::decode(&command(0, &[0x0001_0009]), (1, 0))?;
    assert!(matches!(other.param, WindowParam::Plain { attach: None }));
    Ok(())
}

#[test]
fn message_seven_on_an_unhandled_id_sends_nothing() -> io::Result<()> {
    let decoded = WindowDispatch::decode(&command(1, &[0x0007_001A]), (1, 0))?;
    assert!(matches!(decoded.param, WindowParam::Ignored));
    assert!(decoded.sends().is_empty());
    Ok(())
}

/// The plain box: twenty-two Runs to become active, then one confirm.
#[test]
fn message_box_plain_lifecycle() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0,
        open_se_id: 3,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    assert_eq!(window.stage, box_stage::IDLE);
    assert!(window.send(message::OPEN));
    assert_eq!(window.stage, box_stage::BUILD);
    // Stage 1 plays the parameter's SE and moves to 2.
    window.run(1.0, None, &mut se);
    assert_eq!(window.stage, box_stage::OPENING);
    assert_eq!(
        se,
        vec![WindowSe {
            bank: 0,
            id: 3,
            reason: WindowSeReason::Open
        }]
    );
    se.clear();

    for run in 0..21 {
        window.run(1.0, None, &mut se);
        if run < 20 {
            assert_eq!(window.stage, box_stage::OPENING, "run {run}");
        }
    }
    assert_eq!(window.stage, box_stage::ACTIVE);
    assert!(window.accepting_input());
    assert_eq!(window.result(), 0, "a live box answers 0 (0x00325300)");
    // Confirm: (0, 1) and the close animation.
    window.run(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(
        se,
        vec![WindowSe {
            bank: 0,
            id: 1,
            reason: WindowSeReason::Confirm
        }]
    );
    assert_eq!(window.stage, box_stage::CLOSING);
    for _ in 0..21 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::DELETING);
    window.run(1.0, None, &mut se);
    assert_eq!(window.stage, box_stage::FINISHED);

    assert_eq!(window.result(), 1);
}

#[test]
fn message_box_choice_cursor_and_cancel() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::CHOICE_CANCELABLE,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    assert_eq!(window.kind, box_kind::CHOICE, "0x00322AB4 folds 3 into 2");
    assert!(window.cancelable());
    let mut se = Vec::new();
    window.send(message::OPEN);
    window.run(1.0, None, &mut se);
    assert!(se.is_empty(), "bank 0xFFFF suppresses the open SE");
    for _ in 0..21 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::ACTIVE);
    // `+0x5C` is unowned, so the down arm's bound never releases.
    assert!(!window.rows_owned());
    window.rows = 3;
    window.run(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.cursor, 1);
    assert_eq!(
        se,
        vec![WindowSe {
            bank: 0,
            id: 0,
            reason: WindowSeReason::Move
        }]
    );
    se.clear();
    // USA2FFF70 blocks input until the six-frame controller releases.
    // Its first Run samples time zero, so six Runs still hold row 1.
    for _ in 0..6 {
        window.run(1.0, Some(WindowInput::Up), &mut se);
        assert_eq!(window.cursor, 1);
        assert!(se.is_empty());
    }
    window.run(1.0, Some(WindowInput::Up), &mut se);
    assert_eq!(window.cursor, 0);
    se.clear();
    for _ in 0..7 {
        window.run(1.0, None, &mut se);
    }

    window.run(1.0, Some(WindowInput::Up), &mut se);
    assert_eq!(window.cursor, 0);
    assert!(se.is_empty());
    // Cancel: cursor 255 then (0, 2).
    window.run(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(window.cursor, BOX_CURSOR_CANCELLED);
    assert_eq!(
        se,
        vec![WindowSe {
            bank: 0,
            id: 2,
            reason: WindowSeReason::Cancel
        }]
    );
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::FINISHED);
    assert_eq!(window.result(), -1, "0x003252F4");
}

/// A kind-2 box has no cancel bit, so circle does nothing.
#[test]
fn choice_without_the_cancel_bit_ignores_circle() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::CHOICE,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    assert!(!window.cancelable());
    let mut se = Vec::new();
    window.send(message::OPEN);
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::ACTIVE);
    window.run(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(window.stage, box_stage::ACTIVE);
    assert!(se.is_empty());
}

#[test]
fn message_box_timeout_closes() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        timeout: 5.0,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    window.send(message::OPEN);
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::ACTIVE);
    for _ in 0..5 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::CLOSING);
    assert!(se.is_empty(), "the timeout arm plays nothing");
}

#[test]
fn suspend_stops_run() {
    let mut window = MessageBoxWindow::new(MessageBoxParam::defaults());
    let mut se = Vec::new();
    window.send(message::OPEN);
    window.send(message::SUSPEND);
    assert!(window.suspended());
    for _ in 0..40 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(window.stage, box_stage::BUILD);
    window.send(message::RESUME);
    window.run(1.0, None, &mut se);
    assert_eq!(window.stage, box_stage::OPENING);
}

#[test]
fn the_retail_savestates_box_rectangle() {
    let main = BoxTextBlock {
        width: 424,
        lines: 7,
        // 32 x 32 cell at the first sprite's own `+0x28` = 1.40625.
        first_line_height: 45,
    };
    let options = BoxTextBlock {
        width: 72,
        lines: 2,
        first_line_height: 45,
    };
    let layout = message_box_layout(
        main,
        options,
        3,
        true,
        BOX_EMBLEM_SIZE,
        BOX_DECORATION_SIZE,
        1,
    );
    assert_eq!(layout.frame, [552, 304], "the frame body's drawn rectangle");
    assert_eq!(layout.column_width, 424);
    assert_eq!(layout.text_height, 272);
    assert_eq!(
        layout.text_origin[0], -180,
        "the first main glyph's plane x"
    );
    assert_eq!(layout.option_origin[0], 18, "the first option glyph's");
    assert_eq!(layout.emblem_u_shift, 128, "emblem variant 3 slides two");
    assert!(layout.frame_alternate_clut, "+0x78 = 1 is the orange CLUT");
    assert_eq!(layout.option_text_width, 72);
    assert!(
        (box_underline_scale(layout.option_text_width) - 0.281_25).abs() < 1e-6,
        "the live underline's own +0x24"
    );
}

/// A plain box has no option list, so nothing widens its column and the
/// underline scales to nothing.
#[test]
fn a_plain_box_has_no_underline() {
    let main = BoxTextBlock {
        width: 200,
        lines: 1,
        first_line_height: 44,
    };
    let layout = message_box_layout(
        main,
        BoxTextBlock::default(),
        1,
        false,
        BOX_EMBLEM_SIZE,
        [0, 0],
        0,
    );
    assert_eq!(layout.option_text_width, 0);
    assert_eq!(box_underline_scale(layout.option_text_width), 0.0);
    assert_eq!(layout.column_width, 200);
}
