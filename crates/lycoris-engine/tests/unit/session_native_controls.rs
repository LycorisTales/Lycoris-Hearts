//! Native pause through the real input journal, complete Run, and replay path.
use super::*;
use crate::world::background_global::EmptyMapFixtureAssets;

fn with_controls_stack(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(work)?
        .join()
        .map_err(|_| io::Error::other("native controls test panicked"))?
}

fn control_session() -> io::Result<PlaybackSession> {
    let words = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(std::iter::repeat_n(0x0f, 256))
        .chain([0]);
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "native-controls-fixture".into(),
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
        payload: words.flat_map(u32::to_le_bytes).collect::<Vec<_>>().into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    // The synthetic scene has no disc-backed map or process image; it installs
    // the already-settled native lifecycle facts explicitly below.
    options.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    let mut session = PlaybackSession::start(prepared, Box::new(EmptyMapFixtureAssets), options)?;
    session.world.application.installed = true;
    session.world.application.flags_176 = 0x30;
    session.world.map.displayed = Some(754);
    session.set_initial_playtime(123)?;
    session
        .world
        .fade
        .replace(0, crate::fade::ColorFade::new(0, 0x8000_0000, 60., 0, 0)?)?;
    session.record_inputs(true);
    Ok(session)
}

#[test]
fn replay_detects_a_changed_cursor_even_if_the_picture_digest_matches() -> io::Result<()> {
    with_controls_stack(|| {
        let mut original = control_session()?;
        original.run()?;
        let mut transcript = crate::session::test_replay::recorded(&mut original)?;
        transcript.target_random.as_mut().unwrap().table.draw();
        assert!(transcript.until(0)?.target_random.is_none());
        let mut replay = control_session()?;
        replay.world.policy.accuracy = crate::accuracy::AccuracyPolicy::Strict;
        replay.install_replay_transcript(transcript)?;
        let error = replay
            .replay_transcript_step()
            .err()
            .ok_or_else(|| io::Error::other("cursor mismatch went undetected"))?;
        assert!(error.to_string().contains("table or cursor"), "{error}");
        Ok(())
    })
}

fn press(session: &mut PlaybackSession, button: u16) {
    session.set_pad_state(crate::pad::Ps2PadState {
        connected: true,
        held: button,
        pressed: button,
        ..Default::default()
    });
}

#[test]
fn native_pause_freezes_gameplay_but_animates_and_replays_the_sign() -> io::Result<()> {
    with_controls_stack(|| {
        let mut session = control_session()?;
        let slots = session.interpreter.slots_snapshot();
        let world_clock = session.world.map.world_clock;
        let mut playtime = session.world.playtime.unwrap();
        let initial_rng = session.interpreter.random.state();
        let mut frames = Vec::new();
        press(&mut session, crate::pad::START);
        for frame in 0..20 {
            let outcome = session.run()?;
            playtime.advance();
            assert_eq!(outcome.tick, Tick(frame + 1));
            assert_eq!(outcome.report.commands, 0);
            assert!(!outcome.finished);
            assert_eq!(session.interpreter.slots_snapshot(), slots);
            assert_eq!(session.world.map.world_clock, world_clock);
            assert_eq!(
                session.world.playtime,
                Some(playtime),
                "elapsed playtime is the VSync counter, not the world clock"
            );
            assert_eq!(session.world.fade_colors, [None; 3]);
            assert!(outcome.audio.pause.scene_held);
            assert_eq!(outcome.audio.pause.master_volume, 0x17ff);
            frames.push(
                session
                    .latest()
                    .unwrap()
                    .snapshot()
                    .in_game_pause
                    .unwrap()
                    .frame,
            );
        }
        assert_eq!(
            frames,
            [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 0, 0, 0, 0]
        );
        assert_ne!(
            session.interpreter.random.state(),
            initial_rng,
            "native scene Random is sampled before IsPause"
        );
        let paused = crate::session::test_replay::recorded(&mut session)?;
        let mut restored = control_session()?;
        restored.install_replay_transcript(paused.clone())?;
        while restored.tick().0 < paused.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), paused.target_digest);
        assert_eq!(restored.world.in_game_pause, session.world.in_game_pause);
        let (mut session, digest) =
            crate::session::test_replay::replay_to(control_session()?, &paused, 20)?;
        assert_eq!(digest, paused.target_digest);
        press(&mut session, crate::pad::START);
        let resumed = session.run()?;
        assert!(!resumed.audio.pause.scene_held);
        assert_eq!(resumed.audio.pause.master_volume, 0x3fff);
        assert!(session.latest().unwrap().snapshot().in_game_pause.is_none());
        assert_ne!(session.interpreter.slots_snapshot(), slots);
        assert_ne!(session.world.playtime, Some(playtime));
        assert_ne!(session.world.fade_colors, [None; 3]);
        Ok(())
    })
}

#[test]
fn paused_gameplay_inputs_do_not_queue_actions_for_resume() -> io::Result<()> {
    with_controls_stack(|| {
        let mut session = control_session()?;
        press(&mut session, crate::pad::START);
        assert!(session.run()?.audio.pause.scene_held);

        // A viewer can deliver several semantic inputs at one boundary;
        // native ReadPad has only that field's pressed/held words.
        for _ in 0..6 {
            session.push_window_input(crate::message::WindowInput::Confirm);
        }
        press(&mut session, crate::pad::CROSS);
        assert!(session.run()?.audio.pause.scene_held);
        assert_eq!(
            session.world.pad.edge & crate::pad::CROSS,
            crate::pad::CROSS
        );
        assert!(session.world.run_input.is_none());
        assert_eq!(session.world.messages.windows.queued_inputs(), 0);

        session.set_pad_state(crate::pad::Ps2PadState {
            connected: true,
            released: crate::pad::CROSS,
            ..Default::default()
        });
        assert!(session.run()?.audio.pause.scene_held);
        assert_eq!(session.world.pad.held & crate::pad::CROSS, 0);
        assert_eq!(session.world.pad.edge & crate::pad::CROSS, 0);
        assert!(session.world.run_input.is_none());

        let paused = crate::session::test_replay::recorded(&mut session)?;
        let mut restored = control_session()?;
        restored.install_replay_transcript(paused.clone())?;
        while restored.tick().0 < paused.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), paused.target_digest);
        assert_eq!(restored.world.messages.windows.queued_inputs(), 0);

        press(&mut session, crate::pad::START);
        let resumed = session.run()?;
        assert!(!resumed.audio.pause.scene_held);
        assert!(session.world.run_input.is_none());
        assert_eq!(session.world.messages.windows.queued_inputs(), 0);
        assert_eq!(session.world.pad.edge & crate::pad::CROSS, 0);
        Ok(())
    })
}

#[cfg(feature = "step2-debug")]
fn control_free_camera_session() -> io::Result<PlaybackSession> {
    let mut session = control_session()?;
    session
        .world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    session
        .world
        .camera_system
        .system
        .set_target_position([0.0; 3]);
    session.world.apply_debug_menu_command(
        session.assets.as_mut(),
        &mut session.interpreter,
        crate::debug_actions::DebugMenuCommand::ToggleFreeCamera,
    )?;
    session.world.map.world_clock.counters = [500, 700];
    session.world.map.world_clock.running = [true, true];
    session.record_inputs(true);
    Ok(session)
}

#[cfg(feature = "step2-debug")]
#[test]
fn free_camera_fades_reappears_on_paused_movement_and_replays_without_scene_progress()
-> io::Result<()> {
    with_controls_stack(|| {
        let mut session = control_free_camera_session()?;
        session.set_pad_state(crate::pad::Ps2PadState {
            connected: true,
            ..Default::default()
        });
        for _ in 0..43 {
            session.run()?;
        }
        let faded = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert!(faded.marker_alpha <= 0.0);
        assert!(faded.hud.is_none());
        let clock = session.world.map.world_clock;
        let slots = session.interpreter.slots_snapshot();
        let fade = session.world.fade_colors;
        let rotation = session
            .world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .marker_quaternion;
        press(&mut session, crate::pad::START);
        assert!(session.run()?.audio.pause.scene_held);
        let paused = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert!(
            paused.hud.is_some(),
            "Start admits free-camera text while paused"
        );
        assert!(
            paused.marker_alpha <= 0.0,
            "Start does not change target alpha"
        );
        assert_ne!(
            session
                .world
                .debug_runtime
                .free_camera
                .as_ref()
                .unwrap()
                .marker_quaternion,
            rotation
        );
        press(&mut session, crate::pad::R1);
        assert!(session.run()?.audio.pause.scene_held);
        let moved = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert_eq!(
            moved.marker_alpha, 2.0,
            "next Paint sees the revived target"
        );
        assert_eq!(
            session
                .world
                .debug_runtime
                .free_camera
                .as_ref()
                .unwrap()
                .target_alpha,
            2.0
        );
        assert_eq!(
            moved.hud.unwrap().lines()[1],
            "Terget(0,0,0)",
            "HUD was submitted before controls"
        );
        session.set_pad_state(crate::pad::Ps2PadState {
            connected: true,
            ..Default::default()
        });
        assert!(session.run()?.audio.pause.scene_held);
        let visible = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert_eq!(visible.marker_alpha, 1.95);
        assert_eq!(visible.marker_position, [0.0, 0.0, 64.0]);
        assert_eq!(visible.hud.unwrap().lines()[1], "Terget(0,0,64)");
        for _ in 0..45 {
            assert!(session.run()?.audio.pause.scene_held);
        }
        let still_paused = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert!(still_paused.marker_alpha <= 0.0);
        assert!(
            still_paused.hud.is_some(),
            "pause independently admits text after refading"
        );
        assert_eq!(session.world.map.world_clock, clock);
        assert_eq!(session.interpreter.slots_snapshot(), slots);
        assert_eq!(session.world.fade_colors, fade);
        let recorded = crate::session::test_replay::recorded(&mut session)?;
        let mut restored = control_free_camera_session()?;
        restored.install_replay_transcript(recorded.clone())?;
        while restored.tick().0 < recorded.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), recorded.target_digest);
        assert_eq!(restored.world.debug_runtime, session.world.debug_runtime);
        let (mut session, digest) = crate::session::test_replay::replay_to(
            control_free_camera_session()?,
            &recorded,
            recorded.target_tick,
        )?;
        assert_eq!(digest, recorded.target_digest);
        assert_eq!(
            session.latest().unwrap().snapshot().debug_free_camera,
            Some(still_paused)
        );
        Ok(())
    })
}
