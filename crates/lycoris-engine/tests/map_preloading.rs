//! Host readiness is an explicit replay input, not a worker scheduling guess.
use crate::common::{self, command, evd};
use lycoris_core::Tick;
use lycoris_engine::{
    session::{PlaybackSession, ReplayTranscript},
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

fn readiness(transcript: &ReplayTranscript) -> Vec<(u64, u32)> {
    transcript
        .map_readiness
        .iter()
        .map(|r| (r.tick, r.map))
        .collect()
}

#[test]
fn readiness_pending_reversed_completion_warm_cold_and_rewound_share_the_recorded_runs()
-> io::Result<()> {
    let control = Arc::new(Mutex::new(Transport::default()));
    let mut original = session(control.clone(), false)?;
    original.record_inputs(true);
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
    let transcript = common::recorded(&mut original)?;
    assert_eq!(readiness(&transcript), [(5, 507), (9, 504)]);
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
    // A host rewinds by replaying the recording on a fresh session; live play
    // then continues with the provider's own readiness.
    let cold = Arc::new(Mutex::new(Transport {
        cold: true,
        ..Default::default()
    }));
    let (_, digest) = common::replay_to(session(cold.clone(), false)?, &transcript, 130)?;
    assert_eq!(digest, digests[129]);
    assert_eq!(cold.lock().unwrap().forced.len(), 2);
    let live = Arc::new(Mutex::new(Transport::default()));
    let (mut rewound, digest) = common::replay_to(session(live.clone(), false)?, &transcript, 4)?;
    assert_eq!(digest, digests[3]);
    for (tick, expected) in (5..=12).zip(&digests[4..12]) {
        live.lock().unwrap().tick = tick;
        assert_eq!(&rewound.run()?.digest, expected);
    }
    assert!(live.lock().unwrap().resets >= 1);
    Ok(())
}

#[test]
fn strict_failure_rolls_back_readiness_admitted_before_the_failed_run() -> io::Result<()> {
    let transport = Arc::new(Mutex::new(Transport::default()));
    let mut session = session(transport.clone(), true)?;
    session.record_inputs(true);
    for tick in 1..=8 {
        transport.lock().unwrap().tick = tick;
        session.run()?;
    }
    transport.lock().unwrap().tick = 9;
    assert_eq!(
        session.run().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(session.tick(), Tick(8));
    assert_eq!(readiness(&common::recorded(&mut session)?), [(5, 507)]);
    assert_ne!(session.world().map.slots.slots()[1].status & 3, 0);
    Ok(())
}

#[test]
fn a_rewound_session_admits_new_loads_live() -> io::Result<()> {
    let mut words = vec![0, 0];
    for _ in 0..15 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x40, 1, &[504]));
    for _ in 0..50 {
        words.extend(command(0x0f, 0, &[]));
    }
    let start = || {
        PlaybackSession::start(
            common::prepared_usa(evd(&words)),
            Box::new(Assets(Arc::new(Mutex::new(Transport {
                warm: true,
                ..Default::default()
            })))),
            common::session_options(),
        )
    };
    let mut original = start()?;
    original.record_inputs(true);
    original.advance(10)?;
    let transcript = common::recorded(&mut original)?;
    assert!(transcript.map_readiness.is_empty());
    let (mut rewound, _) = common::replay_to(start()?, &transcript, 3)?;
    rewound.record_inputs(true);
    rewound.advance(25)?;
    assert_eq!(rewound.world().map.slots.slots()[1].status & 3, 0);
    let branch = common::recorded(&mut rewound)?;
    assert_eq!(branch.base_tick, 3);
    assert_eq!(readiness(&branch), [(17, 504)]);
    let expected = rewound.last_digest().to_owned();
    let (mut again, _) = common::replay_to(start()?, &transcript, 3)?;
    again.advance(25)?;
    assert_eq!(again.last_digest(), expected);
    Ok(())
}

#[test]
fn preparation_io_failure_then_retry_preserves_every_replay_admission() -> io::Result<()> {
    let transport = Arc::new(Mutex::new(Transport::default()));
    let mut original = session(transport.clone(), false)?;
    original.record_inputs(true);
    original.advance(3)?;
    let mut transcript = common::recorded(&mut original)?;
    {
        let mut t = transport.lock().unwrap();
        t.warm = true;
        t.fail_once = Some(507);
    }
    assert_eq!(original.run().unwrap_err().kind(), io::ErrorKind::Other);
    let failed = common::recorded(&mut original)?;
    assert_eq!((failed.base_tick, failed.target_tick), (3, 3));
    assert!(failed.map_readiness.is_empty() && failed.boundaries.is_empty());
    assert!(original.world().map.ready_maps.is_empty());
    transcript.append(failed)?;
    original.advance(5)?;
    let retried = common::recorded(&mut original)?;
    assert_eq!(readiness(&retried), [(4, 504), (4, 507)]);
    transcript.append(retried)?;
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
    eager.record_inputs(true);
    deferred.record_inputs(true);
    deferred.defer_unread_live_digests(true);
    let mut skipped = 0;
    let mut transcript: Option<ReplayTranscript> = None;
    for tick in 1..=150 {
        eager_control.lock().unwrap().tick = tick;
        deferred_control.lock().unwrap().tick = tick;
        let expected = eager.run()?.digest;
        let outcome = deferred.run()?;
        if outcome.digest.is_empty() {
            skipped += 1;
        } else {
            assert_eq!(outcome.digest, expected);
        }
        if tick % 7 == 0 {
            // A take reads a still-deferred digest.
            let segment = common::recorded(&mut deferred)?;
            assert_eq!(
                segment.target_digest,
                common::recorded(&mut eager)?.target_digest
            );
            match transcript.as_mut() {
                Some(joined) => joined.append(segment)?,
                None => transcript = Some(segment),
            }
        }
        assert_eq!(deferred.resolved_digest(), expected);
    }
    assert!(skipped > 100, "only {skipped} live digests were deferred");
    let mut transcript = transcript.ok_or_else(|| io::Error::other("nothing was taken"))?;
    transcript.append(common::recorded(&mut deferred)?)?;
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
