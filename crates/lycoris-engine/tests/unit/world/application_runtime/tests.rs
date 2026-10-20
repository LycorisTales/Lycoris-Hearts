use super::super::{PlaybackPolicy, World};
use super::*;
use lycoris_core::GameBuild;

#[test]
fn keep_going_command0a_updates_flag99_before_next_condition() -> io::Result<()> {
    let policy = PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.field_active = true;
    world.map.displayed = Some(5);
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: vec![1, 2, 3].into()
    }));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );

    let words = [
        0x0144_5645u32,
        0,
        0,
        0x8003_000a,
        0x8000_0302,
        0x0100_0001,
        99,
        1,
        0,
        0x0000_000f,
    ];
    let payload: std::sync::Arc<[u8]> = words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let mut slots = interpreter.slots_snapshot();
    slots[0].defaults.status = 0x80;
    slots[0].script_number = 77;
    slots[0].payload = Some(payload);
    slots[0].cursor = crate::script::Cursor(Some(12));
    interpreter.restore_slots(slots)?;
    let mut assets = super::super::NoAssets;
    let mut host = super::super::WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    interpreter.run(&mut host)?;
    assert!(interpreter.flags.get(0));
    assert!(interpreter.flags.get(99));
    assert_eq!(world.game_mode.pending, 3);
    assert!(interpreter.trace().iter().any(|entry| entry.opcode == 0x02));
    assert!(interpreter.trace().iter().any(|entry| entry.opcode == 0x0f));
    assert!(!interpreter.trace().iter().any(|entry| entry.opcode == 0x00));
    Ok(())
}

#[test]
fn step3_source_backed_task4_reuses_retired_title_slot_without_starting_battle() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes.clone()
    }));
    assert_eq!(world.application.records[0].status, 0);
    assert_eq!(world.application.records[1].number, 3);
    assert_eq!(world.application.records[2].number, 2);
    assert!(world.request_battle_preload_application_task());
    assert_eq!(world.application.records[0].status, 1);
    let wrong = TaskArtifact {
        number: 4,
        disk: 32,
        overlay_index: 4,
        sha256: "wrong".into(),
        decoded: bytes.clone(),
    };
    assert!(!world.publish_battle_preload_application_artifact(wrong));
    assert_eq!(world.application.records[0].status, 1);
    let battle = TaskArtifact {
        number: 4,
        disk: 29,
        overlay_index: 4,
        sha256: "battle".into(),
        decoded: bytes,
    };
    assert!(world.publish_battle_preload_application_artifact(battle.clone()));
    assert_eq!(world.application.records[0].number, 4);
    assert_eq!(world.application.records[0].flags, 3);
    assert_eq!(world.application.records[0].status, 3);
    assert_eq!(world.application.task_readiness(4), 2);
    assert!(!world.publish_battle_preload_application_artifact(battle));
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.application = Default::default();
    saved.restore(&mut world)?;
    assert_eq!(world.application.records[0].status, 3);
    assert_eq!(world.application.artifacts[0].as_ref().unwrap().disk, 29);
    Ok(())
}
#[test]
fn task4_preload_uses_next_free_row_when_title_slot_was_reclaimed() {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes.clone()
    }));
    assert_eq!(world.application.set_process_task(5, 0), Some(0));
    assert!(world.request_battle_preload_application_task());
    assert_eq!(world.application.records[3].number, 4);
    assert!(
        world.publish_battle_preload_application_artifact(TaskArtifact {
            number: 4,
            disk: 29,
            overlay_index: 4,
            sha256: "battle".into(),
            decoded: bytes
        })
    );
    assert_eq!(world.application.records[3].status, 3);
}
#[test]
fn disabled_source_tag_denies_without_claiming_missing_child() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-tag-state".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.flags.set(440, true); // tag1 state2
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    interpreter.flags.set(440, true);
    let pad = Ps2PadState {
        connected: true,
        pressed: crate::pad::CROSS,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, pad, 1.)?;
    assert_eq!(world.game_mode.menu.selected_tag_state(), Some(2));
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    Ok(())
}
#[test]
fn nondeferred_camp_children_stop_before_blank_page_transition() {
    // Friends (tag 4) is a native wrapper lifecycle; Items without a
    // session seed still stops before any page mutation.
    for selection in [2] {
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        assert!(world.game_mode.menu.start(3));
        assert!(world.game_mode.menu.select_tag(selection));
        world
            .game_mode
            .menu
            .refresh_tag_states(Some(&crate::flags::EventFlags::from_words([0; 256])));
        let before = world.game_mode.menu.clone();
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        );
        let pad = Ps2PadState {
            connected: true,
            pressed: crate::pad::CROSS,
            ..Default::default()
        };
        let error = world
            .run_application_mode(&mut interpreter, pad, 1.)
            .unwrap_err();
        assert!(error.to_string().contains("FL02"));
        assert_eq!(world.game_mode.menu, before);
    }
}
#[test]
fn camp_settings_uses_native_fades_clear_and_top_init_for_both_results() -> io::Result<()> {
    use super::super::game_mode::{CampSettingsOutcome, CampSettingsStage};
    use crate::accuracy::AccuracyPolicy;
    for (accuracy, outcome) in [
        (AccuracyPolicy::Strict, CampSettingsOutcome::End),
        (AccuracyPolicy::Preview, CampSettingsOutcome::Back),
    ] {
        let mut world = World::new_session(
            GameBuild::Usa,
            PlaybackPolicy {
                accuracy,
                ..Default::default()
            },
        );
        assert!(world.game_mode.menu.start(3));
        assert!(world.game_mode.menu.select_tag(5));
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        );
        let press = |held| Ps2PadState {
            connected: true,
            held,
            pressed: held,
            ..Default::default()
        };
        for _ in 0..8 {
            world.run_application_mode(&mut interpreter, press(0), 1.0)?;
        }
        world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
        assert_eq!(world.game_mode.menu.page, CampPage::Top);
        assert_eq!(world.game_mode.menu.selection, 5);
        assert_eq!(world.game_mode.menu.request, Some(CampRequest::Settings));
        assert_eq!(
            world.game_mode.menu.settings_stage,
            Some(CampSettingsStage::FadingOut)
        );
        assert!(world.camp_settings_request().is_none());
        assert!(!world.game_mode.menu.settings_child_active());
        assert!(world.game_mode.menu.cursor_point().is_some());
        assert!(world.game_mode.menu.admit_settings(world.tick, 0).is_none());
        assert!(world.game_mode.menu.admit_settings(world.tick, 1).is_none());
        let opening = world.take_audio_publication(1, 1.0);
        let opening_order = opening
            .camp_settings_opening_order
            .expect("native Camp confirm cue was not qualified for diagnostics");
        assert_eq!(opening.requests[opening_order].order, opening_order);
        assert!(matches!(
            opening.requests[opening_order].kind,
            crate::world::audio::AudioRequestKind::SePlay {
                bank: 0,
                id: 1,
                packed: 0,
                positional: false,
                spatial: None,
                params: crate::world::audio::SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0,
                },
            }
        ));
        let mut native_digest = Vec::new();
        opening.fold_digest(&mut |word| native_digest.push(word));
        let mut without_handoff = opening.clone();
        without_handoff.camp_settings_opening_order = None;
        let mut unchanged_digest = Vec::new();
        without_handoff.fold_digest(&mut |word| unchanged_digest.push(word));
        assert_eq!(native_digest, unchanged_digest);

        let mut outgoing_alpha = Vec::new();
        for frame in 0..20 {
            world.run_fade(1.0)?;
            outgoing_alpha.push(world.fade_colors[0].unwrap()[0] >> 24);
            assert_eq!(world.game_mode.menu.selection, 5);
            assert!(!world.game_mode.menu.cancel());
            assert!(!world.game_mode.menu.exit_shortcut());
            assert!(!world.game_mode.menu.select_tag(6));
            assert!(world.game_mode.menu.take_request().is_none());
            if frame < 19 {
                assert_eq!(world.fade.get(0).unwrap().working(), 1);
                world.run_application_mode(
                    &mut interpreter,
                    press(crate::pad::CROSS | crate::pad::TRIANGLE | crate::pad::DOWN),
                    1.0,
                )?;
                assert!(world.camp_settings_request().is_none());
            }
        }
        assert_eq!(outgoing_alpha.first(), Some(&0));
        assert!(outgoing_alpha.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(world.fade.get(0).unwrap().working(), 3);
        world.tick = 21;
        world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
        world.run_fade(1.0)?;
        assert_eq!(world.fade_colors[0], Some([0x8000_0000; 4]));
        let request = world.camp_settings_request().unwrap();
        assert_eq!(request.opened_tick, 21);
        assert!(world.game_mode.menu.settings_child_active());
        assert!(world.game_mode.menu.cursor_point().is_none());
        assert!(world.game_mode.menu.native_cursor.position().is_none());
        assert!(
            world
                .game_mode
                .menu
                .top_row_windows
                .iter()
                .all(Option::is_none)
        );
        assert!(
            world
                .game_mode
                .menu
                .party_card_windows
                .iter()
                .all(Option::is_none)
        );
        assert!(!world.game_mode.menu.row_points_initialized);
        let retained = world.game_mode.menu.clone();
        for input in [crate::pad::DOWN, crate::pad::TRIANGLE, crate::pad::CIRCLE] {
            assert!(
                world
                    .run_application_mode(&mut interpreter, press(input), 100.0)?
                    .is_empty()
            );
            assert_eq!(world.game_mode.menu, retained);
        }
        let held_audio = world.take_audio_publication(1, 1.0);
        assert!(held_audio.requests.is_empty());
        assert_eq!(held_audio.camp_settings_opening_order, None);
        let stale = super::super::game_mode::CampSettingsRequest {
            sequence: request.sequence.wrapping_add(1),
            ..request
        };
        assert!(
            world
                .game_mode
                .menu
                .complete_settings(stale, super::super::game_mode::CampSettingsOutcome::End,)
                .is_err()
        );
        assert_eq!(world.game_mode.menu, retained);
        world.game_mode.menu.complete_settings(request, outcome)?;
        assert!(world.game_mode.menu.active);
        assert_eq!(world.game_mode.menu.selection, 5);
        assert!(world.game_mode.menu.settings_child_active());
        world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
        assert!(world.game_mode.menu.settings_release_pending);
        assert_eq!(world.camp_settings_request(), None);
        assert_eq!(
            world.game_mode.menu.settings_stage,
            Some(CampSettingsStage::Returning)
        );
        assert!(!world.game_mode.menu.settings_child_active());
        assert!(world.game_mode.menu.row_points_initialized);
        assert_eq!(world.game_mode.menu.entry_clock(), 1.0);
        assert_eq!(world.game_mode.menu.selection_clock(), 1.0);
        assert_eq!(world.fade.get(0).unwrap().working(), 1);
        assert!(world.take_audio_publication(1, 1.0).requests.is_empty());
        let mut incoming_alpha = Vec::new();
        for _ in 0..15 {
            world.run_fade(1.0)?;
            incoming_alpha.push(world.fade_colors[0].unwrap()[0] >> 24);
            world.run_application_mode(&mut interpreter, press(crate::pad::TRIANGLE), 1.0)?;
            assert_eq!(world.game_mode.menu.selection, 5);
            assert!(world.game_mode.menu.request.is_none());
            assert_eq!(
                world.game_mode.menu.settings_stage,
                Some(CampSettingsStage::Returning)
            );
        }
        assert_eq!(incoming_alpha.first(), Some(&128));
        assert!(incoming_alpha.windows(2).all(|pair| pair[0] > pair[1]));
        world.run_fade(1.0)?;
        assert_eq!(world.fade.get(0).unwrap().working(), 0);
        assert_eq!(world.fade_colors[0], None);
        world.run_application_mode(&mut interpreter, press(crate::pad::DOWN), 1.0)?;
        assert_eq!(world.game_mode.menu.settings_stage, None);
        assert_eq!(world.game_mode.menu.selection, 5);
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
        assert!(!world.game_mode.menu.settings_release_pending);
        world.run_application_mode(&mut interpreter, press(crate::pad::DOWN), 1.0)?;
        assert_eq!(world.game_mode.menu.selection, 6);
    }
    Ok(())
}

#[test]
#[ignore = "requires read-only original USA PAF5"]
fn actual_usa_settings_return_recreates_native_top_rows_and_cursor() -> io::Result<()> {
    use crate::world::{camp_cursor_layout::CampCursorLayout, game_mode::CampSettingsOutcome};
    use lycoris_formats::{paf, source};
    use std::{path::Path, sync::Arc};
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = source::open_source(Path::new(&path), source::DEFAULT_READ_LIMIT)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let archive = paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("original USA PAF5 missing"))?;
    let layout = Arc::new(CampCursorLayout::load(&archive)?);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.camp_cursor_layout = Some(Arc::clone(&layout));
    assert!(world.game_mode.menu.start(3));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let press = |input| Ps2PadState {
        connected: true,
        held: input,
        pressed: input,
        ..Default::default()
    };
    for _ in 0..40 {
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    }
    assert!(world.game_mode.menu.select_tag(5));
    for _ in 0..10 {
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    }
    let row_x = |world: &World| {
        world.game_mode.menu.top_row_windows[4]
            .as_ref()
            .unwrap()
            .pose()
            .evaluate(0.0, [0, 0])
            .primitives[2]
            .position
            .unwrap()[0]
    };
    let focused_x = row_x(&world);
    assert!(world.game_mode.menu.native_cursor.position().is_some());
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
    for _ in 0..20 {
        world.run_fade(1.0)?;
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    }
    let request = world.camp_settings_request().unwrap();
    assert!(
        world
            .game_mode
            .menu
            .top_row_windows
            .iter()
            .all(Option::is_none)
    );
    assert!(world.game_mode.menu.native_cursor.position().is_none());
    world
        .game_mode
        .menu
        .complete_settings(request, CampSettingsOutcome::End)?;
    world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    assert_eq!(world.game_mode.menu.selection, 5);
    assert!(world.game_mode.menu.native_cursor.position().is_some());
    assert!(Arc::ptr_eq(
        &layout,
        world.camp_cursor_layout.as_ref().unwrap()
    ));
    assert!(
        row_x(&world) < focused_x,
        "new rows start their authored entry PAF"
    );
    for _ in 0..20 {
        world.run_fade(1.0)?;
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    }
    assert_eq!(
        row_x(&world),
        focused_x,
        "original selected-row PAF settles again"
    );
    assert!(world.game_mode.menu.native_cursor.position().is_some());
    assert!(!world.game_mode.menu.native_cursor.moving());
    Ok(())
}

#[test]
fn friends_tag_four_runs_native_dictionary_wrapper_and_rebuilds_camp() -> io::Result<()> {
    use crate::message::window::{Overlay, WindowInput};
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    assert!(world.game_mode.menu.start(3));
    world
        .game_mode
        .menu
        .refresh_tag_states(Some(&crate::flags::EventFlags::from_words([0; 256])));
    assert!(world.game_mode.menu.select_tag(4));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Dictionary);
    assert_eq!(
        world.fade.get(0).map(|fade| fade.target_color()),
        Some(0x8000_0000)
    );
    assert!(!world.game_mode.menu.dictionary.unwrap().constructed);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert!(!world.game_mode.menu.dictionary.unwrap().constructed);
    // The 20-frame black fade holds at its end (flags 17).
    world
        .fade
        .replace(0, ColorFade::new(0, 0x8000_0000, 0., 17, 0)?)?;
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert!(world.game_mode.menu.dictionary.unwrap().constructed);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    // Work state 0 sent (22, 1): the absent process now exists.
    assert_eq!(world.game_mode.menu.dictionary.unwrap().state, 1);
    assert!(world.messages.windows.send(
        world.tick,
        22,
        crate::message::window::message::PUBLISH_RESULT,
        None
    ));
    // Its Init and Loading Runs publish result 0 and the loading fade.
    world.messages.windows.run(world.tick, 1.0, None, None);
    world.messages.windows.run(world.tick, 1.0, None, None);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.dictionary.unwrap().state, 2);
    assert_eq!(world.fade.get(0).map(|fade| fade.target_color()), Some(0));
    // No camp cursor runs under the dictionary: Cross and Circle belong
    // to window 22 and must not rebuild the wrapper or leave the page.
    let wrapper = world.game_mode.menu.dictionary;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Dictionary);
    assert_eq!(world.game_mode.menu.dictionary, wrapper);
    // Let the dictionary enter its list, then cancel it (result 2).
    for _ in 0..12 {
        world.messages.windows.run(world.tick, 1.0, None, None);
    }
    world
        .messages
        .windows
        .run(world.tick, 1.0, Some(WindowInput::Cancel), None);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.dictionary.unwrap().state, 3);
    assert_eq!(
        world.fade.get(0).map(|fade| fade.target_color()),
        Some(0x8000_0000)
    );
    // State 3 waits while the black fade is still running.
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Dictionary);
    world
        .fade
        .replace(0, ColorFade::new(0, 0x8000_0000, 0., 17, 0)?)?;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.dictionary = None;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.dictionary.unwrap().state, 3);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;

    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert!(world.game_mode.menu.dictionary.is_none());
    assert!(!world.messages.windows.send(
        world.tick,
        22,
        crate::message::window::message::PUBLISH_RESULT,
        None
    ));
    assert_eq!(world.fade.get(0).map(|fade| fade.target_color()), Some(0));
    assert_eq!(world.game_mode.menu.selection, 4);
    Ok(())
}

#[test]
fn status_party_cursor_uses_source_party_and_returns_after_child_work() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "status-party".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_party([1, 2, 3, 0, 0]);
    ready.state.config.set_current_character(2);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Status);
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 0);
    assert_eq!(world.game_mode.menu.status_party.unwrap().count, 3);
    // The Top-created cards keep their PAF254 clock into Status.
    let cards = world.game_mode.menu.status_party.unwrap().entry_clock();
    assert_eq!(cards, world.game_mode.menu.party_back_clock());

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 1);
    assert_eq!(world.game_mode.menu.status_party.unwrap().previous, Some(0));
    assert_eq!(
        world.game_mode.menu.status_party.unwrap().entry_clock(),
        cards + 7.
    );
    assert_eq!(
        world.game_mode.menu.status_party.unwrap().selection_clock(),
        0.
    );
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 2);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.status_party.as_mut().unwrap().selected = 0;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 2);
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.page,
        CampPage::Status,
        "OnPush publishes result before controller Work"
    );
    let pending = crate::checkpoint::WorldState::capture(&world);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    pending.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Status);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::PersonalStatus);
    assert_eq!(world.game_mode.menu.status_personal.unwrap().character, 3);
    assert_eq!(world.game_mode.menu.personal_facts.unwrap().character, 3);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.status_personal = None;
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.status_personal.is_some());
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert!(world.game_mode.menu.status_personal.unwrap().returning);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Status);
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 2);

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert!(world.game_mode.menu.status_party.unwrap().returning);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert!(world.game_mode.menu.status_party.is_none());
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.status_party.unwrap().selected,
        2,
        "retained list remembers selection on reactivation"
    );
    Ok(())
}
#[test]
fn status_party_uses_four_native_owners_when_all_config_slots_are_populated() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-four-party-owners".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_party([1, 2, 3, 4, 5]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    // Publication retains the complete config; the native provider admits
    // only four card owners (USA411430..4114B4, GetMaxParty40F3A0).
    assert!(world.camp_presentation().unwrap().party[4].is_some());
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().count, 4);
    let owner = world.game_mode.menu.status_party;
    assert!(!world.game_mode.menu.start_status_party(5, 0));
    assert_eq!(world.game_mode.menu.status_party, owner);
    for selected in [1, 2, 3, 0] {
        world.run_application_mode(&mut interpreter, pad(0), 6.)?;
        world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
        assert_eq!(
            world.game_mode.menu.status_party.unwrap().selected,
            selected,
            "the fifth config slot cannot register a missing native card cursor"
        );
    }
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 3);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 3);
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.status_party.unwrap().count, 4);
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 3);
    Ok(())
}

#[test]
fn live_top_tag_three_admits_source_backed_link_and_publishes_equipped_ids() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(3));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    interpreter.flags.set(1715, true); // slot0 Link ID 1
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Link);
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().equipped_ids[0],
        1
    );
    let flags_before_detail = interpreter.flags.clone();
    world.run_application_mode(&mut interpreter, pad(crate::pad::SQUARE), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().detail_id,
        Some(1)
    );
    let detail_checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.link.as_mut().unwrap().detail_id = None;
    detail_checkpoint.restore(&mut world)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().detail_id,
        Some(1)
    );
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(world.game_mode.menu.link.as_ref().unwrap().detail_id, None);
    assert_eq!(interpreter.flags, flags_before_detail);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().stage,
        crate::message::window_link::LinkStage::Returning
    );
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    Ok(())
}
#[test]
fn link_child_returns_on_parent_run_with_checkpointed_list_state() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(3));
    assert!(world.game_mode.menu.confirm());
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().stage,
        crate::message::window_link::LinkStage::List
    );
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().list_rows.len(),
        10
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world
        .game_mode
        .menu
        .link
        .as_mut()
        .unwrap()
        .list_rows
        .clear();
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().list_rows.len(),
        10
    );
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().stage,
        crate::message::window_link::LinkStage::ListResult
    );
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().stage,
        crate::message::window_link::LinkStage::Navi
    );
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.link.as_ref().unwrap().stage,
        crate::message::window_link::LinkStage::Returning
    );
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    // TopInit rebuilds the party back, not the Link window.
    assert!(world.game_mode.menu.link.is_none());
    Ok(())
}

#[test]
fn live_top_tag_two_admits_source_backed_items_browse_and_returns() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-live".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Items);
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    assert!(world.game_mode.menu.items.is_some());
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.items_rows.as_deref(), Some(&[][..]));
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.items = None;
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.items.is_some());
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    // List OnPush Circle stops the list; with no tab working the back
    // ends and BackDataLoop returns to Top.
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.items.as_ref().unwrap().phase,
        crate::message::window_items::ItemsPhase::Returning
    );
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    Ok(())
}

#[test]
fn top_cursor_keeps_the_party_back_until_cross() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "top-back".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let idle = Ps2PadState {
        connected: true,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, idle, 1.)?;
    let clock = world.game_mode.menu.party_back_clock();
    assert!(clock > 0.0);
    for tag in [2, 3, 2] {
        assert!(world.game_mode.menu.select_tag(tag));
        world.run_application_mode(&mut interpreter, idle, 1.)?;
        assert_eq!(world.game_mode.menu.page, CampPage::Top);
        assert!(world.game_mode.menu.items.is_none());
        assert!(world.game_mode.menu.link.is_none());
    }
    assert!(world.game_mode.menu.party_back_clock() > clock);

    world.run_application_mode(&mut interpreter, idle, 6.)?;
    world.run_application_mode(
        &mut interpreter,
        Ps2PadState {
            pressed: crate::pad::CROSS,
            ..idle
        },
        1.,
    )?;
    assert_eq!(world.game_mode.menu.page, CampPage::Items);
    assert!(world.game_mode.menu.items.is_some());
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    Ok(())
}

#[test]
fn items_child_source_binding_uses_current_personal_inventory() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-source".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_current_character(2);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    assert_eq!(world.game_mode.menu.items_normal_usage, Some((0, 100)));
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([1, 0, 1, 0]);
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap().len(), 1);
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap()[0].item, 1);
    assert_eq!(world.game_mode.menu.items_normal_usage, Some((1, 100)));
    world.game_mode.menu.items.as_mut().unwrap().selected_row = 5;
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([0; 4]);
    world.refresh_camp_presentations(None)?;
    assert!(world.game_mode.menu.items_rows.as_ref().unwrap().is_empty());
    assert_eq!(world.game_mode.menu.items.as_ref().unwrap().selected_row, 0);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.items_rows = None;
    world.game_mode.menu.items = None;
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.items.is_some());
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    // A live invalid item must fail publication and leave the previous
    // checkpointed projection intact, not silently become an empty row.
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([0xff, 0xff, 1, 0]);
    assert!(world.refresh_camp_presentations(None).is_err());
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    use super::super::game_mode::CampItemsFocus;

    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert!(!world.game_mode.menu.items_list_moving());

    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::Tabs));
    world.run_application_mode(&mut interpreter, pad(crate::pad::RIGHT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));

    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::R1), 1.)?;
    assert!(world.game_mode.menu.items.as_ref().unwrap().special_bank);
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::R1), 1.)?;
    assert!(!world.game_mode.menu.items.as_ref().unwrap().special_bank);
    // Tab Circle stops the tab; the list is already idle, so Items ends.
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.items.as_ref().unwrap().phase,
        crate::message::window_items::ItemsPhase::Returning
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap()
        .inventory
        .second[0] = crate::inventory::ItemInfo([0; 4]);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert_eq!(world.game_mode.menu.items_focus, None);
    assert!(world.game_mode.menu.items.is_none());
    Ok(())
}
#[test]
fn items_square_detail_waits_for_list_entry_and_checkpoints() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut table = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    table[28 + 0x14] = 0x10;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-detail".into(),
        std::sync::Arc::from(table),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.people.get_mut(1).unwrap().inventory.second[0] =
        crate::inventory::ItemInfo([1, 0, 1, 0]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    world.refresh_camp_presentations(None)?;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, pad(crate::pad::SQUARE), 1.)?;
    assert!(world.game_mode.menu.items_detail.is_none());
    for _ in 0..8 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::SQUARE), 1.)?;
    assert_eq!(world.game_mode.menu.items_detail.unwrap().item, 1);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.run_application_mode(&mut interpreter, pad(0x0004), 1.)?;
    assert!(world.game_mode.menu.items_detail.is_some());
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert!(world.game_mode.menu.items_detail.is_none());
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.items_detail.unwrap().item, 1);
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    Ok(())
}
#[test]
fn discard_waits_for_count_action_and_list_parent_work() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut table = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    table[28 + 0x14] = 0x10;
    table[28 + 0x15] = 0x80;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-discard".into(),
        std::sync::Arc::from(table),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.people.get_mut(1).unwrap().inventory.second[0] =
        crate::inventory::ItemInfo([1, 0, 5, 0]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    world.refresh_camp_presentations(None)?;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::Action)
    );
    assert_eq!(world.game_mode.menu.items_action.unwrap().selected, 1);
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().selected, 2);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::Count)
    );
    // Count PAF370 entry duration11 blocks directions, but not Cross/Circle.
    for _ in 0..11 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert!(!world.game_mode.menu.items_action.unwrap().count_moving());
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::LastAsk)
    );
    assert!(!world.game_mode.menu.items_action.unwrap().ask_yes);
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert!(!world.game_mode.menu.items_action.unwrap().ask_yes);
    for _ in 0..8 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert!(world.game_mode.menu.items_action.unwrap().ask_yes);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::AskResult)
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let quantity = |world: &World| {
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory
            .get(0)
            .unwrap()
            .quantity()
    };
    let no_pad = Ps2PadState::default();
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::CountResult)
    );
    assert_eq!(quantity(&world), 5);
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::ActionResult)
    );
    assert_eq!(quantity(&world), 5);
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    assert_eq!(quantity(&world), 3);
    assert!(interpreter.flags.get(437));
    assert_eq!(
        world.game_mode.menu.items_rows.as_ref().unwrap()[0].quantity,
        3
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::AskResult)
    );
    assert_eq!(quantity(&world), 5);
    Ok(())
}
#[test]
fn unsupported_camp_use_preview_retains_menu_and_inventory_strict_refuses() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    use crate::accuracy::AccuracyPolicy;
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let mut seed = crate::game_state::SessionSeed::blank(
            GameBuild::Usa,
            "use-refusal".into(),
            std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
        )?;
        let ready = seed.ready_mut().unwrap();
        ready.state.config.set_current_character(1);
        ready.state.people.get_mut(1).unwrap().inventory.second[0] =
            crate::inventory::ItemInfo([1, 0, 5, 0]);
        let inventory = ready.state.people.get(1).unwrap().inventory.clone();
        let mut world = World::new_session(
            GameBuild::Usa,
            PlaybackPolicy {
                accuracy,
                ..Default::default()
            },
        );
        world.install_session_seed(ready.clone());
        assert!(world.game_mode.menu.start(3));
        assert!(world.game_mode.menu.select_tag(2));
        assert!(world.game_mode.menu.confirm());
        let child = world.prepare_camp_items_child()?;
        assert!(world.game_mode.menu.start_items_child(child));
        world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
        assert!(world.game_mode.menu.start_items_action(
            super::super::camp_item_actions::CampItemActions {
                item: 1,
                inventory_index: 0,
                quantity: 5,
                can_use: true,
                can_discard: true,
                kind: 7,
                target_mode: 0,
                effect: 1,
            }
        ));
        let before = world.game_mode.menu.items_action;
        let result = world.run_camp_items_browse(
            Ps2PadState {
                connected: true,
                held: crate::pad::CROSS,
                pressed: crate::pad::CROSS,
                ..Default::default()
            },
            0,
            0,
            &ready.state.flags,
            1.0,
        );
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .inventory,
            inventory
        );
        assert_eq!(world.game_mode.menu.items_action, before);
        assert_eq!(
            world.game_mode.menu.items_focus,
            Some(CampItemsFocus::Action)
        );
        if accuracy == AccuracyPolicy::Strict {
            assert!(result.unwrap_err().to_string().contains("FL02"));
        } else {
            result?;
            assert!(
                world
                    .diagnostics
                    .iter()
                    .any(|d| d.message.contains("decline item Use")
                        && d.message.contains("preview-fallback-not-engine-accurate"))
            );
            world.run_camp_items_browse(
                Ps2PadState {
                    connected: true,
                    held: crate::pad::CIRCLE,
                    pressed: crate::pad::CIRCLE,
                    ..Default::default()
                },
                0,
                0,
                &ready.state.flags,
                1.0,
            )?;
            assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
        }
    }
    Ok(())
}
#[test]
fn camp_item_list_pages_on_the_held_repeat_word_and_after_a_warning_cross() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    use crate::pad::{CROSS, L2, R2};
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-page".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let flags = ready.state.flags.clone();
    let open = |count: u8| -> io::Result<World> {
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        world.install_session_seed(ready.clone());
        assert!(world.game_mode.menu.start(3));
        assert!(world.game_mode.menu.select_tag(2));
        assert!(world.game_mode.menu.confirm());
        let child = world.prepare_camp_items_child()?;
        assert!(world.game_mode.menu.start_items_child(child));
        world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
        world.game_mode.menu.items_rows = Some(
            (0..count)
                .map(|index| crate::message::window_items::CampItemRow {
                    inventory_index: index,
                    item: 100 + u16::from(index),
                    quantity: 1,
                    equipped: index == 2,
                    kind: 7,
                    can_discard: false,
                    can_use: false,
                })
                .collect(),
        );
        for _ in 0..3 {
            world.game_mode.menu.tick_animation(9.0);
        }
        assert!(!world.game_mode.menu.items_list_moving());
        world.game_mode.menu.items.as_mut().unwrap().selected_row = 2;
        Ok(world)
    };
    let run = |world: &mut World, pressed: u16, repeat: u16| -> io::Result<(usize, usize)> {
        world.run_camp_items_browse(
            Ps2PadState {
                connected: true,
                held: repeat,
                pressed,
                ..Default::default()
            },
            repeat,
            pressed & 0x00f0,
            &flags,
            1.0,
        )?;
        let items = world.game_mode.menu.items.as_ref().unwrap();
        Ok((items.first_visible_row, items.selected_row))
    };
    // Twenty rows bind the ICampScroll (USA407048): CCampCursor::Run pages on
    // the repeat word (31F238), so a held R2 keeps paging; only a fresh press
    // wraps (31D1D8).
    let mut long = open(20)?;
    assert_eq!(run(&mut long, R2, R2)?, (8, 10));
    assert_eq!(run(&mut long, 0, R2)?, (12, 14));
    assert_eq!(run(&mut long, 0, R2)?, (12, 19));
    assert_eq!(run(&mut long, 0, R2)?, (12, 19), "held R2 does not wrap");
    assert_eq!(run(&mut long, R2, R2)?, (0, 0));
    // Six rows fit: only OnPush's fresh press pages (406C48).
    let mut short = open(6)?;
    assert_eq!(run(&mut short, 0, L2)?, (0, 2));
    assert_eq!(run(&mut short, L2, L2)?, (0, 0));
    // Same-Run Cross + R2 on the equipped row: OnPush warns (406A18) and
    // keeps the cursor, so a bound list still pages; a fitting one does not.
    let mut long = open(20)?;
    assert_eq!(run(&mut long, CROSS | R2, CROSS | R2)?, (8, 10));
    let mut short = open(6)?;
    assert_eq!(run(&mut short, CROSS | R2, CROSS | R2)?, (0, 2));
    assert_eq!(short.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    Ok(())
}

#[test]
fn held_count_direction_uses_shared_native_repeat_and_checkpoint() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-repeat".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    let facts = super::super::camp_item_actions::CampItemActions {
        item: 1,
        inventory_index: 0,
        quantity: 20,
        can_discard: true,
        can_use: false,
        kind: 1,
        target_mode: 0,
        effect: 0,
    };
    assert!(world.game_mode.menu.start_items_action(facts));
    world
        .game_mode
        .menu
        .items_action
        .as_mut()
        .unwrap()
        .select_action(true);
    assert!(world.game_mode.menu.start_items_count());
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    for _ in 0..11 {
        world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    }
    assert!(!world.game_mode.menu.items_action.unwrap().count_moving());
    let mut hold = |world: &mut World, edge: u16| -> io::Result<()> {
        let pad = Ps2PadState {
            connected: true,
            held: crate::pad::UP,
            pressed: edge,
            ..Default::default()
        };
        let repeat = world.pad.window_direction_edges(crate::pad::UP, edge);
        world.run_application_mode_with_repeat(&mut interpreter, pad, repeat, edge, 1.)?;
        Ok(())
    };
    hold(&mut world, crate::pad::UP)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    for _ in 0..6 {
        hold(&mut world, 0)?;
    }
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..6 {
        hold(&mut world, 0)?;
    }
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    hold(&mut world, 0)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 3);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    for _ in 0..7 {
        hold(&mut world, 0)?;
    }
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 3);
    Ok(())
}

#[test]
fn map_camp_runs_the_map_display_and_exits_on_circle() -> io::Result<()> {
    struct Points;
    impl crate::world::EventAssets for Points {
        fn warp_region(
            &mut self,
            region: u8,
        ) -> io::Result<Option<crate::message::warp::WarpRegion>> {
            assert_eq!(region, 1);
            let mut member = Vec::from(2u32.to_le_bytes());
            for (map, x, y) in [(136u16, 72i16, -147i16), (312, -40, 60)] {
                let mut row = [0u8; 16];
                row[..2].copy_from_slice(&map.to_le_bytes());
                row[2..4].copy_from_slice(&x.to_le_bytes());
                row[4..6].copy_from_slice(&y.to_le_bytes());
                row[6..8].copy_from_slice(&15u16.to_le_bytes());
                if map == 312 {
                    row[8..10].copy_from_slice(&90i16.to_le_bytes());
                    row[12] = 2; // floor
                    row[13] = 1; // arrow shown
                }
                member.extend_from_slice(&row);
            }
            crate::message::warp::WarpRegion::parse(&member, std::sync::Arc::default()).map(Some)
        }
    }
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    assert!(world.game_mode.menu.start_map(312));
    assert_eq!(world.game_mode.menu.page, CampPage::Map);
    assert_eq!(world.game_mode.menu.map.unwrap().region, Some(1));
    world.fill_map_camp_points(&mut Points)?;
    assert_eq!(
        world.game_mode.menu.map.unwrap().cursor(),
        Some([-40.0, 60.0]),
        "Init matches record map 312 against config +0x49C % 1000"
    );

    let map = world.game_mode.menu.map.unwrap();
    let marker = map.marker.unwrap();
    assert_eq!(
        (marker.position, marker.floor, map.floor),
        ([-40, 60], 2, 2)
    );
    assert_eq!(marker.arrow(), Some(0.0));
    assert_eq!(map.icons, [None; 4], "no session cfg targets");
    assert_eq!(map.warp_icons, [None; 24], "no session flags");
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let mut pad = Ps2PadState {
        connected: true,
        ..Default::default()
    };
    pad.sticks[0] = 255; // right: (127 - 32) capped at 90 -> 90/16 = 5
    world.run_camp_input_for_test(&mut interpreter, pad, 1.0)?;
    assert_eq!(
        world.game_mode.menu.map.unwrap().cursor(),
        Some([-35.0, 60.0])
    );
    assert!(
        world.game_mode.menu.idle_clock() == 0.0,
        "no camp idle listener"
    );
    let home = Ps2PadState {
        connected: true,
        pressed: crate::pad::L1,
        ..Default::default()
    };
    world.run_camp_input_for_test(&mut interpreter, home, 1.0)?;
    assert!(world.game_mode.menu.map.unwrap().working);
    for _ in 0..8 {
        world.run_camp_input_for_test(&mut interpreter, Ps2PadState::default(), 1.0)?;
    }
    assert_eq!(
        world.game_mode.menu.map.unwrap().cursor(),
        Some([-40.0, 60.0])
    );
    let circle = Ps2PadState {
        connected: true,
        pressed: crate::pad::R1,
        ..Default::default()
    };
    world.run_camp_input_for_test(&mut interpreter, circle, 1.0)?;
    assert!(!world.game_mode.menu.map.unwrap().working);
    assert!(world.audio_requests.iter().any(|request| matches!(
        request.kind,
        super::super::audio::AudioRequestKind::SePlay { bank: 0, id: 2, .. }
    )));
    assert_eq!(world.game_mode.menu.request, None);
    world.run_camp_input_for_test(&mut interpreter, Ps2PadState::default(), 1.0)?;
    assert_eq!(
        world.game_mode.menu.request,
        Some(CampRequest::Exit),
        "state_Run hands the idle-fade exit to state_Exit"
    );
    let mut unplaced = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    assert!(unplaced.game_mode.menu.start_map(312));
    let error = unplaced
        .run_camp_input_for_test(&mut interpreter, pad, 1.0)
        .unwrap_err();
    assert!(error.to_string().contains("FL02"), "{error}");
    Ok(())
}
#[test]
fn strict_camp_sound_stack_publishes_once_with_native_task_transition() -> io::Result<()> {
    let policy = PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Strict,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.field_active = true;
    world.map.displayed = Some(5);
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes.clone()
    }));
    world.game_mode.pending = 3;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(world.publish_camp_application_artifact(TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".into(),
        decoded: bytes
    }));
    world.fade.replace(0, ColorFade::new(0, 0, 0., 17, 0)?)?;
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .contains(&ModeEffect::RunCampTask)
    );
    world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(world.game_mode.environment.as_ref().unwrap().audio_pushed);
    assert_eq!(
        world
            .audio_requests
            .iter()
            .filter(|request| matches!(
                request.kind,
                super::super::audio::AudioRequestKind::SeStack {
                    pushed: true,
                    fade: 12
                }
            ))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn checkpoint_midcamp_restores_application_and_environment() -> io::Result<()> {
    let policy = PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.field_active = true;
    world.map.displayed = Some(5);
    let file = crate::placement::character_file(1, GameBuild::Usa);
    let crate::actors::CreateOutcome::Created(hero) = world.actors.create(1, 0, file, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    world.actors.get_mut(hero).unwrap().halt_mask = 2;
    world.actors.get_mut(hero).unwrap().data_attached = true;
    world.map.visibility.set_display(0, true);
    world.map.world_clock.selected = 1;
    world.camera_system.system.lens_mut().angle_260 = 47.5;
    world.camera_system.rail_frame = 8.25;
    world.application.battle_tactics_pause_byte = 0xa5;
    let field_camera = world.camera_system.clone();
    world.script_pause = super::super::script_pause::ScriptPauseFloat::from_bits(4.0f32.to_bits());
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes.clone()
    }));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    assert_eq!(
        world.game_mode.request(3, &mut world.application, Some(0)),
        super::super::game_mode::ModeRequest::Accepted
    );
    let first = world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(first.contains(&ModeEffect::SaveAndHalt));
    assert_eq!(world.map.world_clock.selected, 0);
    assert_eq!(world.actors.get(hero).unwrap().halt_mask, 10);
    assert_eq!(f32::from_bits(world.script_pause.bits()), 3.);
    assert!(world.publish_camp_application_artifact(TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".into(),
        decoded: bytes
    }));
    world.fade.replace(0, ColorFade::new(0, 0, 0., 17, 0)?)?;
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .contains(&ModeEffect::RunCampTask)
    );
    world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(world.game_mode.menu.active);
    assert_eq!(world.game_mode.menu.saved_pause_byte, Some(0xa5));
    assert_eq!(world.application.battle_tactics_pause_byte, 1);
    for group in 0..crate::script_sprites::GROUP_COUNT {
        assert_eq!(world.script_sprites.helper_display(group), Some(false));
    }
    assert_eq!(world.map.visibility.display(0), Some(false));
    assert!(world.actors.get(hero).unwrap().render.no_render);
    assert!(
        world
            .game_mode
            .environment
            .as_ref()
            .unwrap()
            .display
            .is_some()
    );
    assert!(
        world
            .game_mode
            .environment
            .as_ref()
            .unwrap()
            .windows
            .is_some()
    );

    assert_eq!(
        world
            .game_mode
            .environment
            .as_ref()
            .and_then(|environment| environment.camera.as_ref())
            .map(|camera| camera.saved()),
        Some(&field_camera)
    );
    assert_ne!(world.camera_system.rail_frame, 8.25);
    world.camera_system.system.lens_mut().angle_260 = 13.0;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode = Default::default();
    world.application = Default::default();
    world.map.world_clock.selected = 1;
    world.actors.get_mut(hero).unwrap().halt_mask = 0;
    world.actors.get_mut(hero).unwrap().render.no_render = false;
    world.map.visibility.set_display(0, true);
    world.script_pause = Default::default();
    world.camera_system = Default::default();
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.active);
    assert_eq!(world.camera_system.system.lens().angle_260, 13.0);
    world.camera_system.system.lens_mut().angle_260 = field_camera.system.lens().angle_260 + 1.0;
    let mut changed = world.clone();
    if let Some(camera) = changed
        .game_mode
        .environment
        .as_mut()
        .and_then(|environment| environment.camera.take())
    {
        let mut saved = camera.saved().clone();
        saved.rail_frame = 9.0;
        changed.game_mode.environment.as_mut().unwrap().camera = Some(
            super::super::camp_camera::CampCameraSnapshot::push(&mut saved)?,
        );
    }
    assert_ne!(
        changed.seeded_digest(String::new()),
        world.seeded_digest(String::new())
    );

    assert_eq!(world.application.task_readiness(3), 4);
    assert_eq!(world.actors.get(hero).unwrap().halt_mask, 10);
    assert!(world.actors.get(hero).unwrap().render.no_render);
    assert_eq!(world.map.visibility.display(0), Some(false));
    assert_eq!(f32::from_bits(world.script_pause.bits()), 1.);

    assert!(world.actors.remove(hero));
    let crate::actors::CreateOutcome::Created(replacement) = world.actors.create(2, 0, None, 0)?
    else {
        return Err(io::Error::other("replacement creation refused"));
    };
    let crate::actors::CreateOutcome::Created(new_slot) = world.actors.create(3, 0, None, 0)?
    else {
        return Err(io::Error::other("new-slot creation refused"));
    };
    assert_eq!(replacement.index, hero.index);
    assert_ne!(replacement.generation, hero.generation);
    world.actors.get_mut(replacement).unwrap().halt_mask = 0x55;
    world.actors.get_mut(new_slot).unwrap().halt_mask = 0x33;
    let exit = Ps2PadState {
        connected: true,
        pressed: crate::pad::CIRCLE,
        ..Default::default()
    };

    for _ in 0..128 {
        if world.fade.get(0).is_none_or(|fade| fade.working() != 1) {
            break;
        }
        world.fade.run(1.0, false)?;
    }
    assert_ne!(world.fade.get(0).map(|fade| fade.working()), Some(1));
    world.run_application_mode(&mut interpreter, Ps2PadState { pressed: 0, ..exit }, 6.)?;
    assert_eq!(
        world.run_application_mode(&mut interpreter, exit, 1.)?,
        vec![ModeEffect::BeginExitFade]
    );
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .is_empty()
    );
    world.fade.replace(0, ColorFade::new(0, 0, 0., 17, 0)?)?;
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .is_empty()
    );
    assert_eq!(world.application.task_readiness(3), 7);
    let release_checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.application.records[1] = Default::default();
    release_checkpoint.restore(&mut world)?;
    assert_eq!(world.application.task_readiness(3), 7);
    let mut assets = super::super::NoAssets;
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(3), 6);
    assert_eq!(world.application.battle_tactics_pause_byte, 0xa5);
    for group in 0..crate::script_sprites::GROUP_COUNT {
        assert_eq!(world.script_sprites.helper_display(group), Some(true));
    }
    assert_eq!(
        world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?,
        vec![ModeEffect::RestoreField]
    );
    assert_eq!(world.map.world_clock.selected, 1);
    assert_eq!(world.actors.get(replacement).unwrap().halt_mask, 2);
    assert_eq!(world.actors.get(new_slot).unwrap().halt_mask, 0);
    assert!(!world.actors.get(replacement).unwrap().render.no_render);
    assert!(!world.actors.get(new_slot).unwrap().render.no_render);
    assert_eq!(world.map.visibility.display(0), Some(true));

    assert_eq!(world.camera_system, field_camera);
    assert!(!world.game_mode.menu.active);
    assert_eq!(world.application.task_readiness(3), 6);
    assert!(world.application.artifacts.iter().any(|artifact| {
        artifact
            .as_ref()
            .is_some_and(|artifact| artifact.number == 3)
    }));
    Ok(())
}

#[test]
fn camp_task_only_starts_after_source_artifact_and_run_stage() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    let field = TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".to_owned(),
        decoded: bytes.clone(),
    };
    assert!(world.install_field_application_task(field));
    assert_eq!(world.application.task_readiness(2), 4);
    assert!(world.messages.windows.overlay_running(Overlay::Field));
    assert_eq!(
        world.game_mode.request(3, &mut world.application, Some(0)),
        super::super::game_mode::ModeRequest::Accepted
    );
    let effects = world.advance_application_mode(true);
    assert_eq!(
        effects,
        vec![
            ModeEffect::SaveAndHalt,
            ModeEffect::BeginCamp,
            ModeEffect::StopMapNameAndLoadCampAssets
        ]
    );
    assert_eq!(world.application.task_readiness(3), 1);
    let camp = TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".to_owned(),
        decoded: bytes,
    };
    assert!(world.publish_camp_application_artifact(camp));
    assert_eq!(world.application.task_readiness(3), 3);
    assert!(
        world
            .advance_application_mode(false)
            .contains(&ModeEffect::RunCampTask)
    );
    assert_eq!(world.application.task_readiness(3), 3);
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::CampFadeIn]
    );
    assert_eq!(world.application.task_readiness(3), 4);
    assert!(world.game_mode.menu.active);
    assert!(world.messages.windows.overlay_running(Overlay::Camp));
    assert!(world.game_mode.menu.cancel());
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::BeginExitFade]
    );
    assert!(world.advance_application_mode(true).is_empty());
    assert!(world.advance_application_mode(false).is_empty());
    assert_eq!(world.application.task_readiness(3), 7);
    assert!(world.battle.runtime.is_none());
    let mut assets = super::super::NoAssets;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(3), 6);
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::RestoreField]
    );
    assert!(!world.messages.windows.overlay_running(Overlay::Camp));
    assert!(world.messages.windows.overlay_running(Overlay::Field));
    let retained = world
        .application
        .artifacts
        .iter()
        .find_map(|artifact| artifact.as_ref().filter(|artifact| artifact.number == 3))
        .cloned()
        .unwrap();
    assert_eq!(
        world.game_mode.request(3, &mut world.application, Some(0)),
        super::super::game_mode::ModeRequest::Accepted
    );
    world.advance_application_mode(true);
    // SetProcessTask reuses the retained decoded image at raw5/readiness3;
    // a fresh disk-read stage3/readiness2 is not repeated.
    assert_eq!(world.application.task_readiness(3), 3);
    assert_eq!(
        world
            .application
            .records
            .iter()
            .find(|row| row.number == 3)
            .unwrap()
            .status,
        5
    );
    assert_eq!(
        world
            .application
            .artifacts
            .iter()
            .find_map(|artifact| { artifact.as_ref().filter(|artifact| artifact.number == 3) }),
        Some(&retained)
    );
    Ok(())
}

#[test]
fn field_start_reopens_world_clock_saved_under_pushed_time_enable() -> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "saved clock enable".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    world.install_session_seed(seed.ready().unwrap().clone());
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.config.update_application_flag_byte(3, 0x10, 0)?;
    world.map.world_clock = seed.state.config.world_clock();
    assert!(!world.map.world_clock.enabled);
    world.field_active = true;
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: vec![1, 2, 3].into()
    }));
    // USA CGame::Step1 384D18..28 sets cfg+3 bit4 on every field start.
    assert!(world.map.world_clock.enabled);
    let config = &world.session_seed.as_ref().unwrap().state.config;
    assert!(config.world_clock().enabled);
    Ok(())
}
// CCampItemListWindow::OnPush 406968: Select sorts every possession by its
// OtherData 1 member 9 key, keeps the cursor index and plays PlayOrderlySound
// (SE8); the special bank (+2D5) takes the press and changes nothing.
#[test]
fn items_select_sorts_the_possessions_and_keeps_the_cursor_index() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut table = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    for item in 1..=3 {
        table[28 * item + 0x14] = 0x10;
    }
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-sort".into(),
        std::sync::Arc::from(table),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let inventory = &mut ready.state.people.get_mut(1).unwrap().inventory;
    for (slot, item) in [3u8, 1, 2].into_iter().enumerate() {
        inventory.second[slot] = crate::inventory::ItemInfo([item, 0, item, 0]);
    }
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.camp_item_sort_keys = Some(std::sync::Arc::from([0u16, 10, 20, 30]));
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    world.refresh_camp_presentations(None)?;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    let _ = world.take_audio_publication(1, 1.0);
    let order = |world: &World| {
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory
            .second[..3]
            .iter()
            .map(|entry| (entry.item(), entry.quantity()))
            .collect::<Vec<_>>()
    };
    let selected = world.game_mode.menu.items.as_ref().unwrap().selected_row;
    world.run_application_mode(&mut interpreter, pad(crate::pad::SELECT), 1.)?;
    assert_eq!(order(&world), [(1, 1), (2, 2), (3, 3)]);
    assert_eq!(
        world.game_mode.menu.items.as_ref().unwrap().selected_row,
        selected
    );
    assert!(
        world
            .take_audio_publication(1, 1.0)
            .requests
            .iter()
            .any(|request| matches!(
                request.kind,
                crate::world::audio::AudioRequestKind::SePlay { bank: 0, id: 8, .. }
            ))
    );

    // The special bank ignores Select.
    let inventory = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory;
    inventory.second.swap(0, 2);
    world.game_mode.menu.items.as_mut().unwrap().special_bank = true;
    let before = order(&world);
    world.run_application_mode(&mut interpreter, pad(crate::pad::SELECT), 1.)?;
    assert_eq!(order(&world), before);
    assert!(world.take_audio_publication(1, 1.0).requests.is_empty());
    Ok(())
}
