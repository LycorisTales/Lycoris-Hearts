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

/// CItemGetCard::InitTextPos USA392630: `(float)(plate - row) / 2.0 + plate_x`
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
    // A caption narrower than the blank digits converts as unsigned
    // (392928..392950) and the halfword keeps cvt.w.s's saturation.
    let [_, number, _] = money_text_positions(-200, 400, 10, 96, 12, 16);
    assert_eq!(number, -1);
}
