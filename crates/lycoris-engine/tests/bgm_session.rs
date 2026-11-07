//! Session transaction regressions using an idle, explicitly qualified owner.
//! Source decoding and readiness have separate actual-asset fixtures.
use crate::common;
use lycoris_core::GameBuild;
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
fn replays_to_earlier_targets_reproduce_the_music_digest() -> io::Result<()> {
    let mut session = session()?;
    session.record_inputs(true);
    let mut digests = Vec::new();
    for _ in 0..8 {
        digests.push(session.run()?.digest);
    }
    let transcript = common::recorded(&mut session)?;
    for target in [3, 6, 2] {
        let (replayed, digest) = common::replay_to(self::session()?, &transcript, target)?;
        assert_eq!(digest, digests[target as usize - 1]);
        assert_eq!(replayed.generation(), session.generation());
    }
    Ok(())
}

#[test]
fn a_rewind_leaves_out_held_credits_after_its_target_run() -> io::Result<()> {
    let mut session = session()?;
    session.record_inputs(true);
    for _ in 0..3 {
        session.run()?;
    }
    let port = session.bgm_service_port().unwrap();
    port.held_credit(3)?;
    port.held_credit(3)?;
    assert_eq!(serial(&session.run()?), 6);
    let transcript = common::recorded(&mut session)?;
    let (mut rewound, _) = common::replay_to(self::session()?, &transcript, 3)?;
    rewound.set_pad_state(lycoris_engine::pad::Ps2PadState::default());
    assert_eq!(serial(&rewound.run()?), 4);
    assert_eq!(serial(&rewound.run()?), 5);
    Ok(())
}

#[test]
fn cold_transcript_reconstructs_held_credits_at_the_saved_target() -> io::Result<()> {
    let mut warm = session()?;
    warm.record_inputs(true);
    for _ in 0..3 {
        warm.run()?;
    }
    let port = warm.bgm_service_port().unwrap();
    port.held_credit(3)?;
    port.held_credit(3)?;
    let transcript = common::recorded(&mut warm)?;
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
fn tick_zero_held_recording_keeps_origin_and_reconstructs_on_the_armed_attachment() -> io::Result<()>
{
    let mut warm = session()?;
    warm.record_inputs(true);
    let port = warm.bgm_service_port().unwrap();
    port.held_credit(0)?;
    port.held_credit(0)?;
    let transcript = warm.take_recorded_inputs()?;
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
    cold.record_inputs(true);
    assert_eq!(cold.take_recorded_inputs()?.target_digest, expected);
    assert_eq!(cold.bgm_attachment(), 1);
    warm.resume_bgm_after_export()?;
    cold.resume_bgm_after_export()?;
    cold.set_bgm_reconstruction_sink(None);
    let next = warm.run()?;
    assert_eq!(serial(&next), 3);
    assert_eq!(cold.run()?.digest, next.digest);
    Ok(())
}
