use super::*;
use crate::message::text_pool::{MESSAGE_BOX_TEXT_ID, TextPoolOp};
use crate::message::window::{MessageBoxParam, box_kind};

fn open_box(manager: &mut WindowRuntime, kind: u8) {
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    assert!(manager.send(0, 9, message::START, Some(&param)));
    assert!(manager.send(0, 9, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, 9, message::OPEN, None));
}

const DELETE_RELEASES: [TextPoolOp; 2] = [
    TextPoolOp::ClearById(MESSAGE_BOX_TEXT_ID as i32),
    TextPoolOp::ClearTextCache(MESSAGE_BOX_TEXT_ID as i32),
];

#[test]
fn a_message_box_with_no_text_slot_answers_its_first_run_and_clears_id_0x16() {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(window::Overlay::Field, true);
    open_box(&mut manager, box_kind::CHOICE);
    // Run stage 1 makes the question and, for +0x7A == 2, the options
    // (USA2FE694, 2FEB64..2FEC9C).
    assert_eq!(manager.message_box_text_due(), Some(true));
    assert!(manager.refuse_message_box_text());
    assert_eq!(manager.message_box_text_due(), None);
    let input = manager.take_input();
    manager.run(1, 1.0, input, None);
    // 2FE69C..2FE6B0: Run answers 1, and CRadiSceneAfter::Run deletes the
    // box in the same pass (2C4D18..2C4D44); its destructor's Delete
    // (300610) clears id 0x16 (2FDA20, 2FDA30).
    assert!(manager.get(9).is_none());
    assert_eq!(manager.take_text_ops(), DELETE_RELEASES);
}

#[test]
fn a_finished_message_box_clears_id_0x16_at_stage_5_and_again_when_deleted() {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(window::Overlay::Field, true);
    open_box(&mut manager, box_kind::PLAIN);
    assert_eq!(manager.message_box_text_due(), Some(false));
    for tick in 1..=22 {
        let input = manager.take_input();
        manager.run(tick, 1.0, input, None);
    }
    assert!(manager.take_text_ops().is_empty());
    manager.push_input(WindowInput::Confirm);
    for tick in 23..=46 {
        let input = manager.take_input();
        manager.run(tick, 1.0, input, None);
    }
    // USA300220: stage 5 calls Delete, then stores 6.
    assert_eq!(manager.take_text_ops(), DELETE_RELEASES);
    // STOP deletes the box; the destructor calls Delete again (300610),
    // whose `+0x0C` test (2FDA0C) sees 6.
    assert!(manager.send(46, 9, message::STOP, None));
    assert_eq!(manager.take_text_ops(), DELETE_RELEASES);
}
