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

/// The item-get card's text positions: `(float)(plate - row) / 2.0 + plate_x`
/// truncated by cvt.w.s (an odd remainder drops its half), the name at the
/// unrounded start plus the caption; money moves the number object back by
/// its blank digits and puts the mark after the whole number object.
#[test]
fn init_text_pos_centres_with_ee_truncation() {
    // 384 - (87 + 100) = 197; 197 / 2 = 98.5; -192 + 98.5 = -93.5.
    assert_eq!(item_text_positions(-192, 384, 87, 100), [-93, -6]);
    // 400 - (80 + 40 + 16) = 264: x0 = -200 + 132 = -68; the number object
    // (96 wide, 40 shown) starts at -68 + 80 - 56 = -44; the mark at 52.
    assert_eq!(
        money_text_positions(-200, 400, 80, 96, 40, 16),
        [-68, -44, 52]
    );
    // A caption narrower than the blank digits converts as unsigned and the
    // halfword keeps cvt.w.s's saturation.
    let [_, number, _] = money_text_positions(-200, 400, 10, 96, 12, 16);
    assert_eq!(number, -1);
}

/// Deleted mid-entry, the card's exit plays on from where its entry stood; a
/// card closed by Cross exits from its settled end.
#[test]
fn a_deleted_card_exits_from_where_its_entry_stood() {
    let open = || {
        let mut window = ItemGetWindow::default();
        window.set_parameter(Some(&WindowParam::ItemGet {
            abstraction: 1,
            item: 10,
        }));
        let _ = window.take_grant();
        window.resolve_grant(true);
        window.send(11);
        window
    };
    let mut window = open();
    window.run(4.0, None, false);
    window.send(12);
    let snapshot = window.snapshot().expect("the exiting card");
    assert_eq!(
        (snapshot.phase, snapshot.clock(), snapshot.exit_entry()),
        (ItemGetPhase::Exiting, 0.0, 4.0)
    );
    let mut settled = open();
    settled.run(TRANSITION_FRAMES, None, false);
    settled.run(1.0, Some(WindowInput::Confirm), false);
    let snapshot = settled.snapshot().expect("the exiting card");
    assert_eq!(
        (snapshot.phase, snapshot.exit_entry()),
        (ItemGetPhase::Exiting, f32::MAX)
    );
}

fn opened_card(granted: bool) -> ItemGetWindow {
    let mut window = ItemGetWindow::default();
    window.set_parameter(Some(&WindowParam::ItemGet {
        abstraction: 1,
        item: 10,
    }));
    let _ = window.take_grant();
    window.resolve_grant(granted);
    window.send(11);
    window
}

/// A delete during the card's own exit plays the exit again from where it
/// stood; a delete once the window has finished does nothing.
#[test]
fn a_delete_during_the_exit_plays_it_again_from_its_pose() {
    let mut window = opened_card(true);
    window.run(TRANSITION_FRAMES, None, false);
    window.run(1.0, Some(WindowInput::Confirm), false);
    window.run(4.0, None, false);
    window.send(12);
    let snapshot = window.snapshot().expect("the exiting card");
    assert_eq!(
        (
            snapshot.clock(),
            snapshot.earlier_exits().collect::<Vec<_>>()
        ),
        (0.0, vec![4.0])
    );
    window.run(TRANSITION_FRAMES, None, false);
    assert_eq!(window.phase, ItemGetPhase::Finished);
    window.send(12);
    assert_eq!(window.phase, ItemGetPhase::Finished);
    assert!(window.snapshot().is_none());
}

/// A card deleted while it runs, or during its failure talk, ends with its
/// exit: no failure talk follows.
#[test]
fn a_deleted_card_ends_with_its_exit() {
    let mut entering = opened_card(false);
    entering.run(4.0, None, false);
    entering.send(12);
    entering.run(TRANSITION_FRAMES, None, false);
    assert_eq!(entering.phase, ItemGetPhase::Finished);
    assert!(!entering.take_failure_talk());

    let mut talking = opened_card(false);
    talking.run(TRANSITION_FRAMES, None, false);
    talking.run(1.0, Some(WindowInput::Confirm), false);
    talking.run(TRANSITION_FRAMES, None, false);
    assert_eq!(talking.phase, ItemGetPhase::FailureTalk);
    assert!(talking.take_failure_talk());
    talking.send(12);
    let snapshot = talking.snapshot().expect("the exit plays again");
    assert_eq!(snapshot.earlier_exits().collect::<Vec<_>>(), vec![f32::MAX]);
    talking.run(TRANSITION_FRAMES, None, false);
    assert_eq!(talking.phase, ItemGetPhase::Finished);
    assert!(!talking.take_failure_talk());
}

/// Deleted once opened but before it entered, the card leaves as it enters.
#[test]
fn a_card_deleted_before_it_enters_leaves_from_its_first_pose() {
    let mut window = ItemGetWindow::default();
    window.set_parameter(Some(&WindowParam::ItemGet {
        abstraction: 1,
        item: 10,
    }));
    window.send(11);
    window.send(12);
    assert_eq!(window.phase, ItemGetPhase::WaitingParameter);
    let _ = window.take_grant();
    window.resolve_grant(true);
    let snapshot = window.snapshot().expect("the exiting card");
    assert_eq!(
        (snapshot.phase, snapshot.exit_entry()),
        (ItemGetPhase::Exiting, 0.0)
    );
}
