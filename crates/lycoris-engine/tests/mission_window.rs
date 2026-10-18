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
fn long_mission_list_pages_on_shoulders() {
    let rows: Vec<_> = (1..=15)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    let mut window = MissionWindow::default();
    window.set_session(&rows, 0);
    window.send(11);
    window.run(LIST_TRANSITION, None);
    window.take_sounds();
    // Past ten rows, CCampCursor's ICampScroll pages (USA31F238, 31D0B0).
    let mut page = |input| {
        window.run(1.0, Some(input));
        (window.first, window.cursor)
    };
    assert_eq!(page(WindowInput::NextTab), (5, 5));
    assert_eq!(page(WindowInput::NextTab), (5, 14));
    assert_eq!(page(WindowInput::NextTab), (0, 0));
    assert_eq!(page(WindowInput::PreviousTab), (5, 14));
    assert_eq!(window.take_sounds(), vec![0; 4]);
}

#[test]
fn held_shoulders_repeat_on_a_long_list_and_cross_comes_first() {
    use lycoris_engine::pad::{CROSS, R2};
    let open = |count: u8, status: u8| {
        let rows: Vec<_> = (1..=count)
            .map(|mission| MissionRow { mission, status })
            .collect();
        let mut window = MissionWindow::default();
        window.set_session(&rows, 0);
        window.send(11);
        window.run(LIST_TRANSITION, None);
        window.take_sounds();
        window
    };
    // Fifteen rows bind the ICampScroll (USA38EC50): the repeat word pages.
    let mut long = open(15, 1);
    window_page(&mut long, (R2, R2), (5, 5));
    window_page(&mut long, (0, R2), (5, 14));
    window_page(&mut long, (0, R2), (5, 14));
    window_page(&mut long, (R2, R2), (0, 0));
    assert_eq!(long.take_sounds(), vec![0; 3]);
    // A fitting list pages only on OnPush's fresh press (38EAF8).
    let mut short = open(6, 1);
    window_page(&mut short, (0, R2), (0, 0));
    window_page(&mut short, (R2, R2), (0, 5));
    // Same-Run Cross: an accepted row opens the ask (no page) ...
    let mut accept = open(15, 1);
    accept.run_with_pad(1.0, Some(WindowInput::Confirm), (CROSS | R2, CROSS | R2));
    assert_eq!((accept.first, accept.cursor), (0, 0));
    assert_eq!(accept.focus, MissionFocus::TakeAsk);
    // ... a warning one keeps a bound list paging, a fitting list does not.
    let mut warn = open(15, 2);
    warn.run_with_pad(1.0, Some(WindowInput::Confirm), (CROSS | R2, CROSS | R2));
    assert_eq!((warn.first, warn.cursor), (5, 5));
    assert_eq!(warn.take_sounds(), vec![3, 0]);
    let mut warn = open(6, 2);
    warn.run_with_pad(1.0, Some(WindowInput::Confirm), (CROSS | R2, CROSS | R2));
    assert_eq!((warn.first, warn.cursor), (0, 0));
    assert_eq!(warn.take_sounds(), vec![3]);
}

fn window_page(window: &mut MissionWindow, pad: (u16, u16), expected: (usize, usize)) {
    window.run_with_pad(1.0, None, pad);
    assert_eq!((window.first, window.cursor), expected, "pad {pad:?}");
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
