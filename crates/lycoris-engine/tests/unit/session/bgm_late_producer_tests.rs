//! Run ledger regressions; source decoding has separate actual-asset tests.
use super::*;
use crate::{
    bgm_control::{BgmOrigin, BgmRequest, QualifiedBgmInit},
    bgm_service::{BgmService, BgmServicePort},
    bgm_source::BgmWorkBudget,
};

struct Assets(Arc<BgmService>);
impl EventAssets for Assets {
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(Some(self.0.clone()))
    }
}

fn session() -> io::Result<PlaybackSession> {
    // The explicitly manager-disabled fixture isolates operation collection.
    // It claims neither a decoded music body nor native SE/DSP qualification.
    let port = Arc::new(BgmService::new(QualifiedBgmInit::usa_small_ring(true))?);
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "late-sound-producer".into(),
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
        payload: [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut session = PlaybackSession::start(
        prepared,
        Box::new(Assets(port)),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )?;
    let owner = session
        .world
        .audio
        .native_bgm
        .as_mut()
        .ok_or_else(|| io::Error::other("test control owner absent"))?;
    let mut control = owner.snapshot();
    control.active_bank = 0;
    owner.restore(&control).map_err(io::Error::other)?;
    Ok(session)
}

fn origin(tick: u64, order: u32) -> BgmOrigin {
    BgmOrigin {
        session: 1,
        tick,
        order,
        serial: (tick << 32) | u64::from(order + 1),
    }
}

fn volume(session: &mut PlaybackSession, tick: u64, order: u32, value: i32) -> io::Result<()> {
    session
        .world
        .audio
        .native_bgm
        .as_mut()
        .ok_or_else(|| io::Error::other("test control owner absent"))?
        .request(
            BgmRequest::Volume {
                bank: 0,
                volume: value,
                time: 0,
            },
            origin(tick, order),
        )
        .map_err(io::Error::other)?;
    Ok(())
}

#[test]
fn post_sound_operations_commit_in_their_original_run_before_the_next_source_credit()
-> io::Result<()> {
    // PlaybackSession's field controller and character tails run after Sound.
    // Both command and effect ordinals must join the same Run's Publication.
    let mut session = session()?;
    session.prepare_and_stage_bgm_run()?;
    session.world.set_tick(1);
    session.interpreter.set_tick(1);
    volume(&mut session, 1, 0, 12_000)?;
    session.run_native_bgm_sound(1.0)?;
    let sound_step = session
        .bgm_control_step
        .as_ref()
        .ok_or_else(|| io::Error::other("test Sound step absent"))?
        .clone();
    assert_eq!(sound_step.commands.len(), 1);
    assert_eq!(sound_step.effects.len(), 1);
    volume(&mut session, 1, 1, 6_000)?;
    let latest = session
        .world
        .audio
        .native_bgm
        .as_ref()
        .ok_or_else(|| io::Error::other("test control owner absent"))?
        .snapshot();
    assert_eq!(latest.commands.len(), 1);
    assert_eq!(latest.effects.len(), 1);
    let late_command = latest.commands[0].clone();
    let late_effect = latest.effects[0].clone();
    let mut audio = crate::world::AudioPublication::default();
    session.commit_native_bgm_run(&mut audio)?;
    let BgmDispatch::NativeCommitted(batch) = &audio.bgm_dispatch else {
        return Err(io::Error::other("test native Run was not committed"));
    };
    assert_eq!(batch.control.register, latest.register);
    assert!(batch.control.commands.is_empty());
    assert!(batch.control.effects.is_empty());
    assert_eq!(
        batch.effects.as_ref(),
        [sound_step.effects[0].clone(), late_effect].as_slice()
    );
    let committed = session
        .world
        .bgm_work
        .as_ref()
        .ok_or_else(|| io::Error::other("test source cut absent"))?
        .clone();
    assert_eq!(
        committed.pending_commands,
        [sound_step.commands[0].clone(), late_command.clone()]
    );
    assert_eq!(committed.pending_commands[1].origin, origin(1, 1));
    assert_eq!(
        committed.pending_commands[1].boundary,
        late_command.boundary
    );
    assert_eq!(committed.cut.accepted_credit, 1);
    assert_eq!(committed.work.controls.iop_frame, 1);
    committed.validate()?;
    session.finish_native_bgm_run()?;

    let port = session
        .bgm_service_port()
        .ok_or_else(|| io::Error::other("test source service absent"))?;
    let held_credit = committed.clock().next(BgmCreditKind::Held, 1)?;
    let expected = committed.work.execute(
        &committed.prepared,
        &held_credit,
        &committed.pending_commands,
        BgmWorkBudget::default(),
    )?;
    let replay = committed.work.execute(
        &committed.prepared,
        &held_credit,
        &committed.pending_commands,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(expected.next.digest(), replay.next.digest());
    assert_eq!(expected.receipts, replay.receipts);
    port.held_credit(1)?;
    let held = port.freeze(BgmBarrierKind::Checkpoint)?;
    assert_eq!(held.work.digest(), expected.next.digest());
    assert_eq!(held.work.controls.register, latest.register);
    assert!(held.pending_commands.is_empty());
    assert_eq!(held.cut.accepted_credit, 2);
    assert_eq!(held.work.controls.iop_frame, 2);
    held.validate()?;
    // The saved command prefix reconstructs under a new physical attachment.
    port.restore(committed.clone(), 2)?;
    session.bgm_attachment = 2;
    port.resume(committed.cut)?;
    port.held_credit(1)?;
    assert_eq!(
        port.freeze(BgmBarrierKind::Checkpoint)?.work.digest(),
        held.work.digest()
    );
    // Publication drained the controller, so the following Run has no stale
    // producer to retag or reject. The source credit remains independently 3.
    session.prepare_and_stage_bgm_run()?;
    session.world.set_tick(2);
    session.interpreter.set_tick(2);
    session.run_native_bgm_sound(1.0)?;
    session.commit_native_bgm_run(&mut audio)?;
    let next = session
        .world
        .bgm_work
        .as_ref()
        .ok_or_else(|| io::Error::other("test next source cut absent"))?;
    assert_eq!(next.cut.accepted_credit, 3);
    assert!(next.pending_commands.is_empty());
    next.validate()?;
    Ok(())
}

#[test]
fn late_collection_preserves_the_source_guard_for_a_stale_producer() -> io::Result<()> {
    let mut session = session()?;
    session.prepare_and_stage_bgm_run()?;
    session.world.set_tick(1);
    session.interpreter.set_tick(1);
    session.run_native_bgm_sound(1.0)?;
    volume(&mut session, 0, 0, 6_000)?;
    let port = session
        .bgm_service_port()
        .ok_or_else(|| io::Error::other("test source service absent"))?;
    let predecessor = port.cut()?;
    let Err(error) = session.commit_native_bgm_run(&mut crate::world::AudioPublication::default())
    else {
        return Err(io::Error::other("a previous-Run producer was accepted"));
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("represented Run/source boundary")
    );
    assert_eq!(port.cut()?, predecessor);
    Ok(())
}
