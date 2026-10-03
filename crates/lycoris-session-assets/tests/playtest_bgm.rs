//! Batch3B: actual USA music6 through SourceAssets, native Sound and source work.
//! Map163/file369/attachment2/script0 supplies the exact Set/Play bytes. The
//! yielding 0F and trigger13 below are explicitly additional fixtures; no
//! historical trigger13 caller was recovered for the recorded map163 start.
//! These opt-in cases require the original source and never launch an endpoint.
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    bgm_control::{
        BgmControlSnapshot, BgmController, BgmEffect, BgmInfo, BgmOrigin, BgmPhase, BgmRequest,
    },
    bgm_service::{
        BgmBarrierKind, BgmBatchAck, BgmBatchDisposition, BgmCommittedBatch, BgmCreditJournal,
        BgmCreditKind, BgmDispatch, BgmFrozenCut, BgmRunCommit, BgmServicePort,
    },
    bgm_source::{BgmOutputSpan, BgmPreparedAdmission},
    flags::EventFlags,
    game_state::{ReturnLocation, SessionSeed},
    pad::{Ps2PadState, START},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, RunOutcome, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const MAP: u32 = 163;
const RUN_LIMIT: usize = 96;
const CREDIT_LIMIT: usize = 64;
const SCRIPT_HASH: &str = "e1e84db033b003a98880b98d20cecb00bf397bf24d34cfabd53c52f0c95518c6";
const MUSIC_HASH: &str = "17e1b2a9093e1a4e198e2c08ad254d1dc6a0110a53ec80a590b079f93c3b3cee";
const FIRST13_HASH: &str = "3cbd07b5583787757c9d855e04add6ca9d73068cb6cbe6bbfe21aa589ff73def";
const FRAME_LENGTHS: [usize; 13] = [
    514, 501, 627, 626, 541, 507, 504, 446, 523, 487, 501, 477, 429,
];

fn usa_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other(
                "original USA source required: set LYCORIS_USA_ISO or LYCORIS_GAME_PATH",
            )
        })
}

fn source() -> io::Result<(SourceAssets, String)> {
    let (assets, build, revision) = SourceAssets::open(&usa_path()?)?;
    assert_eq!(
        build,
        GameBuild::Usa,
        "this fixture qualifies USA source only"
    );
    Ok((assets, revision))
}

fn music6(assets: &mut SourceAssets) -> io::Result<BgmPreparedAdmission> {
    let admission = assets
        .prepare_bgm_source(6)?
        .ok_or_else(|| io::Error::other("USA retail music6 has no qualified BGM factory"))?;
    admission.validate()?;
    assert_eq!(admission.descriptor.disk, 47);
    assert_eq!(admission.descriptor.bytes, 2_555_904);
    assert_eq!(Sha256::digest_hex(admission.work.input()), MUSIC_HASH);
    let first13_end = 72_461 + FRAME_LENGTHS.iter().sum::<usize>();
    assert_eq!(
        Sha256::digest_hex(&admission.work.input()[72_198..first13_end]),
        FIRST13_HASH
    );
    // An immutable admission/cache hit must contain no synthesis/return work.
    let fresh = admission.work.checkpoint();
    assert_eq!(fresh.full_returns, 0);
    assert!(!fresh.first_on);
    assert_eq!(fresh.source_frames_read, 0);
    assert!(fresh.cells.is_empty());
    Ok(admission)
}

fn authored_start(assets: &mut SourceAssets) -> io::Result<Arc<[u8]>> {
    assets.prepare_map_for_script(MAP, || false)?;
    let payload = assets
        .map_script(MAP, 0)?
        .ok_or_else(|| io::Error::other("map163/script0 is missing"))?;
    assert_eq!(payload.len(), 816);
    assert_eq!(Sha256::digest_hex(&payload), SCRIPT_HASH);
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    let set = script.instruction(0x110)?;
    let play = script.instruction(0x11c)?;
    assert_eq!(set.header, 0x8000_0270);
    assert_eq!(set.operands, &[6, 0, 168, 97, 30, 0, 0, 0]);
    assert_eq!(play.header, 0x8000_0071);
    assert!(play.operands.is_empty());
    Ok(payload)
}

fn field_seed(assets: &mut SourceAssets) -> io::Result<SessionSeed> {
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(
        report.finished,
        "source R1 initializer must actually finish"
    );
    let pose = assets
        .map_stand_position(MAP, 1)?
        .filter(|pose| !pose.empty)
        .ok_or_else(|| io::Error::other("map163 authored stand1 is missing"))?;
    // Actual RLF2 source: c9cf74b3...; stand indices are direct, not +1.
    assert_eq!(pose.authored, [-43.0, -3.0, -302.0]);
    assert_eq!(pose.rotation, [0.0; 3]);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("R1 seed is not ready"))?;
    assert!(ready.state.config.startup_script().is_none());
    let position = [pose.authored[0], pose.authored[1], pose.authored[2], 1.0];
    let posture = [pose.rotation[0], pose.rotation[1], pose.rotation[2], 1.0];
    let returned = ReturnLocation {
        map: MAP,
        position: pose.authored.map(|value| value.round() as i32),
    };
    ready.entry.active_map = Some(MAP);
    ready.entry.return_location = Some(returned);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(returned);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    Ok(seed)
}

fn wait_fixture(authored: &[u8], retain_active_wait: bool) -> Arc<[u8]> {
    let mut bytes = b"EVD\x01".to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&authored[0x110..0x120]);
    // Native named no-op, keep-going clear: let Sound observe the actual Play
    // before installing the added wait. Installing while phase0 would release.
    bytes.extend_from_slice(&0x0000_000fu32.to_le_bytes());
    // Additional blocking kind13/flags1. After its native release, preserve
    // the actual map initializer's flag99 cleanup before the flags0 fixture.
    for word in [0x0000_0103u32, 0x0001_000d] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    assert_eq!(&authored[0x2ac..0x2b4], &[0x10, 1, 0, 0x80, 0x63, 0, 0, 0]);
    bytes.extend_from_slice(&authored[0x2ac..0x2b4]);
    if retain_active_wait {
        for word in [0x0000_0103u32, 0x0000_000d] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.into()
}

fn field_fixture() -> io::Result<PlaybackSession> {
    field_fixture_with_active_wait(true)
}

fn field_fixture_with_active_wait(retain_active_wait: bool) -> io::Result<PlaybackSession> {
    field_fixture_with_tail(retain_active_wait, &[])
}

fn field_fixture_with_tail(retain_active_wait: bool, tail: &[u32]) -> io::Result<PlaybackSession> {
    let (mut assets, revision) = source()?;
    let authored = authored_start(&mut assets)?;
    music6(&mut assets)?;
    let seed = field_seed(&mut assets)?;
    let mut payload = wait_fixture(&authored, retain_active_wait).to_vec();
    payload.truncate(payload.len() - 4);
    for word in tail {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    payload.extend_from_slice(&0u32.to_le_bytes());
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build: GameBuild::Usa,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: MAP as i32,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload.into(),
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (map, 3) => assets.map_script(map.unwrap_or(MAP), entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(MAP as i32), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(MAP);
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 1;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert!(session.is_field());
    assert!(session.world().audio.native_bgm.is_some());
    assert!(session.bgm_service_port().is_some());
    Ok(session)
}

fn port(session: &PlaybackSession) -> io::Result<Arc<dyn BgmServicePort>> {
    session
        .bgm_service_port()
        .ok_or_else(|| io::Error::other("native BGM service is absent"))
}

fn cut(port: &Arc<dyn BgmServicePort>) -> io::Result<BgmFrozenCut> {
    let cut = port.freeze(BgmBarrierKind::Hold)?;
    cut.validate()?;
    Ok(cut)
}

fn digest(cut: &BgmFrozenCut) -> [u8; 32] {
    let mut sha = Sha256::new();
    cut.fold_digest(&mut |word| sha.update(&word.to_le_bytes()));
    sha.finish()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn drain(
    port: &Arc<dyn BgmServicePort>,
    disposition: BgmBatchDisposition,
) -> io::Result<Vec<BgmCommittedBatch>> {
    let mut batches = Vec::new();
    while let Some(batch) = port.peek_batch()? {
        for span in batch.output.iter() {
            span.validate()?;
            assert_eq!(hex(&span.source_hash()), MUSIC_HASH);
        }
        port.ack_batch(BgmBatchAck {
            session_generation: batch.session_generation,
            service_serial: batch.service_serial,
            disposition,
        })?;
        batches.push(batch);
    }
    Ok(batches)
}

fn ordinary(
    session: &mut PlaybackSession,
    disposition: BgmBatchDisposition,
) -> io::Result<(RunOutcome, BgmFrozenCut, Vec<BgmCommittedBatch>)> {
    let outcome = session.run()?;
    let batch = match &outcome.audio.bgm_dispatch {
        BgmDispatch::NativeCommitted(batch) => batch.clone(),
        _ => return Err(io::Error::other("Run did not publish a native BGM batch")),
    };
    for span in batch.output.iter() {
        span.validate()?;
        assert_eq!(hex(&span.source_hash()), MUSIC_HASH);
    }
    let port = port(session)?;
    let head = cut(&port)?;
    assert_eq!(head.cut.ee_tick, outcome.tick.0);
    // Ordinary batches are returned directly; only Held batches use outbox.
    let mut batches = drain(&port, disposition)?;
    assert!(
        batches.is_empty(),
        "ordinary Run left an undelivered Held batch"
    );
    batches.push(batch);
    port.resume(head.cut)?;
    Ok((outcome, head, batches))
}

fn held(
    port: &Arc<dyn BgmServicePort>,
    disposition: BgmBatchDisposition,
) -> io::Result<(BgmFrozenCut, Vec<BgmCommittedBatch>)> {
    let before = cut(port)?;
    let credit = before
        .clock()
        .next(BgmCreditKind::Held, before.cut.ee_tick)?;
    port.resume(before.cut)?;
    port.admit_credit(credit)?;
    let after = cut(port)?;
    assert_eq!(after.cut.ee_tick, before.cut.ee_tick);
    assert_eq!(after.cut.accepted_credit, before.cut.accepted_credit + 1);
    assert_eq!(after.clock().iop_frame, before.clock().iop_frame + 1);
    let batches = drain(port, disposition)?;
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].service_serial, credit.serial);
    port.resume(after.cut)?;
    Ok((after, batches))
}

fn wait_flags(session: &PlaybackSession) -> Vec<u16> {
    session
        .interpreter()
        .slots()
        .iter()
        .flat_map(|slot| slot.triggers.iter())
        .flatten()
        .filter(|record| record.kind == 0x0d)
        .map(|record| record.flags)
        .collect()
}

fn spans(batches: &[BgmCommittedBatch]) -> Vec<BgmOutputSpan> {
    batches
        .iter()
        .flat_map(|batch| batch.output.iter().cloned())
        .collect()
}

#[test]
#[ignore = "requires original USA source; opt-in native BGM acceptance"]
fn source_wait13_requires_twelve_returns_then_iop_query_and_later_sound_main() -> io::Result<()> {
    let mut session = field_fixture()?;
    let port = port(&session)?;
    let mut installed = false;
    let mut eleven = None;
    for _ in 0..RUN_LIMIT {
        let (_, head, _) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        installed |= wait_flags(&session).contains(&1);
        if let Some(owner) = &head.work.current {
            assert!(owner.fault.is_none());
            if owner.checkpoint.full_returns == 11 {
                eleven = Some(head);
                break;
            }
        }
    }
    assert!(installed, "the explicit flags1 fixture never installed");
    let eleven = eleven
        .ok_or_else(|| io::Error::other("source never reached exactly eleven full PCM returns"))?;
    assert!(!eleven.work.current.as_ref().unwrap().checkpoint.first_on);
    assert_eq!(eleven.work.controls.played_counter, 0);
    assert_eq!(eleven.control.manager.published_played, 0);
    assert_ne!(eleven.control.phase, BgmPhase::Idle);
    assert!(wait_flags(&session).contains(&1));
    let ee_tick = session.tick();
    let (twelve, _) = held(&port, BgmBatchDisposition::Accepted)?;
    assert_eq!(
        twelve
            .work
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .full_returns,
        12
    );
    assert!(twelve.work.current.as_ref().unwrap().checkpoint.first_on);
    assert_eq!(
        twelve.work.controls.played_counter, 0,
        "first-on is not retroactive at wake entry"
    );
    assert_eq!(
        twelve.control, eleven.control,
        "IOP held work cannot execute EE Sound/Main"
    );
    assert_eq!(session.tick(), ee_tick);
    assert!(wait_flags(&session).contains(&1));
    let (later, _) = held(&port, BgmBatchDisposition::Accepted)?;
    assert!(later.work.controls.played_counter > 0);
    assert_eq!(later.control.manager.published_played, 0);
    assert!(wait_flags(&session).contains(&1));
    let mut phase7_seen = false;
    let mut published = false;
    let mut active_flags0 = false;
    for _ in 0..16 {
        let before = cut(&port)?;
        port.resume(before.cut)?;
        let (_, head, _) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        phase7_seen |= head.control.phase == BgmPhase::AwaitPlayedPublication;
        published |= head.control.manager.published_played > 0;
        if before.control.phase != BgmPhase::Idle {
            assert!(
                wait_flags(&session).contains(&1),
                "Script must see the prior Sound phase"
            );
        }
        if wait_flags(&session).contains(&0) {
            assert_eq!(before.control.phase, BgmPhase::Idle);
            assert_eq!(head.control.phase, BgmPhase::Idle);
            assert_eq!(head.control.active_bank, 0);
            active_flags0 = true;
            break;
        }
    }
    assert!(phase7_seen && published && active_flags0);
    let owner = session.world().audio.native_bgm.as_ref().unwrap();
    assert!(!owner.trigger_holds(1).map_err(io::Error::other)?);
    assert!(owner.trigger_holds(0).map_err(io::Error::other)?);
    for _ in 0..3 {
        ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    }
    assert!(
        wait_flags(&session).contains(&0),
        "flags0 must keep holding while bank0 remains active"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt-in native BGM acceptance"]
fn source_scene_pause_keeps_iop_work_and_freezes_script_sound_ramp() -> io::Result<()> {
    // map_change state8 waits for map_script_running to clear. The sibling
    // flags0 fixture deliberately never ends while this bank is active;
    // this fixture ends after the same flags1 release and source flag99 clear.
    let mut session = field_fixture_with_active_wait(false)?;
    let port = port(&session)?;
    let mut ready = false;
    for _ in 0..RUN_LIMIT {
        ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        let controller = session.world().audio.native_bgm.as_ref().unwrap();
        if controller.phase() == BgmPhase::Idle
            && controller.trigger_holds(0).map_err(io::Error::other)?
            && !wait_flags(&session).contains(&1)
            && session.world().map.transition.is_none()
        {
            ready = true;
            break;
        }
    }
    assert!(
        ready,
        "scene entry did not settle within {RUN_LIMIT} Runs: transition={:?} waits={:?} script_cursors={:?} app176={:#x} app174={:#x} app_pending={} flags0={} flags99={}",
        session.world().map.transition,
        wait_flags(&session),
        session
            .interpreter()
            .slots()
            .iter()
            .map(|slot| slot.cursor.0)
            .collect::<Vec<_>>(),
        session.world().application.flags_176,
        session.world().application.flags_174,
        session.world().application.pending_1ac,
        session.interpreter().flags.get(0),
        session.interpreter().flags.get(99)
    );
    let before = cut(&port)?;
    port.resume(before.cut)?;
    let cursors: Vec<_> = session
        .interpreter()
        .slots()
        .iter()
        .map(|slot| slot.cursor.0)
        .collect();
    let clock = session.world().map.world_clock;
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: START,
        pressed: START,
        ..Default::default()
    });
    let (outcome, paused, _) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    assert!(
        session.world().in_game_pause.holds_simulation(),
        "authored field pause gate must admit the ordinary Start edge"
    );
    assert!(outcome.audio.pause.scene_held);
    assert_eq!(paused.control.phase, before.control.phase);
    assert_eq!(paused.control.ramp, before.control.ramp);
    assert_eq!(
        paused.control.manager.published_played,
        before.control.manager.published_played
    );
    assert_eq!(session.world().map.world_clock, clock);
    assert_eq!(
        session
            .interpreter()
            .slots()
            .iter()
            .map(|slot| slot.cursor.0)
            .collect::<Vec<_>>(),
        cursors
    );
    assert_eq!(
        paused.work.controls.played_counter,
        before.work.controls.played_counter + 1
    );
    assert!(
        paused
            .work
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .source_frames_read
            > before
                .work
                .current
                .as_ref()
                .unwrap()
                .checkpoint
                .source_frames_read
    );
    session.set_pad_state(Ps2PadState {
        connected: true,
        released: START,
        ..Default::default()
    });
    ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: START,
        pressed: START,
        ..Default::default()
    });
    ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    assert!(!session.world().in_game_pause.holds_simulation());
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt-in native BGM acceptance"]
fn source_audio_delivery_off_and_accepted_have_identical_credit_heads_and_pcm() -> io::Result<()> {
    let mut audible = field_fixture()?;
    let mut off = field_fixture()?;
    let audible_port = port(&audible)?;
    let off_port = port(&off)?;
    let mut pcm = Vec::new();
    for index in 0..48 {
        let (a, ah, ab) = ordinary(&mut audible, BgmBatchDisposition::Accepted)?;
        let (b, bh, bb) = ordinary(&mut off, BgmBatchDisposition::Discarded)?;
        assert_eq!(a.digest, b.digest);
        assert_eq!(digest(&ah), digest(&bh));
        assert_eq!(spans(&ab), spans(&bb));
        pcm.extend(spans(&ab));
        if index % 4 == 0 {
            let (ah, ab) = held(&audible_port, BgmBatchDisposition::Accepted)?;
            let (bh, bb) = held(&off_port, BgmBatchDisposition::Discarded)?;
            assert_eq!(digest(&ah), digest(&bh));
            assert_eq!(spans(&ab), spans(&bb));
            pcm.extend(spans(&ab));
        }
    }
    assert!(!pcm.is_empty());
    assert!(
        pcm.iter()
            .flat_map(|span| span.pcm.iter())
            .flatten()
            .any(|sample| *sample != 0),
        "actual source waveform was never read"
    );
    assert!(
        pcm.windows(2)
            .all(|pair| pair[1].span_serial == pair[0].span_serial + 1)
    );
    for span in &pcm {
        span.validate()?;
    }
    let a = audible.export_replay_transcript_checked()?;
    let b = off.export_replay_transcript_checked()?;
    assert_eq!(a.bgm_credits, b.bgm_credits);
    assert_eq!(a.target_digest, b.target_digest);
    let journal = BgmCreditJournal::from_spans(a.bgm_credits, a.target_tick)?;
    assert_eq!(journal.clock().accepted_serial, 60);
    assert_eq!(journal.clock().iop_frame, 60);
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt-in native BGM acceptance"]
fn source_exact_checkpoint_seek_restores_decoder_future_and_next_dma() -> io::Result<()> {
    let mut session = field_fixture()?;
    let port = port(&session)?;
    let mut prefix = Vec::new();
    for _ in 0..32 {
        let (_, _, batches) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        prefix.extend(spans(&batches));
    }
    // The first ordinary Run after a held credit captures the complete source
    // cut in the production World checkpoint, with no live-provider authority.
    let (_, batches) = held(&port, BgmBatchDisposition::Accepted)?;
    prefix.extend(spans(&batches));
    let (_, _, batches) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    prefix.extend(spans(&batches));
    let target = session.tick();
    let expected = cut(&port)?;
    let checkpoint = session
        .checkpoints()
        .nearest_at_or_before(target.0)
        .ok_or_else(|| io::Error::other("production source checkpoint is absent"))?;
    assert_eq!(checkpoint.tick, target.0);
    assert_eq!(
        digest(
            checkpoint
                .world
                .bgm_work
                .as_ref()
                .ok_or_else(|| io::Error::other("checkpoint omitted the numeric source cut"))?
        ),
        digest(&expected)
    );
    port.resume(expected.cut)?;
    let mut future = Vec::new();
    for _ in 0..4 {
        let (outcome, head, batches) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        future.push((outcome.digest, digest(&head), spans(&batches)));
    }
    let reconstruction = Arc::new(Mutex::new(Vec::<BgmOutputSpan>::new()));
    let observed = Arc::clone(&reconstruction);
    let report = session.seek_with_bgm(
        target,
        |_| false,
        move |batch| {
            observed
                .lock()
                .map_err(|_| io::Error::other("reconstruction log poisoned"))?
                .extend(batch.output.iter().cloned());
            Ok(())
        },
    )?;
    assert_eq!(
        report.from.0, 0,
        "source output reconstruction must use the canonical origin"
    );
    assert_eq!(report.replayed, target.0);
    let restored = cut(&port)?;
    assert_eq!(digest(&restored), digest(&expected));
    assert_eq!(
        restored.work.current.as_ref().unwrap().checkpoint.digest(),
        expected.work.current.as_ref().unwrap().checkpoint.digest()
    );
    assert_eq!(
        *reconstruction.lock().unwrap(),
        prefix,
        "canonical seek must reconstruct every through-cut source span exactly once"
    );
    assert!(
        port.peek_batch()?.is_none(),
        "canonical through-cut output must already be consumed"
    );
    port.resume(restored.cut)?;
    for (expected_engine, expected_work, expected_pcm) in future {
        let (outcome, head, batches) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        assert_eq!(outcome.digest, expected_engine);
        assert_eq!(digest(&head), expected_work);
        assert_eq!(spans(&batches), expected_pcm);
    }
    Ok(())
}

// A separate source-backed manager fixture exercises native controls for which
// no map163 historical caller was recovered. It does not inject a World or a
// fabricated catalog; every body and service profile comes from SourceAssets.
struct ManagerFixture {
    assets: SourceAssets,
    controller: BgmController,
    port: Arc<dyn BgmServicePort>,
    tick: u64,
    effects: Vec<lycoris_engine::bgm_control::StampedBgmEffect>,
}

impl ManagerFixture {
    fn new() -> io::Result<Self> {
        let (mut assets, _) = source()?;
        authored_start(&mut assets)?;
        music6(&mut assets)?;
        let port = assets
            .bgm_service_port()?
            .ok_or_else(|| io::Error::other("qualified source service absent"))?;
        let controller = BgmController::new(port.profile()).map_err(io::Error::other)?;
        Ok(Self {
            assets,
            controller,
            port,
            tick: 0,
            effects: Vec::new(),
        })
    }
    fn origin(&self, order: u32) -> BgmOrigin {
        BgmOrigin {
            session: 1,
            tick: self.tick,
            order,
            serial: (self.tick << 32) + u64::from(order) + 1,
        }
    }
    fn run(&mut self, requests: &[BgmRequest], reset: bool) -> io::Result<BgmFrozenCut> {
        let mut prepared = Vec::new();
        for music in self.port.prepared_demands()? {
            let admission = self
                .assets
                .prepare_bgm_source(music)?
                .ok_or_else(|| io::Error::other(format!("source music{music} missing")))?;
            prepared.push(admission);
        }
        let base = self.port.freeze(BgmBarrierKind::Run)?;
        for admission in prepared {
            self.port.bind_prepared(admission)?;
        }
        self.tick += 1;
        let staged = self
            .port
            .stage_before_run(base.clock().next(BgmCreditKind::BeforeRun, self.tick)?)?;
        self.controller
            .observe(&staged.candidate.callbacks)
            .map_err(io::Error::other)?;
        for (order, request) in requests.iter().enumerate() {
            self.controller
                .request(request.clone(), self.origin(order as u32))
                .map_err(io::Error::other)?;
        }
        let step = if reset {
            self.controller
                .reset(self.origin(requests.len() as u32))
                .map_err(io::Error::other)?
        } else {
            self.controller
                .run_sound(1.0, staged.candidate.source_boundary(self.tick))
                .map_err(io::Error::other)?
        };
        self.effects.extend(step.effects.iter().cloned());
        let committed = self.port.commit_run(BgmRunCommit {
            from: staged.from,
            ee_tick: self.tick,
            controller: step.snapshot,
            consumed_receipt: staged
                .candidate
                .callbacks
                .last()
                .map_or(staged.candidate.consumed_receipt, |row| row.serial),
            commands: step.commands.into(),
            effects: step.effects.into(),
        })?;
        while let Some(batch) = self.port.peek_batch()? {
            for span in batch.output.iter() {
                span.validate()?;
            }
            self.port.ack_batch(BgmBatchAck {
                session_generation: batch.session_generation,
                service_serial: batch.service_serial,
                disposition: BgmBatchDisposition::Accepted,
            })?;
        }
        committed.frozen.validate()?;
        self.port.resume(committed.frozen.cut)?;
        Ok(committed.frozen)
    }
    fn until(&mut self, predicate: impl Fn(&BgmFrozenCut) -> bool) -> io::Result<BgmFrozenCut> {
        for _ in 0..CREDIT_LIMIT {
            let head = self.run(&[], false)?;
            if predicate(&head) {
                return Ok(head);
            }
        }
        Err(io::Error::other(
            "bounded native manager fixture did not reach its source-backed condition",
        ))
    }
}

fn set(music: u32) -> BgmRequest {
    BgmRequest::Set(BgmInfo {
        bank: 0,
        music,
        volume: 25_000,
        field_08: 0,
        field_0c: 0,
        flags: 0,
    })
}

#[test]
#[ignore = "requires original USA source; opt-in native BGM acceptance"]
fn source_fade0_stop_replacement_and_reset_preserve_native_owner_order() -> io::Result<()> {
    let mut fixture = ManagerFixture::new()?;
    // The original Set differs only in its qualified EE fade30 field; this
    // explicit control fixture chooses fade0 and separately qualifies music25.
    fixture.run(&[set(6), BgmRequest::Play { bank: 0 }], false)?;
    let first = fixture
        .until(|head| head.control.phase == BgmPhase::Idle && head.control.active_bank == 0)?;
    let original_token = first.work.current.as_ref().unwrap().token;
    let original_source = first
        .work
        .current
        .as_ref()
        .unwrap()
        .descriptor
        .identity
        .clone();
    fixture.run(&[set(25), BgmRequest::Play { bank: 0 }], false)?;
    let replacement = fixture
        .until(|head| head.control.phase == BgmPhase::Idle && head.control.banks[0].music == 25)?;
    let replacement_owner = replacement.work.current.as_ref().unwrap();
    assert_eq!(replacement_owner.descriptor.music, 25);
    assert_ne!(replacement_owner.token, original_token);
    assert_ne!(replacement_owner.descriptor.identity, original_source);
    let stop = fixture
        .effects
        .iter()
        .position(|row| {
            matches!(
                row.effect,
                BgmEffect::StopAccepted {
                    selector: -1,
                    fade: 0
                }
            )
        })
        .unwrap();
    let new_play = fixture
        .effects
        .iter()
        .position(|row| matches!(row.effect, BgmEffect::PlayAccepted { music: 25, .. }))
        .unwrap();
    assert!(
        stop < new_play,
        "old Stop must be accepted before the replacement Play"
    );
    assert!(
        fixture
            .effects
            .iter()
            .all(|row| !matches!(row.effect, BgmEffect::StopAccepted { fade, .. } if fade != 0))
    );
    fixture.run(&[BgmRequest::Stop { bank: 0, fade: 0 }], false)?;
    let stopped = fixture.until(|head| {
        head.control.phase == BgmPhase::Idle
            && head.control.active_bank == -1
            && head
                .work
                .current
                .as_ref()
                .is_some_and(|owner| owner.handle == 0)
    })?;
    assert!(
        !fixture
            .controller
            .trigger_holds(0)
            .map_err(io::Error::other)?
    );
    assert!(!stopped.work.current.as_ref().unwrap().checkpoint.first_on);
    fixture.run(&[set(6), BgmRequest::Play { bank: 0 }], false)?;
    fixture.until(|head| head.control.phase == BgmPhase::Idle && head.control.active_bank == 0)?;
    let before_reset: BgmControlSnapshot = fixture.controller.snapshot();
    let reset = fixture.run(&[], true)?;
    assert_eq!(reset.control.reset_id, before_reset.reset_id + 1);
    assert_eq!(reset.control.phase, BgmPhase::Idle);
    assert_eq!(reset.control.active_bank, -1);
    assert!(reset.control.banks.iter().all(|bank| bank.music == 0));
    fixture.until(|head| {
        head.work
            .current
            .as_ref()
            .is_some_and(|owner| owner.handle == 0)
    })?;
    assert!(fixture.effects.iter().any(|row| matches!(row.effect, BgmEffect::Reset { previous_reset } if previous_reset == before_reset.reset_id)));
    assert!(
        fixture
            .effects
            .windows(2)
            .all(|pair| pair[1].effect_serial > pair[0].effect_serial)
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt-in native Save-window BGM acceptance"]
fn playtest3_source_save_window_push_write_and_pop_preserve_music() -> io::Result<()> {
    use lycoris_engine::{
        message::{
            save_load_window::{SlotKind, State},
            window_manager::SaveLoadHostRequestKind,
        },
        pad::{CIRCLE, CROSS, UP},
        session::SaveLoadHostEvent,
        world::AudioRequestKind,
    };
    let (mut caller_assets, _) = source()?;
    let caller = caller_assets
        .person_act_script_for_action(2126, 100, 1, 2, Some(2))?
        .ok_or_else(|| io::Error::other("map163 Save-flag source caller absent"))?;
    assert_eq!(
        Sha256::digest_hex(&caller),
        "4ec4f0a7babb8d8667e068e20833809cba71e3365a7774804e29e7af3feda1b7"
    );
    let caller_script = Script::parse(&caller, 1 << 20, 65_536)?;
    let start = caller_script.instruction(92)?;
    assert_eq!(start.header, 0x8000_011b);
    assert_eq!(start.operands, &[19, 0, 1, 0]);
    // Observe a real blocked source return first. The yielding fixture delay
    // then puts the exact Window19 START at that same IOP cut; no transport
    // flag, ring cursor or producer history is injected by this test.
    let authored = authored_start(&mut caller_assets)?;
    let tail_offset = wait_fixture(&authored, false).len() - 4;
    let mut probe = field_fixture_with_tail(false, &[0x0f; 320])?;
    let mut delay = None;
    for _ in 0..320 {
        let (_, head, _) = ordinary(&mut probe, BgmBatchDisposition::Accepted)?;
        if head.control.phase == BgmPhase::Idle
            && head.control.active_bank == 0
            && head
                .work
                .current
                .as_ref()
                .is_some_and(|owner| owner.checkpoint.return_submitted)
        {
            let cursor = probe
                .interpreter()
                .slots()
                .iter()
                .find(|slot| slot.mode() == 3 && slot.script_number == 0)
                .and_then(|slot| slot.cursor.0)
                .ok_or_else(|| io::Error::other("Save source probe lost its yielding script"))?;
            let yielded = cursor
                .checked_sub(tail_offset)
                .filter(|bytes| *bytes >= 4 && bytes.is_multiple_of(4))
                .ok_or_else(|| {
                    io::Error::other("Save source probe did not reach the yielding tail")
                })?
                / 4;
            delay = Some(yielded - 1);
            break;
        }
    }
    let delay = delay.ok_or_else(|| {
        io::Error::other("source probe never published native return backpressure")
    })?;
    // Actual map163 Set/Play + readiness wait, explicit observed delay, then
    // Window19 START from entity2126/action1/member2/script2@92. Host facts
    // below exercise the ordinary Save owner.
    let mut tail = vec![0x0f; delay];
    tail.extend_from_slice(&[
        start.header,
        u32::from_le_bytes([
            start.operands[0],
            start.operands[1],
            start.operands[2],
            start.operands[3],
        ]),
    ]);
    let mut session = field_fixture_with_tail(false, &tail)?;
    let source_port = port(&session)?;
    let mut pause_publications = 0;
    let mut interrupted_push = false;
    let mut pushed_producer = None;
    let mut paused = None;
    for _ in 0..320 {
        let (outcome, head, batches) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        if batches
            .iter()
            .flat_map(|batch| batch.effects.iter())
            .any(|row| matches!(row.effect, BgmEffect::Push { .. }))
        {
            let owner = head
                .work
                .current
                .as_ref()
                .ok_or_else(|| io::Error::other("Save Pause lost its source owner"))?;
            interrupted_push |=
                owner.checkpoint.transfer_pending || owner.checkpoint.return_submitted;
            pushed_producer = Some(owner.checkpoint.producer_checkpoint()?);
            eprintln!(
                "PLAYTEST3_SAVE_PUSH tick={} delay={delay} interrupted={interrupted_push}",
                outcome.tick.0
            );
        }
        pause_publications += outcome
            .audio
            .requests
            .iter()
            .filter(|row| matches!(row.kind, AudioRequestKind::BgmPause { bank: 0, fade: 60 }))
            .count();
        if head.control.phase == BgmPhase::Idle
            && head.control.active_bank == -1
            && head.work.retained.is_some()
        {
            paused = Some(head);
            break;
        }
    }
    let paused = paused
        .ok_or_else(|| io::Error::other("Save-window caller never completed native Pause"))?;
    assert_eq!(pause_publications, 1);
    assert!(
        interrupted_push,
        "Save-window Pause must snapshot an outstanding native return"
    );
    let saved = paused.work.retained.as_ref().unwrap();
    assert_eq!(
        saved.producer,
        pushed_producer.expect("ordinary Save must issue native Push")
    );
    assert_eq!(saved.descriptor.music, 6);
    assert!(saved.producer.producer.cursor.offset > saved.descriptor.identity.first_frame);
    assert_eq!(session.world().native_save_bgm_state(), 0);
    let runtime = session
        .world()
        .messages
        .windows
        .save_load_snapshot()
        .unwrap();
    assert_eq!(runtime.captured_bgm_bank, Some(0));
    let pending = runtime
        .pending
        .expect("ordinary Save window requests catalog");
    assert_eq!(pending.kind, SaveLoadHostRequestKind::ReadCatalog);
    session.queue_save_load_event(SaveLoadHostEvent::Catalog {
        sequence: pending.sequence,
        result: Ok([SlotKind::Empty; 99]),
        completed: [false; 99],
    })?;
    ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    let press = |session: &mut PlaybackSession, button: u16| -> io::Result<()> {
        let sequence = session
            .world()
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .animation_sequence;
        session.queue_save_load_event(SaveLoadHostEvent::Animation {
            sequence,
            settled: true,
        })?;
        session.set_pad_state(Ps2PadState {
            connected: true,
            held: button,
            pressed: button,
            ..Default::default()
        });
        ordinary(session, BgmBatchDisposition::Accepted)?;
        session.set_pad_state(Ps2PadState {
            connected: true,
            released: button,
            ..Default::default()
        });
        ordinary(session, BgmBatchDisposition::Accepted)?;
        Ok(())
    };
    press(&mut session, CROSS)?;
    assert!(matches!(
        session
            .world()
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .state(),
        State::Confirm { yes: false, .. }
    ));
    press(&mut session, UP)?;
    press(&mut session, CROSS)?;
    press(&mut session, 0)?; // Source confirmation closes only after animation fact.
    let pending = session
        .world()
        .messages
        .windows
        .save_load_request()
        .expect("normal Save write request");
    assert_eq!(
        pending.kind,
        SaveLoadHostRequestKind::Save {
            slot: 1,
            overwrite: false
        }
    );
    session.queue_save_load_event(SaveLoadHostEvent::Io {
        sequence: pending.sequence,
        result: Ok(()),
    })?;
    ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    assert_eq!(
        session
            .world()
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .state(),
        &State::Success
    );
    press(&mut session, CROSS)?;
    press(&mut session, CIRCLE)?;
    let pending = session
        .world()
        .messages
        .windows
        .save_load_request()
        .expect("Save-window close request");
    assert_eq!(pending.kind, SaveLoadHostRequestKind::Close { result: 1 });
    session.queue_save_load_event(SaveLoadHostEvent::Close {
        sequence: pending.sequence,
    })?;
    let (closed, _, _) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
    assert_eq!(
        closed
            .audio
            .requests
            .iter()
            .filter(|row| matches!(row.kind, AudioRequestKind::BgmPlay { bank: 0 }))
            .count(),
        1
    );
    let mut resumed = None;
    for _ in 0..RUN_LIMIT {
        let (_, head, _) = ordinary(&mut session, BgmBatchDisposition::Accepted)?;
        // EE phase7 can finish against its retained played-time publication
        // before the queued IOP Pop has acquired a live handle. Inspect the
        // source owner too, so this cut actually includes the resumed producer.
        if head.control.phase == BgmPhase::Idle
            && head.control.active_bank == 0
            && head
                .work
                .current
                .as_ref()
                .is_some_and(|owner| owner.handle > 0)
        {
            resumed = Some(head);
            break;
        }
    }
    let resumed = resumed
        .ok_or_else(|| io::Error::other("Save-window close did not resume retained music"))?;
    let live = resumed.work.current.as_ref().unwrap();
    assert_eq!(live.descriptor.as_ref(), saved.descriptor.as_ref());
    assert!(live.checkpoint.producer.cursor.offset >= saved.producer.producer.cursor.offset);
    assert!(
        live.checkpoint.full_returns
            >= paused
                .work
                .current
                .as_ref()
                .unwrap()
                .checkpoint
                .full_returns
    );
    assert_eq!(resumed.work.controls.ramp.snapshot().duration, 60);
    assert!(live.fault.is_none());
    let before = cut(&source_port)?;
    source_port.resume(before.cut)?;
    let transcript = session.export_replay_transcript();
    let target = session.tick();
    let mut replay = field_fixture_with_tail(false, &tail)?;
    replay.install_replay_transcript(transcript)?;
    for _ in 0..target.0 {
        replay.replay_transcript_step()?;
    }
    let replay_port = port(&replay)?;
    let after = cut(&replay_port)?;
    assert_eq!(after.work.digest(), before.work.digest());
    replay_port.resume(after.cut)?;
    Ok(())
}

fn musician_field_fixture() -> io::Result<(PlaybackSession, String)> {
    let (mut assets, revision) = source()?;
    assets.prepare_map_for_script(940, || false)?;
    let entry = assets
        .map_script(940, 0)?
        .ok_or_else(|| io::Error::other("map940 initializer absent"))?;
    assert_eq!(
        Sha256::digest_hex(&entry),
        "f705ac0639dae8924d52339f3feaa91d2dab8a9ac673d4c76e5ae9de040e84e4"
    );
    let musician = assets
        .map_script(940, 297)?
        .ok_or_else(|| io::Error::other("map940 musician helper absent"))?;
    assert_eq!(
        Sha256::digest_hex(&musician),
        "6a81f9da855c9e7a0b3cbcf0faf993695ea97827c6679e2dfe68f80eac58210a"
    );
    let script = Script::parse(&musician, 1 << 20, 65_536)?;
    assert_eq!(script.instruction(388)?.header, 0x8000_0270);
    assert_eq!(
        script.instruction(388)?.operands,
        &[48, 0, 168, 97, 30, 0, 60, 0]
    );
    assert_eq!(script.instruction(400)?.header, 0x8000_0071);
    // This source helper authors float-slot stand1011 at [-4508,0,4445].
    // Its native condition06 compares hero proximity to that stand, after
    // flag4723, rather than receiving a music request from an NPC action EVD.
    for (offset, operands) in [
        (12, [0x0000_0f50, 1011, (-4508i32) as u32]),
        (28, [0x0000_0f50, 0x0100_03f3, 0]),
        (44, [0x0000_0f50, 0x0200_03f3, 4445]),
    ] {
        let expected: Vec<u8> = operands.into_iter().flat_map(u32::to_le_bytes).collect();
        assert_eq!(script.instruction(offset)?.operands, expected.as_slice());
    }
    let admission = assets
        .prepare_bgm_source(48)?
        .ok_or_else(|| io::Error::other("music48 source absent"))?;
    admission.validate()?;
    let music_hash = Sha256::digest_hex(admission.work.input());
    let (mut seed, initialized) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(initialized.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("musician source seed not ready"))?;
    assert!(ready.state.config.startup_script().is_none());
    // Explicit fixture state: skip the first-visit event, enable the actual
    // map helper and stand at its authored music point. The source script
    // itself performs every Set/Play and publishes the nonzero fade duration.
    // Flag4473=0 takes the inverted first-visit jump to80; flag266=0
    // falls through the initializer's launch at164. The flag266=1 branch
    // skips both helper297 and the initial map music at180.
    ready.state.flags.set(4723, true);
    for flag in [0, 220, 4473, 266] {
        ready.state.flags.set(flag, false);
    }
    let position = [-4508.0f32, 0.0, 4445.0, 1.0];
    let posture = [0.0f32, 0.0, 0.0, 1.0];
    let returned = ReturnLocation {
        map: 940,
        position: [-4508, 0, 4445],
    };
    ready.entry.active_map = Some(940);
    ready.entry.return_location = Some(returned);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(returned);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build: GameBuild::Usa,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 940,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        entry,
        DiscoveryLimits::default(),
        |entry| match entry.mode {
            3 => assets.map_script(entry.map.unwrap_or(940), entry.script),
            1 => assets.event_script(entry.file.unwrap_or(940), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(940);
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 1;
    // The captured user session selects Preview. Run the untouched initializer
    // with that policy and report any declared continuations. The source BGM
    // branch below still has no fallback or altered operands.
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert_eq!(session.world().map.displayed, Some(940));
    Ok((session, music_hash))
}

fn musician_run(session: &mut PlaybackSession) -> io::Result<(RunOutcome, BgmFrozenCut)> {
    let outcome = session.run()?;
    let BgmDispatch::NativeCommitted(batch) = &outcome.audio.bgm_dispatch else {
        return Err(io::Error::other(
            "musician Run did not commit native source work",
        ));
    };
    for span in batch.output.iter() {
        span.validate()?;
    }
    let source_port = port(session)?;
    assert!(source_port.peek_batch()?.is_none());
    let head = cut(&source_port)?;
    assert_eq!(head.cut.ee_tick, outcome.tick.0);
    source_port.resume(head.cut)?;
    Ok((outcome, head))
}

#[test]
#[ignore = "requires original USA source; opt-in authored map940 musician acceptance"]
fn playtest3_source_map940_musician_fade_runs_and_replays() -> io::Result<()> {
    use lycoris_engine::world::AudioRequestKind;
    let (mut session, music_hash) = musician_field_fixture()?;
    let mut set_count = 0;
    let mut played = None;
    for _ in 0..320 {
        let (outcome, head) = musician_run(&mut session)?;
        set_count += outcome
            .audio
            .requests
            .iter()
            .filter(|row| {
                matches!(
                    row.kind,
                    AudioRequestKind::BgmSet {
                        bank: 0,
                        music: 48,
                        volume: 25_000,
                        field_08: 30,
                        field_0c: 60,
                        flags: 0
                    }
                )
            })
            .count();
        if head.control.phase == BgmPhase::Idle
            && head.control.active_bank == 0
            && head
                .work
                .current
                .as_ref()
                .is_some_and(|owner| owner.handle > 0 && owner.descriptor.music == 48)
        {
            played = Some(head);
            break;
        }
    }
    let played = played.ok_or_else(|| {
        let slots: Vec<_> = session.interpreter().slots().iter().filter(|slot| slot.live())
            .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0, slot.values.local, slot.float_slot))
            .collect();
        let actors: Vec<_> = session.world().actors.iter()
            .map(|actor| (actor.number, actor.packed, actor.placement.position.as_array()))
            .collect();
        let flags = [0, 99, 266, 4473, 4723].map(|flag| (flag, session.interpreter().flags.get(flag)));
        io::Error::other(format!("authored map940 musician helper did not start music48: set_count={set_count} flags={flags:?} slots={slots:?} actors={actors:?} limitations={:?}", session.world().preview_limitations.counts()))
    })?;
    assert_eq!(set_count, 1);
    let owner = played.work.current.as_ref().unwrap();
    assert!(owner.fault.is_none());
    assert_eq!(owner.descriptor.offset, 0);
    assert_eq!(owner.descriptor.catalog.start_offset, 0);
    assert_eq!(played.work.controls.ramp.snapshot().duration, 60);
    let first_frames = owner.checkpoint.source_frames_read;
    let mut audible = false;
    let mut last = played;
    for _ in 0..96 {
        let (outcome, head) = musician_run(&mut session)?;
        let BgmDispatch::NativeCommitted(batch) = &outcome.audio.bgm_dispatch else {
            unreachable!()
        };
        for span in batch
            .output
            .iter()
            .filter(|span| hex(&span.source_hash()) == music_hash)
        {
            audible |= span.pcm.iter().any(|sample| *sample != [0, 0]);
        }
        last = head;
    }
    assert!(audible, "source musician music48 must return audible PCM");
    let owner = last.work.current.as_ref().unwrap();
    assert_eq!(owner.descriptor.music, 48);
    assert!(owner.checkpoint.source_frames_read > first_frames);
    assert!(owner.checkpoint.first_on && owner.fault.is_none());
    assert_eq!(last.work.controls.ramp.current(), 127);
    let transcript = session.export_replay_transcript();
    let target = session.tick().0;
    let (mut replay, replay_hash) = musician_field_fixture()?;
    assert_eq!(replay_hash, music_hash);
    replay.install_replay_transcript(transcript)?;
    for _ in 0..target {
        replay.replay_transcript_step()?;
    }
    let replay_port = port(&replay)?;
    let cold = cut(&replay_port)?;
    assert_eq!(cold.work.digest(), last.work.digest());
    replay_port.resume(cold.cut)?;
    for limitation in session.world().preview_limitations.counts().keys() {
        assert!(
            !limitation.starts_with("SC17:"),
            "musician BGM must execute without an accuracy fallback"
        );
        eprintln!("PLAYTEST3_MUSICIAN_LIMIT {limitation}");
    }
    eprintln!(
        "PLAYTEST3_MUSICIAN map940 script297 set388 play400 music48 fresh_fade60 ticks={target} hash={music_hash}"
    );
    Ok(())
}
