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
        window.run(TRANSITION_FRAMES, None, false);
        window.run(1.0, Some(WindowInput::Confirm), false);
        assert_eq!(window.phase, ItemGetPhase::Exiting);
        window.run(TRANSITION_FRAMES - 1.0, None, false);
        assert_eq!(
            window.result, 1,
            "acquisition is visible until exit settles"
        );
        window.run(1.0, None, false);
        assert_eq!(window.phase, ItemGetPhase::Finished);
        assert_eq!(window.result, -1, "script may now restore field control");
        assert!(window.snapshot().is_none());
    }
}

#[test]
fn held_cross_closes_the_card_once_it_settles() {
    let mut window = ItemGetWindow::default();
    window.set_parameter(Some(&WindowParam::ItemGet {
        abstraction: 1,
        item: 1000,
    }));
    let _ = window.take_grant();
    window.resolve_grant(true);
    window.send(11);
    window.run(1.0, None, true);
    assert_eq!(
        window.phase,
        ItemGetPhase::Entering,
        "not while it slides in"
    );
    window.run(TRANSITION_FRAMES, None, false);
    window.run(1.0, None, true);
    assert_eq!(window.phase, ItemGetPhase::Exiting);
}
