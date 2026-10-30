use super::*;

#[test]
fn replacement_child_accepts_buttons_after_reward_card_retires() -> std::io::Result<()> {
    use super::super::event_item_replace::{Phase, Replacement};
    use crate::inventory::{ItemInfo, PersonalInventory};
    use lycoris_formats::item_parameters::ItemParameters;
    let mut bytes = vec![0; 3 * 28];
    bytes[28 + 0x15] = 0x80;
    bytes[56 + 0x15] = 0x80;
    let table = ItemParameters::parse(&bytes, 3)?;
    let mut inv = PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    };
    inv.second[0] = ItemInfo([1, 0, 1, 0]);
    let mut window = CampStyleWindow::new(None, true);
    window.event_item_replacement = Some(Replacement::new(&[(2, 1)], &inv, &table)?);
    let mut se = Vec::new();
    window.run_input(9.0, None, &mut se);
    assert!(window.card.is_none());
    assert!(window.accepting_input() && window.accepts_input(WindowInput::Down));
    window.run_input_with_pad(1.0, Some(WindowInput::Confirm), &mut se, 0x4000);
    assert_eq!(window.event_item_replacement.unwrap().phase, Phase::Owned);
    assert_eq!(se.last().unwrap().id, 1);
    window.run_input_with_pad(1.0, Some(WindowInput::Cancel), &mut se, 0x2000);
    assert_eq!(
        window.event_item_replacement.unwrap().phase,
        Phase::Incoming
    );
    assert_eq!(se.last().unwrap().id, 2);
    window.run_input_with_pad(1.0, Some(WindowInput::Down), &mut se, 0x40);
    assert_eq!(window.event_item_replacement.unwrap().incoming_cursor, 1);
    let checkpoint = window;
    window.run_input_with_pad(1.0, Some(WindowInput::Down), &mut se, 0x40);
    assert_eq!(window.event_item_replacement.unwrap().incoming_cursor, 0);
    assert_eq!(
        checkpoint.event_item_replacement.unwrap().incoming_cursor,
        1
    );
    Ok(())
}

#[test]
fn the_finish_rule_needs_a_rise_and_a_fall() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::new(None, true);
    window.send(11);
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    for _ in 0..30 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(
        window.window_result(),
        CAMP_RESULT_RUNNING,
        "a count that never rises leaves the window running"
    );
    window.manager_elements = 1;
    window.run(1.0, false, &mut se);
    assert_eq!(window.peak, 1);
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    window.manager_elements = 0;
    window.run(1.0, false, &mut se);
    assert_eq!(window.peak, 0);
    assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
}

#[test]
fn the_map_name_plate_wipes_holds_and_fades() {
    let mut window = MapNameWindow {
        live_map: 163,
        ..MapNameWindow::default()
    };
    assert!(window.send(11));
    assert_eq!(window.plate_y, MAP_NAME_DEFAULT_Y);
    assert_eq!(window.frames, MAP_NAME_DEFAULT_FRAMES);
    // The first field: the wipe has moved one unit and the text is still
    // behind its eight-unit lead-in, so it draws nothing yet.
    window.process(1.0);
    let first = window.snapshot().unwrap_or_else(|| panic!("a live plate"));
    assert_eq!(first.phase, NamePlatePhase::Entering);
    assert_eq!(first.width, name_plate::WIDTH_PER_UNIT as i32);
    assert_eq!(
        first.text_alpha(),
        0.0,
        "the initial name plate remains transparent"
    );
    // The text ramp starts eight units behind zero and ends at +24, so
    // thirty-two more fields finish both ramps.
    for _ in 0..32 {
        window.process(1.0);
    }
    let held = window.snapshot().unwrap_or_else(|| panic!("a live plate"));
    assert_eq!(held.phase, NamePlatePhase::Holding);
    assert_eq!(held.width, name_plate::FULL_WIDTH);
    assert_eq!(held.text_alpha(), name_plate::TEXT_ALPHA);
    // The gradient runs 120 -> 24 across the plate, unmirrored.
    assert_eq!(held.plate_alpha[0], name_plate::PLATE_ALPHA[0]);
    assert_eq!(held.plate_alpha[1], 24, "120 + (-8.0 * 12)");
    // The hold runs the parameter's own duration, then the four-unit
    // pause, then the sixty-unit exit.
    for _ in 0..MAP_NAME_DEFAULT_FRAMES {
        window.process(1.0);
    }
    assert_eq!(window.phase, NamePlatePhase::Leaving);
    for _ in 0..(name_plate::EXIT_PAUSE as u32 + name_plate::EXIT_UNITS as u32) {
        window.process(1.0);
    }
    assert_eq!(window.phase, NamePlatePhase::Dead);
    assert!(window.snapshot().is_none());
}

#[test]
fn the_chr_in_out_window_requires_settled_animation_and_a_committed_mutation() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(20);
    let Some(row) = window.program else {
        panic!("window 20 has a program");
    };
    assert_eq!(row.manager, "event chr in out window manager");
    assert_eq!(row.finish, CampFinish::CardAnimation);
    assert_eq!(row.finish.input(), WindowInput::Confirm);
    window.paf_durations[2] = Some(CampPafDuration { entry: 9, exit: 9 });
    window.send(11);
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    window.run(1.0, false, &mut se);
    assert_eq!(
        window.manager_elements, 1,
        "entry creates one manager element"
    );
    // A Cross before the source member's ninth frame cannot finish the
    // notice. The same card state survives a checkpoint clone.
    for _ in 0..4 {
        window.run(1.0, false, &mut se);
    }
    let mut restored = window;
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(
        window.event_party.phase,
        super::super::event_party::Phase::In
    );
    assert_eq!(window.event_party.settled, Some(false));
    restored.run_input(1.0, Some(WindowInput::Confirm), &mut Vec::new());
    assert_eq!(window, restored);
    while window.card.is_some_and(|card| card.clock() < 9.0) {
        window.run(1.0, false, &mut se);
        restored.run(1.0, false, &mut Vec::new());
    }
    assert_eq!(window, restored);
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert!(window.event_party.pending.is_some());
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    window.resolve_event_party();
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_DONE);

    assert_eq!(
        window.arm,
        Some(crate::message::camp_windows::ChrInOutArm::InChrDisp)
    );
    assert_eq!(window.variant, 2);
    assert_eq!(
        se.iter()
            .map(|sound| (sound.bank, sound.id))
            .collect::<Vec<_>>(),
        vec![(0, 9)]
    );
}

#[test]
fn reward_cards_keep_their_visible_exit_until_native_completion() {
    for id in [23, 24] {
        let mut window = CampStyleWindow::for_window(id);
        window.paf_durations[0] = Some(CampPafDuration { entry: 2, exit: 5 });
        if id == 24 {
            window.queue_event_item(856, 1, false);
        }
        window.send(11);
        let mut sounds = Vec::new();
        for _ in 0..3 {
            window.run_input(1.0, None, &mut sounds);
        }
        if id == 24 {
            assert_eq!(window.take_event_item_grant(), Some((856, 1)));
            window.resolve_event_item_grant(true);
        }
        window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
        assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
        let card = window.camp_card().expect("acknowledged reward still draws");
        assert!(card.visible && card.exiting);
        assert_eq!(card.clock(), 0.0);
        assert!(!window.accepting_input());
        let sound_count = sounds.len();

        window.run_input(1.0, None, &mut sounds);
        window.send(12);
        assert_eq!(window.camp_card().unwrap().clock(), 1.0);
        for clock in 2..5 {
            window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
            let card = window
                .camp_card()
                .expect("exit has not reached its endpoint");
            assert!(card.visible && card.exiting);
            assert_eq!(card.clock(), clock as f32);
            assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
        }
        assert_eq!(
            sounds.len(),
            sound_count,
            "exit does not replay its open sound"
        );
        window.run_input(1.0, None, &mut sounds);
        assert!(window.camp_card().is_none());
        assert_eq!(window.manager_elements, 0);
        assert_eq!(
            window.window_result(),
            if id == 23 {
                CAMP_RESULT_DONE
            } else {
                CAMP_RESULT_IDLE
            }
        );
        window.run_input(1.0, None, &mut sounds);
        assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
    }
}

/// The point cursor confirms a route or cancels from native winRun.
#[test]
fn the_warp_window_answers_the_cursors_cancel() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(18);
    let Some(row) = window.program else {
        panic!("window 18 has a program");
    };
    assert_eq!(row.manager, "warp window manager");
    assert_eq!(row.finish, CampFinish::PointCursor);
    assert_eq!(
        row.finish.input(),
        WindowInput::Cancel,
        "the policy chooses the native cancel arm"
    );
    assert_eq!(
        (row.paf_slot, row.paf_id),
        (10, 5),
        "warp windows use their dedicated PAF slot"
    );
    assert_eq!(row.card, None, "winFrameIn builds a cursor, not a card");
    window.send(11);
    window.run(1.0, false, &mut se);
    assert_eq!(
        window.window_result(),
        CAMP_RESULT_RUNNING,
        "winInit writes no result of its own"
    );
    window.run(1.0, false, &mut se);
    window.run(1.0, false, &mut se);
    assert_eq!(window.manager_elements, 2, "entry builds two cursor parts");
    assert_eq!(window.warp_points(), Some([].as_slice()));
    assert_eq!(crate::message::warp::TEXTURE_MEMBERS[1], [53, 54, 55]);
    assert!(window.press_skip(1.0, &mut se));
    assert_eq!(window.window_result(), CAMP_RESULT_DONE);
    assert!(window.closed_by_policy);
}

#[test]
fn warp_accepted_selection_closes_input_and_emits_native_sound_once() {
    for (input, selected, sound, result) in [
        (
            WindowInput::Confirm,
            0,
            1,
            super::super::warp::result_for_point(4),
        ),
        (WindowInput::Cancel, 0, 2, CAMP_RESULT_DONE),
        (WindowInput::Confirm, -1, 3, CAMP_RESULT_RUNNING),
    ] {
        let mut window = CampStyleWindow::for_window(18);
        window.frame = camp_state::ON;
        window.result = CAMP_RESULT_RUNNING;
        window.warp_region = Some(1);
        window.set_warp_selected(&[4]);
        window.warp_table_index = selected;
        window.warp_cursor = if selected >= 0 { 0 } else { u8::MAX };
        window.warp_ring_active = selected >= 0;
        let mut se = Vec::new();
        window.run_warp(1.0, Some(input), &mut se);
        assert_eq!(window.result, result);
        assert_eq!(
            se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
            [(0, sound)]
        );
        if result != CAMP_RESULT_RUNNING {
            window.run_warp(1.0, Some(input), &mut se);
            assert_eq!(se.len(), 1, "USA OnPush clears display working byte+D8");
        }
    }
}

#[test]
fn event_item_grant_is_once_per_card_and_checkpoint_owned() {
    let mut window = CampStyleWindow::new(CAMP_PROGRAMS.iter().find(|p| p.window == 24), true);
    window.paf_durations[0] = Some(CampPafDuration { entry: 9, exit: 9 });
    window.queue_event_item(856, 1, false);
    window.state = BaseState::Run;
    window.flags = 1;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    window.win_run(1.0, None, &mut se);
    assert!(window.card.is_none());
    let before_grant = window;
    assert_eq!(window.take_event_item_grant(), Some((856, 1)));
    assert_eq!(window.take_event_item_grant(), None);
    window.resolve_event_item_grant(true);
    let after_grant = window;
    assert!(window.card.is_some());
    assert_eq!(window.take_event_item_grant(), None);
    for _ in 0..900 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(window.result, CAMP_RESULT_DONE);
    assert_eq!(window.take_event_item_grant(), None);
    let mut restored = before_grant;
    assert_eq!(restored.take_event_item_grant(), Some((856, 1)));
    restored.resolve_event_item_grant(true);
    assert_eq!(restored, after_grant);
}

#[test]
fn event_item_queue_splits_equipment_and_preserves_all_refusals() {
    let mut window = CampStyleWindow::new(CAMP_PROGRAMS.iter().find(|p| p.window == 24), true);
    window.queue_event_item(856, 60, false);
    window.queue_event_item(856, 50, false);
    window.queue_event_item(100, 8, true);
    assert_eq!(
        window.event_items,
        [(856, 99), (100, 1), (100, 1), (100, 1), (100, 1)]
    );
    window.state = BaseState::Run;
    window.flags = 1;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    for _ in 0..5 {
        window.win_run(1.0, None, &mut se);
        assert!(window.take_event_item_grant().is_some());
        window.resolve_event_item_grant(false);
    }
    window.win_run(1.0, None, &mut se);
    assert_eq!(window.event_items_len, 5);
    assert_eq!(window.event_items_cursor, 0);
    assert!(window.event_item_refused);
}

#[test]
fn chooser_child_exit_pauses_parent_and_survives_restore() {
    use super::super::event_party::Phase;
    let mut window = CampStyleWindow::for_window(20);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.selected_party = [1, 2, 3, 4];
    window.party_len = 4;
    window.send(11);
    let mut se = Vec::new();
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    window.event_party.phase = Phase::Confirm;
    window.variant = super::super::camp_windows::PARTY_LIST_VARIANT;
    window.party_edit_slot = 0;
    window.party_confirm_cursor = 0;
    window.paf_durations[usize::from(super::super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)] =
        Some(CampPafDuration {
            entry: 11,
            exit: 11,
        });
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert!(window.party_confirm_exiting);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    assert_eq!(
        window.event_party.outgoing, 0,
        "selector parent has not latched child yet"
    );
    for _ in 0..5 {
        window.run_input(1.0, None, &mut se);
    }
    let mut restored = window;
    for _ in 0..5 {
        window.run_input(1.0, None, &mut se);
        restored.run_input(1.0, None, &mut Vec::new());
    }
    assert_eq!(window, restored);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    window.run_input(1.0, None, &mut se);
    assert_eq!(
        window.event_party.phase,
        Phase::Out,
        "state_select advances only after the 11-frame child exit"
    );
    assert_eq!(window.event_party.outgoing, 1);
    assert!(
        window.event_party.pending.is_none(),
        "no mutation before notice phases"
    );
}

#[test]
fn castle_warp_base_steps_floors_and_slides_the_number() {
    let mut window = CampStyleWindow::for_window(18);
    window.frame = camp_state::ON;
    window.result = CAMP_RESULT_RUNNING;
    window.warp_region = Some(2);
    let mut base = crate::world::game_mode::MapCamp::new(0);
    base.region = Some(2);
    base.floor = 1;
    base.floor_number = Some(crate::world::game_mode::FloorNumber::new(1));
    window.warp_base = Some(base);
    let mut se = Vec::new();
    window.run_warp(1.0, Some(WindowInput::Up), &mut se);
    assert_eq!(
        se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
        [(0, 15)],
        "PlayWinMoveSound"
    );
    let base = window.warp_base.unwrap();
    assert_eq!(base.floor, 2);
    let number = base.floor_number.unwrap();
    assert_eq!((number.shown, number.wanted), (1, 2));
    assert_eq!(number.slide().map(|(id, _)| id), Some(0x2A4));
    assert_eq!(number.plan(), None);

    // Town has no floors: Up is ignored by the base arm.
    let mut window = CampStyleWindow::for_window(18);
    window.frame = camp_state::ON;
    window.result = CAMP_RESULT_RUNNING;
    window.warp_region = Some(0);
    let mut base = crate::world::game_mode::MapCamp::new(0);
    base.region = Some(0);
    window.warp_base = Some(base);
    let mut se = Vec::new();
    window.run_warp(1.0, Some(WindowInput::Up), &mut se);
    assert!(se.is_empty());
    assert_eq!(window.warp_base.unwrap().floor, 0);
}

/// CPartyNowListWindow::Init USA39F318 opens on the second slot, and
/// CPartyChrParamWindow::Update USA39DB10 fills from any personal record, so
/// the hero, who is off the friends list, still has an info row.
#[test]
fn party_select_opens_on_second_slot_and_shows_the_unlisted_hero() {
    use super::super::camp_windows::{PartyCharacterInfo, PartyFocus, PartyRosterEntry};
    let entry = |character: u16, level: u8| PartyRosterEntry {
        info: PartyCharacterInfo {
            character,
            level,
            ..PartyCharacterInfo::default()
        },
        ..PartyRosterEntry::default()
    };
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    window.set_party_roster_entries(&[entry(2, 5)], &[entry(1, 9)], 1);
    assert_eq!(
        window.recruited[..usize::from(window.recruited_len)],
        [0, 2],
        "CreatePartyList USA3A1900 lists only the friends"
    );
    window.flags = 1;
    window.send(11);
    assert_eq!(
        (window.party_focus, window.party_cursor),
        (PartyFocus::CurrentParty, 1)
    );
    assert_eq!(window.selected_info_character(), 2);
    window.party_cursor = 0;
    assert_eq!(window.selected_info_character(), 1);
    assert_eq!(
        window.party_character_info(1).map(|info| info.level),
        Some(9)
    );
}
