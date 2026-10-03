//! Session transaction regressions using an idle, explicitly qualified owner.
//! Source decoding and readiness have separate actual-asset fixtures.
use crate::common;
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    bgm_control::QualifiedBgmInit,
    bgm_service::{BgmDispatch, BgmService, BgmServicePort},
    session::PlaybackSession,
    world::{EventAssets, PlaybackPolicy},
};
use std::{io, sync::Arc};

struct Assets(Arc<BgmService>);
impl EventAssets for Assets {
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(Some(self.0.clone()))
    }
}

fn session() -> io::Result<PlaybackSession> {
    let owner = Arc::new(BgmService::new(QualifiedBgmInit::usa_small_ring(false))?);
    let mut words = vec![0, 0];
    for _ in 0..40 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    common::session_with(
        common::evd(&words),
        Assets(owner),
        GameBuild::Usa,
        PlaybackPolicy::default(),
    )
}

fn serial(outcome: &lycoris_engine::session::RunOutcome) -> u64 {
    match &outcome.audio.bgm_dispatch {
        BgmDispatch::NativeCommitted(batch) => batch.service_serial,
        other => panic!("native fixture published {other:?}"),
    }
}

#[test]
fn repeated_seek_rebinds_music_without_changing_saved_lineage() -> io::Result<()> {
    let mut session = session()?;
    let mut digests = Vec::new();
    for _ in 0..8 {
        digests.push(session.run()?.digest);
    }
    let generation = session.generation();
    for target in [3, 6, 2] {
        let reserved = session.reserve_bgm_attachment()?;
        assert_eq!(reserved, session.reserve_bgm_attachment()?);
        let report = session.seek(Tick(target), |_| false)?;
        assert_eq!(session.bgm_attachment(), reserved);
        assert_eq!(session.generation(), generation);
        assert_eq!(report.digest, digests[target as usize - 1]);
    }
    Ok(())
}

#[test]
fn continuation_after_the_recorded_tip_admits_new_clock_credits() -> io::Result<()> {
    let mut session = session()?;
    for _ in 0..4 {
        session.run()?;
    }
    session.seek(Tick(3), |_| false)?;
    assert_eq!(serial(&session.run()?), 4);
    assert_eq!(serial(&session.run()?), 5);
    session.seek(Tick(7), |_| false)?;
    assert_eq!(serial(&session.run()?), 8);
    Ok(())
}

#[test]
fn cancelled_seek_restores_the_complete_later_held_cut_and_journal() -> io::Result<()> {
    let mut session = session()?;
    for _ in 0..8 {
        session.run()?;
    }
    let port = session.bgm_service_port().unwrap();
    port.held_credit(8)?;
    port.held_credit(8)?;
    let saved = session.export_replay_transcript_checked()?;
    let old_attachment = session.bgm_attachment();
    let error = session.seek(Tick(6), |tick| tick >= 2).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted, "{error}");
    assert_eq!(session.tick(), Tick(8));
    assert!(session.bgm_attachment() > old_attachment + 1);
    let restored = session.export_replay_transcript_checked()?;
    assert_eq!(restored.target_digest, saved.target_digest);
    assert_eq!(restored.bgm_credits, saved.bgm_credits);
    session.resume_bgm_after_export()?;
    assert_eq!(serial(&session.run()?), 11);
    Ok(())
}

#[test]
fn cancellation_at_the_final_boundary_restores_history_and_the_later_held_cut() -> io::Result<()> {
    for (target, cancel_on_poll) in [(0, 1), (0, 2), (1, 1), (6, 1)] {
        let mut session = session()?;
        for _ in 0..8 {
            session.run()?;
        }
        let port = session.bgm_service_port().unwrap();
        port.held_credit(8)?;
        port.held_credit(8)?;
        let saved = session.export_replay_transcript_checked()?;
        let ticks = session.history().ticks().collect::<Vec<_>>();
        let picture = session.history().peek(Tick(8)).cloned();
        let mut target_polls = 0;
        let error = session
            .seek(Tick(target), |tick| {
                if tick != target {
                    return false;
                }
                target_polls += 1;
                target_polls == cancel_on_poll
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(session.tick(), Tick(8));
        assert_eq!(session.history().ticks().collect::<Vec<_>>(), ticks);
        assert_eq!(session.history().peek(Tick(8)), picture.as_ref());
        let restored = session.export_replay_transcript_checked()?;
        assert_eq!(restored.target_digest, saved.target_digest);
        assert_eq!(restored.bgm_credits, saved.bgm_credits);
        session.resume_bgm_after_export()?;
        assert_eq!(serial(&session.run()?), 11);
    }
    Ok(())
}

#[test]
fn new_input_after_seek_forks_before_old_held_credits_are_replayed() -> io::Result<()> {
    let mut session = session()?;
    for _ in 0..3 {
        session.run()?;
    }
    let port = session.bgm_service_port().unwrap();
    port.held_credit(3)?;
    port.held_credit(3)?;
    assert_eq!(serial(&session.run()?), 6);
    session.seek(Tick(3), |_| false)?;
    session.set_pad_state(lycoris_engine::pad::Ps2PadState::default());
    assert_eq!(serial(&session.run()?), 4);
    assert_eq!(serial(&session.run()?), 5);
    Ok(())
}

#[test]
fn cold_transcript_reconstructs_held_credits_at_the_saved_target() -> io::Result<()> {
    let mut warm = session()?;
    for _ in 0..3 {
        warm.run()?;
    }
    let port = warm.bgm_service_port().unwrap();
    port.held_credit(3)?;
    port.held_credit(3)?;
    let transcript = warm.export_replay_transcript_checked()?;
    let expected = transcript.target_digest.clone();
    let mut cold = session()?;
    cold.install_replay_transcript(transcript)?;
    cold.replay_transcript_step()?;
    cold.replay_transcript_step()?;
    assert_eq!(cold.replay_transcript_step()?.digest, expected);
    assert_eq!(cold.bgm_service_port().unwrap().cut()?.accepted_credit, 5);
    assert_eq!(serial(&cold.run()?), 6);
    Ok(())
}

#[test]
fn tick_zero_held_save_keeps_origin_and_reconstructs_on_the_armed_attachment() -> io::Result<()> {
    let mut warm = session()?;
    let port = warm.bgm_service_port().unwrap();
    port.held_credit(0)?;
    port.held_credit(0)?;
    let transcript = warm.export_replay_transcript_checked()?;
    let expected = transcript.target_digest.clone();
    assert_eq!(warm.bgm_attachment(), 1);
    assert_eq!(port.cut()?.accepted_credit, 2);
    let mut cold = session()?;
    let rows = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = rows.clone();
    cold.set_bgm_reconstruction_sink(Some(Arc::new(move |batch| {
        observed
            .lock()
            .unwrap()
            .push((batch.session_generation, batch.service_serial));
        Ok(())
    })));
    cold.install_replay_transcript(transcript)?;
    assert_eq!(*rows.lock().unwrap(), vec![(1, 1), (1, 2)]);
    assert_eq!(
        cold.export_replay_transcript_checked()?.target_digest,
        expected
    );
    assert_eq!(cold.bgm_attachment(), 1);
    warm.resume_bgm_after_export()?;
    cold.resume_bgm_after_export()?;
    let next = warm.run()?;
    assert_eq!(serial(&next), 3);
    assert_eq!(cold.run()?.digest, next.digest);
    cold.set_bgm_reconstruction_sink(None);
    cold.reserve_bgm_attachment()?;
    cold.seek(Tick(0), |_| false)?;
    assert_eq!(cold.bgm_service_port().unwrap().cut()?.accepted_credit, 0);
    assert_eq!(cold.run()?.digest, next.digest);
    Ok(())
}
