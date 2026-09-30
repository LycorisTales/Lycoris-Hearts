use lycoris_engine::commands::{DecodedCommand, table};
use lycoris_engine::message::{
    WindowDispatch, WindowInput, WindowParam, WindowRuntime,
    window::{
        self, MessageBoxParam, MessageBoxWindow, WindowSeReason, box_kind, box_stage, message,
    },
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
fn operand_word_zero_is_the_id_and_the_message() -> io::Result<()> {
    for (id, message_number) in [(9u32, 7i32), (20, 5), (2, 11), (24, 1)] {
        let word = id | ((message_number as u32) << 16);
        let decoded = WindowDispatch::decode(&command(0, &[word]), (1, 0))?;
        assert_eq!(decoded.window, id, "{word:#010x}");
        assert_eq!(decoded.message, message_number, "{word:#010x}");
    }
    Ok(())
}

/// The row is `Implemented` and `World::executes` agrees, so the interpreter no
/// longer reports "no world effect applied" for `0x1B`.
#[test]
fn the_table_row_is_implemented() {
    let row = table::info(0x1b);
    assert_eq!(row.name, "window_message_dispatch");
    assert_eq!(row.route, table::CommandRoute::GenericWorldOwner);
    assert!(lycoris_engine::world::World::executes(0x1b));
}

#[test]
fn every_window_id_matches_its_class() -> io::Result<()> {
    let expected: &[(u32, &str)] = &[
        (1, "mission window"),
        (2, "money window"),
        (3, "battle end window"),
        (4, "battle analysis window"),
        (5, "field map name disp window"),
        (6, "chara name disp window"),
        (7, "item select window"),
        (8, "battle character status window"),
        (9, "message box window"),
        (10, "item get window"),
        (12, "lottery window"),
        (13, "party select window"),
        (14, "battle damage window"),
        (15, "count down window"),
        (16, "battle upgrade window"),
        (17, "training window"),
        (18, "warp window"),
        (19, "memory card window system"),
        (20, "event chr in out window"),
        (21, "battle tactics window"),
        (22, "frend dictionary window"),
        (23, "frend get window"),
        (24, "ev item get window"),
        (25, "letterbox"),
        (26, "clock window"),
        (27, "battle special damage window"),
    ];
    assert_eq!(window::CLASSES.len(), expected.len());
    for (id, name) in expected {
        let Some(row) = window::class(*id) else {
            return Err(io::Error::other(format!("window {id} has no class")));
        };
        assert_eq!(row.name, *name);
    }

    assert!(window::class(0).is_none());
    assert!(window::class(11).is_none());
    assert_eq!(window::PROCESS_COUNT, 28);
    Ok(())
}

/// The nine window ids `lycoris event-sweep --ticks 300` reaches over all 893
/// shipped event scripts, with the class behind each.
///
/// This is the corpus fact the implementation is scoped against; it is a test
/// so a later change to the class table cannot silently drop one.
#[test]
fn the_event_corpus_reaches_nine_window_ids() {
    let corpus: &[(u32, &str)] = &[
        (2, "money window"),
        (5, "field map name disp window"),
        (8, "battle character status window"),
        (9, "message box window"),
        (18, "warp window"),
        (20, "event chr in out window"),
        (21, "battle tactics window"),
        (23, "frend get window"),
        (24, "ev item get window"),
    ];
    for (id, name) in corpus {
        assert_eq!(window::class(*id).map(|row| row.name), Some(*name));
    }

    let simulated: Vec<u32> = corpus
        .iter()
        .filter(|(id, _)| {
            window::class(*id).is_some_and(|row| row.support == window::WindowSupport::Modelled)
        })
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(simulated, vec![2, 5, 8, 9, 18, 20, 23, 24]);
    let refused: Vec<u32> = corpus
        .iter()
        .filter(|(id, _)| {
            window::class(*id).is_some_and(|row| row.support == window::WindowSupport::Lifecycle)
        })
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(refused, vec![21], "the remaining battle lifecycle owner");
}

/// Every id whose class table row says `Modelled` has a `Run` this port really
/// steps: the message box, the name plates, the obi (in its own module) and a
/// [`window_camp::CampProgram`]. A row cannot claim simulation without one.
#[test]
fn every_modelled_class_has_a_transcription() {
    use lycoris_engine::message::window_camp;
    for row in window::CLASSES {
        if row.support != window::WindowSupport::Modelled {
            assert!(
                window_camp::program(row.id).is_none(),
                "{} has a program but is not marked Modelled",
                row.name
            );
            continue;
        }
        let owned = matches!(
            row.id,
            1 | 5 | 6 | 7 | 8 | 9 | 10 | 12 | 17 | 19 | 22 | 26 | window::OBI_ID
        ) || window_camp::program(row.id).is_some();
        assert!(owned, "{} claims Modelled with no transcription", row.name);
    }
    // The five camp-style programs, in the census's own execution order.
    let programs: Vec<u32> = window_camp::CAMP_PROGRAMS
        .iter()
        .map(|row| row.window)
        .collect();
    assert_eq!(programs, vec![13, 24, 2, 23, 20, 18]);
}

#[test]
fn decodes_the_shipped_message_box_of_416_26() -> io::Result<()> {
    let operands = [
        0x0007_0009,
        0x0005_0002,
        0x0000_0014,
        0x0000_0000,
        0x0001_0000,
        0x000B_0000,
        0x0000_FEC0,
        0x0000_0000,
        0x0000_0140,
    ];
    let decoded = WindowDispatch::decode(&command(1, &operands), (1, 0))?;
    assert_eq!(decoded.window, 9);
    assert_eq!(decoded.message, message::SET_PARAMETER);
    let WindowParam::MessageBox(param) = decoded.param else {
        return Err(io::Error::other("id 9 takes the 0x002E8880 arm"));
    };
    assert_eq!(param.message_data, 2);
    assert_eq!(param.field_08, 5);
    assert_eq!(param.field_0c, 20);
    assert_eq!(param.timeout, 0.0, "no auto-close (0x00324F7C)");
    assert_eq!(param.kind, box_kind::PLAIN);
    assert_eq!(param.cursor, 0);
    assert_eq!((param.open_se_bank, param.open_se_id), (0, 11));
    assert_eq!(param.points, [-320, 0, 0, 0, 320, 0]);

    let sends: Vec<i32> = decoded.sends().iter().map(|send| send.message).collect();
    assert_eq!(
        sends,
        vec![message::START, message::SET_PARAMETER, message::OPEN]
    );
    Ok(())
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
fn the_four_sound_effects_are_the_four_call_sites() {
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::CHOICE_CANCELABLE,
        open_se_bank: 4,
        open_se_id: 7,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    window.send(message::OPEN);
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    assert_eq!(se.len(), 1);
    assert_eq!((se[0].bank, se[0].id), (4, 7));
    assert_eq!(se[0].reason, WindowSeReason::Open);
    se.clear();
    window.rows = 4;
    window.run(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!((se[0].bank, se[0].id), (0, 0));
    assert_eq!(se[0].reason, WindowSeReason::Move);
    se.clear();
    // USA 2FFF70: the six-frame movement controller owns input until it
    // releases. An immediate cancel during its first sample is not accepted.
    window.run(1.0, Some(WindowInput::Cancel), &mut se);
    assert!(se.is_empty());
    for _ in 0..6 {
        window.run(1.0, None, &mut se);
    }
    window.run(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!((se[0].bank, se[0].id), (0, 2));
    assert_eq!(se[0].reason, WindowSeReason::Cancel);
    // A fresh box, confirmed instead.
    let mut window = MessageBoxWindow::new(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    let mut se = Vec::new();
    window.send(message::OPEN);
    for _ in 0..22 {
        window.run(1.0, None, &mut se);
    }
    assert!(se.is_empty(), "bank 0xFFFF skips the call (0x00324984)");
    window.run(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!((se[0].bank, se[0].id), (0, 1));
    assert_eq!(se[0].reason, WindowSeReason::Confirm);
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
fn the_inputs_are_the_four_pad_bits() {
    assert_eq!(WindowInput::Up.pad_bit(), 0x0010);
    assert_eq!(WindowInput::Down.pad_bit(), 0x0040);
    assert_eq!(WindowInput::Confirm.pad_bit(), 0x4000);
    assert_eq!(WindowInput::Cancel.pad_bit(), 0x2000);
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
fn the_two_parameter_bytes_pick_the_emblem_and_the_parchment() {
    let block = window::BoxTextBlock {
        width: 200,
        lines: 1,
        first_line_height: 44,
    };
    let options = window::BoxTextBlock {
        width: 40,
        lines: 2,
        first_line_height: 44,
    };
    let at = |variant: u8, clut: bool, cursor: u8| {
        window::message_box_layout(
            block,
            options,
            variant,
            clut,
            window::BOX_EMBLEM_SIZE,
            window::BOX_DECORATION_SIZE,
            cursor,
        )
    };
    // `+0x79 = 0` hides the emblem, and the frame loses both its width and its
    // 128-unit floor with it.
    let none = at(0, false, 0);
    assert!(!none.emblem);
    assert_eq!(none.frame[0], 200 + 32);
    // 28 + 4 main, 28*2 + 4 options, +12 = 104, no emblem floor.
    assert_eq!(none.frame[1], 104 + 32);
    // Every later variant slides the source U by one emblem width.
    assert_eq!(at(1, false, 0).emblem_u_shift, 0);
    assert_eq!(at(3, false, 0).emblem_u_shift, 128);
    assert_eq!(at(4, false, 0).emblem_u_shift, 192);

    assert!(at(1, true, 0).frame_alternate_clut);
    assert_eq!(at(1, true, 0).frame, at(1, false, 0).frame);
    assert_eq!(at(1, true, 0).text_origin, at(1, false, 0).text_origin);
    // The cursor row moves the decoration by 28 and leaves everything else.
    let row0 = at(1, false, 0);
    let row1 = at(1, false, 1);
    assert_eq!(row1.frame, row0.frame);
    assert_eq!(row1.text_origin, row0.text_origin);
    assert_eq!(row1.option_origin, row0.option_origin);
    assert_eq!(
        row1.decoration_origin[1] - row0.decoration_origin[1],
        window::BOX_LINE_PITCH
    );
    assert_eq!(row1.decoration_origin[0], row0.decoration_origin[0]);
}

#[test]
fn a_single_line_box_is_vertically_centred_and_the_emblem_is_the_floor() {
    let one = window::BoxTextBlock {
        width: 500,
        lines: 1,
        first_line_height: 44,
    };
    let two = window::BoxTextBlock {
        width: 500,
        lines: 2,
        first_line_height: 44,
    };
    let options = window::BoxTextBlock {
        width: 46,
        lines: 2,
        first_line_height: 44,
    };
    let layout = |main| {
        window::message_box_layout(
            main,
            options,
            1,
            false,
            window::BOX_EMBLEM_SIZE,
            window::BOX_DECORATION_SIZE,
            0,
        )
    };
    let single = layout(one);
    let double = layout(two);
    // 32 + 60 + 12 = 104 against 60 + 60 + 12 = 132.
    assert_eq!(single.text_height, 104);
    assert_eq!(double.text_height, 132);
    // The block's top is minus half its height in both.
    assert_eq!(single.text_origin[1], -(104 >> 1) + 44);
    assert_eq!(double.text_origin[1], -(132 >> 1) + 44);
    // The emblem is 128 tall, so the shorter box stops shrinking at 128 + 32.
    assert_eq!(single.frame[1], 128 + 32);
    assert_eq!(double.frame[1], 132 + 32);
    // Both keep the same width, which depends on the column and not the rows.
    assert_eq!(single.frame[0], double.frame[0]);
}
