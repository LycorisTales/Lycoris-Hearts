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
            purchasable: true,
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

/// One Run of the manager, taking the queue's next button the way
/// `World::set_tick` does before it hands it on.
fn step(manager: &mut WindowRuntime, tick: u64, sync: f32, auto: Option<u32>) {
    let input = manager.take_input();
    manager.run(tick, sync, input, auto);
}
use crate::message::window::{MessageBoxParam, WindowSeReason, box_kind};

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
        if matches!(subtype, 8 | 9) {
            // The shop's manager runs before its list, so it deletes the
            // list a Run after the Circle.
            step(&mut manager, 2, 1.0, None);
        }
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

/// The debug-room party script's id-13 window publishes the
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
    assert!(
        current.is_some_and(|card| card.party() == [1, 2, 3] && card.party_cursor == 1),
        "the current-party list opens on the second slot"
    );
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
    assert_eq!(manager.result, 0);
    step(&mut manager, 9, 1.0, None);
    manager.send(10, 13, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1, "the party change is reported");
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
    assert_eq!(manager.result, 1, "the result waits for the exit");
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
    window.warp_table_index = 1; // Written by the previous display step.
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

/// The world display adopts its base and goal icons at frame-in and publishes
/// them with the map; a later seed leaves the open display alone.
#[test]
fn world_warp_publishes_the_icons_it_opened_with() {
    let region = super::super::warp::WarpRegion {
        points: vec![super::super::warp::WarpPoint {
            id: 20,
            map: 43,
            x: 40,
            y: 7,
            radius: 1,
            kind: 5,
            bearing: 0,
            floor: 0,
            arrow: 0,
            cover: 0,
        }],
        name_rmf: std::sync::Arc::from(Vec::new()),
    };
    let icons = super::super::warp::WarpIcons::new(&region, 500, [0, 0, 20, 0]);
    assert!(icons.slots[2].is_some());
    let mut manager = field_manager();
    manager.set_warp_icons_seed(icons);
    manager.set_warp_region(Some(region), Vec::new(), vec![None]);
    assert!(manager.send(0, 18, message::START, None));
    manager.set_warp_session(500, false, false);
    assert!(manager.send(0, 18, message::OPEN, None));
    let mut published = None;
    for tick in 1..=30 {
        step(&mut manager, tick, 1.0, None);
        published = manager.publish().warp;
        if published.is_some() {
            break;
        }
    }
    assert_eq!(published.expect("the world map is on").icons, icons);
    manager.set_warp_icons_seed(super::super::warp::WarpIcons::EMPTY);
    assert_eq!(
        manager.publish().warp.map(|warp| warp.icons),
        Some(icons),
        "the icons are built when the display opens"
    );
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

fn open_plain_box(manager: &mut WindowRuntime) {
    let param = WindowParam::MessageBox(MessageBoxParam {
        kind: box_kind::PLAIN,
        open_se_bank: 0xFFFF,
        ..MessageBoxParam::defaults()
    });
    assert!(manager.send(0, 9, message::START, Some(&param)));
    assert!(manager.send(0, 9, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, 9, message::OPEN, None));
}

fn box_stage_of(manager: &WindowRuntime) -> u32 {
    match &manager.get(9).expect("the message box").state {
        WindowProcessState::MessageBox(window) => window.stage,
        _ => panic!("window 9 is a message box"),
    }
}

/// The money card reads the new-press pad word itself and clears nothing, so
/// a box opened after it still gets the press: as the real pad words and as
/// the queued Confirm.
#[test]
fn money_card_leaves_the_press_for_a_later_message_box() {
    for real_pad in [true, false] {
        let mut manager = field_manager();
        assert!(manager.send(0, 2, message::START, None));
        let WindowProcessState::CampStyle(window) = &mut manager.processes[0].state else {
            panic!("the money card uses the camp-style manager");
        };
        window.paf_durations[0] =
            Some(super::super::window_camp::CampPafDuration { entry: 2, exit: 2 });
        assert!(manager.send(0, 2, message::OPEN, None));
        open_plain_box(&mut manager);
        for tick in 1..=22 {
            step(&mut manager, tick, 1.0, None);
        }
        assert_eq!(box_stage_of(&manager), window::box_stage::ACTIVE);
        if real_pad {
            manager.set_save_load_pad(crate::pad::CROSS, crate::pad::CROSS);
            manager.set_held_pad(crate::pad::CROSS);
            manager.run(23, 1.0, None, None);
        } else {
            manager.run(23, 1.0, Some(WindowInput::Confirm), None);
        }
        assert_eq!(
            box_stage_of(&manager),
            window::box_stage::CLOSING,
            "real pad words: {real_pad}"
        );
    }
}

/// The lottery card reads the new-press word itself: a window
/// opened earlier that takes the Run's one input cannot starve it.
#[test]
fn lottery_card_is_not_starved_by_an_earlier_window() {
    let mut manager = field_manager();
    let mut random = crate::rng::EngineRandom::from_seed(1);
    open_plain_box(&mut manager);
    assert!(manager.send(0, 12, message::START, None));
    assert!(manager.send(0, 12, message::OPEN, None));
    for tick in 1..=22 {
        manager.run_with_random(tick, 1.0, None, None, Some(&mut random));
    }
    assert_eq!(box_stage_of(&manager), window::box_stage::ACTIVE);
    manager.set_save_load_pad(crate::pad::CROSS, crate::pad::CROSS);
    manager.run_with_random(23, 1.0, Some(WindowInput::Confirm), None, Some(&mut random));
    assert_eq!(box_stage_of(&manager), window::box_stage::CLOSING);
    let WindowProcessState::Lottery(lottery) = &manager.get(12).expect("the lottery").state else {
        panic!("window 12 is the lottery");
    };
    assert_eq!(lottery.revealed, 1, "the same press reveals the first card");
}

/// The scene deletes a window whose Run answers non-zero. The item-get
/// window answers 1 in the Run its exit animation ends with no failure talk,
/// and in the Run after the failure talk ended (state 4). The card closes
/// itself on Confirm; the failure talk follows only that close.
#[test]
fn a_finished_item_get_card_leaves_the_list_in_the_run_it_finishes() {
    use crate::message::field_item_get::TRANSITION_FRAMES;
    for granted in [true, false] {
        let mut manager = field_manager();
        assert!(manager.send(0, 10, message::START, None));
        let param = WindowParam::ItemGet {
            abstraction: 0,
            item: 42,
        };
        assert!(manager.send(0, 10, message::SET_PARAMETER, Some(&param)));
        assert!(manager.take_item_get_grant().is_some());
        manager.resolve_item_get_grant(granted);
        assert!(manager.send(0, 10, message::OPEN, None));
        manager.run(1, TRANSITION_FRAMES, None, None);
        manager.run(2, 1.0, Some(WindowInput::Confirm), None);
        manager.run(3, TRANSITION_FRAMES - 1.0, None, None);
        assert!(manager.get(10).is_some(), "the exit is still playing");
        manager.run(3, 1.0, None, None);
        if granted {
            assert!(
                manager.get(10).is_none(),
                "deleted in the Run its exit ended"
            );
        } else {
            assert!(manager.take_item_get_failure_talk());
            manager.run(4, 1.0, None, None);
            assert!(manager.get(10).is_some(), "the failure talk is up");
            manager.finish_item_get_failure_talk();
            assert!(manager.get(10).is_some());
            manager.run(5, 1.0, None, None);
            assert!(manager.get(10).is_none(), "state 4's Run answers 1");
        }
        assert_eq!(manager.closed, 1);
        assert!(manager.open_ids().is_empty());
        // The script's later poll and STOP find no window.
        manager.send(6, 10, message::PUBLISH_RESULT, None);
        assert_eq!(manager.result, WINDOW_RESULT_ABSENT);
        assert!(!manager.send(6, 10, message::STOP, None));
    }
}

/// A script CLOSE while the card is up deletes it: its exit plays and the
/// window ends with it, with no failure talk even when the grant failed.
#[test]
fn a_closed_item_get_card_ends_with_its_exit_and_no_failure_talk() {
    use crate::message::field_item_get::TRANSITION_FRAMES;
    let mut manager = field_manager();
    assert!(manager.send(0, 10, message::START, None));
    let param = WindowParam::ItemGet {
        abstraction: 0,
        item: 42,
    };
    assert!(manager.send(0, 10, message::SET_PARAMETER, Some(&param)));
    assert!(manager.take_item_get_grant().is_some());
    manager.resolve_item_get_grant(false);
    assert!(manager.send(0, 10, message::OPEN, None));
    manager.run(1, TRANSITION_FRAMES, None, None);
    assert!(manager.send(1, 10, message::CLOSE, None));
    manager.run(2, TRANSITION_FRAMES, None, None);
    manager.run(3, 1.0, None, None);
    assert!(!manager.take_item_get_failure_talk());
    assert!(manager.get(10).is_none());
}

/// A talk's name command: `cmd[4]` bit 3 sends window 5 START, the parameter
/// (y -0x8000, frames 0) and OPEN; a later source-0 command with bit 3 sends
/// it CLOSE. Hiding the map-name plate starts its disappearance (4 calls,
/// then the 60-unit exit ramp), and its Run answers 1 once state 0 is back,
/// so the list deletes it on the 64th Run.
#[test]
fn talk_name_command_routes_bit_3_to_window_5_until_its_close_deletes_it() {
    use crate::message::window_camp::MapNameSource;
    use crate::message::{NameWindow, SpeakerEntry};
    let mut manager = field_manager();
    manager.set_session(&[], 0, 12);
    let entry = SpeakerEntry {
        character: 3,
        variant: 0,
    };
    let name = NameWindow {
        mode: 9,
        window: 5,
        y: 96,
        message: 0,
        speaker: Some(0),
        name: Some([0x006C; 16]),
        flipped: false,
    };
    assert!(manager.talk_name_command(1, &name, Some(entry), Some(1), 2));
    assert!(manager.get(6).is_none(), "window 6 is not sent anything");
    manager.run(2, 1.0, None, None);
    let plate = manager.publish().map_name.expect("window 5's plate");
    assert_eq!((plate.x, plate.y), (-300, -208));
    assert_eq!(plate.text.source, MapNameSource::Talk);
    assert!(!plate.text.simple);
    assert_eq!(plate.text.character, 3);
    assert_eq!(plate.text.name, Some([0x006C; 16]));
    // Frames 0 hold until hidden.
    for tick in 3..400 {
        manager.run(tick, 1.0, None, None);
    }
    assert!(manager.publish().map_name.is_some());

    let hide = NameWindow { mode: 8, ..name };
    assert!(manager.talk_name_command(400, &hide, Some(entry), Some(1), 2));
    let mut runs = 0;
    while manager.get(5).is_some() {
        runs += 1;
        assert!(runs < 100, "the plate never left");
        manager.run(400 + runs, 1.0, None, None);
    }
    assert_eq!(runs, 64);
    assert!(manager.publish().map_name.is_none());
    assert!(!manager.publish().name_disp_routed);
}

/// The map-name plate: a plate shown on one map
/// answers 1 without Process once another map is displayed.
#[test]
fn a_map_name_plate_is_deleted_when_the_displayed_map_changes() {
    let mut manager = field_manager();
    manager.set_session(&[], 0, 12);
    assert!(manager.send(0, 5, message::START, None));
    assert!(manager.send(0, 5, message::OPEN, None));
    manager.run(1, 1.0, None, None);
    assert!(manager.publish().map_name.is_some());
    manager.set_session(&[], 0, 13);
    manager.run(2, 1.0, None, None);
    assert!(manager.get(5).is_none());
}

/// The party join/leave window: a joiner already in the party takes the abort
/// arm (abort flag 1, end state). That Run runs the end state (result 1,
/// member null) and answers 0; the next one answers the abort flag and the
/// list deletes it.
#[test]
fn the_event_party_abort_arm_is_deleted_one_run_after_its_answer() {
    let mut manager = field_manager();
    manager.set_session(&[7, 0, 0, 0, 0], 0, 1);
    assert!(manager.send(0, 20, message::START, None));
    let param = WindowParam::EventChrInOut {
        character: 7,
        flags: [false; 3],
    };
    assert!(manager.send(0, 20, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, 20, message::OPEN, None));
    // Init, Loading, then the pending frame-in and state_end.
    for tick in 1..=3 {
        manager.run(tick, 1.0, None, None);
    }
    manager.send(3, 20, message::PUBLISH_RESULT, None);
    assert_eq!(manager.result, 1);
    manager.run(4, 1.0, None, None);
    assert!(manager.get(20).is_none());
}

/// The event item-get window: an empty list takes state 4 with a countdown
/// of 2; its Run counts it down and answers 1 once it is negative, on its
/// third call.
#[test]
fn an_empty_event_item_window_is_deleted_on_its_third_win_run() {
    let mut manager = field_manager();
    assert!(manager.send(0, 24, message::START, None));
    assert!(manager.send(0, 24, message::OPEN, None));
    // Runs 1 and 2: Init and Loading. Run 3: frame-in and the first winRun.
    for tick in 1..=4 {
        manager.run(tick, 1.0, None, None);
        assert!(manager.get(24).is_some(), "Run {tick}");
    }
    manager.run(5, 1.0, None, None);
    assert!(manager.get(24).is_none());
}

/// The money window's frame-out latches its closing flag and starts the
/// card's exit; its Run answers 1 once the element count is back at 0.
#[test]
fn a_framed_out_money_window_is_deleted_when_its_card_has_left() {
    let mut manager = field_manager();
    assert!(manager.send(0, 2, message::START, None));
    let WindowProcessState::CampStyle(window) = &mut manager.processes[0].state else {
        panic!("the money card uses the camp-style manager");
    };
    window.paf_durations[0] =
        Some(super::super::window_camp::CampPafDuration { entry: 2, exit: 2 });
    assert!(manager.send(0, 2, message::OPEN, None));
    for tick in 1..=6 {
        manager.run(tick, 1.0, None, None);
    }
    assert!(manager.send(6, 2, message::CLOSE, None));
    manager.run(7, 1.0, None, None);
    assert!(manager.get(2).is_some(), "the card's exit is still playing");
    manager.run(8, 1.0, None, None);
    assert!(manager.get(2).is_none());
}

/// A camp-style window's init state: a failed manager setup answers -1.
#[test]
fn a_camp_window_without_a_manager_answers_its_first_run() {
    use super::super::window_camp::{CampStyleWindow, program};
    let mut window = CampStyleWindow::new(program(2), false);
    window.run_input(1.0, None, &mut Vec::new());
    assert!(window.run_answer);
    let mut built = CampStyleWindow::for_window(2);
    built.run_input(1.0, None, &mut Vec::new());
    assert!(!built.run_answer);
}

/// The warp window's end step, run by the window's destructor, sets a game
/// flag bit (5); the world applies it once.
#[test]
fn deleting_the_warp_window_reports_its_win_end() {
    let mut manager = field_manager();
    assert!(manager.send(0, 18, message::START, None));
    assert!(!manager.take_warp_manager_ended());
    assert!(manager.send(1, 18, message::STOP, None));
    assert!(manager.take_warp_manager_ended());
    assert!(!manager.take_warp_manager_ended());
}
