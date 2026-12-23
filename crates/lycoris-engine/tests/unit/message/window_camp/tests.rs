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

/// Window 5 with the script's sentinel parameter (x and y -0x8000, frames
/// 0xFFFF, packet 7), shown on map 163.
fn map_name_window_shown(mirror: bool, widescreen: bool) -> MapNameWindow {
    use super::super::window::NameDispParam;
    let mut window = MapNameWindow {
        live_map: 163,
        widescreen,
        ..MapNameWindow::default()
    };
    window.set_name_parameter(
        &NameDispParam {
            mirror,
            x: i16::MIN,
            y: i16::MIN,
            frames: 0xFFFF,
            simple: true,
            simple_file: 3,
            simple_packet: 7,
            ..NameDispParam::default()
        },
        MapNameSource::Script,
    );
    assert!(window.send(11));
    window
}

fn map_name_plate(window: &MapNameWindow) -> (i32, [u8; 2], f32, u8) {
    let plate = window.snapshot().unwrap_or_else(|| panic!("a live plate"));
    (
        plate.width,
        plate.plate_alpha,
        plate.text_alpha(),
        plate.shadow_alpha,
    )
}

#[test]
fn an_empty_primary_slot_ends_each_live_map_title_phase_before_it_steps() {
    let entering = map_name_window_shown(false, false);
    let mut holding = entering;
    for _ in 0..32 {
        assert_eq!(holding.run(), 0);
    }
    let mut leaving = holding;
    leaving.hide();
    for mut window in [entering, holding, leaving] {
        window.live_map = 0;
        let before = window;
        assert_eq!(window.run(), 1);
        assert_eq!(window, before);
    }
}

#[test]
fn a_suspended_map_title_checks_the_current_slot_only_when_resumed() {
    let mut window = map_name_window_shown(false, false);
    assert!(window.send(8));
    window.live_map = 0;
    let paused = window;
    assert_eq!(window.run(), 0);
    assert_eq!(window, paused);
    assert!(window.send(9));
    assert_eq!(window.run(), 1);

    let mut restored = paused;
    restored.live_map = restored.map;
    assert!(restored.send(9));
    assert_eq!(restored.run(), 0);
    assert_eq!(restored.runs, 1);
}

/// The field map name window's show and the name plate's process at sync
/// count 1, every value in the EE's arithmetic (mul.s truncates, div.s rounds
/// to nearest).
#[test]
fn the_map_name_plate_wipes_holds_and_fades() {
    let mut window = map_name_window_shown(false, false);
    assert_eq!(
        (window.plate_x, window.plate_y, window.frames),
        (
            MAP_NAME_DEFAULT_X,
            MAP_NAME_DEFAULT_Y,
            MAP_NAME_DEFAULT_FRAMES
        )
    );
    // Init: a zero-width sprite with alpha-0 corners.
    assert_eq!(map_name_plate(&window), (0, [0, 0], 0.0, 0));
    assert_eq!(window.window_result(), 1, "state 2 answers 1");
    // Run 1: wipe 1 -> 21.333334 texels; left 1 * (120 / 12), right
    // 1 * ((120 - 8) / 12); the text ramp is still at -7.
    assert_eq!(window.run(), 0);
    assert_eq!(map_name_plate(&window), (21, [10, 9], 0.0, 0));
    for _ in 1..6 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (128, [60, 36], 0.0, 0));
    // Run 9: the text ramp reaches 1 -> (128 / 24) * 1 = 5, shadow 0.4 * 5.
    for _ in 6..9 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (192, [90, 36], 5.0, 2));
    for _ in 9..12 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (256, [120, 24], 21.0, 8));
    // Run 32: the text ramp reaches 24. 128 / 24 rounds to 0x40AAAAAB and
    // times 24 chops to exactly 128; the same Run makes the state 3.
    for _ in 12..31 {
        window.run();
    }
    assert_eq!(window.phase, NamePlatePhase::Entering);
    window.run();
    assert_eq!(window.phase, NamePlatePhase::Holding);
    assert_eq!(map_name_plate(&window), (256, [120, 24], 128.0, 51));
    assert_eq!(window.window_status(), 1, "the hold shows the window");
    // The hold is the parameter's 120 units: Disappear on Run 152.
    for _ in 32..151 {
        window.run();
    }
    assert_eq!(window.phase, NamePlatePhase::Holding);
    window.run();
    assert_eq!(window.phase, NamePlatePhase::Leaving);
    // Three more calls only count the delay down.
    for _ in 0..3 {
        assert_eq!(window.run(), 0);
        assert_eq!(map_name_plate(&window), (256, [120, 24], 128.0, 51));
    }
    // Run 156 arms both ramps at 60 and takes their first step: left
    // 59 * (120 / 60), right 59 * (24 / 60), text (128 / 60) * 59.
    window.run();
    assert_eq!(map_name_plate(&window), (256, [118, 23], 125.0, 50));
    // Run 185: ramp 30.
    for _ in 156..185 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (256, [60, 12], 64.0, 25));
    // Run 215: the ramp reads 0 and the plate is still live (the test is a
    // strict less-than); Run 216 clears it and answers 1.
    for _ in 185..215 {
        assert_eq!(window.run(), 0);
    }
    assert_eq!(window.phase, NamePlatePhase::Leaving);
    assert_eq!(map_name_plate(&window), (256, [0, 0], 0.0, 0));
    assert_eq!(window.run(), 1);
    assert_eq!(window.phase, NamePlatePhase::Dead);
    assert!(window.snapshot().is_none());
    assert_eq!(window.run(), 0, "state 0 answers 0");
}

/// Show and init on the mirrored side.
#[test]
fn the_map_name_plate_mirrors_its_anchor_and_gradient() {
    let mut window = map_name_window_shown(true, true);
    assert_eq!(window.plate_x, 407, "-(-300 - 107)");
    for _ in 0..12 {
        window.run();
    }
    let plate = window.snapshot().unwrap_or_else(|| panic!("a live plate"));
    assert_eq!((plate.x, plate.y, plate.mirror), (407, -208, true));
    assert_eq!(plate.plate_alpha, [24, 120], "base 0x18, slope +8.0");
    assert_eq!(map_name_window_shown(false, true).plate_x, -407);
}

/// Hide, disappear and process.
#[test]
fn the_map_name_plate_hides_through_the_exit_ramp_and_zero_frames_hold() {
    use super::super::window::NameDispParam;
    // A talk's name command (frames 0) holds
    // until it is hidden.
    let mut window = MapNameWindow {
        live_map: 163,
        ..MapNameWindow::default()
    };
    let mut name = [0u16; 16];
    name[..3].copy_from_slice(&[0x10, 0x11, 0x12]);
    window.set_name_parameter(
        &NameDispParam {
            character: 17,
            x: i16::MIN,
            y: i16::MIN,
            name: Some(name),
            ..NameDispParam::default()
        },
        MapNameSource::Talk,
    );
    assert!(window.send(11));
    for _ in 0..600 {
        assert_eq!(window.run(), 0);
    }
    assert_eq!(window.phase, NamePlatePhase::Holding);
    let plate = window.snapshot().unwrap_or_else(|| panic!("a live plate"));
    assert_eq!((plate.x, plate.y), (-300, -208));
    assert_eq!(plate.text.source, MapNameSource::Talk);
    assert_eq!((plate.text.simple, plate.text.character), (false, 17));
    assert_eq!(plate.text.name, Some(name));
    // Message 4 hides the sprites and the ramps keep running; 3 shows them.
    assert!(window.send(4));
    assert!(window.snapshot().is_none());
    assert_eq!(window.window_status(), 0);
    assert!(window.send(3));
    assert!(window.snapshot().is_some());
    // Message 8 suspends Run; 9 resumes it.
    assert!(window.send(8));
    assert!(window.send(12));
    assert_eq!(window.phase, NamePlatePhase::Leaving);
    for _ in 0..10 {
        assert_eq!(window.run(), 0);
    }
    assert_eq!(window.window_status(), 3);
    assert!(window.send(9));
    // Message 0x0C: three calls of delay, then the 60-unit ramp.
    for _ in 0..3 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (256, [120, 24], 128.0, 51));
    window.run();
    assert_eq!(map_name_plate(&window), (256, [118, 23], 125.0, 50));
    for _ in 0..59 {
        assert_eq!(window.run(), 0);
    }
    assert_eq!(window.run(), 1);
    assert!(window.snapshot().is_none());
    // Hidden mid-wipe, the sprite keeps the width it had reached (the width
    // is written only while the wipe is short of 12) and the exit
    // ramp starts from full alpha.
    let mut window = map_name_window_shown(false, false);
    for _ in 0..6 {
        window.run();
    }
    assert!(window.send(12));
    for _ in 0..4 {
        window.run();
    }
    assert_eq!(map_name_plate(&window), (128, [118, 23], 125.0, 50));
    // Hide in state 0 or 4 is Clear: the plate goes at once.
    assert!(window.send(12));
    assert_eq!(window.phase, NamePlatePhase::Dead);
    assert!(window.snapshot().is_none());
}

/// Starting the window process zeroes x, y and frames, and Show replaces only
/// the sentinels.
#[test]
fn the_map_name_plate_shown_without_a_parameter_keeps_the_constructors_zeroes() {
    let mut window = MapNameWindow {
        live_map: 163,
        ..MapNameWindow::default()
    };
    assert!(window.send(11));
    assert_eq!((window.plate_x, window.plate_y, window.frames), (0, 0, 0));
    // Maps outside 1..=999 show nothing.
    for map in [0, 1000] {
        let mut window = MapNameWindow {
            live_map: map,
            ..MapNameWindow::default()
        };
        assert!(window.send(11));
        assert!(window.snapshot().is_none());
        assert_eq!(window.phase, NamePlatePhase::Dead);
    }
}

/// The talk's name window callback (window 5 is sent y -0x8000) and the Voice
/// Only arm's 0xB8 stands.
#[test]
fn the_talk_name_routed_to_window_5_takes_shows_default_y() {
    use super::super::NameWindow;
    use super::super::window::NameDispParam;
    let name = NameWindow {
        mode: 9,
        window: 5,
        y: 96,
        message: 0,
        speaker: Some(0),
        name: None,
        flipped: false,
    };
    let param = NameDispParam {
        character: 17,
        x: i16::MIN,
        y: 96,
        ..NameDispParam::default()
    };
    let mut window = MapNameWindow {
        live_map: 163,
        ..MapNameWindow::default()
    };
    window.set_talk_name_parameter(&name, param);
    assert!(window.send(11));
    assert_eq!(
        (window.plate_x, window.plate_y, window.frames),
        (-300, -208, 0)
    );
    assert_eq!(window.text.source, MapNameSource::Talk);
    let flipped = NameWindow {
        y: 0xB8,
        flipped: true,
        ..name
    };
    let mirrored = NameDispParam {
        mirror: true,
        y: 0xB8,
        ..param
    };
    window.set_talk_name_parameter(&flipped, mirrored);
    assert!(window.send(11));
    assert_eq!((window.plate_x, window.plate_y), (300, 0xB8));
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
fn reward_cards_keep_their_visible_exit_until_completion() {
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
        // The card reads nothing until its entry has settled.
        for _ in 0..2 {
            window.run_input(1.0, None, &mut sounds);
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

/// The point cursor confirms a route or cancels from the window run.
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
        "the policy chooses the cancel arm"
    );
    assert_eq!(
        (row.paf_slot, row.paf_id),
        (10, 5),
        "warp windows use their dedicated PAF slot"
    );
    assert_eq!(row.card, None, "the window opens a cursor, not a card");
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
fn warp_accepted_selection_closes_input_and_emits_its_sound_once() {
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
        window.run_warp(1.0, Some(input), (0, 0), &mut se);
        assert_eq!(window.result, result);
        assert_eq!(
            se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
            [(0, sound)]
        );
        if result != CAMP_RESULT_RUNNING {
            window.run_warp(1.0, Some(input), (0, 0), &mut se);
            assert_eq!(se.len(), 1, "accepted input plays no second sound");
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
    se.clear();
    window.win_run(1.0, None, &mut se);
    assert_eq!(window.event_items_len, 5);
    assert_eq!(window.event_items_cursor, 0);
    assert!(window.event_item_refused);
    // The event item window's run creates the list window with the window move
    // sound.
    assert_eq!(
        se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
        [(0, 15)]
    );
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
    window.run_warp(1.0, Some(WindowInput::Up), (0, 0), &mut se);
    assert_eq!(
        se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
        [(0, 15)],
        "the window move sound"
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
    window.run_warp(1.0, Some(WindowInput::Up), (0, 0), &mut se);
    assert!(se.is_empty());
    assert_eq!(window.warp_base.unwrap().floor, 0);
}

/// The party list opens on the second slot, and the party parameter card
/// fills from any personal record, so the hero, who is off the friends list,
/// still has an info row.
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
        "the party list holds only the friends"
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

/// The event item card and friend card: while the entry moves nothing is read
/// and the timer stays; once settled the held word's Cross (0x4000) closes the
/// card.
#[test]
fn reward_cards_read_held_cross_only_once_settled() {
    let held = CardPad {
        held: crate::pad::CROSS,
        pressed: 0,
    };
    for id in [23, 24] {
        let mut window = CampStyleWindow::for_window(id);
        window.paf_durations[0] = Some(CampPafDuration { entry: 4, exit: 5 });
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
        // Cross held through the whole entry.
        while window.card.is_some_and(|card| card.clock() < 4.0) {
            window.run_input_with_card_pad(1.0, None, &mut sounds, 0, (0, 0), held);
            let card = window.card.expect("the card is still up");
            assert!(card.working, "window {id}: no read while the entry moves");
            assert_eq!(card.dwell(), 0.0, "window {id}: the timer waits too");
        }
        // Settled with no button: the timer counts the sync count.
        window.run_input_with_card_pad(1.0, None, &mut sounds, 0, (0, 0), CardPad::default());
        assert_eq!(window.card.map(|card| card.dwell()), Some(1.0));
        assert!(window.accepting_input());
        // Settled with Cross held, not newly pressed: it closes.
        window.run_input_with_card_pad(1.0, None, &mut sounds, 0, (0, 0), held);
        assert!(!window.accepting_input(), "window {id}: held Cross closes");
        assert!(window.camp_card().is_some_and(|card| card.exiting));
    }
}

/// The 600 counts from the settle and is tested before the add.
#[test]
fn reward_card_dwell_counts_600_from_the_settle() {
    let mut window = CampStyleWindow::for_window(23);
    window.paf_durations[0] = Some(CampPafDuration { entry: 4, exit: 5 });
    window.send(11);
    let mut sounds = Vec::new();
    let mut entry_runs = 0;
    while window.card.is_none_or(|card| card.clock() < 4.0) {
        window.run_input(1.0, None, &mut sounds);
        entry_runs += 1;
        assert!(entry_runs < 32, "the card never settled");
    }
    assert_eq!(window.card.map(|card| card.dwell()), Some(0.0));
    let mut runs = 0;
    while window.accepting_input() {
        window.run_input(1.0, None, &mut sounds);
        runs += 1;
        assert!(runs < 700, "the dwell never ended");
    }
    assert_eq!(runs, 601, "600 adds, then the Run that finds 600");
    assert_eq!(
        window.card.map(|card| card.dwell()),
        Some(CARD_DWELL_FRAMES)
    );
}

/// The money window: new-press Cross (0x4000) is read only while the shown
/// amount differs from the party's, and snaps the roll. The held word does
/// nothing.
#[test]
fn money_card_snaps_its_roll_on_new_press_cross() {
    use super::super::camp_windows::money_status;
    let cross = CardPad {
        held: crate::pad::CROSS,
        pressed: crate::pad::CROSS,
    };
    let held = CardPad {
        held: crate::pad::CROSS,
        pressed: 0,
    };
    let mut window = CampStyleWindow::for_window(2);
    window.paf_durations[0] = Some(CampPafDuration { entry: 2, exit: 2 });
    window.set_session(&[1, 0, 0, 0, 0], 100);
    window.send(11);
    let mut se = Vec::new();
    // Cross newly pressed on every Run of the entry and the settle changes
    // nothing: the amounts are equal.
    for _ in 0..8 {
        window.run_input_with_card_pad(1.0, None, &mut se, 0, (0, 0), cross);
    }
    assert_eq!(
        (window.money_status, window.money_shown),
        (money_status::DONE, 100)
    );
    window.set_session(&[1, 0, 0, 0, 0], 5000);
    window.run_input_with_card_pad(1.0, None, &mut se, 0, (0, 0), held);
    assert_eq!(window.money_status, money_status::ROLLING);
    assert_ne!(
        window.money_shown, 5000,
        "held Cross does not snap the roll"
    );
    window.run_input_with_card_pad(1.0, None, &mut se, 0, (0, 0), cross);
    assert_eq!(
        (window.money_status, window.money_shown),
        (money_status::DONE, 5000)
    );
}

/// The castle map: while the floor number's slide plays, the castle takes no
/// push (no floor step, no Circle).
#[test]
fn the_castle_takes_no_push_while_the_floor_number_slides() {
    use crate::world::game_mode::{FLOOR_SLIDE_FRAMES, FloorNumber, MapCamp};
    let mut window = CampStyleWindow::for_window(18);
    window.frame = camp_state::ON;
    window.result = CAMP_RESULT_RUNNING;
    window.warp_region = Some(2);
    let mut base = MapCamp::new(0);
    base.region = Some(2);
    base.floor = 1;
    base.floor_number = Some(FloorNumber::new(1));
    window.warp_base = Some(base);
    let mut se = Vec::new();
    window.run_warp(1.0, Some(WindowInput::Up), (0, 0), &mut se);
    assert_eq!(window.warp_base.unwrap().floor, 2);
    // The exit slide (7 frames, 0x2A4) is still moving: Up and Circle are
    // both refused.
    window.warp_base.as_mut().unwrap().run_floor_number(1.0);
    se.clear();
    window.run_warp(1.0, Some(WindowInput::Up), (0, 0), &mut se);
    window.run_warp(1.0, Some(WindowInput::Cancel), (0, 0), &mut se);
    assert!(se.is_empty());
    assert_eq!(window.warp_base.unwrap().floor, 2);
    assert_eq!(window.result, CAMP_RESULT_RUNNING);
    // Once the slide has run its frames the next push is taken.
    for _ in 1..FLOOR_SLIDE_FRAMES as usize {
        window.warp_base.as_mut().unwrap().run_floor_number(1.0);
    }
    window.run_warp(1.0, Some(WindowInput::Up), (0, 0), &mut se);
    assert_eq!(window.warp_base.unwrap().floor, 3);
    assert_eq!(
        se.iter().map(|s| (s.bank, s.id)).collect::<Vec<_>>(),
        [(0, 15)]
    );
}

/// The party drop question in the join/leave window: Cross on Yes is silent,
/// Cross on No plays OK, Circle plays Cancel.
#[test]
fn the_event_party_drop_ask_is_silent_on_yes() {
    use super::super::event_party::Phase;
    let ask = |cursor: u8, input: WindowInput| {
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
        window.party_confirm_cursor = cursor;
        se.clear();
        window.run_input(1.0, Some(input), &mut se);
        assert!(window.party_confirm_exiting);
        se.iter().map(|s| s.id).collect::<Vec<_>>()
    };
    assert!(ask(0, WindowInput::Confirm).is_empty());
    assert_eq!(ask(1, WindowInput::Confirm), [1]);
    assert_eq!(ask(0, WindowInput::Cancel), [2]);
}

#[test]
fn forced_join_waits_for_a_removable_member_even_when_every_slot_is_locked() {
    use super::super::{camp_windows::ChrInOutArm, event_party::Phase, window::WindowParam};
    let open = |protected| {
        let mut window = CampStyleWindow::for_window(20);
        window.set_party_roster(&[], 1);
        window.set_party_protection(protected);
        window.set_session(&[1, 2, 3, 4, 5], 0);
        window.set_parameter(Some(&WindowParam::EventChrInOut {
            character: 9,
            flags: [true, false, false],
        }));
        window.send(11);
        for _ in 0..3 {
            window.run(1.0, false, &mut Vec::new());
        }
        window
    };
    // The current character is locked even without a protection bit.
    let mut window = open([false, true, true, true]);
    assert_eq!(window.arm, Some(ChrInOutArm::Select));
    let mut sounds = Vec::new();
    for input in [
        WindowInput::Cancel,
        WindowInput::Up,
        WindowInput::Confirm,
        WindowInput::Down,
        WindowInput::Confirm,
        WindowInput::Down,
        WindowInput::Confirm,
        WindowInput::Down,
        WindowInput::Confirm,
        WindowInput::Cancel,
    ] {
        window.run_input(1.0, Some(input), &mut sounds);
        assert_eq!(window.event_party.phase, Phase::Select);
        assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
        assert!(window.asks_choice() && !window.run_answer);
        assert!(window.event_party.pending.is_none());
    }
    assert_eq!(window.selected_party, [1, 2, 3, 4]);
    assert_eq!(window.party_extra, 5);

    let mut window = open([false, true, false, true]);
    assert_eq!(window.event_party.phase, Phase::Select);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut sounds);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
    assert_eq!(window.event_party.phase, Phase::Select);
    window.run_input(1.0, Some(WindowInput::Down), &mut sounds);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut sounds);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    assert_eq!(window.party_edit_slot, 2);
}

/// The join/leave window's select arm adds the prompt, both party parameter
/// cards and the party arrow beside the list; the list starts on point id 2
/// and the parameter switch follows the cursor. The select state deletes them
/// together.
#[test]
fn the_event_party_select_arm_publishes_its_children() {
    use super::super::camp_windows::{
        CHR_SELECT_ARROW_VARIANT, CHR_SELECT_JOINER_INFO_VARIANT, CHR_SELECT_MEMBER_INFO_VARIANT,
        CHR_SELECT_PROMPT_VARIANT, PARTY_LIST_VARIANT, PARTY_SELECT_CONFIRM_VARIANT, PartyPanel,
    };
    use super::super::event_party::Phase;
    let mut window = CampStyleWindow::for_window(20);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.set_parameter(Some(&super::super::window::WindowParam::EventChrInOut {
        character: 9,
        flags: [false; 3],
    }));
    for variant in [
        CHR_SELECT_PROMPT_VARIANT,
        CHR_SELECT_MEMBER_INFO_VARIANT,
        CHR_SELECT_JOINER_INFO_VARIANT,
    ] {
        window.paf_durations[usize::from(variant)] = Some(CampPafDuration { entry: 9, exit: 9 });
    }
    window.paf_durations[usize::from(PARTY_SELECT_CONFIRM_VARIANT)] = Some(CampPafDuration {
        entry: 11,
        exit: 11,
    });
    window.send(11);
    let mut se = Vec::new();
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(window.event_party.phase, Phase::Select);
    assert_eq!(window.party_cursor, 1);
    let cards = window.camp_cards();
    let variants: Vec<_> = cards
        .iter()
        .map(|card| card.map(|card| card.variant))
        .collect();
    assert_eq!(
        variants,
        [
            Some(PARTY_LIST_VARIANT),
            Some(PARTY_SELECT_CONFIRM_VARIANT),
            Some(CHR_SELECT_PROMPT_VARIANT),
            Some(CHR_SELECT_MEMBER_INFO_VARIANT),
            Some(CHR_SELECT_JOINER_INFO_VARIANT),
            Some(CHR_SELECT_ARROW_VARIANT),
        ]
    );
    let member = cards[3].unwrap();
    assert_eq!(
        (member.character, member.party_panel),
        (2, Some(PartyPanel::Info))
    );
    assert_eq!(cards[4].unwrap().character, 9);
    assert!(
        cards[2..]
            .iter()
            .all(|card| card.is_some_and(|card| card.visible && !card.exiting))
    );
    // The member card follows the list cursor.
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.camp_cards()[3].unwrap().character, 3);
    // Yes on the drop ask: once its 11-frame exit has played the children
    // are deleted together; the arrow is hidden at once.
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    for _ in 0..11 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(window.event_party.phase, Phase::Out);
    let cards = window.camp_cards();
    assert!(cards[5].is_none());
    assert!(
        cards[2..5]
            .iter()
            .all(|card| card.is_some_and(|card| card.exiting))
    );
    for _ in 0..9 {
        window.run_input(1.0, None, &mut se);
    }
    assert!(window.chr_select_children.is_none());
    assert!(window.camp_cards()[2..].iter().all(Option::is_none));
}

/// The select arm's four children are manager elements until the camp window
/// run destroys them after their exits; the arrow, with no exit, goes in the
/// Run it is deleted. The member card's face countdown counts down in its Run.
#[test]
fn the_event_party_select_children_are_manager_elements() {
    use super::super::camp_windows::{
        CHR_SELECT_JOINER_INFO_VARIANT, CHR_SELECT_MEMBER_INFO_VARIANT, CHR_SELECT_PROMPT_VARIANT,
        PARTY_SELECT_CONFIRM_VARIANT,
    };
    let mut window = CampStyleWindow::for_window(20);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.set_parameter(Some(&super::super::window::WindowParam::EventChrInOut {
        character: 9,
        flags: [false; 3],
    }));
    window.paf_durations[usize::from(CHR_SELECT_PROMPT_VARIANT)] =
        Some(CampPafDuration { entry: 9, exit: 5 });
    window.paf_durations[usize::from(CHR_SELECT_MEMBER_INFO_VARIANT)] =
        Some(CampPafDuration { entry: 9, exit: 9 });
    window.paf_durations[usize::from(CHR_SELECT_JOINER_INFO_VARIANT)] =
        Some(CampPafDuration { entry: 9, exit: 9 });
    window.paf_durations[usize::from(PARTY_SELECT_CONFIRM_VARIANT)] = Some(CampPafDuration {
        entry: 11,
        exit: 11,
    });
    window.send(11);
    let mut se = Vec::new();
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    // The list card and the four children.
    assert_eq!(window.manager_elements, 5);
    assert_eq!(window.chr_select_children.unwrap().member_face_delay, 1);
    window.run(1.0, false, &mut se);
    assert_eq!(window.chr_select_children.unwrap().member_face_delay, 0);
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.chr_select_children.unwrap().member_face_delay, 1);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    for _ in 0..11 {
        window.run_input(1.0, None, &mut se);
    }
    // The Run of the Yes: the arrow is gone at once.
    assert_eq!(window.manager_elements, 4);
    for _ in 0..4 {
        window.run_input(1.0, None, &mut se);
    }
    // Exit clock 5: the prompt's 5-frame exit has ended.
    assert_eq!(window.manager_elements, 3);
    for _ in 0..4 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(window.manager_elements, 1);
    assert!(window.chr_select_children.is_none());
}

/// The party list links the slots without a wrap: Up on the first slot has no
/// neighbour, so nothing moves and neither the parameter switch nor the cursor
/// sound runs.
#[test]
fn event_party_select_up_at_the_top_does_not_move() {
    let mut window = CampStyleWindow::for_window(13);
    window.frame = camp_state::ON;
    window.event_party.phase = super::super::event_party::Phase::Select;
    window.party_len = 4;
    window.party_cursor = 0;
    let mut se = Vec::new();
    window.run_event_party(1.0, Some(WindowInput::Up), &mut se);
    assert_eq!(window.party_cursor, 0);
    assert!(se.is_empty());
}

/// The join/leave window's initialisation asks for the face file, so its
/// frame-in (0xC0, 0x40) draws the joiner's face first, then each member's,
/// then updates the icons. Both cards find their entries already coloured, so
/// the faces show from the frame-in Run, and a member on the sheet shows at
/// once when the cursor reaches it.
#[test]
fn the_event_party_cards_show_what_the_face_sheet_holds() {
    use super::super::camp_windows::{
        CHR_SELECT_JOINER_INFO_VARIANT, CHR_SELECT_MEMBER_INFO_VARIANT, CHR_SELECT_PROMPT_VARIANT,
        PARTY_SELECT_CONFIRM_VARIANT,
    };
    let mut window = CampStyleWindow::for_window(20);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.set_parameter(Some(&super::super::window::WindowParam::EventChrInOut {
        character: 9,
        flags: [false; 3],
    }));
    for variant in [
        CHR_SELECT_PROMPT_VARIANT,
        CHR_SELECT_MEMBER_INFO_VARIANT,
        CHR_SELECT_JOINER_INFO_VARIANT,
        PARTY_SELECT_CONFIRM_VARIANT,
    ] {
        window.paf_durations[usize::from(variant)] = Some(CampPafDuration { entry: 9, exit: 9 });
    }
    window.send(11);
    let mut se = Vec::new();
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    let occupied: Vec<_> = window
        .face_sheet
        .slots()
        .iter()
        .map(|slot| slot.occupied.then_some(slot.character))
        .collect();
    assert_eq!(
        occupied,
        [Some(9), Some(1), Some(2), Some(3), Some(4), None]
    );
    let cards = window.camp_cards();
    let (member, joiner) = (cards[3].unwrap(), cards[4].unwrap());
    assert!(member.face_from_sheet && joiner.face_from_sheet);
    assert_eq!(member.face, Some((2, 0)));
    assert_eq!(joiner.face, Some((9, 0)));
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.camp_cards()[3].unwrap().face, Some((3, 0)));
}

/// The frame-in draws each member under its live face selector, so the card
/// finds that coloured entry when the cursor reaches the member.
#[test]
fn the_event_party_frame_in_draws_members_under_their_face_selectors() {
    use super::super::camp_windows::{
        CHR_SELECT_JOINER_INFO_VARIANT, CHR_SELECT_MEMBER_INFO_VARIANT, CHR_SELECT_PROMPT_VARIANT,
        PARTY_SELECT_CONFIRM_VARIANT,
    };
    let mut selectors = [0u8; 305];
    selectors[1] = 5;
    selectors[2] = 1;
    selectors[3] = 1;
    let mut window = CampStyleWindow::for_window(20);
    window.set_face_selectors(&selectors);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.set_parameter(Some(&super::super::window::WindowParam::EventChrInOut {
        character: 9,
        flags: [false; 3],
    }));
    for variant in [
        CHR_SELECT_PROMPT_VARIANT,
        CHR_SELECT_MEMBER_INFO_VARIANT,
        CHR_SELECT_JOINER_INFO_VARIANT,
        PARTY_SELECT_CONFIRM_VARIANT,
    ] {
        window.paf_durations[usize::from(variant)] = Some(CampPafDuration { entry: 9, exit: 9 });
    }
    window.send(11);
    let mut se = Vec::new();
    for _ in 0..3 {
        window.run(1.0, false, &mut se);
    }
    assert_eq!(window.camp_cards()[3].unwrap().face, Some((2, 1)));
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.camp_cards()[3].unwrap().face, Some((3, 1)));
}

/// Window 13's info card: its init starts the face file's load, the update a
/// selection reaches draws the member and sets the face countdown to 2; the
/// card's Run counts it down after the cursor's and at 0 updates the icons.
/// So a face not yet on the sheet first shows in the Run after its Update, the
/// Update's own Run having counted 2 -> 1.
#[test]
fn the_party_info_card_shows_a_new_face_from_the_run_after_its_update() {
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 3, 0, 0], 0);
    window.flags = 1;
    window.send(11);
    assert_eq!(window.selected_info_character(), 2);
    let shown = |window: &CampStyleWindow| window.party_info_face.shown(&window.face_sheet);
    assert_eq!(shown(&window), None, "drawn, its colours not yet copied");
    window.run_party_info_face();
    assert_eq!(shown(&window), None, "countdown 2 -> 1");
    window.run_party_info_face();
    assert_eq!(shown(&window), Some((2, 0)), "countdown 1 -> 0 shows it");

    window.state = BaseState::Run;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.selected_info_character(), 3);
    assert_eq!(shown(&window), None, "the switch's Run: 2 -> 1");
    window.run_input(1.0, None, &mut se);
    assert_eq!(shown(&window), Some((3, 0)), "1 -> 0 shows it");
}

/// The current-party list's select PAF waits behind its entry; handing the
/// cursor to the friends list starts the deselect PAF, and taking it back the
/// select PAF.
#[test]
fn the_current_party_list_plays_select_and_deselect_pafs() {
    use super::super::camp_windows::{
        NOW_LIST_DESELECT_PAF, NOW_LIST_SELECT_PAF, PARTY_SELECT_CURRENT_PARTY_VARIANT, PartyFocus,
    };
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    window.paf_durations[usize::from(PARTY_SELECT_CURRENT_PARTY_VARIANT)] =
        Some(CampPafDuration { entry: 9, exit: 9 });
    window.now_list_select_durations = [Some(1), Some(1)];
    window.flags = 1;
    window.send(11);
    let started =
        |window: &CampStyleWindow| window.camp_cards()[0].and_then(|card| card.select_paf());
    assert_eq!(started(&window), None, "waits behind the entry");

    window.state = BaseState::Run;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    window.run_input(1.0, None, &mut se);
    assert_eq!(started(&window), None, "the entry still moves");
    for _ in 0..12 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(
        started(&window).map(|(id, _)| id),
        Some(NOW_LIST_SELECT_PAF)
    );

    let turn = |window: &CampStyleWindow| {
        let card = window.camp_cards()[0].unwrap();
        (card.party_focus_turn, card.party_focus_turn_clock())
    };
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(window.party_focus, PartyFocus::CurrentParty);
    assert_eq!(
        started(&window).map(|(id, _)| id),
        Some(NOW_LIST_SELECT_PAF)
    );
    assert_eq!(turn(&window).0, 0);
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::Friends);
    assert_eq!(started(&window), Some((NOW_LIST_DESELECT_PAF, 0.0)));
    assert_eq!(turn(&window), (-1, 0.0));

    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(window.party_focus, PartyFocus::Friends);
    assert_eq!(started(&window), Some((NOW_LIST_DESELECT_PAF, 1.0)));
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::CurrentParty);
    assert_eq!(started(&window), Some((NOW_LIST_SELECT_PAF, 0.0)));
    assert_eq!(turn(&window), (1, 0.0));
}

/// The friends list is not selected at the frame-in; taking the cursor
/// starts its select PAF and handing it back its deselect PAF.
#[test]
fn the_friends_list_plays_select_and_deselect_pafs() {
    use super::super::camp_windows::{
        FRIENDS_DESELECT_PAF, FRIENDS_SELECT_PAF, PARTY_SELECT_FRIENDS_VARIANT, PartyFocus,
    };
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    window.paf_durations[usize::from(PARTY_SELECT_FRIENDS_VARIANT)] =
        Some(CampPafDuration { entry: 9, exit: 9 });
    window.friends_select_durations = [Some(1), Some(1)];
    window.flags = 1;
    window.send(11);
    let started =
        |window: &CampStyleWindow| window.camp_cards()[1].and_then(|card| card.select_paf());

    window.state = BaseState::Run;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    for _ in 0..12 {
        window.run_input(1.0, None, &mut se);
    }
    assert_eq!(started(&window), None, "not selected by the frame-in");

    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(started(&window), None);
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::Friends);
    assert_eq!(started(&window), Some((FRIENDS_SELECT_PAF, 0.0)));

    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(started(&window), Some((FRIENDS_SELECT_PAF, 1.0)));
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::CurrentParty);
    assert_eq!(started(&window), Some((FRIENDS_DESELECT_PAF, 0.0)));
}

/// Back from the friends list the cursor stands on the first empty slot, or
/// on End with a full party; No on the leave prompt returns it to the list's
/// slot index, which End leaves at 0 and a refused slot push still sets.
#[test]
fn the_current_party_cursor_returns_to_the_first_empty_slot() {
    use super::super::camp_windows::PartyFocus;
    let open = |party: &[u16; 5]| {
        let mut window = CampStyleWindow::for_window(13);
        window.set_session(party, 0);
        window.flags = 1;
        window.send(11);
        window.state = BaseState::Run;
        window.frame = camp_state::ON;
        window
    };
    let mut se = Vec::new();

    let mut window = open(&[1, 2, 0, 0, 0]);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(window.party_focus, PartyFocus::Friends);
    assert_eq!(window.party_cursor, 1);
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::CurrentParty);
    assert_eq!((window.party_cursor, window.party_edit_slot), (2, 2));
    window.current_character = 1;
    window.run_input(1.0, Some(WindowInput::Up), &mut se);
    window.run_input(1.0, Some(WindowInput::Up), &mut se);
    assert_eq!(window.party_cursor, 0);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, None, &mut se);
    assert_eq!(window.party_focus, PartyFocus::CurrentParty);
    assert_eq!(window.party_edit_slot, 0);

    let mut window = open(&[1, 2, 3, 4, 0]);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, None, &mut se);
    assert_eq!((window.party_cursor, window.party_edit_slot), (4, 0));
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(window.party_focus, PartyFocus::Confirm);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(
        (window.party_focus, window.party_cursor),
        (PartyFocus::CurrentParty, 0)
    );
}

/// No and Yes on the leave prompt delete it in the press Run, its exit playing
/// from its entry pose. Yes answers in the next Run and deletes both lists,
/// whose exits play while nothing takes input; the info card stays.
#[test]
fn the_leave_prompt_exits_on_no_and_yes() {
    use super::super::camp_windows::{
        CampCardState, PARTY_SELECT_CONFIRM_VARIANT, PARTY_SELECT_CURRENT_PARTY_VARIANT,
        PARTY_SELECT_FRIENDS_VARIANT, PartyFocus,
    };
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    for variant in [
        PARTY_SELECT_CONFIRM_VARIANT,
        PARTY_SELECT_CURRENT_PARTY_VARIANT,
        PARTY_SELECT_FRIENDS_VARIANT,
    ] {
        window.paf_durations[usize::from(variant)] = Some(CampPafDuration { entry: 3, exit: 2 });
    }
    window.flags = 1;
    window.send(11);
    window.state = BaseState::Run;
    window.frame = camp_state::ON;
    let mut se = Vec::new();
    let prompt = |window: &CampStyleWindow| window.camp_cards()[3].filter(|card| card.visible);
    let clocks = |card: CampCardState| (card.exiting, card.clock(), card.entry_clock());

    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, None, &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    assert_eq!(
        (window.party_focus, window.party_cursor),
        (PartyFocus::CurrentParty, 0)
    );
    assert_eq!(prompt(&window).map(clocks), Some((true, 0.0, 2.0)));
    window.run_input(1.0, None, &mut se);
    assert_eq!(prompt(&window).map(clocks), Some((true, 1.0, 2.0)));
    window.run_input(1.0, None, &mut se);
    assert_eq!(prompt(&window), None);

    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, None, &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    assert_eq!(prompt(&window).map(clocks), Some((true, 0.0, 2.0)));
    assert_eq!(window.result, CAMP_RESULT_RUNNING);
    assert!(!window.camp_cards()[0].unwrap().exiting);
    let entry = window.card.unwrap().clock();

    window.run_input(1.0, None, &mut se);
    assert_eq!(window.result, 2);
    assert_eq!(prompt(&window).map(clocks), Some((true, 1.0, 2.0)));
    assert!(prompt(&window).is_some_and(|card| card.prompt_held && !card.cursor_only));
    for list in [0, 1] {
        assert_eq!(
            window.camp_cards()[list].map(clocks),
            Some((true, 0.0, entry))
        );
    }

    window.run_input(1.0, Some(WindowInput::Down), &mut se);
    assert_eq!(window.party_confirm_cursor, 0);
    assert_eq!(
        prompt(&window).map(|card| (card.cursor_only, card.cursor_cleared, card.clock())),
        Some((true, true, 2.0)),
        "the cursor follows the destroyed prompt once"
    );
    assert_eq!(window.camp_cards()[0].map(clocks), Some((true, 1.0, entry)));
    window.run_input(1.0, None, &mut se);
    assert!(prompt(&window).is_some_and(|card| card.cursor_only && !card.cursor_cleared));
    let cards = window.camp_cards();
    assert!(cards[0].is_none() && cards[1].is_none());
    assert!(cards[2].is_some_and(|card| card.visible));
}

fn open_party_select_with_prompt_durations() -> CampStyleWindow {
    use super::super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT;
    let mut window = CampStyleWindow::for_window(13);
    window.set_session(&[1, 2, 0, 0, 0], 0);
    window.paf_durations[usize::from(PARTY_SELECT_CONFIRM_VARIANT)] =
        Some(CampPafDuration { entry: 3, exit: 2 });
    window.flags = 1;
    window.send(11);
    window.state = BaseState::Run;
    window.frame = camp_state::ON;
    window
}

/// A prompt opened while the one No deleted still exits enters beside it;
/// the older draws first.
#[test]
fn a_new_leave_prompt_enters_beside_an_exiting_one() {
    let mut window = open_party_select_with_prompt_durations();
    let mut se = Vec::new();
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, None, &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    let cards = window.camp_cards();
    let old = cards[3].unwrap();
    assert!(old.visible && old.exiting && old.prompt_deleted && !old.prompt_held);
    assert_eq!((old.clock(), old.entry_clock()), (1.0, 2.0));
    let live = cards[4].unwrap();
    assert!(live.visible && !live.exiting);
    assert_eq!(live.clock(), 0.0);

    window.run_input(1.0, None, &mut se);
    let cards = window.camp_cards();
    assert!(cards[3].is_some_and(|card| card.visible && !card.exiting && card.clock() == 1.0));
    assert!(cards[4].is_none());
}

/// A frame-out between the Yes press and the manager's next Run leaves the
/// answer unset: the lists go with the frame-out.
#[test]
fn a_frame_out_before_the_yes_run_sets_no_answer() {
    let mut window = open_party_select_with_prompt_durations();
    let mut se = Vec::new();
    window.run_input(1.0, Some(WindowInput::Cancel), &mut se);
    window.run_input(1.0, None, &mut se);
    window.run_input(1.0, Some(WindowInput::Confirm), &mut se);
    window.send(12);
    for _ in 0..2 {
        window.run_input(1.0, None, &mut se);
        assert_eq!(window.result, CAMP_RESULT_RUNNING);
    }
    assert!(window.camp_cards()[0].is_some_and(|card| card.exiting && !card.prompt_deleted));
}

/// A frame-out during a card's entry stops the entry where it stood; the exit
/// plays on from there.
#[test]
fn a_card_cut_mid_entry_exits_from_its_entry_pose() {
    let mut window = CampStyleWindow::for_window(23);
    window.paf_durations[0] = Some(CampPafDuration { entry: 9, exit: 5 });
    window.send(11);
    let mut sounds = Vec::new();
    for _ in 0..3 {
        window.run_input(1.0, None, &mut sounds);
    }
    let entry = window.camp_card().unwrap().clock();
    assert!(entry < 9.0);
    window.send(12);
    window.run_input(1.0, None, &mut sounds);
    let card = window.camp_card().expect("the exit still draws");
    assert!(card.exiting);
    assert_eq!(card.entry_clock(), entry);
    assert_eq!(card.clock(), 1.0);
}
