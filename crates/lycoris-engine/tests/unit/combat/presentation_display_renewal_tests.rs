use super::*;

/// Every sprite placed and shown; `x0` moves the whole layout.
fn placed(count: usize, x0: i16, duration: u16, attribute: u16) -> Arc<Paf> {
    let primitives = (0..count)
        .map(|index| paf::Primitive {
            masked_word: 0x8000_0000,
            masked_word_written: true,
            attribute_mask: 0x8000_0000,
            position: Some([x0 + index as i16 * 12, 3]),
            size: Some([20, 32]),
            colours: Some([0x8080_8080; 4]),
            ..paf::Primitive::default()
        })
        .collect();
    let mut source = paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        primitives,
        scratch_records: 0,
    }
    .snapshot();
    source.duration = duration;
    source.attribute = attribute;
    Arc::new(source)
}

fn wide_bits(window: &BattlePafWindow) -> Vec<bool> {
    window
        .primitives()
        .iter()
        .map(|primitive| primitive.attribute(0) & paf::ATTRIBUTE_WIDE_SCALE != 0)
        .collect()
}

#[test]
fn hud_created_in_four_three_renews_to_the_sixteen_nine_creation() {
    let layout = placed(17, -578, 120, 0xC000);
    let alias = [-193, 0];
    let narrow = HeroHud::new_at_wide(layout.clone(), 1.0, [0; 2], false);
    let wide = HeroHud::new_at_wide(layout, 1.0, alias, true);
    let mut hud = narrow.clone();
    assert_eq!(wide_bits(&hud.window), [false; 17]);

    hud.window.renew_display(true, alias);
    assert_eq!(wide_bits(&hud.window), [true; 17]);
    assert_eq!(hud.window.offset(), alias);
    assert_eq!(hud.window.primitives()[0].position, Some([-578 - 193, 3]));
    assert_eq!(hud.window, wide.window);

    hud.window.renew_display(false, [0; 2]);
    assert_eq!(hud.window, narrow.window);
}

#[test]
fn fence_renewal_rebuilds_the_mode_member_at_the_live_clock() {
    let four_three = placed(4, -300, 120, 0xC000);
    let sixteen_nine = placed(4, -400, 120, 0xC000);
    let mut fence = ConversationFence::default();
    fence.request_in();
    fence.window = Some(BattlePafWindow::new(four_three, 1.0));
    fence.run(2.0);
    let mut expected = BattlePafWindow::new(sixteen_nine.clone(), 1.0);
    expected.run(2.0);
    fence.renew_window(Some(sixteen_nine));
    assert_eq!(fence.window, Some(expected));

    // A stopped creation handle has left the pool; renewal settles it.
    let stop = |x0| placed(4, x0, 2, 0);
    let mut window = BattlePafWindow::new(stop(-300), 1.0);
    window.run(5.0);
    window.run(5.0);
    assert!(window.idle());
    let mut expected = BattlePafWindow::new(stop(-400), 1.0);
    expected.run(5.0);
    expected.run(5.0);
    window.renew_layout(0x50, stop(-400), [0; 2], false);
    assert_eq!(window, expected);

    // FenceIn creates nothing from an absent member.
    fence.renew_window(None);
    assert!(fence.window.is_none());
}

#[test]
fn fence_renewal_keeps_a_running_exit_fade() {
    let alpha = |fence: &ConversationFence| {
        fence.window.as_ref().unwrap().primitives()[0]
            .colours
            .unwrap()[0]
            >> 24
    };
    let mut fence = ConversationFence::default();
    fence.request_in();
    fence.window = Some(BattlePafWindow::new(placed(4, -300, 120, 0xC000), 1.0));
    fence.request_out(10.0);
    fence.run(4.0);
    fence.run(4.0);
    assert!(alpha(&fence) < 0x80);
    fence.renew_window(Some(placed(4, -400, 120, 0xC000)));
    assert!(fence.remaining.is_some());
    assert!(alpha(&fence) < 0x80);
    assert_eq!(
        fence.window.as_ref().unwrap().primitives()[0].position,
        Some([-400, 3])
    );
}
