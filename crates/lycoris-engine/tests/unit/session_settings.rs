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
    // Strict camp admission is exercised separately by application_runtime.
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
    session.refresh_initial_checkpoint();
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
    session.refresh_initial_checkpoint();
    Ok(session)
}

#[test]
fn native_camp_settings_transition_runs_only_modal_ticks_and_replays_the_return() -> io::Result<()>
{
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
        for tick in 2..=20 {
            let outgoing = session.run()?;
            assert_eq!(outgoing.tick, Tick(tick));
            assert!(outgoing.audio.requests.is_empty());
            assert!(session.camp_settings_request().is_none());
            assert_eq!(session.interpreter.slots_snapshot(), script_slots);
            assert_eq!(session.interpreter.trace().len(), trace_len);
            assert_eq!(session.world.map.world_clock, clocks);
        }
        let black = session.run()?;
        assert_eq!(black.tick, Tick(21));
        assert_eq!(session.world.fade_colors[0], Some([0x8000_0000; 4]));
        let request = session.camp_settings_request().unwrap();
        assert_eq!(request.opened_tick, 21);
        let digest = session.last_digest().to_owned();
        assert_eq!(session.run().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(session.tick(), Tick(21));
        assert_eq!(session.last_digest(), digest);
        session.complete_camp_settings(request, CampSettingsOutcome::End)?;
        assert_eq!(session.tick(), Tick(21), "completion cannot perform a Run");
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
        let transcript = session.export_replay_transcript();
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
        session.seek(Tick(11), |_| false)?;
        assert_eq!(
            session.world.game_mode.menu.settings_stage,
            Some(CampSettingsStage::FadingOut)
        );
        session.seek(target, |_| false)?;
        assert_eq!(session.last_digest(), transcript.target_digest);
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
        assert_eq!(
            session.seek(Tick(2), |_| true).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(
            session.settings_input_release,
            "refused seek retains the neutral input gate"
        );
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
            let transcript = session.export_replay_transcript();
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

#[test]
fn vibration_settings_apply_at_sync_and_replay_the_same_motor_future() -> io::Result<()> {
    with_settings_stack(|| {
        use crate::vibration::MotorPair;
        use crate::world::game_mode::NativeVibrationOption;

        for confirmation in [false, true] {
            let mut session = settings_session()?;
            session.world.set_native_vibration_option(false, false);
            session.refresh_initial_checkpoint();
            let initial = session.world.vibration.clone();
            let request = session.camp_settings_request().unwrap();
            let option = NativeVibrationOption {
                enabled: true,
                confirmation,
            };
            let stale = CampSettingsRequest {
                sequence: request.sequence.wrapping_add(1),
                ..request
            };
            assert!(
                session
                    .complete_camp_settings_with_vibration(
                        stale,
                        CampSettingsOutcome::End,
                        Some(option)
                    )
                    .is_err()
            );
            assert_eq!(session.world.vibration, initial);
            session.complete_camp_settings_with_vibration(
                request,
                CampSettingsOutcome::End,
                Some(option),
            )?;
            assert_eq!(session.tick(), Tick(0));
            assert_eq!(
                session.world.vibration, initial,
                "host acknowledgment cannot apply the option"
            );

            let accepted = session.run()?;
            assert!(session.world.vibration.pad0.enabled);
            assert_eq!(
                accepted.vibration,
                MotorPair {
                    small: false,
                    large: if confirmation { 192 } else { 0 },
                }
            );
            let transcript = session.export_replay_transcript();
            assert_eq!(
                transcript.boundaries[0]
                    .settings_completion
                    .unwrap()
                    .vibration,
                Some(option)
            );
            let mut restored = settings_session()?;
            restored.world.set_native_vibration_option(false, false);
            restored.refresh_initial_checkpoint();
            restored.install_replay_transcript(transcript.clone())?;
            let replay = restored.replay_transcript_step()?;
            assert_eq!(replay.digest, transcript.target_digest);
            assert_eq!(replay.vibration, accepted.vibration);
            assert_eq!(restored.world.vibration, session.world.vibration);
            for _ in 0..12 {
                let expected = session.run()?;
                let actual = restored.run()?;
                assert_eq!(actual.vibration, expected.vibration);
                assert_eq!(actual.digest, expected.digest);
            }
            assert_eq!(
                session.world.committed_vibration_pair(),
                MotorPair::default()
            );
        }
        Ok(())
    })
}

#[test]
fn launch_dialogue_mode_survives_initial_picture_and_tick_zero_replay() -> io::Result<()> {
    with_settings_stack(|| {
        let mut session = settings_session()?;
        session.configure_entry_dialogue_mode(crate::game_state::DialogueMode::VoiceOnly)?;
        session.seek(Tick(0), |_| false)?;
        assert_eq!(session.world.talk.runtime.config.message_speed, 2);
        let transcript = session.export_replay_transcript();
        assert_eq!(transcript.target_tick, 0);
        let mut restored = settings_session()?;
        restored.configure_entry_dialogue_mode(crate::game_state::DialogueMode::VoiceOnly)?;
        restored.install_replay_transcript(transcript.clone())?;
        assert_eq!(restored.last_digest(), transcript.target_digest);
        assert_eq!(restored.world.talk.runtime.config.message_speed, 2);
        let request = session.camp_settings_request().unwrap();
        session.complete_camp_settings(request, CampSettingsOutcome::Back)?;
        session.run()?;
        assert_eq!(session.world.talk.runtime.config.message_speed, 2);
        assert!(
            session
                .configure_entry_dialogue_mode(crate::game_state::DialogueMode::TextOnly)
                .is_err()
        );
        Ok(())
    })
}

#[test]
fn dialogue_settings_preserve_other_native_config_bits() -> io::Result<()> {
    use crate::game_state::{CONFIG_BYTES, ConfigState, DialogueMode};
    let mut bytes = vec![0xa5; CONFIG_BYTES];
    bytes[0] = 0xcf;
    let mut config = ConfigState::from_bytes(&bytes)?;
    for mode in DialogueMode::ALL {
        config.set_dialogue_mode(mode);
        assert_eq!(config.dialogue_mode(), mode);
        assert_eq!(config.bytes()[0] & !0x30, bytes[0] & !0x30);
        assert_eq!(&config.bytes()[1..], &bytes[1..]);
    }
    Ok(())
}

fn source_control_settings_session() -> io::Result<PlaybackSession> {
    // This fixture exercises the saved EE config/command ledger, not source
    // decoder or DSP qualification, which have separate disc-backed tests.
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
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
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
    session.refresh_initial_checkpoint();
    Ok(session)
}

#[test]
fn sound_output_settings_preserve_other_saved_options() -> io::Result<()> {
    use crate::game_state::{CONFIG_BYTES, ConfigState};
    let bytes = vec![0xa5; CONFIG_BYTES];
    let mut config = ConfigState::from_bytes(&bytes)?;
    for raw in [0, 1, 2, 3, 0xff] {
        config.set_sound_output(raw);
        assert_eq!(config.sound_output(), raw & 3);
        assert_eq!(config.bytes()[0] & !0x0c, bytes[0] & !0x0c);
        assert_eq!(&config.bytes()[1..], &bytes[1..]);
    }
    Ok(())
}

#[test]
fn sound_output_entry_and_settings_completion_replay_the_same_native_command() -> io::Result<()> {
    with_settings_stack(|| {
        for outcome in [CampSettingsOutcome::End, CampSettingsOutcome::Back] {
            let mut session = source_control_settings_session()?;
            session.configure_entry_sound_output(3)?;
            session.seek(Tick(0), |_| false)?;
            assert_eq!(
                session
                    .world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .sound_output(),
                3
            );
            let mut rng = session.interpreter.random.clone();
            // Every Sync samples the scene's event0 once, even during the
            // settings pause. The speaker request must add no further draw.
            rng.next_event_value();
            let request = session.camp_settings_request().unwrap();
            session.set_sound_output(1);
            assert_eq!(
                session
                    .world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .sound_output(),
                3
            );
            session.complete_camp_settings(request, outcome)?;
            session.run()?;
            assert_eq!(
                session
                    .world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .sound_output(),
                1
            );
            let expected = session.world.audio.native_bgm.as_ref().unwrap().snapshot();
            assert_eq!(expected.sound.as_ref().unwrap().speaker_mode, 1);
            assert!(expected.commands.iter().any(|command| matches!(
                &command.command,
                crate::bgm_control::BgmSourceCommand::Sound(
                    crate::native_sound::NativeSoundCommand::Speaker { mode: 1 }
                )
            )));
            assert_eq!(session.interpreter.random, rng);
            let transcript = session.export_replay_transcript();
            assert_eq!(transcript.boundaries[0].sound_output, Some(1));
            let mut restored = source_control_settings_session()?;
            restored.configure_entry_sound_output(3)?;
            restored.set_sound_output(0);
            restored.install_replay_transcript(transcript.clone())?;
            assert!(restored.pending_sound_output.is_none());
            assert_eq!(
                restored.replay_transcript_step()?.digest,
                transcript.target_digest
            );
            assert_eq!(
                restored.world.audio.native_bgm.as_ref().unwrap().snapshot(),
                expected
            );
            session.seek(Tick(0), |_| false)?;
            assert_eq!(
                session
                    .world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .sound_output(),
                3
            );
            session.seek(Tick(1), |_| false)?;
            assert_eq!(
                session.world.audio.native_bgm.as_ref().unwrap().snapshot(),
                expected
            );
            assert!(session.configure_entry_sound_output(0).is_err());
        }
        Ok(())
    })
}

#[test]
fn sound_output_input_survives_cancelled_seek_and_invalid_replay_is_rejected() -> io::Result<()> {
    with_settings_stack(|| {
        let mut session = source_control_settings_session()?;
        session.set_sound_output(3);
        assert_eq!(
            session.seek(Tick(2), |_| true).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(session.pending_sound_output, Some(3));
        let request = session.camp_settings_request().unwrap();
        session.complete_camp_settings(request, CampSettingsOutcome::End)?;
        session.run()?;
        let mut transcript = session.export_replay_transcript();
        transcript.boundaries[0].sound_output = Some(4);
        let mut restored = source_control_settings_session()?;
        assert_eq!(
            restored
                .install_replay_transcript(transcript)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(restored.tick(), Tick(0));
        Ok(())
    })
}

#[test]
fn battle_camera_option_preserves_other_saved_bits_and_replays_at_the_completion_sync()
-> io::Result<()> {
    let mut bytes = vec![0xa5; crate::game_state::CONFIG_BYTES];
    bytes[0] = 0x7f;
    let mut config = crate::game_state::ConfigState::from_bytes(&bytes)?;
    for (homing, mode) in [(false, 0), (true, 2)] {
        config.set_battle_camera_homing(homing);
        assert_eq!(config.battle_camera_mode(), mode);
        assert_eq!(config.bytes()[0] & 0x3f, bytes[0] & 0x3f);
        assert_eq!(&config.bytes()[1..], &bytes[1..]);
    }
    with_settings_stack(|| {
        let mut session = source_control_settings_session()?;
        let request = session.camp_settings_request().unwrap();
        let before = session
            .world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .battle_camera_mode();
        session.complete_camp_settings_with_native_options(
            request,
            CampSettingsOutcome::End,
            None,
            Some(true),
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
            before
        );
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
        let transcript = session.export_replay_transcript();
        assert_eq!(
            transcript.boundaries[0]
                .settings_completion
                .unwrap()
                .battle_camera_homing,
            Some(true)
        );
        let mut restored = source_control_settings_session()?;
        restored.install_replay_transcript(transcript.clone())?;
        restored.replay_transcript_step()?;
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
        Ok(())
    })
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
        assert_eq!(
            session.seek(Tick(3), |_| true).unwrap_err().kind(),
            io::ErrorKind::Interrupted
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
        let transcript = session.export_replay_transcript();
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
        session.seek(Tick(1), |_| false)?;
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
        session.seek(Tick(2), |_| false)?;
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

/// A long session keeps a bounded window of reported diagnostics, and a host
/// that marks the running total before a Run still sees that Run's reports.
#[test]
fn reported_diagnostics_keep_a_bounded_newest_window() {
    let event = |tick: u64| DiagnosticEvent {
        severity: Severity::Warning,
        code: "test.diagnostic".into(),
        message: tick.to_string(),
        build: GameBuild::Usa,
        source: None,
        event: None,
        script: None,
        opcode: None,
        tick: Some(Tick(tick)),
    };
    let mut kept = Vec::new();
    let mut trimmed = 0u64;
    for tick in 0..(SESSION_DIAGNOSTICS_KEPT as u64 * 5) {
        append_reported_diagnostics(&mut kept, &mut trimmed, vec![event(tick)]);
        assert!(kept.len() <= 2 * SESSION_DIAGNOSTICS_KEPT);
    }
    let total = trimmed + kept.len() as u64;
    assert_eq!(total, SESSION_DIAGNOSTICS_KEPT as u64 * 5);
    assert_eq!(kept.last().and_then(|row| row.tick), Some(Tick(total - 1)));
    // One oversized Run is retained whole even though it exceeds the window.
    let burst = (0..(SESSION_DIAGNOSTICS_KEPT as u64 * 3))
        .map(|offset| event(total + offset))
        .collect::<Vec<_>>();
    append_reported_diagnostics(&mut kept, &mut trimmed, burst);
    assert_eq!(kept.len(), SESSION_DIAGNOSTICS_KEPT * 3);
    assert_eq!(kept.first().and_then(|row| row.tick), Some(Tick(total)));
}
