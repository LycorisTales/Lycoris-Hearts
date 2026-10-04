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
    session.refresh_initial_checkpoint();
    Ok(session)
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
                "elapsed playtime is the native VSync counter, not Radiata world time"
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
        let paused = session.export_replay_transcript();
        let mut restored = control_session()?;
        restored.install_replay_transcript(paused.clone())?;
        while restored.tick().0 < paused.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), paused.target_digest);
        assert_eq!(restored.world.in_game_pause, session.world.in_game_pause);
        session.seek(Tick(7), |_| false)?;
        session.seek(Tick(20), |_| false)?;
        assert_eq!(session.last_digest(), paused.target_digest);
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
fn timed_pause_watcher_runs_outside_frozen_scene_and_does_not_duck() -> io::Result<()> {
    with_controls_stack(|| {
        let mut session = control_session()?;
        session.world.script_pause =
            crate::world::script_pause::ScriptPauseFloat::from_bits(3f32.to_bits());
        session.refresh_initial_checkpoint();
        let slots = session.interpreter.slots_snapshot();
        for _ in 0..2 {
            let held = session.run()?;
            assert!(held.audio.pause.scene_held);
            assert_eq!(held.audio.pause.master_volume, 0x3fff);
            assert!(session.latest().unwrap().snapshot().in_game_pause.is_none());
            assert_eq!(session.interpreter.slots_snapshot(), slots);
        }
        let released = session.run()?;
        assert!(!released.audio.pause.scene_held);
        assert_eq!(session.world.script_pause.bits(), 0);
        assert_ne!(session.interpreter.slots_snapshot(), slots);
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

        let paused = session.export_replay_transcript();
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
#[test]
fn debug_select_owns_pause_through_the_closing_run_and_replays() -> io::Result<()> {
    with_controls_stack(|| {
        let mut session = control_session()?;
        let slots = session.interpreter.slots_snapshot();
        press(&mut session, crate::pad::SELECT);
        let opened = session.run()?;
        assert!(session.world.debug_menu.is_open());
        assert!(opened.audio.pause.scene_held);
        assert_eq!(opened.audio.pause.master_volume, 0x3fff);
        assert!(session.latest().unwrap().snapshot().in_game_pause.is_none());
        assert!(session.latest().unwrap().snapshot().debug_menu.is_some());
        assert_eq!(session.interpreter.slots_snapshot(), slots);

        press(&mut session, crate::pad::SELECT);
        let closing = session.run()?;
        assert!(
            closing.audio.pause.scene_held,
            "TaskEnd clears the debug/manual flags at the next watcher boundary"
        );
        assert_eq!(session.interpreter.slots_snapshot(), slots);
        let closed = session.export_replay_transcript();
        let mut restored = control_session()?;
        restored.install_replay_transcript(closed.clone())?;
        while restored.tick().0 < closed.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), closed.target_digest);
        press(&mut session, crate::pad::START);
        let resumed = session.run()?;
        assert!(!resumed.audio.pause.scene_held);
        assert_eq!(
            session.field_pad.held,
            crate::pad::START,
            "TaskEnd preserves native held state"
        );
        assert_eq!(
            session.field_pad.pressed, 0,
            "TaskEnd clears Start's edge before SceneFirstProc"
        );
        assert!(!session.world.debug_menu.is_open());
        assert_ne!(session.interpreter.slots_snapshot(), slots);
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
    session.refresh_initial_checkpoint();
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
        let recorded = session.export_replay_transcript();
        let mut restored = control_free_camera_session()?;
        restored.install_replay_transcript(recorded.clone())?;
        while restored.tick().0 < recorded.target_tick {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), recorded.target_digest);
        assert_eq!(restored.world.debug_runtime, session.world.debug_runtime);
        session.seek(Tick(45), |_| false)?;
        session.seek(Tick(recorded.target_tick), |_| false)?;
        assert_eq!(session.last_digest(), recorded.target_digest);
        assert_eq!(
            session.latest().unwrap().snapshot().debug_free_camera,
            Some(still_paused)
        );
        Ok(())
    })
}

#[cfg(feature = "step2-debug")]
#[test]
fn free_camera_adopts_the_camera_changed_by_this_run_script_after_scene_managers() -> io::Result<()>
{
    with_controls_stack(|| {
        let payload = [
            0x0144_5645u32,
            0,
            0,
            0x0001_0352,
            10.0f32.to_bits(),
            20.0f32.to_bits(),
            (-100.0f32).to_bits(),
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
        let prepared = PreparedEvent {
            identity: PreparedIdentity {
                source_revision: "free-camera-phase-fixture".into(),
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
            SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
        options.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
        let mut session =
            PlaybackSession::start(prepared, Box::new(EmptyMapFixtureAssets), options)?;
        session.world.application.installed = true;
        session.world.application.flags_176 = 0x30;
        session.world.map.displayed = Some(754);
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
        // A new background camera source is admitted on this native Run.
        session.world.camera_system.set_scene_map(Some(754));
        session.refresh_initial_checkpoint();
        press(&mut session, crate::pad::R1 | crate::pad::L3);
        let outcome = session.run()?;
        assert_eq!(outcome.report.commands, 1);
        assert_eq!(
            session.world.camera_system.system.camera().world_position(),
            [10.0, 20.0, -100.0]
        );
        let copied = session.world.debug_runtime.free_camera.as_ref().unwrap();
        assert_eq!(
            copied.eye,
            [10.0, 20.0, -100.0],
            "level3 free-camera adoption follows this Run's script and normal Camera phase"
        );
        assert_eq!(copied.target, [0.0; 3]);
        assert!(
            !copied.lens_mode,
            "source adoption returns before L3/R1 controls"
        );
        let frame = session
            .latest()
            .unwrap()
            .snapshot()
            .debug_free_camera
            .unwrap();
        assert_eq!(
            frame.hud.unwrap().lines()[0],
            "Camera(0,0,-9000)",
            "HUD precedes source adoption"
        );
        assert_eq!(
            session
                .latest()
                .unwrap()
                .snapshot()
                .camera
                .position
                .as_array(),
            [10.0, 20.0, -100.0]
        );
        Ok(())
    })
}

#[test]
fn native_paused_run_still_cleans_the_global_se_owner_and_replays() -> io::Result<()> {
    with_controls_stack(|| {
        use crate::combat::{
            effects::{EffectActor, EffectOwner, EffectRevisions},
            runtime::BattleRuntime,
            setup::BattleSetup,
        };
        fn prepared_timer_session() -> io::Result<PlaybackSession> {
            let mut session = control_session()?;
            session.world.battle.runtime = Some(BattleRuntime::test_with_initialized_finish(
                BattleSetup::default(),
                true,
            ));
            session.world.battle.tables = Some(std::sync::Arc::new(
                crate::combat::assets::BattleSourceTables::default(),
            ));
            // Declared post-Finish owner: combat Finish has already discharged
            // its class and only the native second-pass list owner remains.
            session.world.battle.effects.owners.push(EffectOwner {
                identity: EffectActor {
                    actor: crate::actors::ActorId {
                        index: 0,
                        generation: 1,
                    },
                    character: 1,
                    instance: 0,
                },
                revision_owner: None,
                revisions: EffectRevisions::default(),
                elements: Vec::new(),
            });
            session.interpreter.flags.set(220, true);
            session.refresh_initial_checkpoint();
            Ok(session)
        }
        let mut session = prepared_timer_session()?;
        let slots = session.interpreter.slots_snapshot();
        press(&mut session, crate::pad::START);
        let outcome = session.run()?;
        assert!(outcome.audio.pause.scene_held);
        assert_eq!(outcome.report.commands, 0);
        assert_eq!(session.interpreter.slots_snapshot(), slots);
        assert!(
            session.world.battle.effects.owners.is_empty(),
            "global SE cleanup must run despite scene suspension"
        );
        let transcript = session.export_replay_transcript();
        let mut replay = prepared_timer_session()?;
        replay.install_replay_transcript(transcript.clone())?;
        replay.replay_transcript_step()?;
        assert_eq!(replay.last_digest(), transcript.target_digest);
        assert!(replay.world.battle.effects.owners.is_empty());
        session.seek(Tick(0), |_| false)?;
        assert_eq!(session.world.battle.effects.owners.len(), 1);
        session.seek(Tick(1), |_| false)?;
        assert_eq!(session.last_digest(), transcript.target_digest);
        assert!(session.world.battle.effects.owners.is_empty());
        Ok(())
    })
}
