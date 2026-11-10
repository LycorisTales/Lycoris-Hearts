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

/// CMessageBoxWindow::Run from the real (new-press, repeat) words: the
/// choice box (USA2FFFEC..3000A4) takes Up only above row 0, else Down only
/// above the last row, else Cross, else Circle when cancellable; the
/// single-button box (2FFD38..2FFD54) tests new-press Cross alone.
#[test]
fn message_box_reads_the_pad_words_in_retail_order() {
    use crate::pad::{CIRCLE, CROSS, DOWN, UP};
    fn active(kind: u8) -> MessageBoxWindow {
        let mut window = MessageBoxWindow::new(MessageBoxParam {
            kind,
            open_se_bank: 0xFFFF,
            ..MessageBoxParam::defaults()
        });
        let mut se = Vec::new();
        window.send(message::OPEN);
        for _ in 0..22 {
            window.run(1.0, None, &mut se);
        }
        assert_eq!(window.stage, box_stage::ACTIVE);
        window.rows = 3;
        window
    }
    let mut se = Vec::new();
    // Top row: Up falls through, and the same Run's Cross confirms.
    let mut window = active(box_kind::CHOICE);
    window.run_with_pad(1.0, Some(WindowInput::Up), (CROSS | UP, UP), &mut se);
    assert_eq!((window.stage, window.cursor), (box_stage::CLOSING, 0));
    // Down above the last row moves, and the button is not tested.
    let mut window = active(box_kind::CHOICE);
    window.run_with_pad(1.0, Some(WindowInput::Down), (CROSS | DOWN, DOWN), &mut se);
    assert_eq!((window.stage, window.cursor), (box_stage::ACTIVE, 1));
    // Circle only where the box can be cancelled, and after Cross.
    let mut window = active(box_kind::CHOICE);
    window.run_with_pad(1.0, Some(WindowInput::Cancel), (CIRCLE, CIRCLE), &mut se);
    assert_eq!(window.stage, box_stage::ACTIVE);
    let mut window = active(box_kind::CHOICE_CANCELABLE);
    window.run_with_pad(1.0, None, (CIRCLE | CROSS, CIRCLE | CROSS), &mut se);
    assert_eq!((window.stage, window.cursor), (box_stage::CLOSING, 0));
    let mut window = active(box_kind::CHOICE_CANCELABLE);
    window.run_with_pad(1.0, None, (CIRCLE, CIRCLE), &mut se);
    assert_eq!(
        (window.stage, window.cursor),
        (box_stage::CLOSING, BOX_CURSOR_CANCELLED)
    );

    // Single button: a repeat pulse is not a press; a direction of the same
    // Run does not take the press away.
    let mut window = active(box_kind::PLAIN);
    window.run_with_pad(1.0, Some(WindowInput::Up), (UP, UP | CROSS), &mut se);
    assert_eq!(window.stage, box_stage::ACTIVE);
    window.run_with_pad(
        1.0,
        Some(WindowInput::Up),
        (CROSS | UP, CROSS | UP),
        &mut se,
    );
    assert_eq!(window.stage, box_stage::CLOSING);
}
