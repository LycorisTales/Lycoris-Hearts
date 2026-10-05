//! Host-input protocol tests; the app's original-USA fixture owns source PCM.
use super::*;
use crate::bgm_service::*;
use crate::world::audio::TitleSoundObservation;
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
        restore_with_delivery(saved: BgmFrozenCut, attachment: u64, delivery: BgmRestoreDelivery) -> io::Result<()>;
        restore_with_journal(saved: BgmFrozenCut, attachment: u64, spans: Vec<BgmCreditSpan>, delivery: BgmRestoreDelivery) -> io::Result<()>;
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
        Box::new(Assets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )?;
    session.world.map.displayed = Some(990);
    Ok(session)
}

#[test]
fn retained_title_sound_waits_replay_observed_inputs_without_a_second_controller() -> io::Result<()>
{
    for (kind, flags) in [(2, 0x40), (13, 0)] {
        let mut original = session(kind, flags)?;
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
        let transcript = original.export_replay_transcript();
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
        let recorded = original.movie_boundaries.clone();
        original.seek(Tick(1), |_| false)?;
        for _ in 1..4 {
            original.observe_retained_title_sound(&port)?;
            assert!(original.pending_title_sound_observation.is_none());
            original.run()?;
            assert_eq!(original.movie_boundaries, recorded);
        }
        assert_eq!(port.reads.load(Ordering::Relaxed), 0);
        assert_eq!(original.last_digest(), expected);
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
    for _ in 0..4 {
        session.pending_title_sound_observation = Some([true, false, true].into());
        session.run()?;
    }
    Ok(session)
}

#[test]
fn automatic_title_observation_reads_live_source_at_history_tip_or_an_independent_branch()
-> io::Result<()> {
    let mut history = held_loading_history()?;
    let port = ObservationProbe::default();
    history.seek(Tick(1), |_| false)?;
    for _ in 1..4 {
        history.observe_retained_title_sound(&port)?;
        history.run()?;
    }
    assert_eq!(port.reads.load(Ordering::Relaxed), 0);
    let error = history.observe_retained_title_sound(&port).unwrap_err();
    assert!(error.to_string().contains("today's retained source"));
    assert_eq!(port.reads.load(Ordering::Relaxed), 1);

    // Mirror actual Sync branch inputs, including the two absent from the
    // narrower BGM helper and movie feedback submitted immediately before Run.
    let branches: [fn(&mut PlaybackSession); 4] = [
        |session| session.set_pad_state(crate::pad::Ps2PadState::default()),
        |session| session.pending_battle_camera_homing = Some(true),
        |session| session.pending_title_after_reset = Some(false),
        |session| {
            session
                .submit_movie_feedback(MovieFeedback {
                    generation: 1,
                    serial: 1,
                    kind: crate::movie::MovieFeedbackKind::NaturalEnd,
                })
                .unwrap();
        },
    ];
    for branch in branches {
        history.seek(Tick(1), |_| false)?;
        let recorded = history.movie_boundaries.clone();
        let before_reads = port.reads.load(Ordering::Relaxed);
        branch(&mut history);
        let error = history.observe_retained_title_sound(&port).unwrap_err();
        assert!(error.to_string().contains("today's retained source"));
        assert_eq!(port.reads.load(Ordering::Relaxed), before_reads + 1);
        // A failed fresh read cannot publish or truncate the branch itself.
        assert_eq!(history.tick(), Tick(1));
        assert_eq!(history.movie_boundaries, recorded);
        assert!(history.pending_title_sound_observation.is_none());
    }
    Ok(())
}

#[test]
fn automatic_title_observation_cannot_fill_a_missing_historical_sound_input() -> io::Result<()> {
    let mut history = held_loading_history()?;
    history.movie_boundaries[1].title_sound_observation = None;
    history.seek(Tick(1), |_| false)?;
    let port = ObservationProbe::default();
    let before = history.last_digest().to_owned();
    let recorded = history.movie_boundaries.clone();
    history.observe_retained_title_sound(&port)?;
    assert_eq!(port.reads.load(Ordering::Relaxed), 0);
    let error = history.run().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(
        error
            .to_string()
            .contains("unowned loading manager bit 0x0040")
    );
    assert_eq!(history.last_digest(), before);
    assert_eq!(history.movie_boundaries, recorded);
    Ok(())
}

#[test]
fn retained_title_sound_observation_expires_and_keeps_the_strict_unowned_guard() -> io::Result<()> {
    let mut session = session(2, 0x40)?;
    session.pending_title_sound_observation = Some([true, false, false].into());
    session.run()?;
    let before = session.last_digest().to_owned();
    let error = session
        .run()
        .expect_err("the next Run needs its own sound observation");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(
        error
            .to_string()
            .contains("unowned loading manager bit 0x0040")
    );
    assert_eq!(session.last_digest(), before);
    assert!(session.pending_title_sound_observation.is_none());
    Ok(())
}

#[test]
fn retained_title_sound_readout_is_scoped_and_changes_digest_without_capturing_commands()
-> io::Result<()> {
    let mut session = session(2, 0x40)?;
    let before = session.world.audio.clone();
    session.world.audio.title_sound_observation = Some(TitleSoundObservation {
        sound_loading: true,
        music_transition: false,
        music_playing: true,
    });
    let digest = |audio: &crate::world::audio::AudioState| {
        let mut words = Vec::new();
        audio.fold_digest(&mut |word| words.push(word));
        words
    };
    assert_ne!(digest(&before), digest(&session.world.audio));
    let cloned = session.world.clone();
    assert_eq!(digest(&cloned.audio), digest(&session.world.audio));
    assert!(session.world.audio.native_bgm.is_none());
    assert!(session.validate_retained_title_sound_observation().is_ok());
    session.world.map.displayed = Some(500);
    assert!(session.validate_retained_title_sound_observation().is_err());
    Ok(())
}
