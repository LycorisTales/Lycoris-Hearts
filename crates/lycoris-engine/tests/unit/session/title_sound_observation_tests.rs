//! Host-input protocol tests; the app's USA-disc fixture owns source PCM.
use super::*;
use crate::bgm_service::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Reading today's service deliberately fails. Historical observation must
/// return before even that failure/readiness query, and issue no source work.
#[derive(Default)]
struct ObservationProbe {
    reads: AtomicUsize,
}

macro_rules! forbid_source_work {
    ($($name:ident($($argument:ident: $kind:ty),*) -> $result:ty;)*) => {
        $(fn $name(&self, $(_: $kind),*) -> $result {
            panic!("observation attempted source work: {}", stringify!($name));
        })*
    };
}

impl BgmServicePort for ObservationProbe {
    fn failure(&self) -> Option<String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Some("today's retained source was queried".into())
    }

    forbid_source_work! {
        profile() -> crate::bgm_control::QualifiedBgmInit;
        bind_prepared(admission: crate::bgm_source::BgmPreparedAdmission) -> io::Result<()>;
        prepared_demands() -> io::Result<Vec<u32>>;
        admit_credit(credit: BgmClockCredit) -> io::Result<()>;
        held_credit(tick: u64) -> io::Result<Option<BgmServiceCut>>;
        freeze(kind: BgmBarrierKind) -> io::Result<BgmFrozenCut>;
        stage_before_run(credit: BgmClockCredit) -> io::Result<BgmStagedRun>;
        commit_run(commit: BgmRunCommit) -> io::Result<BgmRunCommitted>;
        abort_run(from: BgmServiceCut) -> io::Result<()>;
        resume(from: BgmServiceCut) -> io::Result<()>;
        restore(saved: BgmFrozenCut, attachment: u64) -> io::Result<()>;
        restore_snapshot(saved: BgmFrozenCut, attachment: u64) -> io::Result<()>;
        forget_journal_before(serial: u64) -> io::Result<()>;
        journal_through(serial: u64) -> io::Result<Vec<BgmCreditSpan>>;
        cut() -> io::Result<BgmServiceCut>;
        committed_control() -> io::Result<Option<crate::bgm_control::BgmControlSnapshot>>;
        status() -> io::Result<BgmServiceStatus>;
        peek_batch() -> io::Result<Option<BgmCommittedBatch>>;
        ack_batch(ack: BgmBatchAck) -> io::Result<()>;
    }
}

struct Assets;
impl EventAssets for Assets {
    crate::world::background_global::empty_controller_fixture!();
}

fn session(kind: u8, flags: u16) -> io::Result<PlaybackSession> {
    session_with(Box::new(Assets), kind, flags)
}

fn session_with(assets: Box<dyn EventAssets>, kind: u8, flags: u16) -> io::Result<PlaybackSession> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "retained-title-observation".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 990,
            script: 256,
            mode: 1,
            schedule_percent: 0.0,
        },
        // Install the real wait command, yield, then end. This is a host-input
        // protocol fixture, not a replacement for original map990/script256.
        payload: [
            0x0144_5645u32,
            0,
            0,
            0x0103,
            (u32::from(flags) << 16) | u32::from(kind),
            0x0f,
            0,
        ]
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
        assets,
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )?;
    session.world.map.displayed = Some(990);
    Ok(session)
}

/// Offers a service only once armed, so the session itself starts without one.
struct TitleServiceAssets {
    port: Arc<ObservationProbe>,
    armed: Arc<std::sync::atomic::AtomicBool>,
}
impl EventAssets for TitleServiceAssets {
    crate::world::background_global::empty_controller_fixture!();
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(self
            .armed
            .load(Ordering::Relaxed)
            .then(|| Arc::clone(&self.port) as Arc<dyn BgmServicePort>))
    }
}

#[test]
fn title_sound_port_is_offered_only_at_the_standalone_title() -> io::Result<()> {
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut title = session_with(
        Box::new(TitleServiceAssets {
            port: Arc::default(),
            armed: Arc::clone(&armed),
        }),
        2,
        0x40,
    )?;
    assert!(title.title_sound_port()?.is_none());
    armed.store(true, Ordering::Relaxed);
    assert!(title.title_sound_port()?.is_some());
    title.world.map.displayed = Some(1);
    assert!(title.title_sound_port()?.is_none());
    Ok(())
}

#[test]
fn retained_title_sound_waits_replay_observed_inputs_without_a_second_controller() -> io::Result<()>
{
    for (kind, flags) in [(2, 0x40), (13, 0)] {
        let mut original = session(kind, flags)?;
        original.record_inputs(true);
        for view in [
            [true, false, true],
            [true, false, true],
            [false, false, false],
            [false, false, false],
        ] {
            original.pending_title_sound_observation = Some(view.into());
            let outcome = original.run()?;
            assert!(matches!(
                outcome.audio.bgm_dispatch,
                BgmDispatch::LegacyRequests
            ));
            assert!(original.world.audio.native_bgm.is_none());
            assert!(original.bgm_service.is_none());
        }
        let expected = original.last_digest().to_owned();
        let transcript = crate::session::test_replay::recorded(&mut original)?;
        assert_eq!(transcript.boundaries.len(), 4);
        assert!(
            transcript
                .boundaries
                .iter()
                .all(|row| row.title_sound_observation.is_some())
        );
        if kind == 2 {
            let wait = &original.world.loading.waits()[0];
            assert_eq!(wait.owned_bits, 0x40);
            assert_eq!(wait.policy_settled_bits, 0);
            assert!(wait.hold_runs > 0);
        }

        let port = ObservationProbe::default();
        let mut replay = session(kind, flags)?;
        replay.install_replay_transcript(transcript)?;
        for _ in 0..4 {
            replay.observe_retained_title_sound(&port)?;
            replay.replay_transcript_step()?;
        }
        assert_eq!(port.reads.load(Ordering::Relaxed), 0);
        assert_eq!(replay.replay_transcript_target(), None);
        assert_eq!(replay.last_digest(), expected);
    }
    Ok(())
}

fn held_loading_history() -> io::Result<PlaybackSession> {
    let mut session = session(2, 0x40)?;
    session.record_inputs(true);
    for _ in 0..4 {
        session.pending_title_sound_observation = Some([true, false, true].into());
        session.run()?;
    }
    Ok(session)
}

#[test]
fn automatic_title_observation_cannot_fill_a_missing_historical_sound_input() -> io::Result<()> {
    let mut history = held_loading_history()?;
    let mut transcript = crate::session::test_replay::recorded(&mut history)?;
    transcript.boundaries[1].title_sound_observation = None;
    let mut replay = session(2, 0x40)?;
    replay.install_replay_transcript(transcript)?;
    let port = ObservationProbe::default();
    replay.observe_retained_title_sound(&port)?;
    replay.replay_transcript_step()?;
    let before = replay.last_digest().to_owned();
    replay.observe_retained_title_sound(&port)?;
    assert_eq!(port.reads.load(Ordering::Relaxed), 0);
    let error = replay.replay_transcript_step().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(
        error
            .to_string()
            .contains("unowned loading manager bit 0x0040")
    );
    assert_eq!(replay.last_digest(), before);
    Ok(())
}
