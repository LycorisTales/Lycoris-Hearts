//! The mission list and the training list read the Run's pad words
//! themselves (CCampCursor::Run USA31EF3C/31EF4C) and consume nothing, so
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
    // CCampCursor::Run 31EF60..31EF78: Cross is in 0xFF0F, so neither
    // cursor moves and each OnPush takes the Cross.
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
    // Repeat pulses with no new press (Radi+0x54C only).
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
    // The 60-frame dwell (38F634..38F64C) runs out first.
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

/// CMissionSelectList::SetCursorPoints 38EC60..38EC84: with ten rows or
/// fewer the last point's down link is the first point (and the first's up
/// the last), so Up on the first row wraps to the last.
#[test]
fn up_on_the_first_of_five_rows_wraps_to_the_last() {
    let mut manager = open_both();
    manager.set_save_load_pad(crate::pad::UP, crate::pad::UP);
    manager.run(2, 1.0, Some(WindowInput::Up), None);
    assert_eq!(mission(&manager).cursor, 4);
    assert_eq!(cursor_sounds(&mut manager, MISSION), 1);
}
