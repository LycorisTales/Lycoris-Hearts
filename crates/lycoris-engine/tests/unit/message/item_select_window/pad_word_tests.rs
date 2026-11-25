//! The shop and present lists read the Run's pad words themselves, so a
//! physical press reaches them beside any other open window and nothing consumes it; the Run's one
//! `WindowInput` acts only in a Run with no live word (the queue, the policy).
use super::*;
use crate::message::window::{
    MessageBoxParam, Overlay, WindowProcessState, box_kind, box_stage, message,
};
use crate::message::window_manager::WindowRuntime;
use crate::pad::CROSS;

const SHOP: u32 = 7;
const BOX: u32 = 9;

fn shop_row(item: u16) -> ItemSelectRow {
    ItemSelectRow {
        item,
        count: 1,
        maximum_quantity: 1,
        source_slot: 0,
        kind: 4,
        price: 100,
        owned: 0,
        owned_marker: false,
        enabled: true,
        purchasable: true,
    }
}

fn open_box(manager: &mut WindowRuntime) {
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    assert!(manager.send(0, BOX, message::START, Some(&param)));
    assert!(manager.send(0, BOX, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, BOX, message::OPEN, None));
}

fn open_shop(manager: &mut WindowRuntime, rows: u16) {
    assert!(manager.send(0, SHOP, message::START, None));
    assert!(manager.send(
        0,
        SHOP,
        message::SET_PARAMETER,
        Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: 8,
            field_09: 0,
        })
    ));
    let rows: Vec<_> = (0..rows).map(|row| shop_row(42 + row)).collect();
    manager.set_item_select_rows(&rows, 1000);
    assert!(manager.send(0, SHOP, message::OPEN, None));
}

/// The windows open in `order` and run idle until both take input.
fn opened(order: &[u32], rows: u16) -> WindowRuntime {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    for id in order {
        match *id {
            BOX => open_box(&mut manager),
            _ => open_shop(&mut manager, rows),
        }
    }
    for tick in 1..=22 {
        manager.run(tick, 1.0, None, None);
    }
    manager.take_sounds();
    assert!(manager.accepting_input());
    manager
}

fn shop(manager: &WindowRuntime) -> &ItemSelectWindow {
    match &manager.get(SHOP).expect("the shop").state {
        WindowProcessState::ItemSelect(window) => window,
        _ => panic!("window 7 is the item select window"),
    }
}

fn box_stage_of(manager: &WindowRuntime) -> u32 {
    match &manager.get(BOX).expect("the message box").state {
        WindowProcessState::MessageBox(window) => window.stage,
        _ => panic!("window 9 is a message box"),
    }
}

/// The shop's bank-0 sound ids this Run.
fn shop_sounds(manager: &mut WindowRuntime) -> Vec<u32> {
    manager
        .take_sounds()
        .into_iter()
        .filter(|(_, window, _)| *window == SHOP)
        .map(|(_, _, sound)| sound.id)
        .collect()
}

/// (a) A message box opened first and the shop list after it both act on one
/// Cross: the message box and the list cursor each read the new-press pad
/// word. The session's derived Confirm in the same Run adds
/// nothing: one decide sound.
#[test]
fn a_message_box_and_the_shop_list_both_take_one_cross() {
    for derived in [None, Some(WindowInput::Confirm)] {
        let mut manager = opened(&[BOX, SHOP], 2);
        assert_eq!(box_stage_of(&manager), box_stage::ACTIVE);
        manager.set_save_load_pad(CROSS, CROSS);
        manager.set_held_pad(CROSS);
        manager.run(23, 1.0, derived, None);
        assert_eq!(box_stage_of(&manager), box_stage::CLOSING, "{derived:?}");
        assert_eq!(
            shop(&manager).focus,
            ItemSelectFocus::Quantity,
            "{derived:?}"
        );
        assert_eq!(
            shop_sounds(&mut manager),
            vec![1],
            "one decide: {derived:?}"
        );
    }
}

/// (b) A new Cross drops the Run's directions, so Cross + Down decides on the
/// row the cursor was on. A new button the list ignores (Triangle) drops them
/// too.
#[test]
fn a_new_button_with_a_direction_acts_and_the_cursor_stays() {
    let mut manager = opened(&[SHOP], 3);
    manager.set_save_load_pad(CROSS | DOWN, CROSS | DOWN);
    manager.run(23, 1.0, None, None);
    assert_eq!(
        (shop(&manager).cursor, shop(&manager).focus),
        (0, ItemSelectFocus::Quantity)
    );
    assert_eq!(
        shop_sounds(&mut manager),
        vec![1],
        "decide, no cursor sound"
    );

    let mut manager = opened(&[SHOP], 3);
    manager.set_save_load_pad(crate::pad::TRIANGLE | DOWN, DOWN);
    manager.run(23, 1.0, None, None);
    assert_eq!(shop(&manager).cursor, 0);
    assert!(shop_sounds(&mut manager).is_empty());
}

/// (c) The list moves on the repeat word: the first press and each
/// repeat pulse of a held Down move it; a Run with the direction only held
/// (no pulse) does not.
#[test]
fn a_held_direction_moves_the_list_on_each_repeat_pulse() {
    let mut manager = opened(&[SHOP], 3);
    manager.set_save_load_pad(DOWN, DOWN);
    manager.set_held_pad(DOWN);
    manager.run(23, 1.0, None, None);
    assert_eq!(shop(&manager).cursor, 1);
    for tick in 24..=26 {
        manager.set_held_pad(DOWN);
        manager.run(tick, 1.0, None, None);
    }
    assert_eq!(shop(&manager).cursor, 1, "held without a pulse");
    manager.set_save_load_pad(0, DOWN);
    manager.set_held_pad(DOWN);
    manager.run(27, 1.0, None, None);
    assert_eq!(shop(&manager).cursor, 2);
    assert_eq!(
        shop_sounds(&mut manager),
        vec![0, 0],
        "one cursor sound a move"
    );
}

/// (d) A wordless Run still takes the queued input (once: the box opened
/// after the shop does not see it) and the auto-confirm policy's Cancel.
#[test]
fn the_queue_and_the_policy_still_drive_the_shop_list() {
    let mut manager = opened(&[SHOP, BOX], 2);
    manager.run(23, 1.0, Some(WindowInput::Confirm), None);
    assert_eq!(shop(&manager).focus, ItemSelectFocus::Quantity);
    assert_eq!(
        box_stage_of(&manager),
        box_stage::ACTIVE,
        "the shop took it"
    );

    let mut manager = opened(&[SHOP], 2);
    manager.run(23, 1.0, None, Some(0));
    assert_eq!(manager.auto_confirms, 1);
    assert_eq!(shop_sounds(&mut manager), vec![2], "one cancel sound");
    // The manager deletes the list alone on its next Run; the other windows
    // wait for the frame-out.
    manager.run(24, 1.0, None, None);
    assert!(shop(&manager).list_deleted);
    assert_eq!(shop(&manager).phase, ItemSelectPhase::Active);
    assert_eq!(shop(&manager).result, RESULT_END);
}

/// The lottery card reads the new-press word itself; opened before the
/// shop, it no longer takes the Run's derived Confirm, so the shop list gets
/// the same Cross from the words and each acts once.
#[test]
fn the_lottery_card_leaves_a_physical_cross_for_the_shop_list() {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    let mut random = crate::rng::EngineRandom::from_seed(1);
    assert!(manager.send(0, 12, message::START, None));
    assert!(manager.send(0, 12, message::OPEN, None));
    open_shop(&mut manager, 2);
    for tick in 1..=22 {
        manager.run_with_random(tick, 1.0, None, None, Some(&mut random));
    }
    manager.take_sounds();
    manager.set_save_load_pad(CROSS, CROSS);
    let derived = Some(WindowInput::Confirm);
    manager.run_with_random(23, 1.0, derived, None, Some(&mut random));
    let WindowProcessState::Lottery(lottery) = &manager.get(12).expect("the lottery").state else {
        panic!("window 12 is the lottery");
    };
    assert_eq!(lottery.revealed, 1, "one card for one press");
    assert_eq!(shop(&manager).focus, ItemSelectFocus::Quantity);
    assert_eq!(shop_sounds(&mut manager), vec![1], "one decide");
}

/// The shop's money window: a new Cross
/// snaps the rolling amount whatever the cursor does, here with the list
/// busy deciding on the same press.
#[test]
fn the_shop_money_snaps_on_the_runs_new_cross() {
    let mut manager = opened(&[SHOP], 2);
    manager.set_item_select_rows(&[shop_row(42), shop_row(43)], 400);
    manager.run(23, 1.0, None, None);
    assert_ne!(shop(&manager).money_shown, 400, "rolling");
    manager.set_save_load_pad(CROSS, CROSS);
    manager.run(24, 1.0, None, None);
    assert_eq!(shop(&manager).money_shown, 400);
}
