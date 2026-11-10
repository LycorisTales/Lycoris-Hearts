//! The stores the windows make to Radi+0x580 (CRadiPad pad 0 +0x58, "left
//! stick acts as D-pad"), queued by the manager and applied to the world's
//! byte in order.
use super::*;
use crate::message::window::{MessageBoxParam, box_kind};

const MISSION: u32 = 1;
const SHOP: u32 = 7;
const BOX: u32 = 9;
const TRAINING: u32 = 17;
const MEMORY_CARD: u32 = 19;

fn field_manager() -> WindowRuntime {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(window::Overlay::Field, true);
    manager
}

fn settled(manager: &mut WindowRuntime, byte: &mut u8) -> u8 {
    manager.settle_stick_as_dpad(byte);
    *byte
}

fn mission_rows() -> Vec<mission_window::MissionRow> {
    (1..=3)
        .map(|mission| mission_window::MissionRow { mission, status: 1 })
        .collect()
}

#[test]
fn mission_list_saves_at_frame_in_and_writes_back_at_frame_out() {
    let mut manager = field_manager();
    let mut byte = 0;
    assert!(manager.send(0, MISSION, message::START, None));
    manager.set_mission_session(&mission_rows(), 0);
    assert!(!manager.stick_dpad_pending(), "Start alone stores nothing");
    assert!(manager.send(0, MISSION, message::OPEN, None));
    assert!(
        manager.stick_dpad_pending(),
        "the store waits for the world"
    );
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "CMissionManager::winFrameIn USA38F438..38F44C"
    );
    for tick in 1..=12 {
        manager.run(tick, 1.0, None, None);
    }
    assert_eq!(settled(&mut manager, &mut byte), 1);
    assert_eq!(manager.stick_dpad_holders, [(MISSION, 0)]);
    assert_eq!(manager.stick_dpad_saved, [(MISSION, 0, 0)]);
    assert!(manager.send(13, MISSION, message::CLOSE, None));
    assert_eq!(
        settled(&mut manager, &mut byte),
        0,
        "CMissionManager::winFrameOut USA38F380..38F388"
    );
    assert!(manager.stick_dpad_holders.is_empty());
    assert!(manager.stick_dpad_saved.is_empty());
}

#[test]
fn mission_detail_saves_without_writing_one() {
    let mut manager = field_manager();
    let mut byte = 0;
    assert!(manager.send(0, MISSION, message::START, None));
    // config+0x45C names the current mission: winFrameIn takes 38F43C to the
    // detail window and never reaches the store of 1 at 38F44C.
    manager.set_mission_session(&mission_rows(), 2);
    assert!(manager.send(0, MISSION, message::OPEN, None));
    assert_eq!(settled(&mut manager, &mut byte), 0);
    // Whatever another owner wrote meanwhile, winFrameOut writes the saved
    // value back (38F380..38F388).
    byte = 1;
    assert!(manager.send(1, MISSION, message::CLOSE, None));
    assert_eq!(settled(&mut manager, &mut byte), 0);
}

#[test]
fn each_manager_writes_back_its_own_saved_copy() {
    let mut manager = field_manager();
    let mut byte = 0;
    let param = WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    };
    assert!(manager.send(0, SHOP, message::START, None));
    assert!(manager.send(0, SHOP, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, SHOP, message::OPEN, None));
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "CShopWindowBase::winFrameIn USA2FB7CC..2FB7D8"
    );
    assert!(manager.send(1, TRAINING, message::START, None));
    assert!(manager.send(1, TRAINING, message::OPEN, None));
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "CTrainingWindowManager::winFrameIn USA3A3AE8..3A3AFC"
    );
    // The shop saved 0 and training saved 1; each store is its own copy, so
    // the order of the frame-outs decides the byte, as on the console.
    assert!(manager.send(2, SHOP, message::CLOSE, None));
    assert_eq!(settled(&mut manager, &mut byte), 0, "USA2FB794..2FB79C");
    assert!(manager.send(3, TRAINING, message::CLOSE, None));
    assert_eq!(settled(&mut manager, &mut byte), 1, "USA3A3A60..3A3A68");
}

#[test]
fn stop_without_frame_out_writes_nothing_and_the_memory_card_clear_restores() {
    let mut manager = field_manager();
    let mut byte = 0;
    assert!(manager.send(0, TRAINING, message::START, None));
    assert!(manager.send(0, TRAINING, message::OPEN, None));
    assert_eq!(settled(&mut manager, &mut byte), 1);
    assert!(manager.send(1, TRAINING, message::STOP, None));
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "the window destructor calls winEnd, never winFrameOut"
    );
    assert!(manager.stick_dpad_holders.is_empty());
    assert!(manager.stick_dpad_saved.is_empty());

    byte = 0;
    assert!(manager.send(2, MEMORY_CARD, message::START, None));
    assert!(!manager.stick_dpad_pending());
    manager.run(3, 1.0, None, None);
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "winInit USA3AE918..3AE938"
    );
    assert!(manager.send(4, MEMORY_CARD, message::STOP, None));
    assert_eq!(
        settled(&mut manager, &mut byte),
        0,
        "Clear USA3AD934..3AD944 through the destructor (3AED1C)"
    );
}

#[test]
fn choice_box_writes_one_while_it_reads_the_pad_and_zero_when_it_leaves() {
    let mut manager = field_manager();
    let mut byte = 0;
    let open = |manager: &mut WindowRuntime, tick: u64, kind: u8| {
        let param = WindowParam::MessageBox(MessageBoxParam {
            kind,
            open_se_bank: 0xFFFF,
            ..MessageBoxParam::defaults()
        });
        assert!(manager.send(tick, BOX, message::START, Some(&param)));
        assert!(manager.send(tick, BOX, message::SET_PARAMETER, Some(&param)));
        assert!(manager.send(tick, BOX, message::OPEN, None));
        for run in 1..=22 {
            manager.run(tick + run, 1.0, None, None);
        }
        assert!(manager.accepting_input());
    };

    open(&mut manager, 0, box_kind::CHOICE);
    assert!(
        !manager.stick_dpad_pending(),
        "the frame tween stores nothing"
    );
    manager.run(23, 1.0, None, None);
    assert_eq!(
        settled(&mut manager, &mut byte),
        1,
        "CMessageBoxWindow::Run USA2FFF7C..2FFF88"
    );
    manager.run(24, 1.0, Some(WindowInput::Confirm), None);
    assert_eq!(settled(&mut manager, &mut byte), 0, "USA3001D8..3001E8");
    assert!(manager.send(25, BOX, message::STOP, None));

    // The single-button box stores nothing while it waits, and the decided
    // path it shares with the choice box still clears the byte.
    byte = 1;
    open(&mut manager, 100, box_kind::PLAIN);
    manager.run(123, 1.0, None, None);
    assert!(!manager.stick_dpad_pending());
    manager.run(124, 1.0, Some(WindowInput::Confirm), None);
    assert_eq!(settled(&mut manager, &mut byte), 0);
}

#[test]
fn talk_selection_stores_queue_behind_the_windows() {
    let mut manager = field_manager();
    let mut byte = 0;
    assert!(manager.send(0, TRAINING, message::START, None));
    assert!(manager.send(0, TRAINING, message::OPEN, None));
    // CTalk::_CbWaitSelect USA2F2360 writes 1 each Run and 2F248C writes 0
    // when the choice closes, with no saved copy: the window's own restore
    // later writes back what it saved before either.
    manager.push_stick_dpad_stores(vec![1, 0]);
    assert_eq!(settled(&mut manager, &mut byte), 0);
    byte = 1;
    assert!(manager.send(1, TRAINING, message::CLOSE, None));
    assert_eq!(settled(&mut manager, &mut byte), 0);
}

#[test]
fn snapshot_round_trip_keeps_waiting_stores_and_saved_copies() -> std::io::Result<()> {
    let mut manager = field_manager();
    let mut byte = 0;
    assert!(manager.send(0, MISSION, message::START, None));
    manager.set_mission_session(&mission_rows(), 0);
    assert!(manager.send(0, MISSION, message::OPEN, None));
    assert_eq!(settled(&mut manager, &mut byte), 1);
    assert!(manager.send(1, TRAINING, message::START, None));
    assert!(manager.send(1, TRAINING, message::OPEN, None));

    let bytes = crate::snapshot::encode(&manager)?;
    let mut loaded: WindowRuntime = crate::snapshot::decode(&bytes, None)?;
    assert_eq!(loaded.stick_dpad_writes, manager.stick_dpad_writes);
    assert_eq!(loaded.stick_dpad_holders, manager.stick_dpad_holders);
    assert_eq!(loaded.stick_dpad_saved, manager.stick_dpad_saved);
    assert!(loaded.stick_dpad_pending());

    assert_eq!(settled(&mut loaded, &mut byte), 1);
    assert!(loaded.send(2, TRAINING, message::CLOSE, None));
    assert_eq!(settled(&mut loaded, &mut byte), 1);
    assert!(loaded.send(2, MISSION, message::CLOSE, None));
    assert_eq!(settled(&mut loaded, &mut byte), 0);
    Ok(())
}
