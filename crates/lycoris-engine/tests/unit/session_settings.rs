//! Isolated host-modal and replay boundaries; no disc, preferences, or saves.
use super::*;
use crate::world::game_mode::{CampSettingsOutcome, CampSettingsRequest};

fn with_settings_stack(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(work)?
        .join()
        .map_err(|_| io::Error::other("settings boundary test panicked"))?
}

fn settled_camp_session() -> io::Result<PlaybackSession> {
    let payload: Arc<[u8]> = [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0x0f, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "settings-modal-test".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    // This fixture tests host journals without source-backed camp geometry.
    // The strict camp check is exercised separately by application_runtime.
    options.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    let mut session = PlaybackSession::start(prepared, Box::new(crate::world::NoAssets), options)?;
    assert!(session.world.game_mode.menu.start(3));
    assert!(session.world.game_mode.menu.select_tag(5));
    session.world.game_mode.menu.tick_animation(6.0);
    // Reconstruct the already-entered Camp boundary. Its parent, rather than
    // the host settings child, owns these native field/script halt masks.
    session.world.game_mode.save_environment_live = true;
    // Accepted Command0A sets flag0 before the modal starts; the native clock
    // gate retains it until Camp's eventual RestoreField, not child return.
    session.interpreter.flags.set(0, true);
    session.world.clock_environment.scripts_halted = true;
    session.world.clock_environment.camera_halted = true;
    session.world.map.world_clock.counters = [900, 2_000];
    session.world.map.world_clock.enabled = true;
    session.world.map.world_clock.running = [true; 2];
    session.world.map.animation.set_halt(
        crate::world::map_animation::HALT_SCENE_ENVIRONMENT,
        crate::world::map_animation::HALT_SCENE_ENVIRONMENT,
    );
    session.record_inputs(true);
    Ok(session)
}

fn settings_session() -> io::Result<PlaybackSession> {
    let mut session = settled_camp_session()?;
    assert!(session.world.game_mode.menu.confirm());
    session
        .world
        .fade
        .replace(0, crate::fade::ColorFade::new(0, 0x8000_0000, 0.0, 17, 0)?)?;
    assert!(session.world.game_mode.menu.admit_settings(0, 3).is_some());
    session.record_inputs(true);
    Ok(session)
}

#[test]
fn camp_settings_transition_runs_only_modal_ticks_and_replays_the_return() -> io::Result<()> {
    with_settings_stack(|| {
        use crate::world::game_mode::CampSettingsStage;
        let mut session = settled_camp_session()?;
        let script_slots = session.interpreter.slots_snapshot();
        let trace_len = session.interpreter.trace().len();
        let clocks = session.world.map.world_clock.clone();
        session.set_pad_state(crate::pad::Ps2PadState {
            connected: true,
            held: crate::pad::CROSS,
            pressed: crate::pad::CROSS,
            ..Default::default()
        });
        let confirm = session.run()?;
        assert_eq!(confirm.tick, Tick(1));
        assert!(confirm.audio.camp_settings_opening_order.is_some());
        assert!(session.camp_settings_request().is_none());
        for tick in 2..=19 {
            let outgoing = session.run()?;
            assert_eq!(outgoing.tick, Tick(tick));
            assert!(outgoing.audio.requests.is_empty());
            assert!(session.camp_settings_request().is_none());
            assert_eq!(session.interpreter.slots_snapshot(), script_slots);
            assert_eq!(session.interpreter.trace().len(), trace_len);
            assert_eq!(session.world.map.world_clock, clocks);
        }
        let hold = session.run()?;
        // The setter draws elapsed 0 on update 1. On update 20 the
        // manager draws 19/20, advances to 20 and reports hold to camp.
        assert_eq!(hold.tick, Tick(20));
        assert_eq!(session.world.fade.get(0).unwrap().working(), 3);
        assert_eq!(session.world.fade_colors[0], Some([0x7900_0000; 4]));
        let request = session.camp_settings_request().unwrap();
        assert_eq!(request.opened_tick, 20);
        let digest = session.last_digest().to_owned();
        assert_eq!(session.run().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(session.tick(), Tick(20));
        assert_eq!(session.last_digest(), digest);
        session.complete_camp_settings(request, CampSettingsOutcome::End)?;
        assert_eq!(session.tick(), Tick(20), "completion cannot perform a Run");
        session.run()?;
        assert_eq!(
            session.world.game_mode.menu.settings_stage,
            Some(CampSettingsStage::Returning)
        );
        assert_eq!(session.world.fade_colors[0], Some([0x8000_0000; 4]));
        for _ in 0..16 {
            session.run()?;
            assert_eq!(session.interpreter.slots_snapshot(), script_slots);
            assert_eq!(session.interpreter.trace().len(), trace_len);
            assert_eq!(session.world.map.world_clock, clocks);
        }
        assert_eq!(session.world.game_mode.menu.settings_stage, None);
        assert_eq!(session.world.game_mode.menu.selection, 5);
        assert!(session.world.game_mode.owns_field_halt());
        let transcript = crate::session::test_replay::recorded(&mut session)?;
        let target = session.tick();
        let mut restored = settled_camp_session()?;
        restored.install_replay_transcript(transcript.clone())?;
        while restored.tick() < target {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), transcript.target_digest);
        assert_eq!(restored.world.game_mode.menu.selection, 5);
        assert_eq!(restored.world.game_mode.menu.settings_stage, None);
        assert_eq!(restored.interpreter.slots_snapshot(), script_slots);
        let (at_fade, _) =
            crate::session::test_replay::replay_to(settled_camp_session()?, &transcript, 11)?;
        assert_eq!(
            at_fade.world.game_mode.menu.settings_stage,
            Some(CampSettingsStage::FadingOut)
        );
        let (_, digest) =
            crate::session::test_replay::replay_to(settled_camp_session()?, &transcript, target.0)?;
        assert_eq!(digest, transcript.target_digest);
        Ok(())
    })
}

#[test]
fn settings_hold_refuses_run_and_queued_input_without_advancing_world() -> io::Result<()> {
    with_settings_stack(|| {
        let mut session = settings_session()?;
        let before = session.world.game_mode.clone();
        let request = session.camp_settings_request().unwrap();
        assert!(!session.world.game_mode.menu.select_tag(6));
        assert!(session.world.game_mode.menu.take_request().is_none());
        session.set_pad_state(crate::pad::Ps2PadState {
            connected: true,
            held: crate::pad::CROSS,
            pressed: crate::pad::CROSS,
            ..Default::default()
        });
        session.push_window_input(crate::message::WindowInput::Confirm);
        session.set_movie_input(crate::movie::MovieInput::new(crate::pad::CROSS));
        assert!(session.pending_pad_state.is_none());
        assert!(session.pending_window_inputs.is_empty());
        assert_eq!(
            session.pending_movie_input,
            crate::movie::MovieInput::default()
        );
        assert_eq!(
            session.run_once().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(session.tick(), Tick(0));
        assert_eq!(session.world.game_mode, before);
        let stale = CampSettingsRequest {
            sequence: request.sequence.wrapping_add(1),
            ..request
        };
        assert!(
            session
                .complete_camp_settings(stale, CampSettingsOutcome::End)
                .is_err()
        );
        assert_eq!(session.camp_settings_request(), Some(request));
        session.complete_camp_settings(request, CampSettingsOutcome::Back)?;
        assert_eq!(
            session.tick(),
            Tick(0),
            "acknowledging a result cannot execute a Run"
        );
        assert_eq!(session.camp_settings_request(), None);
        assert_eq!(
            session.world.game_mode, before,
            "completion applies only at Sync"
        );
        assert!(session.settings_input_release);
        assert!(session.pending_settings_completion.is_some());
        assert!(
            session
                .complete_camp_settings(request, CampSettingsOutcome::Back)
                .is_err()
        );
        Ok(())
    })
}

#[test]
fn settings_completion_is_journalled_and_replayed_with_both_outcomes() -> io::Result<()> {
    with_settings_stack(|| {
        for outcome in [CampSettingsOutcome::End, CampSettingsOutcome::Back] {
            let mut session = settings_session()?;
            let request = session.camp_settings_request().unwrap();
            session.set_dialogue_mode(crate::game_state::DialogueMode::TextOnly);
            session.complete_camp_settings(request, outcome)?;
            session.set_pad_state(crate::pad::Ps2PadState {
                connected: true,
                held: crate::pad::CROSS,
                pressed: crate::pad::CROSS,
                ..Default::default()
            });
            assert_eq!(
                session.pending_pad_state,
                Some(crate::pad::Ps2PadState::default())
            );
            session.run()?;
            assert!(session.world.camp_settings_request().is_none());
            assert_eq!(session.world.game_mode.menu.selection, 5);
            assert!(session.world.game_mode.menu.active);
            assert_eq!(
                session.world.game_mode.menu.settings_stage,
                Some(crate::world::game_mode::CampSettingsStage::Returning)
            );
            assert_eq!(session.world.fade.get(0).unwrap().working(), 1);
            let transcript = crate::session::test_replay::recorded(&mut session)?;
            assert_eq!(transcript.boundaries.len(), 1);
            assert_eq!(
                transcript.boundaries[0].dialogue_mode,
                Some(crate::game_state::DialogueMode::TextOnly)
            );
            let completion = transcript.boundaries[0].settings_completion.unwrap();
            assert_eq!(completion.request, request);
            assert_eq!(completion.outcome, outcome);
            let mut restored = settings_session()?;
            restored.set_dialogue_mode(crate::game_state::DialogueMode::VoiceOnly);
            restored.install_replay_transcript(transcript.clone())?;
            assert!(restored.pending_dialogue_mode.is_none());
            let replay = restored.replay_transcript_step()?;
            assert_eq!(replay.digest, transcript.target_digest);
            assert!(restored.world.camp_settings_request().is_none());
            assert_eq!(restored.world.talk.runtime.config.message_speed, 1);
        }
        Ok(())
    })
}

fn source_control_settings_session() -> io::Result<PlaybackSession> {
    // This fixture exercises the saved EE config and command record, not the
    // decoder or DSP, which have separate disc-backed tests.
    let mut session = settings_session()?;
    let crate::game_state::SessionSeed::Ready(mut seed) = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "settings-modal-test".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    seed.state.config.set_current_character(1);
    seed.state.config.set_party([1, 0, 0, 0, 0]);
    session.world.install_session_seed(*seed);
    let mut control = crate::bgm_control::BgmController::new(
        crate::bgm_control::QualifiedBgmInit::usa_small_ring(false),
    )
    .map_err(io::Error::other)?;
    control
        .install_sound(crate::native_sound::NativeSoundProfile {
            rooms: [crate::native_sound::RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .map_err(io::Error::other)?;
    session.world.audio.native_bgm = Some(control);
    session.record_inputs(true);
    Ok(session)
}

#[test]
fn application_camera_setting_without_camp_commits_at_sync_and_survives_seek_replay()
-> io::Result<()> {
    with_settings_stack(|| {
        let mut session = source_control_settings_session()?;
        let request = session.camp_settings_request().unwrap();
        session.complete_camp_settings(request, CampSettingsOutcome::End)?;
        session.run()?;
        assert!(session.camp_settings_request().is_none());
        let original = session
            .world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .battle_camera_mode();
        session.set_battle_camera_homing(true)?;
        assert_eq!(
            session
                .world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .battle_camera_mode(),
            original
        );
        assert_eq!(session.pending_battle_camera_homing, Some(true));
        session.run()?;
        assert_eq!(
            session
                .world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .battle_camera_mode(),
            2
        );
        let transcript = crate::session::test_replay::recorded(&mut session)?;
        assert!(
            transcript
                .boundaries
                .iter()
                .any(|boundary| boundary.battle_camera_homing == Some(true)
                    && boundary.settings_completion.is_none())
        );
        let mut restored = source_control_settings_session()?;
        restored.set_battle_camera_homing(false)?;
        restored.install_replay_transcript(transcript.clone())?;
        assert_eq!(restored.pending_battle_camera_homing, None);
        for _ in 0..transcript.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(
            restored
                .world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .battle_camera_mode(),
            2
        );
        assert_eq!(restored.last_digest(), transcript.target_digest);
        let (session, _) = crate::session::test_replay::replay_to(
            source_control_settings_session()?,
            &transcript,
            1,
        )?;
        assert_eq!(
            session
                .world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .battle_camera_mode(),
            original
        );
        let (session, _) = crate::session::test_replay::replay_to(
            source_control_settings_session()?,
            &transcript,
            2,
        )?;
        assert_eq!(
            session
                .world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .battle_camera_mode(),
            2
        );
        let mut absent = settings_session()?;
        assert_eq!(
            absent.set_battle_camera_homing(true).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        Ok(())
    })
}
