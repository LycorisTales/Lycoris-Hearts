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
fn constructor_initializes_window_state() {
    let window = CampStyleWindow::new(None, true);
    assert_eq!(window.show, camp_state::ON, "+0x0C = 2");
    assert_eq!(window.frame, camp_state::IDLE, "+0x10 = 0");
    assert_eq!(window.result, -1, "+0x14 = -1");
    assert_eq!(window.index_number, 0, "+0x18 = 0");
    assert_eq!(window.item_num, -1, "+0x1C = -1");
    assert_eq!(window.emotion_num, -1, "+0x20 = -1");
    assert_eq!(window.peak, 0, "+0x24 = 0");
    assert_eq!(window.flags, 0, "the three bits are cleared");
    assert_eq!(window.state, BaseState::Init);
    assert_eq!(BaseState::Init.name(), "init");
    assert_eq!(BaseState::Loading.name(), "loading");
    assert_eq!(BaseState::Run.name(), "run");
}

#[test]
fn frame_in_moves_the_result_word() {
    let mut window = CampStyleWindow::new(None, true);
    assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
    assert!(window.send(11), "message 11 reaches OnFrameIn (+0x2C)");
    assert_eq!(
        window.window_result(),
        CAMP_RESULT_RUNNING,
        "opening changes the result from idle to running"
    );

    assert_eq!(window.frame, camp_state::PENDING_ON);
}

#[test]
fn the_three_base_states_walk_in_two_runs() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::new(None, true);
    window.send(11);
    assert_eq!(window.state, BaseState::Init);
    window.run(1.0, false, &mut se);
    assert_eq!(window.state, BaseState::Loading);
    assert!(!window.data_loaded());
    window.run(1.0, false, &mut se);
    assert_eq!(window.state, BaseState::Run);
    assert!(window.data_loaded(), "+0x34 bit 0");
    assert!(window.load_check(), "the load check starts");

    window.run(1.0, false, &mut se);
    assert_eq!(window.frame, camp_state::ON);
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
}

#[test]
fn a_manager_less_window_never_advances() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::new(None, false);
    for _ in 0..10 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(window.state, BaseState::Init);
    assert!(!window.data_loaded());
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
fn the_item_get_window_publishes_minus_one_zero_one() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(24);
    window.paf_durations[0] = Some(CampPafDuration { entry: 9, exit: 9 });
    window.queue_event_item(856, 1, false);
    window.send(11);
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_IDLE, "winInit");
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING, "winLoading");
    window.run(1.0, false, &mut se);
    assert_eq!(window.frame, camp_state::ON);
    assert_eq!(window.manager_elements, 1, "manager precedes notice");
    assert_eq!(window.take_event_item_grant(), Some((856, 1)));
    window.resolve_event_item_grant(true);
    for _ in 0..600 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(se.first().map(|r| (r.bank, r.id)), Some((0, 6)));
    window.run(9.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_DONE, "queue exhausted");
    window.run(1.0, false, &mut se);
    assert_eq!(
        window.window_result(),
        CAMP_RESULT_DONE,
        "result stays until frame-out"
    );
    window.send(12);
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
}

/// The card's skip button ends the dwell at once — the same cross bit the
/// message box reads — and the policy's press is that button.
#[test]
fn the_policy_presses_the_cards_skip_button() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(23);
    window.paf_durations[0] = Some(CampPafDuration { entry: 9, exit: 9 });
    assert_eq!(
        window.program.map(|row| row.manager),
        Some("frend get window manager")
    );
    window.send(11);
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    assert!(window.accepting_input(), "the card is working");
    assert!(window.close_due(0));
    assert!(window.press_skip(1.0, &mut se));
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    assert!(window.card_exiting);
    assert!(window.closed_by_policy);
    assert!(!window.press_skip(1.0, &mut se), "the exit owns the card");
    window.run(9.0, false, &mut se);
    assert_eq!(window.window_result(), CAMP_RESULT_DONE);
    assert_eq!(
        se.iter()
            .filter(|request| (request.bank, request.id) == (0, 11))
            .count(),
        1,
        "play frend get sound,"
    );
}

#[test]
fn the_money_window_has_the_same_shape() {
    let Some(row) = program(2) else {
        panic!("window 2 has a program");
    };
    assert_eq!(row.manager, "money window manager");
    let Some(card) = row.card else {
        panic!("money card");
    };
    assert_eq!(
        (card.setup_paf, card.entry_paf, card.exit_paf),
        (170, 172, 174)
    );
}

#[test]
fn suspend_and_the_status_byte() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::new(None, true);
    assert_eq!(window.window_status(), 1, "+0x0C = 2 is bit 0");
    assert!(window.send(8));
    assert!(window.suspended());
    assert_eq!(window.window_status(), 3);
    let before = window;
    window.run(1.0, false, &mut se);
    assert_eq!(
        window.state, before.state,
        "a suspended window keeps its state"
    );
    assert!(window.send(9));
    assert!(!window.suspended());
    assert_eq!(window.window_status(), 1);
    assert!(window.send(4), "message 4 is OnHide");
    assert_eq!(window.show, camp_state::OFF);
    assert_eq!(window.window_status(), 0, "+0x0C = -2 clears bit 0");
}

#[test]
fn send_message_answers_the_jump_table() {
    let mut window = CampStyleWindow::new(None, true);
    for message in [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 1000, 1001] {
        assert!(window.send(message), "message {message} is mapped");
    }
    for message in [0, 1, 14, 999, 1002] {
        assert!(!window.send(message), "message {message} is not");
    }
}

#[test]
fn message_two_is_stop_load_check() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::new(None, true);
    window.run(1.0, false, &mut se);
    window.run(1.0, false, &mut se);
    assert!(window.load_check());
    assert!(window.send(2));
    assert!(!window.load_check());
}

#[test]
fn the_programs_have_named_managers_and_sound_banks() {
    for row in CAMP_PROGRAMS {
        assert!(!row.manager.is_empty());
        if let Some(card) = row.card {
            assert_eq!(card.se_bank, 0, "{} plays bank 0", card.class);
        }
    }
    assert_eq!(CARD_SKIP_PAD_BIT, 0x4000);
}

#[test]
fn the_map_name_window_shows_and_hides() {
    let mut window = MapNameWindow {
        live_map: 163,
        ..MapNameWindow::default()
    };
    assert!(!window.visible);
    assert!(window.send(11));
    assert!(window.visible);
    // `Show` -> `Appear`: state 2, and `+0x1C` mirrors it.
    assert_eq!(window.phase, NamePlatePhase::Entering);
    assert_eq!(window.countdown, NamePlatePhase::Entering.word());
    window.run();
    window.run();
    assert_eq!(window.runs, 2);
    assert!(window.send(4));
    assert!(window.hidden);
    window.run();
    assert_eq!(window.runs, 2, "a hidden window does not step");
    assert!(
        !window.send(1),
        "message 1 is the manager's, not the class's"
    );

    assert_eq!(window.window_result(), NamePlatePhase::Entering.word() - 1);
    assert!(window.countdown_owned());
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
fn map_name_parameter_preserves_authored_position_and_resolves_native_sentinels() {
    let parameter = super::super::window::WindowParam::Name {
        character: 0,
        variant: 0,
        explicit_character: false,
        flag_1: true,
        attach_mode: 3,
        flag_7: false,
        words: [0x8000_8000, 0x0078_0000],
    };
    let mut window = MapNameWindow::default();
    window.set_parameter(Some(&parameter));
    assert!(window.show(754, true, window.mirror));
    assert_eq!((window.plate_x, window.plate_y), (407, -208));
    assert_eq!(window.frames, 120);
    assert_eq!(window.packet, 0);
    window.set_parameter(Some(&super::super::window::WindowParam::Name {
        character: 0,
        variant: 0,
        explicit_character: false,
        flag_1: true,
        attach_mode: 3,
        flag_7: false,
        words: [0x0000_0014, 0x0000_0007],
    }));
    assert!(window.show(740, true, window.mirror));
    assert_eq!((window.plate_x, window.plate_y), (20, 0));
    assert_eq!(window.frames, 0);
    assert_eq!(window.packet, 7);
}

#[test]
fn the_map_name_plate_x_is_shifted_not_squeezed() {
    let mut window = MapNameWindow::default();
    assert!(
        !window.show(1000, false, false),
        "map identifiers must be below 1000"
    );
    assert!(!window.visible);
    assert!(window.show(163, false, false));
    assert_eq!(window.plate_x, MAP_NAME_DEFAULT_X);
    assert_eq!(window.map, 163);
    let mut wide = MapNameWindow::default();
    assert!(wide.show(163, true, false));
    assert_eq!(wide.plate_x, -407, "-300 + -107");
    assert_ne!(
        f32::from(wide.plate_x),
        crate::message::window::WIDESCREEN_X_SCALE * f32::from(MAP_NAME_DEFAULT_X),
        "this class does not use message box window's 0x3FAACCCD"
    );
    let mut mirrored = MapNameWindow::default();
    assert!(mirrored.show(163, false, true));
    assert_eq!(
        mirrored.plate_x, 300,
        "mirroring reverses the plate position"
    );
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
fn a_full_party_turns_the_id_20_arm_into_the_list_selector() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(20);
    window.set_session(&[1, 2, 3, 4, 5], 0);
    window.set_parameter(Some(&crate::message::window::WindowParam::EventChrInOut {
        character: 9,
        flags: [false, false, false],
    }));
    window.send(11);
    for _ in 0..4 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(
        window.arm,
        Some(crate::message::camp_windows::ChrInOutArm::Select)
    );
    assert!(window.list_open(), "the selection state opens the list");
    let card = window.camp_card().unwrap_or_else(|| panic!("a live card"));
    assert_eq!(card.class, "party now list window");
    assert_eq!(card.party(), &[1, 2, 3, 4]);
    // Opening a list does not choose a member; child Yes is required.
    assert_eq!(window.list_decided(), None);

    assert_eq!(
        se.iter()
            .map(|sound| (sound.bank, sound.id))
            .collect::<Vec<_>>(),
        vec![(0, 15)]
    );
}

#[test]
fn party_notices_publish_idle_after_their_exit_animation() {
    use super::super::event_party::Phase;

    for (party, character, flags, variant) in [
        ([1, 0, 0, 0, 0], 2, [false, false, false], 2),
        ([1, 2, 0, 0, 0], 2, [false, true, false], 1),
        ([1, 2, 0, 0, 0], 0, [false, false, true], 3),
    ] {
        let mut window = CampStyleWindow::for_window(20);
        let mut sounds = Vec::new();
        window.set_session(&party, 0);
        window.set_parameter(Some(&crate::message::window::WindowParam::EventChrInOut {
            character,
            flags,
        }));
        window.paf_durations[variant] = Some(CampPafDuration { entry: 2, exit: 5 });
        window.send(11);
        for _ in 0..6 {
            window.run_input(1.0, None, &mut sounds);
        }
        window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
        if window.event_party.phase == Phase::In {
            // A departure without an incoming member has no second prompt.
            window.run_input(1.0, None, &mut sounds);
        }
        assert!(window.event_party.pending.is_some());
        assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
        window.resolve_event_party();
        window.run_input(1.0, None, &mut sounds);
        assert_eq!(window.window_result(), CAMP_RESULT_DONE);
        assert!(window.card_exiting);
        assert!(!window.accepting_input());
        assert_eq!(window.variant as usize, variant);

        window.run_input(1.0, None, &mut sounds);
        window.send(12);
        assert_eq!(f32::from_bits(window.card_exit_clock_bits), 1.0);
        for _ in 0..3 {
            window.run_input(1.0, None, &mut sounds);
            assert_eq!(window.window_result(), CAMP_RESULT_DONE);
            assert!(window.camp_card().is_some());
        }
        window.run_input(1.0, None, &mut sounds);
        assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
        assert!(window.camp_card().is_none());
        assert_eq!(window.manager_elements, 0);
        window.run_input(1.0, None, &mut sounds);
        assert_eq!(window.window_result(), CAMP_RESULT_IDLE);
    }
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

#[test]
fn the_next_event_reward_waits_for_exit_and_restores_at_the_same_clock() {
    let mut window = CampStyleWindow::for_window(24);
    window.paf_durations[0] = Some(CampPafDuration { entry: 2, exit: 5 });
    window.queue_event_item(856, 1, false);
    window.queue_event_item(100, 1, true);
    window.send(11);
    let mut sounds = Vec::new();
    for _ in 0..3 {
        window.run_input(1.0, None, &mut sounds);
    }
    assert_eq!(window.take_event_item_grant(), Some((856, 1)));
    window.resolve_event_item_grant(true);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
    window.run_input(2.0, None, &mut sounds);
    assert_eq!(window.take_event_item_grant(), None);
    let checkpoint = window;
    window.run_input(2.0, Some(WindowInput::Confirm), &mut sounds);
    assert_eq!(window.camp_card().unwrap().clock(), 4.0);
    assert_eq!(window.take_event_item_grant(), None);
    window.run_input(1.0, None, &mut sounds);
    assert!(window.camp_card().is_none());
    assert_eq!(window.take_event_item_grant(), Some((100, 1)));

    let mut restored = checkpoint;
    restored.run_input(2.0, Some(WindowInput::Confirm), &mut sounds);
    assert_eq!(restored.take_event_item_grant(), None);
    restored.run_input(1.0, None, &mut sounds);
    assert_eq!(restored.take_event_item_grant(), Some((100, 1)));
    assert_eq!(restored, window);
    restored.resolve_event_item_grant(true);
    let next = restored.camp_card().unwrap();
    assert!(!next.exiting && next.visible);
    assert_eq!(next.item, 100);
    assert_eq!(next.clock(), 0.0);
    assert_eq!(restored.take_event_item_grant(), None);
}

#[test]
fn the_party_selector_dispatches_keepse_for_cursor_and_decisions() {
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    window.set_party_roster(&[3, 4], 1);
    window.send(11);
    for _ in 0..3 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(
        se.iter().map(|request| request.id).collect::<Vec<_>>(),
        vec![15],
        "PlayWinMoveSound opens the selector"
    );
    se.clear();

    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(
        se.iter().map(|request| request.id).collect::<Vec<_>>(),
        vec![0, 1, 0, 1, 2],
        "cursor, OK and cancel callbacks keep their USA retail IDs"
    );
}

#[test]
fn the_money_window_rolls_instead_of_dwelling() {
    use crate::message::camp_windows::money_status;
    let mut se = Vec::new();
    let mut window = CampStyleWindow::for_window(2);
    let Some(row) = window.program else {
        panic!("window 2 has a program");
    };
    assert_eq!(row.finish, CampFinish::MoneyRoll);
    assert!(!row.finish.presses_for_policy());
    window.set_session(&[1, 0, 0, 0, 0], 1000);
    window.paf_durations[0] = Some(CampPafDuration { entry: 9, exit: 9 });
    window.send(11);
    window.run(1.0, false, &mut se);
    window.run(1.0, false, &mut se);
    for _ in 0..5 {
        window.run(1.0, false, &mut se);
    }
    let mut restored = window;
    assert_eq!(window.window_result(), money_status::ENTERING);
    for _ in 0..4 {
        window.run(1.0, false, &mut se);
        restored.run(1.0, false, &mut Vec::new());
    }
    assert_eq!(window, restored, "checkpoint preserves the live PAF clock");
    assert_eq!(window.window_result(), money_status::ENTERING);
    window.run(1.0, false, &mut se);
    assert_eq!(window.money_shown, 1000);
    assert_eq!(window.window_result(), money_status::SETTLED_ANIMATION);
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), money_status::DONE);
    // The script then changes the money and the card rolls to it.
    window.money_target = 2000;
    window.run(1.0, false, &mut se);
    assert_eq!(window.money_shown, 1000, "retain native 30 Hz Work cadence");
    assert!(se.is_empty());
    window.run(1.0, false, &mut se);
    assert_eq!(window.window_result(), money_status::ROLLING);
    assert_eq!(window.money_shown, 1100);
    assert_eq!(
        se.iter()
            .map(|sound| (sound.bank, sound.id))
            .collect::<Vec<_>>(),
        vec![(0, 15)],
        "increasing money plays the count-up sound"
    );
    // The card is still live: nothing in `Work` ends it.
    assert!(window.card.is_some());
    // Console video: 100 -> 9,999,999 takes 71 updates / 142 fields.
    window.money_shown = 100;
    window.money_target = 9_999_999;
    window.money_roll_phase = 0;
    se.clear();
    for _ in 0..141 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(window.money_shown, 9_999_998);
    window.run(1.0, false, &mut se);
    assert_eq!(window.money_shown, 9_999_999);
    assert_eq!(se.len(), 71);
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
fn warp_point_animation_follows_child_lifetime_through_accepted_input_and_reopen() {
    let mut window = CampStyleWindow::for_window(18);
    let mut se = Vec::new();
    window.run_input(1., None, &mut se);
    assert_eq!(window.warp_animation_clock_bits, 0);
    window.send(11);
    for _ in 0..3 {
        window.run_input(1., None, &mut se);
    }
    window.set_warp_selected(&[3]);
    window.warp_table_index = 0;
    let before = f32::from_bits(window.warp_animation_clock_bits);
    window.run_input(1., Some(WindowInput::Confirm), &mut se);
    window.run_input(0.5, None, &mut se);
    assert_eq!(
        f32::from_bits(window.warp_animation_clock_bits),
        before + 1.5,
        "the display still animates while the source script fades it out"
    );
    window.send(12);
    let after = window.warp_animation_clock_bits;
    for _ in 0..4 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(window.warp_animation_clock_bits, after);
    window.send(11);
    assert_eq!(
        window.warp_animation_clock_bits, 0,
        "new children start their own clocks"
    );
    window.run_input(1., None, &mut se);
    assert_eq!(f32::from_bits(window.warp_animation_clock_bits), 1.);
}

#[test]
fn warp_frame_out_retires_children_before_native_idle_result_and_reopens() {
    // USA800/4 loops at 05E0 until GetWindowResult(18) == -1 after
    // message12. Both confirmation and cancellation pass this same loop.
    for input in [WindowInput::Confirm, WindowInput::Cancel] {
        let mut window = CampStyleWindow::for_window(18);
        let mut se = Vec::new();
        window.send(11);
        for _ in 0..3 {
            window.run_input(1.0, None, &mut se);
        }
        window.set_warp_selected(&[3]);
        window.warp_table_index = 0;
        window.run_input(1.0, Some(input), &mut se);
        let answer = window.result;
        assert_eq!(answer, if input == WindowInput::Confirm { 5 } else { 1 });
        assert_eq!(window.manager_elements, 2);
        window.send(12);
        assert_eq!(
            window.manager_elements, 1,
            "free cursor deleted immediately"
        );
        window.run_input(1.0, None, &mut se);
        assert_eq!(
            window.manager_elements, 0,
            "map display retired by manager Run"
        );
        assert_eq!(window.result, answer, "finish check precedes manager Run");
        window.run_input(1.0, None, &mut se);
        assert_eq!(
            window.result, CAMP_RESULT_IDLE,
            "source script may continue after close"
        );
        assert_eq!(
            se.len(),
            1,
            "closing never repeats accepted confirmation or cancel"
        );
        window.send(11);
        window.run_input(1.0, None, &mut se);
        assert_eq!(window.result, CAMP_RESULT_RUNNING);
        assert_eq!(window.manager_elements, 2);
        assert_eq!(window.manager_retiring, 0);
    }
}

#[test]
fn warp_point_sound_follows_ring_lifetime_through_hover_move_and_silent_reopen() {
    let mut window = CampStyleWindow::for_window(18);
    window.set_warp_session(500, false, false);
    window.warp_point = 4;
    window.set_warp_selected(&[4, 7]);
    window.set_warp_navigable(&[4, 7]);
    window.set_warp_geometry(&[[72, -147, 15], [120, -147, 15]]);
    let mut se = Vec::new();
    window.send(11);
    for _ in 0..8 {
        window.run_input(1., None, &mut se);
    }
    let hover = WindowSe {
        bank: 0,
        id: 0,
        reason: WindowSeReason::CampCursor,
    };
    assert_eq!(
        se,
        [],
        "SetSpriteStatus builds the opening ring silently; dwelling stays quiet"
    );
    assert!(window.warp_ring_active);

    window.warp_analog = true;
    window.warp_axis = [90, 0];
    for _ in 0..3 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(window.warp_cursor_position(), Some([87., -147.]));
    assert_eq!(window.warp_cursor, u8::MAX);
    assert!(
        window.warp_ring_active,
        "native ring update precedes hover clearing"
    );
    window.run_input(1., None, &mut se);
    assert!(!window.warp_ring_active);
    for _ in 0..3 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(window.warp_move_remaining(), 4.);
    assert_eq!(se, [], "entering a radius waits for SetMove(4) to settle");
    window.warp_axis = [0; 2];
    for _ in 0..3 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(se, []);
    window.run_input(1., None, &mut se);
    assert_eq!(se, [hover]);

    window.run_input(1., Some(WindowInput::PreviousTab), &mut se);
    assert_eq!(window.warp_move_remaining(), 6.);
    assert!(!window.warp_ring_active);
    let checkpoint = window;
    for _ in 0..5 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(se, [hover], "shoulder move waits six native frames");
    window.run_input(1., None, &mut se);
    assert_eq!(se, [hover, hover]);
    let mut restored = checkpoint;
    let mut replay_se = Vec::new();
    for _ in 0..6 {
        restored.run_input(1., None, &mut replay_se);
    }
    assert_eq!(restored, window);
    assert_eq!(
        replay_se,
        [hover],
        "restored move emits the same sound once"
    );

    window.send(12);
    assert!(!window.warp_ring_active);
    for _ in 0..2 {
        window.run_input(1., None, &mut se);
    }
    window.send(11);
    for _ in 0..4 {
        window.run_input(1., None, &mut se);
    }
    assert_eq!(se, [hover, hover], "reopening builds a fresh ring silently");
    assert!(window.warp_ring_active);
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

/// Native PAF8 is the simulation's animation source. These lengths are
/// read from the original USA archive, including the chooser child; they
/// are not inferred from rendered frames or the old first-Work shortcut.
#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE"]
fn actual_usa_camp_paf_members_supply_animation_completion() -> std::io::Result<()> {
    use lycoris_formats::{paf, source};
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| std::io::Error::other("set LYCORIS_GAME_SOURCE to the game source"))?;
    let source = source::open_source(&path, source::DEFAULT_READ_LIMIT)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), u32::from(CAMP_PAF_ID), 32 * 1024 * 1024)?
        .ok_or_else(|| std::io::Error::other("camp PAF8 missing"))?;
    let mut money = CampStyleWindow::for_window(2);
    money.install_paf_archive(&archive, false)?;
    assert_eq!(
        money.active_paf_duration(),
        Some(CampPafDuration { entry: 9, exit: 9 })
    );
    for id in [23, 24] {
        let mut reward = CampStyleWindow::for_window(id);
        reward.install_paf_archive(&archive, false)?;
        assert_eq!(
            reward.active_paf_duration(),
            Some(CampPafDuration {
                entry: if id == 23 { 9 } else { 11 },
                exit: if id == 23 { 9 } else { 11 },
            })
        );
    }
    let mut party = CampStyleWindow::for_window(20);
    party.install_paf_archive(&archive, false)?;
    party.variant = 2;
    assert_eq!(
        party.active_paf_duration(),
        Some(CampPafDuration { entry: 9, exit: 9 })
    );
    party.variant = super::super::camp_windows::PARTY_LIST_VARIANT;
    assert_eq!(
        party.active_paf_duration(),
        Some(CampPafDuration { entry: 9, exit: 9 })
    );
    let mut chooser = CampStyleWindow::for_window(13);
    chooser.install_paf_archive(&archive, false)?;
    chooser.variant = super::super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT;
    assert_eq!(
        chooser.active_paf_duration(),
        Some(CampPafDuration {
            entry: 11,
            exit: 11
        })
    );
    Ok(())
}

/// Each class selects its own PAF slot and archive.
#[test]
fn the_camp_paf_slots_are_the_managers_own() {
    for row in CAMP_PROGRAMS {
        let expected = if row.window == 18 { (10, 5) } else { (14, 8) };
        assert_eq!(
            (row.paf_slot, row.paf_id),
            expected,
            "{} PAF selection",
            row.manager
        );
    }
    assert_eq!(CAMP_PAF_SLOT, 14);
    assert_eq!(CAMP_PAF_ID, 8);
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
fn chooser_cancel_waits_for_child_exit_and_keeps_party_untouched() {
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
    window.paf_durations[usize::from(super::super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)] =
        Some(CampPafDuration {
            entry: 11,
            exit: 11,
        });
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    for _ in 0..10 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(window.event_party.phase, Phase::Confirm);
    assert!(window.party_confirm_exiting);
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.event_party.phase, Phase::Select);
    assert_eq!(window.event_party.outgoing, 0);
    assert_eq!(window.selected_party, [1, 2, 3, 4]);
    assert!(window.event_party.pending.is_none());
}
