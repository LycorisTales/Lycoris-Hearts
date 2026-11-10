//! The camp-style cursors and the warp map read the Run's pad words
//! themselves (CCampCursor::Run USA31EF3C/31EF4C, CCampFreeCursor::Run
//! 31C674/31C67C, CPartySelectWindowManager::winRun 3A1F28), so a physical
//! press reaches them beside any other open window and nothing consumes it;
//! the Run's one `WindowInput` acts only in a Run with no live word.
use super::*;
use crate::message::camp_windows::PartyFocus;
use crate::message::window::{
    MessageBoxParam, Overlay, WindowParam, WindowProcessState, box_kind, box_stage, message,
};
use crate::message::window_manager::WindowRuntime;
use crate::pad::{CIRCLE, CROSS, DOWN, L1};

const PARTY: u32 = 13;
const WARP: u32 = 18;
const BOX: u32 = 9;

fn field() -> WindowRuntime {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    manager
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

fn open_party(manager: &mut WindowRuntime) {
    manager.set_session(&[1, 2, 3, 0, 99], 0, 994);
    manager.set_party_roster(&[1, 2, 3, 4, 5], 1);
    assert!(manager.send(0, PARTY, message::START, None));
    assert!(manager.send(0, PARTY, message::OPEN, None));
}

/// The party selector (and a message box opened before it, when `with_box`)
/// run idle until they take input. The selector opens on slot 1.
fn party_manager(with_box: bool) -> WindowRuntime {
    let mut manager = field();
    if with_box {
        open_box(&mut manager);
    }
    open_party(&mut manager);
    for tick in 1..=22 {
        manager.run(tick, 1.0, None, None);
    }
    manager.take_sounds();
    assert_eq!(camp(&manager, PARTY).party_cursor, 1);
    assert_eq!(camp(&manager, PARTY).party_focus, PartyFocus::CurrentParty);
    manager
}

fn camp(manager: &WindowRuntime, id: u32) -> &CampStyleWindow {
    match &manager.get(id).expect("the camp-style window").state {
        WindowProcessState::CampStyle(window) => window,
        _ => panic!("window {id} uses the camp-style manager"),
    }
}

fn box_stage_of(manager: &WindowRuntime) -> u32 {
    match &manager.get(BOX).expect("the message box").state {
        WindowProcessState::MessageBox(window) => window.stage,
        _ => panic!("window 9 is a message box"),
    }
}

/// One window's bank-0 sound ids since the last call.
fn sounds_of(manager: &mut WindowRuntime, id: u32) -> Vec<u32> {
    manager
        .take_sounds()
        .into_iter()
        .filter(|(_, window, _)| *window == id)
        .map(|(_, _, sound)| sound.id)
        .collect()
}

/// (a) A message box opened first and the party selector after it both act
/// on one Cross (CMessageBoxWindow::Run USA2FFD4C, CCampCursor::Run 31EF4C).
/// The session's derived Confirm in the same Run adds nothing.
#[test]
fn a_message_box_and_the_party_selector_both_take_one_cross() {
    for derived in [None, Some(WindowInput::Confirm)] {
        let mut manager = party_manager(true);
        assert_eq!(box_stage_of(&manager), box_stage::ACTIVE);
        manager.set_save_load_pad(CROSS, CROSS);
        manager.set_held_pad(CROSS);
        manager.run(23, 1.0, derived, None);
        assert_eq!(box_stage_of(&manager), box_stage::CLOSING, "{derived:?}");
        assert_eq!(
            camp(&manager, PARTY).party_focus,
            PartyFocus::Friends,
            "{derived:?}"
        );
        assert_eq!(sounds_of(&mut manager, PARTY), vec![1], "{derived:?}");
    }
}

/// (b) winRun sorts on the new L1 (USA3A21E8) before the cursors run, and
/// the masked Cross (31EF60..31EF78 keep buttons) still reaches OnPush: both
/// act in one Run. Down + Cross decides on the slot the cursor was on.
#[test]
fn party_selector_sorts_and_decides_on_one_runs_words() {
    let mut manager = party_manager(false);
    let mode = camp(&manager, PARTY).party_sort_mode;
    manager.set_save_load_pad(L1 | CROSS, L1 | CROSS);
    manager.run(23, 1.0, None, None);
    let window = camp(&manager, PARTY);
    assert_eq!(window.party_sort_mode, (mode + 7) % 8, "L1 sorts back one");
    assert_eq!(window.party_focus, PartyFocus::Friends, "Cross took slot 1");
    assert_eq!(
        sounds_of(&mut manager, PARTY),
        vec![0, 1],
        "sort, then decide"
    );

    let mut manager = party_manager(false);
    manager.set_save_load_pad(DOWN | CROSS, DOWN | CROSS);
    manager.run(23, 1.0, None, None);
    let window = camp(&manager, PARTY);
    assert_eq!((window.party_cursor, window.party_edit_slot), (1, 1));
    assert_eq!(window.party_focus, PartyFocus::Friends);
}

/// (c) The current-party cursor moves on the repeat word (31F3E8): the first
/// press and each repeat pulse of a held Down, not the Runs between.
#[test]
fn a_held_direction_moves_the_party_cursor_on_each_repeat_pulse() {
    let mut manager = party_manager(false);
    manager.set_save_load_pad(DOWN, DOWN);
    manager.run(23, 1.0, None, None);
    assert_eq!(camp(&manager, PARTY).party_cursor, 2);
    for tick in 24..=26 {
        manager.set_held_pad(DOWN);
        manager.run(tick, 1.0, None, None);
    }
    assert_eq!(
        camp(&manager, PARTY).party_cursor,
        2,
        "held without a pulse"
    );
    manager.set_save_load_pad(0, DOWN);
    manager.run(27, 1.0, None, None);
    assert_eq!(camp(&manager, PARTY).party_cursor, 3);
    assert_eq!(sounds_of(&mut manager, PARTY), vec![0, 0]);
}

/// (d) A wordless Run still takes the auto-confirm policy's Cancel (the
/// queued presses are `party_selector_publishes_and_commits_a_changed_party`).
#[test]
fn the_policy_still_drives_the_party_selector() {
    let mut manager = party_manager(false);
    manager.run(23, 1.0, None, Some(0));
    assert_eq!(manager.auto_confirms, 1);
    let window = camp(&manager, PARTY);
    assert_eq!(window.party_focus, PartyFocus::Confirm);
    assert!(window.closed_by_policy);
    assert_eq!(sounds_of(&mut manager, PARTY), vec![2]);
}

/// The cursor classes (13, and 20's list, confirm and notices) name the
/// CCampCursor push of the words; the cards (2, 23, and 24 before its lists)
/// read the words in their own Work and get none.
#[test]
fn each_camp_class_names_its_push_from_the_words() {
    for id in [PARTY, 20] {
        let window = CampStyleWindow::for_window(id);
        assert_eq!(
            window.pad_input(CROSS | DOWN, CROSS | DOWN),
            Some(WindowInput::Confirm)
        );
        assert_eq!(window.pad_input(0, DOWN), Some(WindowInput::Down));
        assert_eq!(window.pad_input(L1 | DOWN, DOWN), None, "L1 drops Down");
    }
    for id in [2, 23, 24] {
        assert_eq!(
            CampStyleWindow::for_window(id).pad_input(CROSS, CROSS),
            None
        );
    }
}

fn warp_manager() -> WindowRuntime {
    let mut manager = field();
    manager.set_warp_name(Some(crate::message::layout::LaidPage::default()));
    manager.set_warp_region(None, vec![5, 8], vec![None, None]);
    manager.set_warp_cursor_ids(vec![5, 8]);
    assert!(manager.send(0, WARP, message::START, None));
    manager.set_warp_session(500, false, false);
    assert!(manager.send(0, WARP, message::OPEN, None));
    for tick in 1..=4 {
        manager.run(tick, 1.0, None, None);
    }
    manager.take_sounds();
    manager
}

/// CRadiWarpMapDisp::OnPush tests the new-press Circle (USA3A6810) before
/// Cross (3A6848) on CCampFreeCursor::Run's unmasked words (31C674..31C6A8):
/// Circle + Cross leaves with the cancel sound. Cross alone with no settled
/// point only warns (3A6864).
#[test]
fn the_warp_map_tests_circle_before_cross_on_the_words() {
    let mut manager = warp_manager();
    manager.set_save_load_pad(CIRCLE | CROSS, CIRCLE | CROSS);
    manager.run(5, 1.0, None, None);
    manager.send(5, WARP, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1, "Circle leaves");
    assert_eq!(sounds_of(&mut manager, WARP), vec![2]);

    let mut manager = warp_manager();
    manager.set_save_load_pad(CROSS, CROSS);
    manager.run(5, 1.0, None, None);
    manager.send(5, WARP, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "still running");
    assert_eq!(sounds_of(&mut manager, WARP), vec![3]);
}
