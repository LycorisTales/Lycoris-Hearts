use super::*;

#[test]
fn shop_square_opens_source_detail_and_dismissal_preserves_the_sale_row() {
    for subtype in [8, 9] {
        for (pressed, input, expected_sound) in [
            (
                CROSS,
                Some(WindowInput::Confirm),
                Some(ItemSelectSound::Decide),
            ),
            (
                CIRCLE,
                Some(WindowInput::Cancel),
                Some(ItemSelectSound::Decide),
            ),
            (crate::pad::DOWN, Some(WindowInput::Down), None),
            (SQUARE, None, Some(ItemSelectSound::Decide)),
        ] {
            let mut window = ItemSelectWindow::default();
            window.set_parameter(Some(&WindowParam::ItemSelect {
                character_a: 264,
                character_b: 1,
                field_08: subtype,
                field_09: 0,
            }));
            let mut disabled = row(42, 4);
            disabled.enabled = false;
            window.set_session(&[row(41, 1), disabled], 1000);
            window.send(11);
            assert!(
                !window.run_with_pad(9., None, SQUARE),
                "entry press is not admitted"
            );
            window.cursor = 1;
            assert!(window.run_with_pad(1., None, SQUARE));
            assert_eq!(
                window.publish().detail.unwrap().item,
                42,
                "disabled rows have details"
            );
            assert_eq!(window.take_sounds(), [ItemSelectSound::Decide]);
            window.run_with_pad(9., None, 0);
            assert!(window.run_with_pad(1., None, crate::pad::R3));
            assert!(
                window.detail.is_some(),
                "R3 alone does not dismiss natively"
            );
            assert!(window.run_with_pad(1., input, pressed));
            assert_eq!(window.detail, None);
            assert_eq!(window.detail_exit.unwrap().item, 42);
            assert_eq!(
                window.take_sounds(),
                expected_sound.into_iter().collect::<Vec<_>>()
            );
            assert_eq!(
                (window.cursor, window.first, window.focus, window.quantity),
                (1, 0, ItemSelectFocus::List, 1)
            );
            assert_eq!(window.phase, ItemSelectPhase::Active);
            assert_eq!(
                window.take_action(),
                None,
                "close press cannot buy, sell or equip"
            );
            window.run_with_pad(9., None, 0);
            assert_eq!(
                window.detail_exit, None,
                "source PAF8 completes in nine Runs"
            );
        }
    }
}

#[test]
fn shop_detail_respects_confirm_priority_and_non_shop_square() {
    for subtype in [7, 8] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 4)], 1000);
        window.send(11);
        window.run(11., None);
        window.run_with_pad(1., None, SQUARE);
        assert_eq!(window.detail.is_some(), subtype == 8);
        if subtype == 8 {
            window.run_with_pad(1., None, SQUARE);
            window.take_sounds();
        }
        window.run_with_pad(1., Some(WindowInput::Confirm), CROSS | SQUARE);
        assert_eq!(window.detail, None);
        assert_eq!(
            window.focus,
            if subtype == 8 {
                ItemSelectFocus::Quantity
            } else {
                ItemSelectFocus::Confirm
            }
        );
    }
}

#[test]
fn non_shop_confirmation_retains_parent_and_present_waits_for_caller() {
    for subtype in [0, 2, 7] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 4)], 0);
        window.send(11);
        window.run(11., None);
        window.run(1., Some(WindowInput::Confirm));
        assert_eq!(window.focus, ItemSelectFocus::Confirm);
        assert_eq!(window.take_action(), None);
        window.run(1., Some(WindowInput::Cancel));
        assert!(!window.accepting_input());
        window.run(1., None);
        assert_eq!(window.focus, ItemSelectFocus::List);
        assert_eq!(window.take_action(), None);
        window.run(1., Some(WindowInput::Confirm));
        window.run(1., Some(WindowInput::Confirm));
        assert_eq!(window.take_action(), None, "child has only released");
        window.run(1., Some(WindowInput::Confirm));
        if subtype == 7 {
            assert_eq!(
                window.take_action(),
                Some(ItemSelectAction::Gift {
                    from: 1,
                    to: 48,
                    item: 42,
                    source_slot: 0,
                })
            );
            assert_eq!(window.result, 0, "manager precedes list Work");
            window.run(1., Some(WindowInput::Confirm));
            assert_eq!((window.phase, window.result), (ItemSelectPhase::Decided, 1));
            assert_eq!(window.committed_item, Some(42));
            assert_eq!(window.take_action(), None);
            window.send(12);
            assert_eq!(window.result, 1);
            window.run(11., None);
            assert_eq!(window.result, -1);
        } else {
            assert!(matches!(
                window.take_action(),
                Some(ItemSelectAction::Transfer { item: 42, .. })
            ));
            assert_eq!(window.phase, ItemSelectPhase::Active);
        }
    }
}

#[test]
fn present_leave_question_can_resume_or_publish_cancel_without_a_gift() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 1,
        character_b: 48,
        field_08: 7,
        field_09: 0,
    }));
    window.set_session(&[row(42, 4)], 0);
    window.send(11);
    window.run(11., None);
    window.run(1., Some(WindowInput::Cancel));
    assert_eq!(window.focus, ItemSelectFocus::Leave);
    window.run(1., Some(WindowInput::Confirm)); // first point resumes
    window.run(1., None);
    assert_eq!(window.focus, ItemSelectFocus::List);
    assert_eq!(window.result, 0);
    window.run(1., Some(WindowInput::Cancel));
    window.run(1., Some(WindowInput::Cancel)); // Circle answers point0
    window.run(1., None);
    assert_eq!((window.phase, window.result), (ItemSelectPhase::Decided, 2));
    assert_eq!(window.take_action(), None);
    assert_eq!(window.committed_item, None);
    window.send(12);
    assert_eq!(window.result, 2);
}

fn row(item: u16, kind: u8) -> ItemSelectRow {
    ItemSelectRow {
        item,
        count: 3,
        maximum_quantity: 3,
        source_slot: 0,
        kind,
        price: 25,
        owned: 0,
        owned_marker: false,
        enabled: true,
    }
}

#[test]
fn shop_money_roll_survives_row_refresh_and_emits_native_count_sound() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[], 1000);
    window.send(11);
    window.run(9.0, None);
    window.set_session(&[], 900);
    assert_eq!(window.publish().money_shown, 1000);
    window.run(1.0, None);
    window.run(1.0, None);
    assert_eq!(window.publish().money_shown, 990);
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::MoneyDown]);
    window.set_session(&[], 900);
    window.run(1.0, None);
    window.run(1.0, None);
    assert_eq!(window.publish().money_shown, 980);
    window.take_sounds();
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.publish().money_shown, 900);
    assert!(!window.take_sounds().contains(&ItemSelectSound::MoneyDown));
    window.set_session(&[], 1000);
    window.run(1.0, None);
    window.run(1.0, None);
    assert_eq!(window.publish().money_shown, 910);
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::MoneyUp]);
}

#[test]
fn all_native_subtypes_select_their_manager_family() {
    assert_eq!(ItemSelectKind::from_subtype(0), ItemSelectKind::Bookshelf);
    assert_eq!(ItemSelectKind::from_subtype(2), ItemSelectKind::Library);
    assert_eq!(ItemSelectKind::from_subtype(6), ItemSelectKind::Gramophone);
    assert_eq!(ItemSelectKind::from_subtype(7), ItemSelectKind::Present);
    assert_eq!(ItemSelectKind::from_subtype(8), ItemSelectKind::Shop);
    assert_eq!(ItemSelectKind::from_subtype(10), ItemSelectKind::Invalid);
}

#[test]
fn gramophone_confirms_stop_and_play_before_acting() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 260,
        character_b: 1,
        field_08: 6,
        field_09: 0,
    }));
    window.set_session(&[row(42, 5)], 0);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, ItemSelectFocus::Confirm);
    assert_eq!(window.take_action(), None);
    window.run(1.0, Some(WindowInput::Cancel));
    window.run(1.0, None); // list Work consumes the released child
    assert_eq!(window.focus, ItemSelectFocus::List);
    assert_eq!(window.take_action(), None);

    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, None);
    assert_eq!(
        window.take_action(),
        Some(ItemSelectAction::PlayRecord { item: None })
    );
    window.run(1.0, Some(WindowInput::Down));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Down));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, None);
    assert_eq!(
        window.take_action(),
        None,
        "No must leave playback unchanged"
    );
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, None);
    assert_eq!(
        window.take_action(),
        Some(ItemSelectAction::PlayRecord { item: Some(42) })
    );
}

#[test]
fn gramophone_insert_and_remove_confirm_before_transfer() {
    for subtype in [4, 5] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 23,
            character_b: 41,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 5)], 0);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.run(1.0, Some(WindowInput::Confirm));
        assert_eq!(window.focus, ItemSelectFocus::Confirm);
        assert_eq!(window.take_action(), None);
        window.run(1.0, Some(WindowInput::Confirm));
        window.run(1.0, None);
        assert_eq!(
            window.take_action(),
            Some(ItemSelectAction::Transfer {
                from: 23,
                to: 41,
                item: 42,
                count: 1,
                source_slot: 0,
            })
        );
    }
}

#[test]
fn shop_modal_exit_retains_values_until_longest_native_animation_finishes() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[row(11, 3)], 100);
    window.send(11);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Up));
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.outgoing_focus, None, "count stays under confirm");
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(window.outgoing_focus, Some(ItemSelectFocus::Confirm));
    assert!(!window.outgoing_values.unwrap().closing_quantity);
    assert_eq!(window.publish().focus_clock(), f32::MAX);
    window.run(9.0, None);
    assert_eq!(window.outgoing_focus, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    let values = window.outgoing_values.unwrap();
    assert_eq!(
        (values.quantity, values.unit_price, values.money),
        (2, 25, 100)
    );
    assert!(values.closing_quantity);
    window.set_session(&[], 50);
    assert_eq!(window.outgoing_values, Some(values));
    window.run(9.0, None);
    assert!(
        window.outgoing_focus.is_some(),
        "count116 outlives confirm98"
    );
    window.run(2.0, None);
    assert_eq!(window.outgoing_focus, None);
    assert_eq!(window.outgoing_values, None);
}

#[test]
fn shop_uses_quantity_and_yes_confirmation_before_transaction() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[row(11, 2)], 100);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Up));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(
        window.take_action(),
        Some(ItemSelectAction::Shop {
            buyer: 1,
            seller: 264,
            player: 1,
            buying: true,
            item: 11,
            count: 2,
            unit_price: 25,
            source_slot: 0,
        })
    );
}
#[test]
fn bought_equipment_offers_native_equip_choice() {
    for (player, kind, offered) in [(1, 1, true), (23, 1, false), (23, 2, true), (1, 3, false)] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: player,
            field_08: 8,
            field_09: 0,
        }));
        window.set_session(&[row(11, kind)], 100);
        window.send(11);
        window.run(SHOP_TRANSITION_FRAMES, None);
        window.run(1.0, Some(WindowInput::Confirm));
        window.run(1.0, Some(WindowInput::Confirm));
        window.run(1.0, Some(WindowInput::Confirm));
        assert_eq!(window.focus == ItemSelectFocus::Equip, offered);
        assert!(matches!(
            window.take_action(),
            Some(ItemSelectAction::Shop { .. })
        ));
        if offered {
            window.run(1.0, Some(WindowInput::Confirm));
            assert_eq!(
                window.take_action(),
                Some(ItemSelectAction::Equip { player, item: 11 })
            );
            assert_eq!(window.focus, ItemSelectFocus::List);
            assert!(window.equipment_pending);
            assert!(!window.accepting_input());
            window.run(1.0, Some(WindowInput::Cancel));
            assert_eq!(window.phase, ItemSelectPhase::Active);
            window.equipment_pending = false;
            assert!(window.accepting_input());
            assert_eq!(window.outgoing_focus, Some(ItemSelectFocus::Equip));
            assert!(
                !window.outgoing_values.unwrap().closing_quantity,
                "Equip frame-out must not resurrect count/subtotal"
            );
            window.run(7.0, None);
            assert_eq!(window.outgoing_focus, Some(ItemSelectFocus::Equip));
            window.run(1.0, None);
            assert_eq!(
                window.outgoing_focus, None,
                "native frame-out414 lasts nine runs"
            );
        }
    }
}

#[test]
fn odd_transfer_and_sell_subtypes_keep_parameter_a_as_source() {
    for subtype in [1, 3, 5, 7, 9] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 23,
            character_b: 41,
            field_08: subtype,
            field_09: 0,
        }));
        let kind = if subtype == 5 { 5 } else { 4 };
        window.set_session(&[row(11, kind)], 100);
        window.send(11);
        window.run(11.0, None);
        window.run(1.0, Some(WindowInput::Confirm));
        if subtype == 9 {
            window.run(1.0, Some(WindowInput::Confirm));
            window.run(1.0, Some(WindowInput::Confirm));
            assert!(matches!(
                window.take_action(),
                Some(ItemSelectAction::Shop {
                    buyer: 41,
                    seller: 23,
                    player: 23,
                    buying: false,
                    ..
                })
            ));
        } else {
            window.run(1.0, Some(WindowInput::Confirm));
            window.run(1.0, None);
            let action = window.take_action();
            if subtype == 7 {
                assert!(matches!(
                    action,
                    Some(ItemSelectAction::Gift {
                        from: 23,
                        to: 41,
                        ..
                    })
                ));
            } else {
                assert!(matches!(
                    action,
                    Some(ItemSelectAction::Transfer {
                        from: 23,
                        to: 41,
                        ..
                    })
                ));
            }
        }
    }
}

#[test]
fn buy_quantity_wraps_at_native_purchase_limit_instead_of_catalog_stack() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let mut catalog = row(11, 3);
    catalog.count = 1;
    catalog.maximum_quantity = 9;
    window.set_session(&[catalog], 225);
    window.send(11);
    window.run(11.0, None);
    window.run(1.0, Some(WindowInput::Confirm));
    // USA31AF40: a push waits for the previous seven-frame count PAF.
    for _ in 0..12 {
        window.run(COUNT_ANIM_FRAMES, Some(WindowInput::Up));
    }
    assert_eq!(window.quantity, 4);
    assert_eq!(
        window.take_sounds(),
        std::iter::once(ItemSelectSound::Decide)
            .chain(std::iter::repeat(ItemSelectSound::Cursor).take(12))
            .collect::<Vec<_>>()
    );
}

#[test]
fn disabled_row_uses_the_native_warning_callback() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 23,
        character_b: 41,
        field_08: 7,
        field_09: 0,
    }));
    let mut disabled = row(11, 2);
    disabled.enabled = false;
    window.set_session(&[disabled], 0);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Warning]);
    assert_eq!(window.take_action(), None);
}

#[test]
fn shop_shoulders_page_the_list_keeping_the_row_then_wrap() {
    let shop = |count: u16| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: 8,
            field_09: 0,
        }));
        let rows: Vec<_> = (0..count).map(|item| row(100 + item, 2)).collect();
        window.set_session(&rows, 100_000);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window
    };
    let mut window = shop(20);
    window.cursor = 2;
    let mut page = |window: &mut ItemSelectWindow, next: bool| {
        let input = if next {
            WindowInput::NextTab
        } else {
            WindowInput::PreviousTab
        };
        window.run(1.0, Some(input));
        (window.first, window.cursor)
    };
    assert_eq!(page(&mut window, true), (8, 10), "a page keeps the row");
    assert_eq!(page(&mut window, true), (12, 14), "the end page is clamped");
    assert_eq!(
        page(&mut window, true),
        (12, 19),
        "then the cursor reaches the end"
    );
    assert_eq!(page(&mut window, true), (0, 0), "then a press wraps");
    assert_eq!(window.take_sounds().len(), 4);
    assert_eq!(
        page(&mut window, false),
        (12, 19),
        "previous wraps from the top"
    );
    assert_eq!(page(&mut window, false), (4, 11));

    let mut short = shop(3);
    assert_eq!(page(&mut short, true), (0, 2));
    assert_eq!(page(&mut short, true), (0, 0));
    assert_eq!(page(&mut short, false), (0, 2));
    assert_eq!(short.focus, ItemSelectFocus::List);
}

#[test]
fn shop_list_repeats_held_shoulders_and_runs_cross_before_the_page() {
    use crate::pad::R2;
    let shop = |subtype: u8, count: u16, enabled: bool| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: subtype,
            field_09: 0,
        }));
        let rows: Vec<_> = (0..count)
            .map(|item| ItemSelectRow {
                enabled,
                ..row(100 + item, 2)
            })
            .collect();
        window.set_session(&rows, 100_000);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.take_sounds();
        window.cursor = 2;
        window
    };
    let page = |window: &mut ItemSelectWindow, input, pad: (u16, u16)| {
        window.run_with_pads(1.0, input, pad.0, pad.1);
        (window.first, window.cursor)
    };
    // Twenty rows bind the ICampScroll (USA2F9118): a held R2 repeats.
    let mut window = shop(8, 20, true);
    assert_eq!(page(&mut window, None, (R2, R2)), (8, 10));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 14));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19), "no held wrap");
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Cursor; 3]);
    // Three rows fit: only OnPush's fresh press pages (2F8D08).
    let mut short = shop(8, 3, true);
    assert_eq!(page(&mut short, None, (0, R2)), (0, 2));
    assert_eq!(page(&mut short, None, (R2, R2)), (0, 0));
    // Same-Run Cross + R2. Cross 2F8710 is tested first: an accepted row
    // opens the count child (no page) ...
    let both = (CROSS | R2, CROSS | R2);
    let mut accept = shop(8, 20, true);
    assert_eq!(page(&mut accept, Some(WindowInput::Confirm), both), (0, 2));
    assert_eq!(accept.focus, ItemSelectFocus::Quantity);
    // ... a sale row's plain warning keeps a bound list paging ...
    let mut sale = shop(9, 20, false);
    assert_eq!(page(&mut sale, Some(WindowInput::Confirm), both), (8, 10));
    assert_eq!(
        sale.take_sounds(),
        vec![ItemSelectSound::Warning, ItemSelectSound::Cursor]
    );
    // ... while IsCanReceive's warning window holds the cursor (+470).
    let mut refused = shop(8, 20, false);
    assert_eq!(page(&mut refused, Some(WindowInput::Confirm), both), (0, 2));
    // A fitting list returns after any Cross.
    let mut short_sale = shop(9, 3, false);
    assert_eq!(
        page(&mut short_sale, Some(WindowInput::Confirm), both),
        (0, 2)
    );
    // Square 2F8B48 opens the detail and holds the cursor: no page that Run
    // nor while it stays open.
    let mut detail = shop(8, 20, true);
    assert_eq!(page(&mut detail, None, (SQUARE | R2, SQUARE | R2)), (0, 2));
    assert!(detail.detail.is_some());
    assert_eq!(page(&mut detail, None, (0, R2)), (0, 2));
}

#[test]
fn long_present_list_pages_on_shoulders() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 23,
        character_b: 41,
        field_08: 7,
        field_09: 0,
    }));
    let rows: Vec<_> = (0..12).map(|item| row(100 + item, 2)).collect();
    window.set_session(&rows, 0);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.take_sounds();
    window.cursor = 1;
    // Past eight rows CCampCursor pages through the ICampScroll (USA31F238).
    window.run(1.0, Some(WindowInput::NextTab));
    assert_eq!((window.first, window.cursor), (4, 5));
    window.run(1.0, Some(WindowInput::NextTab));
    assert_eq!((window.first, window.cursor), (4, 11));
    window.run(1.0, Some(WindowInput::PreviousTab));
    assert_eq!((window.first, window.cursor), (0, 7));
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Cursor; 3]);
}

#[test]
fn shop_count_tens_digit_steps_by_ten_clamps_and_wraps_on_fresh_press() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let mut catalog = row(11, 3);
    catalog.maximum_quantity = 25;
    window.set_session(&[catalog], 100_000);
    window.send(11);
    window.run(11.0, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.take_sounds();
    let frames = COUNT_ANIM_FRAMES;
    window.run_with_pad(frames, None, crate::pad::LEFT);
    assert!(window.quantity_tens);
    assert_eq!(window.count_paf, COUNT_LEFT_PAF);
    window.run(frames, Some(WindowInput::Up));
    assert_eq!((window.quantity, window.count_paf), (11, COUNT_UP_PAF));
    window.run(1.0, Some(WindowInput::Up));
    assert_eq!(window.quantity, 11, "no push while the count PAF moves");
    window.run(frames, Some(WindowInput::Up));
    assert_eq!(window.quantity, 21);
    window.run(frames, Some(WindowInput::Up));
    assert_eq!(window.quantity, 25, "an overshoot clamps to the maximum");
    window.run_with_pad(frames, Some(WindowInput::Up), 0);
    assert_eq!(window.quantity, 25, "a repeat stops at the maximum");
    window.run(frames, Some(WindowInput::Up));
    assert_eq!(window.quantity, 1, "a fresh press wraps");
    window.run(frames, Some(WindowInput::Down));
    assert_eq!(window.quantity, 25, "a fresh press wraps from 1");
    window.run(frames, Some(WindowInput::Down));
    assert_eq!(window.quantity, 15);
    window.run_with_pad(frames, None, crate::pad::RIGHT);
    assert!(!window.quantity_tens);
    assert_eq!(window.count_paf, COUNT_RIGHT_PAF);
    window.run(frames, Some(WindowInput::Down));
    assert_eq!(window.quantity, 14);
    assert_eq!(window.publish().quantity_tens, false);
    assert!(
        window
            .take_sounds()
            .iter()
            .all(|sound| *sound == ItemSelectSound::Cursor)
    );
}
