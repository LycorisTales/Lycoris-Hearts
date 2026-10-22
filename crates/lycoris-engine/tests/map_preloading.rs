//! Host readiness is an explicit replay input, not a worker scheduling guess.
use crate::common::{self, command, evd};
use lycoris_core::Tick;
use lycoris_engine::{
    session::PlaybackSession,
    world::{EventAssets, MapPreparation, MapResource},
};
use std::{
    collections::BTreeSet,
    io,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Transport {
    tick: u64,
    warm: bool,
    cold: bool,
    ready: BTreeSet<u64>,
    forced: Vec<MapResource>,
    resets: usize,
    fail_once: Option<u32>,
}
struct Assets(Arc<Mutex<Transport>>);
impl EventAssets for Assets {
    // The controllable transport below delivers a complete empty map.
    common::background::empty_controller_fixture!();
    fn owns_map_readiness(&self) -> bool {
        true
    }
    fn poll_map_preparation(
        &mut self,
        resource: MapResource,
        wait: bool,
    ) -> io::Result<MapPreparation> {
        let mut t = self.0.lock().unwrap();
        if t.fail_once == Some(resource.map) {
            t.fail_once = None;
            return Err(io::Error::other("transient fixture IO failure"));
        }
        let deadline = if resource.map == 507 { 5 } else { 9 };
        if t.warm || (!t.cold && t.tick >= deadline) {
            t.ready.insert(resource.serial);
        }
        if wait && !t.ready.contains(&resource.serial) {
            t.forced.push(resource);
            // Controllable fixture transport supplies its complete empty map
            // here. Production waits for a validated PreparedMapBundle.
            t.ready.insert(resource.serial);
        }
        Ok(if t.ready.contains(&resource.serial) {
            MapPreparation::Ready
        } else {
            MapPreparation::Pending
        })
    }
    fn reset_map_preparation(&mut self) {
        let mut t = self.0.lock().unwrap();
        t.ready.clear();
        t.resets += 1;
    }
}
fn payload(strict_failure: bool) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 1, &[504]));
    words.extend(command(0x40, 2, &[507]));
    for _ in 0..6 {
        words.extend(command(0x0f, 0, &[]));
    }
    if strict_failure {
        words.extend(command(0x14, 0, &[0x310, 7, 1]));
    }
    for _ in 0..300 {
        words.extend(command(0x0f, 0, &[]));
    }
    evd(&words)
}
fn session(transport: Arc<Mutex<Transport>>, strict_failure: bool) -> io::Result<PlaybackSession> {
    PlaybackSession::start(
        common::prepared_usa(payload(strict_failure)),
        Box::new(Assets(transport)),
        common::session_options(),
    )
}

#[test]
fn readiness_pending_reversed_completion_warm_cold_and_seek_share_the_recorded_runs()
-> io::Result<()> {
    let control = Arc::new(Mutex::new(Transport::default()));
    let mut original = session(control.clone(), false)?;
    let mut digests = Vec::new();
    for tick in 1..=150 {
        control.lock().unwrap().tick = tick;
        let outcome = original.run()?;
        digests.push(outcome.digest);
        if tick == 4 {
            assert_ne!(original.world().map.slots.slots()[1].status & 3, 0);
            assert_ne!(original.world().map.slots.slots()[2].status & 3, 0);
        }
    }
    let transcript = original.export_replay_transcript();
    assert_eq!(
        transcript
            .map_readiness
            .iter()
            .map(|r| (r.tick, r.map))
            .collect::<Vec<_>>(),
        [(5, 507), (9, 504)]
    );
    for warm in [true, false] {
        let transport = Arc::new(Mutex::new(Transport {
            warm,
            cold: !warm,
            ..Default::default()
        }));
        let mut replay = session(transport.clone(), false)?;
        replay.install_replay_transcript(transcript.clone())?;
        for expected in &digests {
            assert_eq!(&replay.replay_transcript_step()?.digest, expected);
        }
        assert_eq!(
            transport.lock().unwrap().forced.len(),
            if warm { 0 } else { 2 }
        );
    }
    control.lock().unwrap().cold = true;
    assert_eq!(original.seek(Tick(130), |_| false)?.digest, digests[129]);
    assert_eq!(original.seek(Tick(4), |_| false)?.digest, digests[3]);
    for expected in &digests[4..12] {
        assert_eq!(&original.run()?.digest, expected);
    }
    assert!(control.lock().unwrap().resets >= 2);
    Ok(())
}

#[test]
fn strict_failure_rolls_back_readiness_admitted_before_the_failed_run() -> io::Result<()> {
    let transport = Arc::new(Mutex::new(Transport::default()));
    let mut session = session(transport.clone(), true)?;
    for tick in 1..=8 {
        transport.lock().unwrap().tick = tick;
        session.run()?;
    }
    let before = session.export_replay_transcript();
    transport.lock().unwrap().tick = 9;
    assert_eq!(
        session.run().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(session.tick(), Tick(8));
    assert_eq!(
        session.export_replay_transcript().map_readiness,
        before.map_readiness
    );
    assert_ne!(session.world().map.slots.slots()[1].status & 3, 0);
    Ok(())
}

#[test]
fn seek_past_recorded_tip_admits_new_loads_without_requiring_new_pad_input() -> io::Result<()> {
    let mut words = vec![0, 0];
    for _ in 0..15 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x40, 1, &[504]));
    for _ in 0..50 {
        words.extend(command(0x0f, 0, &[]));
    }
    let transport = Arc::new(Mutex::new(Transport {
        warm: true,
        ..Default::default()
    }));
    let mut session = PlaybackSession::start(
        common::prepared_usa(evd(&words)),
        Box::new(Assets(transport)),
        common::session_options(),
    )?;
    session.advance(10)?;
    let before = session.export_replay_transcript();
    assert_eq!(
        session
            .seek(Tick(40), |tick| tick >= 23)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(
        session.export_replay_transcript(),
        before,
        "cancelled future seek rolls back the readiness journal and its horizon"
    );
    session.seek(Tick(3), |_| false)?;
    session.advance(25)?;
    assert_eq!(session.world().map.slots.slots()[1].status & 3, 0);
    assert_eq!(
        session
            .export_replay_transcript()
            .map_readiness
            .iter()
            .map(|r| (r.tick, r.map))
            .collect::<Vec<_>>(),
        [(17, 504)]
    );
    let expected = session.last_digest().to_owned();
    session.seek(Tick(3), |_| false)?;
    session.advance(25)?;
    assert_eq!(session.last_digest(), expected);
    Ok(())
}

#[test]
fn preparation_io_failure_then_retry_preserves_every_replay_admission() -> io::Result<()> {
    let transport = Arc::new(Mutex::new(Transport::default()));
    let mut original = session(transport.clone(), false)?;
    original.advance(3)?;
    let before = original.export_replay_transcript();
    {
        let mut t = transport.lock().unwrap();
        t.warm = true;
        t.fail_once = Some(507);
    }
    assert_eq!(original.run().unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(original.export_replay_transcript(), before);
    assert!(original.world().map.ready_maps.is_empty());
    original.advance(5)?;
    let transcript = original.export_replay_transcript();
    assert_eq!(
        transcript
            .map_readiness
            .iter()
            .map(|r| (r.tick, r.map))
            .collect::<Vec<_>>(),
        [(4, 504), (4, 507)]
    );
    let mut replay = session(
        Arc::new(Mutex::new(Transport {
            cold: true,
            ..Default::default()
        })),
        false,
    )?;
    replay.install_replay_transcript(transcript)?;
    for _ in 0..8 {
        replay.replay_transcript_step()?;
    }
    assert_eq!(replay.last_digest(), original.last_digest());
    Ok(())
}

#[test]
fn deferred_live_digests_resolve_to_the_eager_digest_and_replay() -> io::Result<()> {
    let eager_control = Arc::new(Mutex::new(Transport::default()));
    let deferred_control = Arc::new(Mutex::new(Transport::default()));
    let mut eager = session(eager_control.clone(), false)?;
    let mut deferred = session(deferred_control.clone(), false)?;
    deferred.defer_unread_live_digests(true);
    let mut skipped = 0;
    for tick in 1..=150 {
        eager_control.lock().unwrap().tick = tick;
        deferred_control.lock().unwrap().tick = tick;
        let expected = eager.run()?.digest;
        let outcome = deferred.run()?;
        if outcome.digest.is_empty() {
            skipped += 1;
        } else {
            // Checkpoint ticks always compute their digest.
            assert_eq!(outcome.digest, expected);
        }
        if tick % 7 == 0 {
            // A save reads a still-deferred digest through its transcript.
            assert_eq!(
                deferred.export_replay_transcript().target_digest,
                eager.export_replay_transcript().target_digest
            );
        }
        assert_eq!(deferred.resolved_digest(), expected);
    }
    assert!(skipped > 100, "only {skipped} live digests were deferred");
    let transcript = deferred.export_replay_transcript();
    let mut replay = session(
        Arc::new(Mutex::new(Transport {
            cold: true,
            ..Default::default()
        })),
        false,
    )?;
    replay.install_replay_transcript(transcript.clone())?;
    while replay.tick().0 < transcript.target_tick {
        replay.replay_transcript_step()?;
    }
    assert_eq!(replay.last_digest(), transcript.target_digest);
    Ok(())
}
