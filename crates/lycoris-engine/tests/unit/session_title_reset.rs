use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    world::{
        application_reset::{ApplicationReset, TitleResetReceipt},
        background_global::empty_controller_fixture,
    },
};

struct Assets;
impl EventAssets for Assets {
    empty_controller_fixture!();
    fn prepare_map_load(&mut self, map: u32) -> io::Result<bool> {
        Ok(map == u32::from(TITLE_MAP))
    }
    fn prepare_process_task(&mut self, number: u8) -> io::Result<Option<TaskArtifact>> {
        Ok(Some(TaskArtifact {
            number,
            disk: u32::from(number),
            overlay_index: u32::from(number),
            sha256: format!("fixture-{number}"),
            decoded: Arc::from([0u8; 64]),
        }))
    }
    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((map == u32::from(TITLE_MAP) && script == u32::from(TITLE_SCRIPT)).then(payload))
    }
}
fn payload() -> Arc<[u8]> {
    [0x0144_5645, 0, 0]
        .into_iter()
        .chain(std::iter::repeat_n(0x0f, 256))
        .chain([0])
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}
fn session() -> io::Result<PlaybackSession> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "native-reset-title-fixture".into(),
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
        payload: payload(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    options.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    let mut session = PlaybackSession::start(prepared, Box::new(Assets), options)?;
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "native-reset-title-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    session
        .world
        .install_session_seed(seed.ready().unwrap().clone());
    session
        .world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    session.world.application.installed = true;
    session.world.application.game_mode_tag = 4;
    session.world.application.set_process_task(1, 0).unwrap();
    session.world.map.next_load_serial = 41;
    let receipt = TitleResetReceipt {
        reason: 1,
        requested_tick: 0,
        tick: 0,
        game_mode_tag: 4,
        settings: [0; 6],
        primitive_horizontal_scale_bits: 1f32.to_bits(),
    };
    session.world.application.reset = Some(ApplicationReset {
        reason: 1,
        requested_tick: 0,
        stage: 3,
        display_masked: true,
        receipt: Some(receipt),
        title_started_tick: None,
    });
    for index in 0..session.interpreter.slots().len() {
        session.interpreter.slot_mut(index).unwrap().clear();
    }
    session.state = SessionState::Completed;
    session.refresh_initial_checkpoint();
    Ok(session)
}
fn stacked(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(work)?
        .join()
        .map_err(|_| io::Error::other("native reset title test panicked"))?
}
#[test]
fn preparation_keeps_receipt_world_clock_and_rng_until_real_run() -> io::Result<()> {
    stacked(|| {
        let mut session = session()?;
        let digest = session.world.seeded_digest("fixture".into());
        let random = session.interpreter.random.clone();
        session.prepare_native_title_after_reset()?;
        assert!(session.native_title_after_reset_prepared());
        assert_eq!(session.tick(), Tick(0));
        assert_eq!(session.world.seeded_digest("fixture".into()), digest);
        assert_eq!(session.interpreter.random, random);
        session.start_native_title_after_reset(true)?;
        assert_eq!(session.tick(), Tick(0));
        assert_eq!(session.world.map.displayed, None);
        assert!(session.native_title_reset().is_some());
        let outcome = session.run()?;
        assert_eq!(outcome.tick, Tick(1));
        assert!(!outcome.finished);
        assert_eq!(session.world.application.task_readiness(1), 4);
        assert_eq!(session.world.application.task_readiness(3), 3);
        assert_eq!(session.world.application.task_readiness(2), 2);
        assert_eq!(session.world.map.displayed, Some(990));
        assert_eq!(session.world.map.next_load_serial, 42);
        assert!(
            session
                .interpreter
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 256)
        );
        assert!(session.interpreter.flags.get(928));
        assert!(session.native_title_reset().is_none());
        assert_eq!(
            session.world.application.reset.unwrap().title_started_tick,
            Some(1)
        );
        assert!(!session.native_reset_display_masked());
        assert_eq!(
            session.export_replay_transcript().boundaries[0].title_after_reset,
            Some(true)
        );
        Ok(())
    })
}
#[test]
fn title_admission_replays_and_seeks_from_the_completed_reset_cut() -> io::Result<()> {
    stacked(|| {
        let mut original = session()?;
        original.start_native_title_after_reset(false)?;
        for _ in 0..3 {
            original.run()?;
        }
        let transcript = original.export_replay_transcript();
        let mut replay = session()?;
        replay.install_replay_transcript(transcript.clone())?;
        while replay.tick().0 < transcript.target_tick {
            replay.replay_transcript_step()?;
        }
        assert_eq!(replay.last_digest(), transcript.target_digest);
        assert_eq!(
            replay.world.application.reset,
            original.world.application.reset
        );
        original.seek(Tick(0), |_| false)?;
        assert!(original.native_title_reset().is_some());
        original.seek(Tick(3), |_| false)?;
        assert_eq!(original.last_digest(), transcript.target_digest);
        assert_eq!(original.world.application.task_readiness(1), 4);
        Ok(())
    })
}

#[test]
fn old_transcript_cannot_omit_the_native_title_acknowledgment() -> io::Result<()> {
    stacked(|| {
        let mut session = session()?;
        let mut transcript = session.export_replay_transcript();
        transcript.version = REPLAY_TRANSCRIPT_VERSION - 1;
        let error = session.install_replay_transcript(transcript).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        Ok(())
    })
}

#[test]
fn an_event_title_return_from_the_field_continues_like_a_game_over() -> io::Result<()> {
    stacked(|| {
        let with_tag = |tag: u16| -> io::Result<PlaybackSession> {
            let mut session = session()?;
            session.world.application.game_mode_tag = tag;
            let reset = session.world.application.reset.as_mut().unwrap();
            reset.receipt.as_mut().unwrap().game_mode_tag = tag;
            Ok(session)
        };
        // Field Step0 leaves tag 3; an event's GameMode 5 then resets with it.
        let mut session = with_tag(3)?;
        session.start_native_title_after_reset(false)?;
        session.run()?;
        assert!(
            session
                .interpreter
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 256)
        );
        assert!(session.native_title_reset().is_none());
        // Tags 5/6 take CTitle's MemoryCardLoadField route, not the logo.
        let mut session = with_tag(6)?;
        assert!(session.prepare_native_title_after_reset().is_err());
        assert!(!session.native_title_after_reset_prepared());
        Ok(())
    })
}
