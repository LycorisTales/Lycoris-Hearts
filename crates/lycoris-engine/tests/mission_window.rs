//! Mission1 native selection, explicit frame-out and current-detail completion.
use lycoris_engine::message::{
    WindowInput,
    mission_window::{
        LIST_TRANSITION, MODAL_TRANSITION, MissionFocus, MissionPhase, MissionRow, MissionWindow,
    },
};

fn list() -> MissionWindow {
    let mut window = MissionWindow::default();
    window.set_session(
        &[MissionRow {
            mission: 7,
            status: 1,
        }],
        0,
    );
    window.send(11);
    window.run(LIST_TRANSITION, None);
    assert_eq!(window.phase, MissionPhase::Active);
    assert_eq!(window.result, 0);
    window
}

#[test]
fn mission_selection_waits_for_explicit_close_then_publishes_minus_one() {
    let mut window = list();
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, MissionFocus::TakeAsk);
    window.run(MODAL_TRANSITION, Some(WindowInput::Confirm));
    assert_eq!(window.take_mission_change(), Some(7));
    assert_eq!(window.take_mission_change(), None);
    assert_eq!(window.result, 1);
    assert!(!window.accepting_input());

    window.run(120.0, Some(WindowInput::Confirm));
    assert_eq!(window.result, 1);
    assert!(window.snapshot().is_some());
    window.send(12);
    window.run(MODAL_TRANSITION - 1.0, None);
    assert_eq!(window.result, 1);
    window.send(12);
    window.run(1.0, None);
    assert_eq!(window.phase, MissionPhase::Finished);
    assert_eq!(window.result, -1);
    assert!(window.snapshot().is_none());
    window.send(12);
    assert_eq!(window.phase, MissionPhase::Finished);
    assert_eq!(window.result, -1);
}

#[test]
fn mission_cancel_has_the_same_script_owned_close_handshake() {
    let mut window = list();
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(window.focus, MissionFocus::EndAsk);
    window.run(MODAL_TRANSITION, Some(WindowInput::Confirm));
    assert_eq!(window.result, 2);
    assert_eq!(window.take_mission_change(), None);
    window.send(12);
    window.run(MODAL_TRANSITION, None);
    assert_eq!(window.result, -1);
}

#[test]
fn current_mission_detail_finishes_without_a_selection_result_and_can_reopen() {
    let mut window = list();
    assert_eq!(window.take_sounds(), vec![15]);
    window.send(11);
    assert_eq!(window.phase, MissionPhase::Active);
    assert!(window.take_sounds().is_empty());
    window.send(12);
    window.run(LIST_TRANSITION, None);
    assert_eq!(window.result, -1);
    window.set_session(&[], 7);
    window.send(11);
    assert_eq!(window.focus, MissionFocus::CurrentDetail);
    assert_eq!(window.current_mission, 7);
    assert_eq!(window.result, 0);
    window.run(MODAL_TRANSITION, None);
    window.run(60.0, Some(WindowInput::Confirm));
    assert_eq!(
        window.phase,
        MissionPhase::Active,
        "native dwell tests strictly less than zero"
    );
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.phase, MissionPhase::Exiting);
    assert_eq!(
        window.result, 0,
        "native detail does not return accepted-list result1"
    );
    window.run(MODAL_TRANSITION, None);
    assert_eq!(window.result, -1);
    assert_eq!(window.take_mission_change(), None);
}
