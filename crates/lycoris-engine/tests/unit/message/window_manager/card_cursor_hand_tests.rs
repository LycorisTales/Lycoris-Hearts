//! A field window cursor's hand: the manager's deletions play the delete
//! PAF on it, queued behind anything of it still moving.
use super::*;
use crate::cursor_orbit::{CARD_CURSOR_DELETE_PAF, CARD_CURSOR_SETUP_PAF, CampCursor, CursorCalls};

fn duration(id: u16) -> Option<u16> {
    match id {
        CARD_CURSOR_SETUP_PAF => Some(1),
        CARD_CURSOR_DELETE_PAF => Some(11),
        _ => None,
    }
}

fn runs(cursor: &mut CampCursor, calls: CursorCalls, count: usize) {
    for _ in 0..count {
        run_card_cursor_calls(cursor, calls, 1.0, duration);
    }
}

fn made() -> CursorCalls {
    let mut calls = CursorCalls::default();
    calls.create();
    calls
}

#[test]
fn a_delete_starts_the_fade_at_once_and_keeps_the_cursor() {
    let mut calls = made();
    let mut cursor = CampCursor::default();
    cursor.run(Some((1, [100.0, 50.0])), 1.0);
    runs(&mut cursor, calls, 3);
    assert_eq!(cursor.position(), None, "a made cursor starts fresh");
    cursor.run(Some((1, [100.0, 50.0])), 1.0);
    assert!(!cursor.hand.deleted());
    calls.delete();
    runs(&mut cursor, calls, 1);
    assert_eq!(cursor.hand.fade(), Some((0, 0.0)));
    runs(&mut cursor, calls, 20);
    assert_eq!(cursor.hand.fade(), Some((0, 20.0)));
    assert_eq!(cursor.position(), Some([100.0, 50.0]));
}

#[test]
fn a_delete_while_the_setup_moves_waits_for_it() {
    let mut calls = made();
    calls.delete();
    let mut cursor = CampCursor::default();
    run_card_cursor_calls(&mut cursor, calls, 0.0, duration);
    assert!(cursor.hand.deleted());
    assert_eq!(cursor.hand.fade(), None);
    runs(&mut cursor, calls, 1);
    assert_eq!(cursor.hand.fade(), Some((0, 0.0)));
}

#[test]
fn a_second_delete_queues_behind_the_first_fade() {
    let mut calls = made();
    let mut cursor = CampCursor::default();
    runs(&mut cursor, calls, 2);
    calls.delete();
    runs(&mut cursor, calls, 5);
    calls.delete();
    runs(&mut cursor, calls, 1);
    assert_eq!(cursor.hand.fade(), Some((0, 5.0)));
    runs(&mut cursor, calls, 5);
    assert_eq!(cursor.hand.fade(), Some((0, 10.0)));
    runs(&mut cursor, calls, 1);
    assert_eq!(cursor.hand.fade(), Some((1, 0.0)));
}

#[test]
fn a_new_cursor_replaces_a_deleted_one() {
    let mut calls = made();
    let mut cursor = CampCursor::default();
    runs(&mut cursor, calls, 2);
    calls.delete();
    runs(&mut cursor, calls, 12);
    calls.create();
    runs(&mut cursor, calls, 1);
    assert!(!cursor.hand.deleted());
    assert_eq!(cursor.hand.fade(), None);
}

#[test]
fn no_cursor_has_nothing_to_delete() {
    let mut calls = CursorCalls::default();
    calls.delete();
    assert_eq!(calls, CursorCalls::default());
}

#[test]
fn exits_delete_the_cursor_once() {
    use super::super::training_window::{TrainingPhase, TrainingWindow};
    let mut training = TrainingWindow::default();
    assert!(training.send(11));
    assert_eq!(training.cursor_calls, made());
    training.phase = TrainingPhase::Active;
    assert!(training.send(12));
    assert_eq!(training.phase, TrainingPhase::Exiting);
    assert!(training.send(12));
    let calls = card_cursor_calls(&WindowProcessState::Training(training));
    assert_eq!((calls.made, calls.deletes), (1, 1));
}
