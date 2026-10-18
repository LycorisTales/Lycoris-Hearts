use super::*;

#[test]
fn delivered_pad_survives_generic_windows_until_the_next_run_and_restores() {
    let mut manager = WindowRuntime::default();
    manager.set_save_load_pad(crate::pad::CROSS, crate::pad::DOWN);
    manager.run(1, 1.0, None, None);
    assert_eq!(
        manager.current_save_load_pad(),
        (crate::pad::CROSS, crate::pad::DOWN)
    );
    assert_eq!(
        manager.save_load_pad,
        (0, 0),
        "generic input remains single-use"
    );
    let saved = manager.clone();
    let mut delivered = Vec::new();
    manager.fold_pad_digest(|word| delivered.push(word));
    manager.run(2, 1.0, None, None);
    assert_eq!(manager.current_save_load_pad(), (0, 0));
    let mut next = Vec::new();
    manager.fold_pad_digest(|word| next.push(word));
    assert_ne!(delivered, next);
    manager = saved;
    assert_eq!(
        manager.current_save_load_pad(),
        (crate::pad::CROSS, crate::pad::DOWN)
    );
    let mut restored = Vec::new();
    manager.fold_pad_digest(|word| restored.push(word));
    assert_eq!(restored, delivered);
}

#[test]
fn shop_raw_square_is_consumed_once_and_restores_the_same_list_row() {
    let mut manager = field_manager();
    assert!(manager.send(0, 7, message::START, None));
    assert!(manager.send(
        0,
        7,
        message::SET_PARAMETER,
        Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: 8,
            field_09: 0,
        })
    ));
    manager.set_item_select_rows(
        &[item_select_window::ItemSelectRow {
            item: 42,
            count: 1,
            maximum_quantity: 1,
            source_slot: 0,
            kind: 4,
            price: 100,
            owned: 0,
            owned_marker: false,
            enabled: true,
        }],
        1000,
    );
    assert!(manager.send(0, 7, message::OPEN, None));
    manager.run(1, 9., None, None);
    manager.set_save_load_pad(crate::pad::SQUARE, 0);
    manager.run(2, 1., None, None);
    let opened = manager.take_sounds();
    assert_eq!(
        manager.publish().item_select.unwrap().detail.unwrap().item,
        42
    );
    assert_eq!(opened.iter().filter(|sound| sound.2.id == 1).count(), 1);
    manager.run(3, 1., None, None);
    assert!(
        manager.publish().item_select.unwrap().detail.is_some(),
        "raw pad is not replayed"
    );
    manager.set_save_load_pad(crate::pad::CROSS, 0);
    manager.run(4, 1., Some(WindowInput::Confirm), None);
    let state = manager.publish().item_select.unwrap();
    assert_eq!(
        (state.cursor, state.focus),
        (0, item_select_window::ItemSelectFocus::List)
    );
    assert!(state.detail.is_none());
    assert!(state.detail_exit.is_some());
    assert_eq!(manager.take_item_select_action(), None);
}

#[test]
fn item_select_uses_list_shoulders_and_publishes_distinct_return_words() {
    let mut manager = field_manager();
    assert!(manager.send(0, 7, message::START, None));
    let param = WindowParam::ItemSelect {
        character_a: 1,
        character_b: 48,
        field_08: 7,
        field_09: 0,
    };
    assert!(manager.send(1, 7, message::SET_PARAMETER, Some(&param)));
    // L2/R2 page from the raw words; no shoulder replaces a same-Run Cross.
    assert_eq!(manager.shoulder_input(0x0100), None);
    assert_eq!(manager.shoulder_input(0x0800), None);
    let WindowProcessState::ItemSelect(window) = &mut manager.processes[0].state else {
        panic!("Window7")
    };
    window.committed_item = Some(42);
    window.result = 1;
    assert!(manager.send(2, 7, 1000, None));
    assert_eq!(manager.result, 42);
    assert!(manager.send(3, 7, 1001, None));
    assert_eq!(manager.result, -1);
    assert!(manager.send(4, 7, 5, None));
    assert_eq!(manager.result, 1);
}

#[test]
fn native_list_shoulders_do_not_replace_party_sort_buttons() {
    for id in [1, 17] {
        let mut manager = field_manager();
        assert!(manager.send(0, id, message::START, None));
        assert_eq!(manager.shoulder_input(0x0400 | 0x0800), None);
        // The lists page L2/R2 from the raw words instead.
        assert_eq!(manager.shoulder_input(0x0100), None);
        assert_eq!(manager.shoulder_input(0x0200), None);
        assert_eq!(manager.shoulder_input(0), None);
        assert!(manager.send(1, id, message::STOP, None));
        assert_eq!(manager.shoulder_input(0x0100 | 0x0200), None);
        assert_eq!(
            manager.shoulder_input(0x0400),
            Some(WindowInput::PreviousTab)
        );
        assert_eq!(manager.shoulder_input(0x0800), Some(WindowInput::NextTab));
    }
}

#[test]
fn camp_load_parameter_reaches_live_field_window19() -> std::io::Result<()> {
    use super::super::save_load_window::{Mode, SlotKind};
    let mut manager = field_manager();
    assert!(manager.send(0, 19, message::START, None));
    assert_eq!(
        manager.save_load_snapshot().unwrap().model.mode(),
        Mode::Save
    );
    assert!(manager.send(
        0,
        19,
        message::SET_PARAMETER,
        Some(&WindowParam::MemoryCard { load: true })
    ));
    let request = manager.save_load_request().unwrap();
    assert_eq!(request.kind, SaveLoadHostRequestKind::ReadCatalog);
    manager.complete_save_load_catalog(request.sequence, Ok([SlotKind::Empty; 99]))?;
    assert_eq!(
        manager.save_load_snapshot().unwrap().model.mode(),
        Mode::Load
    );
    // Changing the operation after catalog admission is still refused.
    assert!(!manager.send(
        1,
        19,
        message::SET_PARAMETER,
        Some(&WindowParam::MemoryCard { load: false })
    ));
    Ok(())
}

fn field_manager() -> WindowRuntime {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(window::Overlay::Field, true);
    manager
}

#[test]
#[ignore = "requires read-only original USA PAF8"]
fn actual_usa_card_cursor_keeps_motion_checkpoint_and_manager_lifetime() -> std::io::Result<()> {
    use lycoris_formats::{paf, source};
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| std::io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), 8, 32 * 1024 * 1024)?
        .ok_or_else(|| std::io::Error::other("PAF8 missing"))?;
    let layout = crate::world::card_cursor_layout::CardCursorLayout::load(&archive)?;
    let mut manager = field_manager();
    manager.send(0, 17, message::START, None);
    manager.send(0, 17, message::OPEN, None);
    for tick in 1..=15 {
        manager.run(tick, 1., None, None);
        assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    }
    let first = manager.card_cursors[0]
        .cursor
        .position()
        .expect("active training stop");
    manager.run(16, 1., Some(WindowInput::Down), None);
    assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    assert_eq!(
        manager.card_cursors[0].cursor.position(),
        Some(first),
        "initiating frame retains old coordinates"
    );
    assert!(manager.card_cursors[0].cursor.moving());
    let checkpoint = manager.clone();
    manager.run(17, 1., Some(WindowInput::Down), None);
    assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    assert_eq!(
        manager.publish().training.unwrap().cursor,
        1,
        "six-frame native move gates input"
    );
    assert_ne!(manager.card_cursors[0].cursor.position(), Some(first));
    assert_ne!(checkpoint.card_cursors(), manager.card_cursors());
    for tick in 18..=22 {
        manager.run(tick, 1., None, None);
        assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    }
    assert!(!manager.card_cursors[0].cursor.moving());
    assert!(
        manager.card_cursors[0]
            .cursor
            .orbit
            .orbit
            .segments()
            .count()
            > 0
    );
    println!(
        "PAF8 training row0={first:?}, row1={:?}",
        manager.card_cursors[0].cursor.position()
    );
    manager.send(23, 17, message::STOP, None);
    assert!(manager.publish().card_cursors.is_empty());
    manager.send(24, 17, message::START, None);
    manager.send(24, 17, message::OPEN, None);
    for tick in 25..=40 {
        manager.run(tick, 1., None, None);
        assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    }
    assert_eq!(manager.card_cursors[0].opened_tick, 24);
    assert_eq!(manager.card_cursors[0].cursor.position(), Some(first));
    assert!(!manager.card_cursors[0].cursor.moving());
    assert_ne!(manager.card_cursors(), checkpoint.card_cursors());

    // USA39A648 holds the list line while the same feather enters Ask.
    // Releasing with No restores the list without retaining a second line.
    manager.send(41, 17, message::STOP, None);
    manager.send(41, 7, message::START, None);
    manager.send(
        41,
        7,
        message::SET_PARAMETER,
        Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: 7,
            field_09: 5,
        }),
    );
    if let WindowProcessState::ItemSelect(window) = &mut manager.processes[0].state {
        window.set_session(
            &[item_select_window::ItemSelectRow {
                item: 723,
                count: 2,
                maximum_quantity: 2,
                source_slot: 0,
                kind: 5,
                price: 0,
                owned: 2,
                owned_marker: false,
                enabled: true,
            }],
            0,
        );
    }
    manager.send(41, 7, message::OPEN, None);
    for tick in 42..=70 {
        manager.run(tick, 1., None, None);
        assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    }
    let list_clock = manager.card_cursors[0].cursor.line_clock();
    manager.run(71, 1., Some(WindowInput::Confirm), None);
    assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    let held = manager.card_cursors[0]
        .held_list_line
        .expect("list's own held underline");
    assert_eq!(held.visible_row, 0);
    assert_eq!(held.clock(), list_clock + 1.);
    assert!(manager.card_cursors[0].cursor.moving());
    let checkpoint = manager.clone();
    for tick in 72..=82 {
        manager.run(tick, 1., None, None);
        assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    }
    assert_eq!(
        manager.card_cursors[0].held_list_line.unwrap().clock(),
        held.clock() + 11.
    );
    assert_eq!(checkpoint.card_cursors[0].held_list_line, Some(held));
    manager.run(83, 1., Some(WindowInput::Cancel), None);
    assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    manager.run(84, 1., None, None);
    assert!(manager.run_card_cursors(&layout, 1.).is_empty());
    assert!(manager.card_cursors[0].held_list_line.is_none());
    Ok(())
}

/// One Run of the manager, taking the queue's next button the way
/// `World::set_tick` does before it hands it on.
fn step(manager: &mut WindowRuntime, tick: u64, sync: f32, auto: Option<u32>) {
    let input = manager.take_input();
    manager.run(tick, sync, input, auto);
}
use crate::message::window::{MessageBoxParam, WindowSeReason, box_kind};

#[test]
fn live_dictionary_keeps_its_own_rows_until_exit() {
    use friend_dictionary_window::{DictionaryPhase, DictionaryRow};
    let rows = [
        DictionaryRow {
            character: 1,
            state: 1,
            name_sort: 1,
            race_sort: 1,
        },
        DictionaryRow {
            character: 2,
            state: 0,
            name_sort: 2,
            race_sort: 2,
        },
    ];
    let mut manager = field_manager();
    manager.set_friend_dictionary_rows(&rows);
    assert!(manager.send(0, 22, window::message::START, None));
    manager.run(0, 1.0, None, None);
    manager.run(1, 1.0, None, None);
    assert!(manager.send(2, 22, window::message::OPEN, None));
    for tick in 2..16 {
        manager.run(tick, 1.0, None, None);
    }
    let phase = |manager: &WindowRuntime| {
        manager
            .publish()
            .friend_dictionary
            .map(|window| window.phase)
    };
    assert_eq!(phase(&manager), Some(DictionaryPhase::List));
    manager.run(16, 1.0, Some(WindowInput::Confirm), None);
    for tick in 17..30 {
        manager.run(tick, 1.0, None, None);
    }
    assert_eq!(phase(&manager), Some(DictionaryPhase::Detail));
    manager.run(30, 1.0, Some(WindowInput::Cancel), None);
    manager.set_friend_dictionary_rows(&rows);
    manager.run(31, 1.0, None, None);
    let window = manager.publish().friend_dictionary.unwrap();
    assert_eq!(window.phase, DictionaryPhase::List);
    assert_eq!(window.rows[0].state, 2, "leaving the detail removed New");
}

#[test]
fn shop_and_gramophone_close_poll_reaches_minus_one_before_script_stop() {
    for subtype in [4, 5, 6, 8, 9] {
        let mut manager = field_manager();
        let param = WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: subtype,
            field_09: 0,
        };
        manager.send(0, 7, message::START, None);
        manager.send(0, 7, 7, Some(&param));
        manager.send(0, 7, 11, None);
        step(&mut manager, 1, 20.0, None);
        manager.run(2, 1.0, Some(WindowInput::Cancel), None);
        manager.send(2, 7, message::PUBLISH_RESULT, None);
        assert_eq!(manager.result, 1, "cancel requests close");
        manager.send(3, 7, 12, None);
        step(&mut manager, 3, 1.0, None);
        manager.send(3, 7, message::PUBLISH_RESULT, None);
        assert_eq!(manager.result, 1, "closing animation still owns the window");
        step(&mut manager, 4, 20.0, None);
        manager.send(4, 7, message::PUBLISH_RESULT, None);
        assert_eq!(manager.result, -1, "the authored close poll must terminate");
        assert!(manager.get(7).is_some(), "the script still owns deletion");
        manager.send(4, 7, message::STOP, None);
        assert!(manager.get(7).is_none());
    }
}

#[test]
fn absent_window_writes_minus_one() {
    let mut manager = field_manager();
    assert!(!manager.send(0, 9, message::PUBLISH_RESULT, None));
    assert_eq!(manager.result, WINDOW_RESULT_ABSENT);
    assert!(manager.send(0, 9, message::START, None));
    assert_eq!(manager.open_ids(), vec![9]);
    assert!(!manager.send(0, 9, message::START, None));
    assert_eq!(manager.opened, 1);
    // A live window answers its own result.
    manager.result = 7;
    manager.send(0, 9, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "stage 0 answers 0 (0x00325300)");
}

#[test]
fn map_name_show_reads_live_display_option() -> std::io::Result<()> {
    let mut manager = field_manager();
    manager.set_session(&[], 0, 754);
    manager.set_display_mode(true);
    assert!(manager.send(0, 5, message::START, None));
    assert!(manager.send(0, 5, 11, None));
    let window = manager
        .processes
        .iter()
        .find_map(|p| match &p.state {
            WindowProcessState::MapName(w) => Some(w),
            _ => None,
        })
        .ok_or_else(|| std::io::Error::other("map-name window missing"))?;
    assert_eq!(window.plate_x, -407);
    assert!(window.widescreen);
    manager.set_display_mode(false);
    let window = manager
        .processes
        .iter()
        .find_map(|p| match &p.state {
            WindowProcessState::MapName(w) => Some(w),
            _ => None,
        })
        .ok_or_else(|| std::io::Error::other("map-name window missing"))?;
    assert!(!window.widescreen);
    Ok(())
}

#[test]
fn ids_without_a_process_refuse() {
    let mut manager = WindowRuntime {
        result: 5,
        ..field_manager()
    };
    assert!(!manager.send(3, 11, message::START, None));
    assert!(manager.open_ids().is_empty());
    assert_eq!(manager.result, 5);
    let refusal = &manager.refusals()[0];
    assert_eq!(refusal.window, 11);
    assert_eq!(refusal.reason, RefusalReason::NoSuchProcess);
    assert_eq!(refusal.first_tick, 3);
}

/// A field-overlay class is created only while its overlay is resident.
#[test]
fn unavailable_overlay_refuses_start_and_restores_after_reentry() {
    let mut manager = WindowRuntime::default();
    assert!(!manager.send(1, 20, message::START, None));
    assert!(manager.open_ids().is_empty());
    assert_eq!(
        manager.refusals()[0].reason,
        RefusalReason::OverlayUnavailable
    );
    manager.send(1, 20, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, WINDOW_RESULT_ABSENT);
    manager.set_overlay_running(window::Overlay::Field, true);
    assert!(manager.send(2, 20, message::START, None));
    manager.set_overlay_running(window::Overlay::Field, false);
    manager.send(3, 20, message::STOP, None);
    assert!(!manager.send(4, 20, message::START, None));
    manager.set_overlay_running(window::Overlay::Field, true);
    assert!(manager.send(5, 20, message::START, None));
}

#[test]
fn field_overlay_window_is_created_and_named() {
    let mut manager = field_manager();
    assert!(manager.send(11, 20, message::START, None));
    assert_eq!(manager.open_ids(), vec![20]);
    let reasons: Vec<RefusalReason> = manager.refusals().iter().map(|row| row.reason).collect();
    assert!(reasons.is_empty());
    assert!(manager.refusals().is_empty());

    manager.send(11, 20, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, -1);
}

/// The debug-room party script's id-13 window publishes the native
/// current-party and friends components, edits one slot, and only commits
/// through the End/cancel confirmation child.
#[test]
fn party_selector_publishes_and_commits_a_changed_party() {
    use super::super::camp_windows::{PartyFocus, PartyPanel};

    let mut manager = field_manager();
    manager.set_session(&[1, 2, 3, 0, 99], 0, 994);
    manager.set_party_roster(&[1, 2, 3, 4, 5], 1);
    assert!(manager.send(4, 13, message::START, None));
    assert!(manager.send(4, 13, message::OPEN, None));
    for tick in 5..8 {
        step(&mut manager, tick, 1.0, None);
    }
    assert!(manager.accepting_input());
    let snapshot = manager.publish();
    let current = snapshot
        .camp_cards
        .iter()
        .find(|card| card.party_panel == Some(PartyPanel::CurrentParty));
    assert!(current.is_some_and(|card| card.party() == [1, 2, 3]));
    let friends = snapshot
        .camp_cards
        .iter()
        .find(|card| card.party_panel == Some(PartyPanel::Friends));
    assert!(friends.is_some_and(|card| {
        card.party_focus == PartyFocus::CurrentParty
            && card.selector_candidates[..usize::from(card.selector_candidate_len)]
                == [0, 1, 2, 3, 4, 5]
            && card.selected_party == [1, 2, 3, 0]
    }));

    // Select party slot 1, move from Remove to character 4, replace 2,
    // then open the confirmation child with Circle and accept Yes.
    for input in [
        WindowInput::Down,
        WindowInput::Confirm,
        WindowInput::Down,
        WindowInput::Down,
        WindowInput::Down,
        WindowInput::Down,
        WindowInput::Confirm,
        WindowInput::Cancel,
        WindowInput::Confirm,
    ] {
        manager.push_input(input);
        step(&mut manager, 8, 1.0, None);
    }
    manager.send(9, 13, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1, "IsPartyChange USA 0x003A0D90");
    assert_eq!(manager.take_party_change(), Some([1, 4, 3, 0, 99]));
    assert_eq!(manager.take_party_change(), None, "commit is one-shot");
    assert_eq!(
        manager
            .refusals()
            .iter()
            .map(|row| row.reason)
            .collect::<Vec<_>>(),
        Vec::<RefusalReason>::new(),
        "id 13 has a simulated manager now"
    );
}

#[test]
fn party_selector_publishes_and_honors_per_slot_removability() {
    use super::super::camp_windows::{PartyFocus, PartyPanel};

    let mut manager = field_manager();
    manager.set_session(&[1, 2, 3, 0, 0], 0, 994);
    manager.set_party_protection([false, true, false, false]);
    manager.set_party_roster(&[1, 2, 3, 4], 1);
    assert!(manager.send(0, 13, message::START, None));
    assert!(manager.send(0, 13, message::OPEN, None));
    for tick in 1..4 {
        step(&mut manager, tick, 1.0, None);
    }

    let current = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::CurrentParty));
    assert!(current.is_some_and(|card| { card.party_removable == [false, false, true, false] }));

    manager.push_input(WindowInput::Down);
    step(&mut manager, 4, 1.0, None);
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, 5, 1.0, None);
    let protected = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::CurrentParty));
    assert!(protected.is_some_and(|card| {
        card.party_focus == PartyFocus::CurrentParty && card.party_cursor == 1
    }));

    manager.push_input(WindowInput::Down);
    step(&mut manager, 6, 1.0, None);
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, 7, 1.0, None);
    let friends = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::Friends));
    assert!(friends.is_some_and(|card| card.party_focus == PartyFocus::Friends));

    manager.push_input(WindowInput::Cancel);
    step(&mut manager, 8, 1.0, None);
    manager.push_input(WindowInput::Down);
    step(&mut manager, 9, 1.0, None);
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, 10, 1.0, None);
    let empty = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::Friends));
    assert!(
        empty.is_some_and(|card| {
            card.party_focus == PartyFocus::Friends && card.party_cursor == 3
        })
    );
}

#[test]
fn party_selector_scroll_window_does_not_chase_the_cursor() {
    use super::super::camp_windows::{PartyFocus, PartyPanel};

    let mut manager = field_manager();
    manager.set_session(&[1, 0, 0, 0, 0], 0, 994);
    manager.set_party_roster(&(1..=20).collect::<Vec<_>>(), 1);
    assert!(manager.send(0, 13, message::START, None));
    assert!(manager.send(0, 13, message::OPEN, None));
    for tick in 1..4 {
        step(&mut manager, tick, 1.0, None);
    }

    // Slot zero is protected; select empty slot one, then advance from
    // Remove at absolute row zero to row ten. The page moves to first=1.
    for input in std::iter::once(WindowInput::Down)
        .chain(std::iter::once(WindowInput::Confirm))
        .chain(std::iter::repeat_n(WindowInput::Down, 10))
    {
        manager.push_input(input);
        step(&mut manager, 4, 1.0, None);
    }
    let friends = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::Friends));
    assert!(friends.is_some_and(|card| {
        card.party_focus == PartyFocus::Friends
            && card.friend_cursor == 10
            && card.friend_first == 1
            && card.cursor_row == 9
    }));

    // Moving one row up remains inside [1,10], so first stays one and the
    // cursor moves to visible row eight.
    manager.push_input(WindowInput::Up);
    step(&mut manager, 5, 1.0, None);
    let friends = manager
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| card.party_panel == Some(PartyPanel::Friends));
    assert!(friends.is_some_and(|card| {
        card.friend_cursor == 9 && card.friend_first == 1 && card.cursor_row == 8
    }));
}

#[test]
fn party_friends_list_pages_on_l2_r2() {
    use super::super::camp_windows::PartyPanel;
    use crate::pad::{L2, R2};

    let mut manager = field_manager();
    manager.set_session(&[1, 0, 0, 0, 0], 0, 994);
    manager.set_party_roster(&(1..=20).collect::<Vec<_>>(), 1);
    assert!(manager.send(0, 13, message::START, None));
    assert!(manager.send(0, 13, message::OPEN, None));
    for tick in 1..4 {
        step(&mut manager, tick, 1.0, None);
    }
    for input in [WindowInput::Down, WindowInput::Confirm] {
        manager.push_input(input);
        step(&mut manager, 4, 1.0, None);
    }
    let page = |manager: &mut WindowRuntime, pad: (u16, u16)| {
        manager.set_save_load_pad(pad.0, pad.1);
        step(manager, 5, 1.0, None);
        let card = manager
            .publish()
            .camp_cards
            .into_iter()
            .find(|card| card.party_panel == Some(PartyPanel::Friends))
            .unwrap();
        (card.friend_first, card.friend_cursor)
    };
    // Remove plus twenty friends: 21 rows, ten shown, end page first=11.
    assert_eq!(page(&mut manager, (R2, R2)), (10, 10));
    assert_eq!(page(&mut manager, (0, R2)), (11, 11), "held R2 repeats");
    assert_eq!(page(&mut manager, (0, R2)), (11, 20));
    assert_eq!(
        page(&mut manager, (0, R2)),
        (11, 20),
        "only a fresh R2 wraps"
    );
    assert_eq!(page(&mut manager, (R2, R2)), (0, 0));
    assert_eq!(page(&mut manager, (L2, L2)), (11, 20));
}

#[test]
fn a_camp_window_runs_to_its_result() {
    use crate::message::window_camp::CARD_DWELL_FRAMES;
    let mut manager = field_manager();
    assert!(manager.send(0, 23, message::START, None));
    let WindowProcessState::CampStyle(window) = &mut manager.processes[0].state else {
        panic!("friend notice uses the camp-style manager");
    };
    window.paf_durations[0] =
        Some(super::super::window_camp::CampPafDuration { entry: 9, exit: 9 });
    assert!(manager.send(0, 23, message::OPEN, None));
    for tick in 1..=4 {
        step(&mut manager, tick, 1.0, None);
    }
    assert!(manager.accepting_input(), "the card is up");
    assert_eq!(manager.sounds.len(), 1, "play frend get sound");
    assert_eq!((manager.sounds[0].2.bank, manager.sounds[0].2.id), (0, 11));
    // Even with the knob at zero the card keeps its own dwell.
    step(&mut manager, 5, 1.0, Some(0));
    assert_eq!(manager.auto_confirms, 0, "no press for a card dwell");
    manager.send(5, 23, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "the card is still working");
    let mut tick = 6;
    while manager.accepting_input() && tick < 1000 {
        step(&mut manager, tick, 1.0, Some(0));
        tick += 1;
    }
    assert!(
        f32::from(tick as u16) >= CARD_DWELL_FRAMES,
        "the card ran its own 600 frames, not the knob's 0"
    );
    manager.send(tick, 23, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "the acknowledged card is exiting");
    step(&mut manager, tick + 1, 9.0, None);
    manager.send(tick + 1, 23, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1, "USA391820..58 waits for the exit");
}

#[test]
fn a_session_press_still_skips_a_card_dwell() {
    let mut manager = field_manager();
    assert!(manager.send(0, 23, message::START, None));
    let WindowProcessState::CampStyle(window) = &mut manager.processes[0].state else {
        panic!("friend notice uses the camp-style manager");
    };
    window.paf_durations[0] =
        Some(super::super::window_camp::CampPafDuration { entry: 9, exit: 9 });
    assert!(manager.send(0, 23, message::OPEN, None));
    for tick in 1..=4 {
        step(&mut manager, tick, 1.0, None);
    }
    assert!(manager.accepting_input());
    manager.push_input(super::super::window::WindowInput::Confirm);
    step(&mut manager, 5, 1.0, None);
    manager.send(5, 23, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0, "the skip starts the authored exit");
    assert!(
        manager
            .publish()
            .camp_cards
            .iter()
            .any(|card| card.visible && card.exiting)
    );
    step(&mut manager, 6, 9.0, None);
    manager.send(6, 23, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1, "USA391820..58 waits for the exit");
}

/// The map-disp stores authored point IDs, up to 24, independent of the
/// three texture uploads. Confirm publishes selected ID+2; cancel is 1.
#[test]
fn warp_result_uses_authored_selected_id_and_cancel_is_independent() {
    let mut manager = field_manager();
    manager.set_warp_name(Some(super::super::layout::LaidPage::default()));
    manager.set_warp_region(None, vec![5, 8], vec![None, None]);
    manager.set_warp_cursor_ids(vec![5, 8]);
    assert!(manager.send(0, 18, message::START, None));
    assert_eq!(
        manager.get(18).unwrap().text.len(),
        1,
        "AttachMessageData precedes StartWindowProcess"
    );
    manager.set_warp_session(500, false, false);
    assert!(manager.send(0, 18, message::OPEN, None));
    for tick in 1..=4 {
        step(&mut manager, tick, 1.0, None);
    }
    let WindowProcessState::CampStyle(window) = &manager.get(18).unwrap().state else {
        panic!("warp process missing");
    };
    assert_eq!(window.warp_points(), Some([5, 8].as_slice()));
    assert_eq!(
        manager.get(18).unwrap().wanted_input(),
        Some(WindowInput::Cancel)
    );
    let mut cancel = manager.clone();
    let WindowProcessState::CampStyle(window) = &mut manager
        .processes
        .iter_mut()
        .find(|process| process.id == 18)
        .unwrap()
        .state
    else {
        panic!("warp state")
    };
    window.warp_table_index = 1; // +0x1F8 written by the previous display Work
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, 5, 1.0, None);
    manager.send(5, 18, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 10, "authored point ID 8 + 2");
    cancel.push_input(WindowInput::Cancel);
    step(&mut cancel, 5, 1.0, None);
    cancel.send(5, 18, message::PUBLISH_RESULT, None);
    assert_eq!(cancel.result, 1, "cancel publishes result 1");
    let mut blocked = field_manager();
    blocked.send(0, 18, message::START, None);
    blocked.set_warp_session(2000, true, false);
    blocked.send(0, 18, message::OPEN, None);
    for tick in 1..=4 {
        step(&mut blocked, tick, 1.0, None);
    }
    blocked.send(4, 18, message::PUBLISH_RESULT, None);
    assert_eq!(blocked.result, 1, "config flag 787 preempts the cursor");
}

#[test]
fn base_map_windows_place_move_return_and_reopen_their_retained_cursor() {
    use crate::world::game_mode::{MapCamp, MapName};
    for location in [1012, 2012] {
        let point = super::super::warp::WarpPoint {
            id: 0,
            map: location as u16,
            x: -40,
            y: 60,
            radius: 15,
            kind: 0,
            bearing: 0,
            floor: 1,
            arrow: 1,
            cover: 0,
        };
        let region = super::super::warp::WarpRegion {
            points: vec![point],
            name_rmf: std::sync::Arc::default(),
        };
        let mut base = MapCamp::new(location);
        base.attach_source(&region, 312, Some(0.0), [0; 4], |_| false);
        let mut manager = field_manager();
        manager.set_warp_region(Some(region), Vec::new(), vec![None]);
        manager.session_warp_base = Some(base);
        manager.set_warp_session(location, false, false);
        assert!(manager.send(0, 18, message::START, None));
        assert!(manager.send(0, 18, message::OPEN, None));
        let state = |manager: &WindowRuntime| match &manager.get(18).unwrap().state {
            WindowProcessState::CampStyle(window) => **window,
            _ => panic!("base map window"),
        };
        for tick in 1..=4 {
            step(&mut manager, tick, 1.0, None);
        }
        assert_eq!(state(&manager).warp_cursor_position(), Some([-40., 60.]));
        assert_eq!(
            state(&manager).warp_base.unwrap().name(),
            Some(MapName::Field(312))
        );
        // Sustained calibrated stick input leaves the source point's radius.
        manager.set_warp_input([80, 0], true);
        for tick in 5..=10 {
            step(&mut manager, tick, 1.0, None);
        }
        assert_eq!(state(&manager).warp_cursor_position(), Some([-10., 60.]));
        assert_eq!(state(&manager).warp_base.unwrap().name(), None);
        let history = state(&manager).warp_base.unwrap().cursor_orbit;
        assert_ne!(history, crate::cursor_orbit::CampOrbit::EMPTY);
        manager.set_warp_input([0; 2], true);
        manager.push_input(WindowInput::PreviousTab);
        step(&mut manager, 11, 1.0, None);
        assert_eq!(state(&manager).warp_move_remaining(), 6.);
        let mut positions = Vec::new();
        for tick in 12..=17 {
            step(&mut manager, tick, 1.0, None);
            positions.push(state(&manager).warp_cursor_position().unwrap()[0]);
        }
        assert!(positions.windows(2).all(|pair| pair[1] < pair[0]));
        assert_eq!(positions.last(), Some(&-40.));
        manager.push_input(WindowInput::Confirm);
        step(&mut manager, 18, 1.0, None);
        assert_eq!(
            state(&manager).result,
            window_camp::CAMP_RESULT_RUNNING,
            "base displays have no Cross destination arm"
        );
        manager.push_input(WindowInput::NextTab);
        step(&mut manager, 19, 1.0, None);
        assert_eq!(state(&manager).result, window_camp::CAMP_RESULT_DONE);
        manager.send(19, 18, message::CLOSE, None);
        manager.send(20, 18, message::OPEN, None);
        for tick in 20..=24 {
            step(&mut manager, tick, 1.0, None);
        }
        assert_eq!(state(&manager).warp_cursor_position(), Some([-40., 60.]));
        assert_ne!(
            state(&manager).warp_base.unwrap().cursor_orbit,
            history,
            "reopening must not retain the previous movement trail"
        );
    }
}

#[test]
fn warp_free_cursor_integrates_analog_and_snaps_to_hovered_points() {
    let mut member = Vec::from(2u32.to_le_bytes());
    for (id, x) in [(4u16, 72i16), (7, 120)] {
        let mut row = [0u8; 16];
        row[..2].copy_from_slice(&136u16.to_le_bytes());
        row[2..4].copy_from_slice(&x.to_le_bytes());
        row[4..6].copy_from_slice(&(-147i16).to_le_bytes());
        row[6..8].copy_from_slice(&15u16.to_le_bytes());
        row[10] = 1;
        row[14..16].copy_from_slice(&id.to_le_bytes());
        member.extend_from_slice(&row);
    }
    let region = super::super::warp::WarpRegion::parse(&member, std::sync::Arc::default()).unwrap();
    let mut manager = field_manager();
    manager.set_warp_region(Some(region), vec![4, 7], vec![None, None]);
    manager.session_warp_name_points = vec![
        super::super::warp::WarpNamePoint {
            map: 123,
            position: [100, -147],
            radius: 100,
            kind: 3,
            unvisited: false,
        },
        super::super::warp::WarpNamePoint {
            map: 5,
            position: [120, -147],
            radius: 1,
            kind: 2,
            unvisited: false,
        },
    ];
    manager.set_warp_cursor_ids(vec![4, 7]);
    assert!(manager.send(0, 18, message::START, None));
    manager.set_warp_session(500, false, false);
    let window = |manager: &WindowRuntime| match &manager.get(18).unwrap().state {
        WindowProcessState::CampStyle(window) => **window,
        _ => panic!("warp state"),
    };
    if let WindowProcessState::CampStyle(window) = &mut manager
        .processes
        .iter_mut()
        .find(|process| process.id == 18)
        .unwrap()
        .state
    {
        window.warp_point = 4;
    }
    assert!(manager.send(0, 18, message::OPEN, None));
    for tick in 1..=4 {
        step(&mut manager, tick, 1.0, None);
    }
    let placed = window(&manager);
    assert_eq!(
        placed.warp_cursor_position(),
        Some([72.0, -147.0]),
        "set sprite status clears +0x470, so the default's set move(0) places the cursor"
    );
    assert_eq!((placed.warp_cursor, placed.warp_table_index), (0, 0));

    manager.set_warp_input([90, 0], true);
    let mut tick = 5;
    for _ in 0..2 {
        step(&mut manager, tick, 1.0, None);
        tick += 1;
    }
    assert_eq!(
        window(&manager).warp_cursor_position(),
        Some([82.0, -147.0])
    );
    assert_eq!(
        window(&manager).warp_cursor,
        0,
        "10 away is still inside ID4"
    );
    step(&mut manager, tick, 1.0, None);
    tick += 1;
    assert_eq!(
        window(&manager).warp_cursor_position(),
        Some([87.0, -147.0])
    );
    assert_eq!(
        window(&manager).warp_cursor,
        u8::MAX,
        "15 away clears the point"
    );
    // That Work wrote +0x1F8 = 0 before clearing the point, so a Cross on
    // the next frame would still select ID4; one frame later it is -1.
    assert_eq!(window(&manager).warp_table_index, 0);
    step(&mut manager, tick, 1.0, None);
    tick += 1;
    assert_eq!(window(&manager).warp_table_index, -1);
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, tick, 1.0, None);
    tick += 1;
    assert_eq!(window(&manager).result, 0, "Cross with no point only warns");

    for _ in 0..2 {
        step(&mut manager, tick, 1.0, None);
        tick += 1;
    }
    let snapping = window(&manager);
    assert_eq!(snapping.warp_cursor_position(), Some([107.0, -147.0]));
    assert_eq!((snapping.warp_cursor, snapping.warp_target), (u8::MAX, 1));
    assert_eq!(snapping.warp_move_remaining(), 4.0);
    assert_eq!(
        snapping.warp_name_map,
        Some(123),
        "area name is independent of icon ID7"
    );
    manager.set_warp_input([0, 0], true);
    let checkpoint = manager.clone();
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, tick, 1.0, None);
    tick += 1;
    assert_eq!(
        manager.result, 0,
        "OnPush is not dispatched while the cursor moves"
    );
    let mid = window(&manager).warp_cursor_draw_position().unwrap();
    assert_eq!(
        window(&manager).warp_name_map,
        Some(123),
        "moving cursor retains the base display name"
    );
    assert!(mid[0] > 107.0 && mid[0] < 120.0, "{mid:?}");
    for _ in 0..3 {
        step(&mut manager, tick, 1.0, None);
        tick += 1;
    }
    let settled = window(&manager);
    assert_eq!(settled.warp_cursor_position(), Some([120.0, -147.0]));
    assert_eq!((settled.warp_cursor, settled.warp_table_index), (1, 1));
    assert_eq!(
        settled.warp_name_map,
        Some(5),
        "base display updates at the settled destination"
    );
    manager.push_input(WindowInput::Confirm);
    step(&mut manager, tick, 1.0, None);
    manager.send(tick, 18, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 9, "authored ID7 plus two");

    let mut restored = checkpoint;
    let mut replay = tick - 5;
    for _ in 0..4 {
        step(&mut restored, replay, 1.0, None);
        replay += 1;
    }
    assert_eq!(window(&restored), settled);
}

#[test]
fn town_warp_display_publishes_only_cancel() {
    let mut manager = field_manager();
    manager.set_warp_region(None, vec![5], vec![None]);
    manager.set_warp_cursor_ids(vec![5]);
    assert!(manager.send(0, 18, message::START, None));
    manager.set_warp_session(1500, false, false);
    assert!(manager.send(0, 18, message::OPEN, None));
    for tick in 1..=4 {
        step(&mut manager, tick, 1.0, None);
    }
    if let WindowProcessState::CampStyle(window) = &mut manager
        .processes
        .iter_mut()
        .find(|process| process.id == 18)
        .unwrap()
        .state
    {
        assert_eq!(
            window.warp_region,
            Some(0),
            "location 1500 is the town display"
        );
        window.warp_table_index = 0;
    }
    for (tick, input) in [
        (5, WindowInput::Confirm),
        (6, WindowInput::NextTab),
        (7, WindowInput::PreviousTab),
    ] {
        manager.push_input(input);
        step(&mut manager, tick, 1.0, None);
        manager.send(tick, 18, message::PUBLISH_RESULT, None);
        assert_eq!(
            manager.result, 0,
            "{input:?} publishes nothing on a town display"
        );
    }
    manager.push_input(WindowInput::Cancel);
    step(&mut manager, 8, 1.0, None);
    manager.send(8, 18, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1);
}

#[test]
fn warp_checkpoint_and_digest_preserve_pending_name_and_cursor() {
    let mut manager = field_manager();
    let mut before = Vec::new();
    manager.set_warp_name(Some(super::super::layout::LaidPage::default()));
    manager.set_warp_session(1000, false, false);
    manager.set_warp_region(None, vec![5, 8], vec![None, None]);
    manager.fold_warp_digest(|word| before.push(word));
    let mut restored = manager.clone();
    let mut same = Vec::new();
    restored.fold_warp_digest(|word| same.push(word));
    assert_eq!(before, same, "pending name is checkpoint-owned");
    assert!(restored.send(0, 18, message::START, None));
    restored.send(0, 18, message::OPEN, None);
    for tick in 1..=4 {
        step(&mut restored, tick, 1.0, None);
    }
    let mut opened = Vec::new();
    restored.fold_warp_digest(|word| opened.push(word));
    assert_ne!(before, opened, "live cursor identity changes digest");
    let checkpoint = restored.clone();
    let WindowProcessState::CampStyle(window) = &mut restored
        .processes
        .iter_mut()
        .find(|process| process.id == 18)
        .unwrap()
        .state
    else {
        panic!("warp state")
    };
    window.warp_cursor = 1; // selected-index state is checkpoint-owned
    let mut moved = Vec::new();
    restored.fold_warp_digest(|word| moved.push(word));
    assert_ne!(opened, moved, "cursor movement changes digest");
    let mut checkpoint_digest = Vec::new();
    checkpoint.fold_warp_digest(|word| checkpoint_digest.push(word));
    assert_eq!(opened, checkpoint_digest, "checkpoint restores cursor");
    let mut ring_only = checkpoint.clone();
    let WindowProcessState::CampStyle(window) = &mut ring_only
        .processes
        .iter_mut()
        .find(|process| process.id == 18)
        .unwrap()
        .state
    else {
        panic!("warp state")
    };
    window.warp_ring_active = !window.warp_ring_active;
    let mut ring_digest = Vec::new();
    ring_only.fold_warp_digest(|word| ring_digest.push(word));
    assert_ne!(
        opened, ring_digest,
        "selection-ring sound ownership changes digest"
    );
}

/// `crate::message::obi` owns id 25, so the manager never shadows it.
#[test]
fn obi_is_owned_elsewhere() {
    let mut manager = field_manager();
    assert!(!manager.send(0, 25, message::START, None));
    assert_eq!(manager.refusals()[0].reason, RefusalReason::OwnedElsewhere);
}

#[test]
fn live_window_sounds_continue_after_diagnostic_history_fills() {
    let mut manager = field_manager();
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0,
        open_se_id: 3,
        ..MessageBoxParam::defaults()
    });
    for tick in 0..200u64 {
        assert!(manager.send(tick, 9, message::START, Some(&param)));
        assert!(manager.send(tick, 9, message::SET_PARAMETER, Some(&param)));
        assert!(manager.send(tick, 9, message::OPEN, None));
        step(&mut manager, tick, 1.0, None);
        let requests = manager.take_sounds();
        assert_eq!(requests.len(), 1, "live callback at tick {tick}");
        assert_eq!((requests[0].0, requests[0].1), (tick, 9));
        assert_eq!((requests[0].2.bank, requests[0].2.id), (0, 3));
        assert!(manager.take_sounds().is_empty(), "dispatch is exactly once");
        assert!(manager.send(tick, 9, message::STOP, None));
    }
    assert_eq!(manager.sounds.len(), TRANSITION_LIMIT);
    assert_eq!(manager.sounds_dropped, 200 - TRANSITION_LIMIT as u64);
}

#[test]
fn message_box_runs_to_a_result() {
    let mut manager = field_manager();
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0,
        open_se_id: 3,
        ..MessageBoxParam::defaults()
    });
    manager.send(0, 9, message::START, Some(&param));
    manager.send(0, 9, message::SET_PARAMETER, Some(&param));
    manager.send(0, 9, message::OPEN, None);
    for tick in 1..=22 {
        step(&mut manager, tick, 1.0, None);
    }
    assert!(manager.accepting_input());
    assert_eq!(manager.sounds.len(), 1);
    assert_eq!(manager.sounds[0].2.reason, WindowSeReason::Open);
    manager.push_input(WindowInput::Confirm);
    for tick in 23..=46 {
        step(&mut manager, tick, 1.0, None);
    }
    manager.send(46, 9, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1);
    assert_eq!(manager.inputs_consumed, 1);
    assert_eq!(manager.auto_confirms, 0);

    assert!(manager.send(46, 9, message::STOP, None));
    assert!(manager.open_ids().is_empty());
    assert_eq!(manager.closed, 1);
}

/// The auto-confirm policy: with no session input the window still reaches
/// a result, and the count says the run completed on the policy.
#[test]
fn auto_confirm_completes_without_input() {
    let mut manager = field_manager();
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    manager.send(0, 9, message::START, Some(&param));
    manager.send(0, 9, message::OPEN, None);
    for tick in 1..=60 {
        step(&mut manager, tick, 1.0, Some(0));
    }
    manager.send(60, 9, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1);
    assert_eq!(manager.auto_confirms, 1);
    assert_eq!(manager.inputs_consumed, 0);
}

/// With no auto-confirm and no input the box stays in its input stage for
/// as long as the run lasts — the console's own behaviour.
#[test]
fn without_input_the_box_waits() {
    let mut manager = field_manager();
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    manager.send(0, 9, message::START, Some(&param));
    manager.send(0, 9, message::OPEN, None);
    for tick in 1..=600 {
        step(&mut manager, tick, 1.0, None);
    }
    assert!(manager.accepting_input());
    manager.send(600, 9, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 0);
}

/// The queue is bounded and drops the oldest.
#[test]
fn input_queue_is_bounded() {
    let mut manager = field_manager();
    for _ in 0..(INPUT_QUEUE_LIMIT + 4) {
        manager.push_input(WindowInput::Down);
    }
    assert_eq!(manager.queued_inputs(), INPUT_QUEUE_LIMIT);
    assert_eq!(manager.inputs_dropped, 4);
}

/// A lifecycle-only window still exists, still takes show/hide, and its
/// poll answers zero — and the refusal names the class.
#[test]
fn lifecycle_window_is_reported_not_simulated() {
    let mut manager = field_manager();
    // Force the resident path for a class whose Run is not simulated by
    // using the name-display window, which is resident and modelled only as
    // far as its result.
    assert!(manager.send(0, 6, message::START, None));
    assert_eq!(manager.open_ids(), vec![6]);
    assert!(manager.send(0, 6, message::HIDE, None));
    manager.send(0, 6, message::PUBLISH_RESULT, None);
    assert_eq!(
        manager.result, -1,
        "chara name disp window's countdown is unowned, so its on get window result answers 0 - 1"
    );
}
