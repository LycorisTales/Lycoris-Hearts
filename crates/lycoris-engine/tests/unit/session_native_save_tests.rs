//! Synthetic host replay evidence, not a fixture for native game behaviour.
use super::*;
use crate::{
    actors::CreateOutcome,
    game_state::SessionSeed,
    normal_save_native::{NativeSaveRequest, NativeSaveTimestamp},
    playtime::PlayTime,
    world::{application::ProcessTask, background_global::EmptyMapFixtureAssets},
};
use lycoris_formats::save::{SaveEncoding, TitleSave};

fn fixture() -> io::Result<PlaybackSession> {
    fixture_with_opcode(0x0f)
}

fn fixture_with_opcode(first_opcode: u32) -> io::Result<PlaybackSession> {
    fixture_with_commands(&[first_opcode])
}

fn fixture_with_commands(commands: &[u32]) -> io::Result<PlaybackSession> {
    // Several actual yielding EVD commands keep the session live across seeks.
    let payload: Arc<[u8]> = [0x0144_5645u32, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .chain([0x0f, 0x0f, 0x0f, 0])
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "native-save-test".into(),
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
    options.policy.particle_fast_seed = 0x12345678;
    let mut session = PlaybackSession::start(prepared, Box::new(EmptyMapFixtureAssets), options)?;
    let SessionSeed::Ready(mut seed) = SessionSeed::blank(
        GameBuild::Usa,
        "native-save-test".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    seed.state.config.set_current_character(1);
    seed.state.config.set_party([1, 0, 0, 0, 0]);
    seed.state.config.set_field_map_and_stand(366, 0);
    session.world.install_session_seed(*seed);
    // Install just the completed-field save boundary. The session intentionally
    // has no field-control task: these tests exercise Run journal/rollback, not
    // movement or source-map loading, and require no disc or savestate fixtures.
    session.world.field_active = true;
    session.world.application.installed = true;
    session.world.application.records[0] = ProcessTask {
        status: 7,
        number: 2,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    session.world.map.displayed = Some(366);
    session.world.playtime = Some(PlayTime::new(111));
    assert!(matches!(
        session.world.actors.create(1, 0, None, 0)?,
        CreateOutcome::Created(_) | CreateOutcome::Existing(_)
    ));
    session.world.audio.bgm_playing_bank = Some(2);
    session.world.audio.bgm[2].staged_music = Some(73);
    session.refresh_initial_checkpoint();
    Ok(session)
}

fn request() -> NativeSaveRequest {
    NativeSaveRequest {
        slot: 99,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 27,
            hour: 12,
            minute: 34,
            second: 56,
        },
        encoding: SaveEncoding::Native,
        bgm_state: 2,
    }
}
fn advance53(seed: u32) -> u32 {
    (0..53).fold(seed, |s, _| {
        s.wrapping_mul(1664525).wrapping_add(1013904223)
    })
}

#[test]
fn native_save_completed_run_and_seek_preserve_rng_payload_and_request() -> io::Result<()> {
    let mut session = fixture()?;
    let initial = session.world.particles.random().parts().0.seed();
    let request = request();
    session.request_native_save(request)?;
    assert_eq!(
        session.world.particles.random().parts().0.seed(),
        initial,
        "request admission must not consume save random draws"
    );
    let first = session.run()?;
    let first_bytes = session.take_native_save_result().expect("Run replies")?;
    assert_eq!(
        session.world.particles.random().parts().0.seed(),
        advance53(initial)
    );
    assert_eq!(
        session.world.faces.fast_random_state().seed(),
        advance53(initial)
    );
    let image = TitleSave::decode(&first_bytes)?;
    assert_eq!(&image.bytes()[0x50..0x54], &99u32.to_le_bytes());
    assert_eq!(&image.bytes()[0x49..0x50], &[56, 34, 12, 27, 9, 0xea, 7]);
    assert_eq!(&image.bytes()[0x8d0..0x8d4], &[2, 0, 73, 0]);
    let transcript = session.export_replay_transcript();
    assert_eq!(
        transcript
            .boundaries
            .iter()
            .filter_map(|b| b.native_save)
            .collect::<Vec<_>>(),
        vec![request]
    );

    // A second confirmed save provides an observable byte stream after the
    // first journalled save, including that first save's random consumption.
    session.request_native_save(request)?;
    let second = session.run()?;
    let expected = session.take_native_save_result().expect("second reply")?;
    let expected_seed = session.world.particles.random().parts().0.seed();
    assert_eq!(expected_seed, advance53(advance53(initial)));
    session.seek(first.tick, |_| false)?;
    assert_eq!(
        session.world.particles.random().parts().0.seed(),
        advance53(initial)
    );
    assert!(
        session.take_native_save_result().is_none(),
        "seek must not republish files"
    );
    session.request_native_save(request)?;
    let replay = session.run()?;
    assert_eq!(replay.digest, second.digest);
    assert_eq!(
        session.world.particles.random().parts().0.seed(),
        expected_seed
    );
    assert_eq!(
        session.take_native_save_result().expect("branch reply")?,
        expected
    );
    Ok(())
}

#[test]
fn rejected_native_save_leaves_same_run_state_and_no_success_marker() -> io::Result<()> {
    let mut requested = fixture()?;
    let mut control = fixture()?;
    let initial = requested.world.particles.random().parts().0.seed();
    let mut invalid = request();
    invalid.timestamp.month = 0;
    requested.request_native_save(invalid)?;
    let outcome = requested.run()?;
    let baseline = control.run()?;
    assert_eq!(
        requested
            .take_native_save_result()
            .expect("rejection reply")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        outcome.digest, baseline.digest,
        "failed encoding cannot alter the completed Run"
    );
    assert_eq!(requested.world.particles.random().parts().0.seed(), initial);
    assert!(
        requested
            .export_replay_transcript()
            .boundaries
            .iter()
            .all(|b| b.native_save.is_none())
    );
    Ok(())
}

#[test]
fn unsupported_run_rolls_back_pending_native_save_without_publication() -> io::Result<()> {
    // Command80 has its required source-number operand, but USA DataIndex
    // member8 has no qualified positive source. It reaches MA01 before save.
    let mut session = fixture_with_commands(&[0x0000_0180, 0])?;
    let before = session
        .world
        .seeded_digest("native-save-rollback".to_owned());
    let initial = session.world.particles.random().parts().0.seed();
    let request = request();
    session.request_native_save(request)?;
    let error = session.run().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("MA01"));
    assert_eq!(session.tick(), Tick(0));
    assert_eq!(session.world.particles.random().parts().0.seed(), initial);
    assert_eq!(
        session
            .world
            .seeded_digest("native-save-rollback".to_owned()),
        before
    );
    assert_eq!(
        session.pending_native_save,
        Some(request),
        "rollback restores admission for retry"
    );
    assert!(session.take_native_save_result().is_none());
    assert!(
        session
            .export_replay_transcript()
            .boundaries
            .iter()
            .all(|b| b.native_save.is_none())
    );
    Ok(())
}
