use super::*;

#[test]
fn acquired_item_and_currency_release_script_wait_after_exit() {
    for abstraction in [0, 1] {
        let mut window = ItemGetWindow::default();
        window.set_parameter(Some(&WindowParam::ItemGet {
            abstraction,
            item: 42,
        }));
        assert!(window.take_grant().is_some());
        assert!(window.take_grant().is_none(), "grant is consumed once");
        window.resolve_grant(true);
        assert_eq!(window.result, 1);
        window.send(11);
        window.run(TRANSITION_FRAMES, None);
        window.run(1.0, Some(WindowInput::Confirm));
        assert_eq!(window.phase, ItemGetPhase::Exiting);
        window.run(TRANSITION_FRAMES - 1.0, None);
        assert_eq!(
            window.result, 1,
            "acquisition is visible until exit settles"
        );
        window.run(1.0, None);
        assert_eq!(window.phase, ItemGetPhase::Finished);
        assert_eq!(window.result, -1, "script may now restore field control");
        assert!(window.snapshot().is_none());
    }
}

#[test]
fn refused_item_keeps_result_until_capacity_message_finishes() {
    let mut window = ItemGetWindow::default();
    window.resolve_grant(false);
    window.send(11);
    window.run(TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.phase, ItemGetPhase::FailureTalk);
    assert_eq!(window.result, 2);
    assert!(window.take_failure_talk());
    assert!(!window.take_failure_talk());
    window.failure_talk_finished();
    assert_eq!(window.phase, ItemGetPhase::Finished);
    assert_eq!(window.result, -1);
}
