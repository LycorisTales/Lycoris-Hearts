//! The mission list and the training list read the Run's pad words
//! themselves through their camp cursors and consume nothing, so
//! two open lists both act on one press. Each case passes the semantic input
//! the session derives from the same words, as `session.rs` does.
use super::*;
use crate::message::window::{Overlay, WindowProcessState, message};
use crate::message::window_manager::WindowRuntime;
use crate::pad::{CROSS, DOWN};

const MISSION: u32 = 1;
const TRAINING: u32 = 17;

fn mission(manager: &WindowRuntime) -> &MissionWindow {
    match &manager.get(MISSION).expect("window 1 is open").state {
        WindowProcessState::Mission(window) => window,
        _ => panic!("window 1 is the mission manager"),
    }
}

fn training(manager: &WindowRuntime) -> &super::super::training_window::TrainingWindow {
    match &manager.get(TRAINING).expect("window 17 is open").state {
        WindowProcessState::Training(window) => window,
        _ => panic!("window 17 is the training manager"),
    }
}

/// Training (opened first, so first in the Run) and a five-row mission list,
/// both settled on their lists.
fn open_both() -> WindowRuntime {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    assert!(manager.send(0, TRAINING, message::START, None));
    assert!(manager.send(0, TRAINING, message::OPEN, None));
    assert!(manager.send(0, MISSION, message::START, None));
    let rows: Vec<_> = (1..=5)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    manager.set_mission_session(&rows, 0);
    assert!(manager.send(0, MISSION, message::OPEN, None));
    manager.run(1, LIST_TRANSITION, None, None);
    assert!(training(&manager).accepting_input());
    assert!(mission(&manager).accepting_input());
    manager.take_sounds();
    manager
}

fn cursor_sounds(manager: &mut WindowRuntime, window: u32) -> usize {
    manager
        .take_sounds()
        .iter()
        .filter(|(_, id, se)| *id == window && se.id == 0)
        .count()
}

#[test]
fn two_open_lists_both_move_on_one_down_press() {
    let mut manager = open_both();
    // Before, the training list took the Run's one input and the mission
    // list never saw the press.
    manager.set_save_load_pad(DOWN, DOWN);
    manager.run(2, 1.0, Some(WindowInput::Down), None);
    assert_eq!(training(&manager).cursor, 1);
    assert_eq!(mission(&manager).cursor, 1);
    let sounds = manager.take_sounds();
    for window in [TRAINING, MISSION] {
        assert_eq!(
            sounds
                .iter()
                .filter(|(_, id, se)| *id == window && se.id == 0)
                .count(),
            1,
            "one cursor sound for window {window}"
        );
    }
}

#[test]
fn a_new_cross_drops_the_same_run_direction_in_both_lists() {
    let mut manager = open_both();
    // Cross is in the cursor's 0xFF0F mask, so neither cursor moves and
    // each list's push handler takes the Cross.
    manager.set_save_load_pad(CROSS | DOWN, CROSS | DOWN);
    manager.run(2, 1.0, Some(WindowInput::Confirm), None);
    assert_eq!(mission(&manager).cursor, 0);
    assert_eq!(mission(&manager).focus, MissionFocus::TakeAsk);
    assert_eq!(training(&manager).cursor, 0);
    assert_eq!(training(&manager).result, 0, "lesson 0 is locked: warning");
    let sounds = manager.take_sounds();
    assert!(
        sounds
            .iter()
            .any(|(_, id, se)| *id == MISSION && se.id == 1)
    );
    assert!(
        sounds
            .iter()
            .any(|(_, id, se)| *id == TRAINING && se.id == 3)
    );
}

#[test]
fn a_held_down_repeats_in_both_lists() {
    let mut manager = open_both();
    // Repeat pulses with no new press (the repeat word only).
    for tick in 2..=4 {
        manager.set_save_load_pad(0, DOWN);
        manager.run(tick, 1.0, Some(WindowInput::Down), None);
        assert_eq!(cursor_sounds(&mut manager, MISSION), 1);
    }
    assert_eq!(mission(&manager).cursor, 3);
    assert_eq!(training(&manager).cursor, 3);
    // No pulse this Run: nothing moves.
    manager.run(5, 1.0, None, None);
    assert_eq!(mission(&manager).cursor, 3);
}

#[test]
fn a_queued_press_with_idle_words_still_goes_to_one_window() {
    let mut manager = open_both();
    manager.run(2, 1.0, Some(WindowInput::Down), None);
    assert_eq!(training(&manager).cursor, 1, "first window takes it");
    assert_eq!(mission(&manager).cursor, 0, "and consumes it");
    // Alone, the mission list still answers the queue.
    assert!(manager.send(3, TRAINING, message::STOP, None));
    manager.run(4, 1.0, Some(WindowInput::Down), None);
    assert_eq!(mission(&manager).cursor, 1);
    manager.run(5, 1.0, Some(WindowInput::Cancel), None);
    assert_eq!(mission(&manager).focus, MissionFocus::EndAsk);
}

#[test]
fn the_detail_reads_new_press_cross_only() {
    let mut window = MissionWindow::default();
    window.set_session(
        &[MissionRow {
            mission: 7,
            status: 1,
        }],
        7,
    );
    window.send(11);
    window.run(MODAL_TRANSITION, None);
    assert_eq!(window.focus, MissionFocus::CurrentDetail);
    // The 60-frame dwell runs out first.
    window.run_with_pad(61.0, None, (0, 0));
    // A held Cross pulse on the repeat word alone is not a new press.
    window.run_with_pad(1.0, None, (0, CROSS));
    assert_eq!(window.phase, MissionPhase::Active);
    // The semantic input the session derived is ignored once the words
    // speak: Down is not a Cross.
    window.run_with_pad(1.0, Some(WindowInput::Confirm), (DOWN, DOWN));
    assert_eq!(window.phase, MissionPhase::Active);
    window.run_with_pad(1.0, Some(WindowInput::Confirm), (CROSS, CROSS));
    assert_eq!(window.phase, MissionPhase::Exiting);
}

/// With ten rows or fewer the mission list's last cursor point's down link
/// is the first point (and the first's up
/// the last), so Up on the first row wraps to the last.
#[test]
fn up_on_the_first_of_five_rows_wraps_to_the_last() {
    let mut manager = open_both();
    manager.set_save_load_pad(crate::pad::UP, crate::pad::UP);
    manager.run(2, 1.0, Some(WindowInput::Up), None);
    assert_eq!(mission(&manager).cursor, 4);
    assert_eq!(cursor_sounds(&mut manager, MISSION), 1);
}

/// Deleted mid-entry, the focused window's exit plays on from where its entry
/// stood (the list's, else an ask's); a settled list exits from its end.
#[test]
fn deleted_windows_exit_from_where_their_entry_stood() {
    let rows: Vec<_> = (1..=3)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    let mut list = MissionWindow::default();
    list.set_session(&rows, 0);
    list.send(11);
    list.run(4.0, None);
    list.send(12);
    let snapshot = list.snapshot().expect("the exiting list");
    assert_eq!(
        (snapshot.phase, snapshot.clock(), snapshot.exit_entry()),
        (MissionPhase::Exiting, 0.0, 4.0)
    );

    let mut ask = MissionWindow::default();
    ask.set_session(&rows, 0);
    ask.send(11);
    ask.run(LIST_TRANSITION, None);
    ask.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(ask.focus, MissionFocus::TakeAsk);
    ask.run(3.0, None);
    ask.send(12);
    let snapshot = ask.snapshot().expect("the exiting ask");
    assert_eq!(
        (snapshot.focus, snapshot.exit_entry()),
        (MissionFocus::TakeAsk, 3.0)
    );

    let mut settled = MissionWindow::default();
    settled.set_session(&rows, 0);
    settled.send(11);
    settled.run(LIST_TRANSITION, None);
    settled.send(12);
    let snapshot = settled.snapshot().expect("the exiting list");
    assert_eq!(snapshot.exit_entry(), f32::MAX);
}

/// A declined ask was deleted on its own: a later delete of the windows leaves
/// its exit playing, and the windows end once it has played.
#[test]
fn a_declined_ask_keeps_its_exit_after_the_windows_are_deleted() {
    let rows: Vec<_> = (1..=3)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    let mut window = MissionWindow::default();
    window.set_session(&rows, 0);
    window.send(11);
    window.run(LIST_TRANSITION, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(MODAL_TRANSITION, None);
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(
        window.snapshot().and_then(|s| s.outgoing_focus),
        Some(MissionFocus::TakeAsk)
    );
    window.send(12);
    window.run(LIST_TRANSITION, None);
    let snapshot = window.snapshot().expect("the ask's exit still plays");
    assert_eq!(
        (snapshot.phase, snapshot.outgoing_clock()),
        (MissionPhase::Exiting, LIST_TRANSITION)
    );
    window.run(MODAL_TRANSITION - LIST_TRANSITION, None);
    assert_eq!(window.phase, MissionPhase::Finished);
}

/// Deleted mid-scroll, the list keeps its scrolled rows and pose for its exit.
#[test]
fn a_list_deleted_mid_scroll_keeps_the_scrolled_pose() {
    let rows: Vec<_> = (1..=12)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    let mut window = MissionWindow::default();
    window.set_session(&rows, 0);
    window.send(11);
    window.run(LIST_TRANSITION, None);
    for _ in 0..10 {
        window.run(1.0, Some(WindowInput::Down));
    }
    assert_eq!(window.snapshot().and_then(|s| s.scroll_from), Some(0));
    window.run(3.0, None);
    window.send(12);
    window.run(2.0, None);
    let snapshot = window.snapshot().expect("the exiting list");
    assert_eq!(
        (
            snapshot.phase,
            snapshot.scroll_from,
            snapshot.scroll_clock()
        ),
        (MissionPhase::Exiting, Some(0), 3.0)
    );
}

/// The detail's Cross deletes the detail only; the cursor waits for the
/// frame-out, which deletes it once.
#[test]
fn the_detail_cross_leaves_the_cursor_to_the_frame_out() {
    let mut window = MissionWindow::default();
    window.set_session(
        &[MissionRow {
            mission: 1,
            status: 2,
        }],
        1,
    );
    window.send(11);
    window.run_with_pad(MODAL_TRANSITION, None, (0, 0));
    assert_eq!(window.focus, MissionFocus::CurrentDetail);
    window.run_with_pad(61.0, None, (0, 0));
    window.run_with_pad(1.0, Some(WindowInput::Confirm), (0, 0));
    assert_eq!(window.phase, MissionPhase::Exiting);
    assert_eq!(window.cursor_calls.deletes, 0);
    window.send(12);
    window.send(12);
    assert_eq!(window.cursor_calls.deletes, 1);
}
