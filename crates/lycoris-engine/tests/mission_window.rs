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
    // CMissionManager::winRun 38F5BC publishes the list's answer in the
    // next Run.
    assert_eq!(window.result, 0);
    assert!(!window.accepting_input());
    window.run(1.0, None);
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
