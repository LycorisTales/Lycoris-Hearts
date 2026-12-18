use super::*;

#[test]
fn retained_title_reconnects_without_a_run_and_keeps_the_playback_generation() -> io::Result<()> {
    use crate::bgm_bridge::{NativeBgm, RetainedTitleSound};
    use lycoris_audio::playback_service::SimulatedSink;
    use lycoris_engine::bgm_control::QualifiedBgmInit;
    use lycoris_engine::bgm_service::{BgmBarrierKind, BgmService, BgmServicePort};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    let port = Arc::new(BgmService::new(QualifiedBgmInit::usa_small_ring(false))?);
    port.resume(port.cut()?)?;
    assert!(port.rebind_delivery(1)?.is_some());
    port.freeze(BgmBarrierKind::Hold)?;
    let (sender, source, link) = session_publication_channel(1);
    let service = AudioPlaybackService::start(
        ServiceConfig::default(),
        source,
        SimulatedSink::try_new(48000, 48000, 8192)?,
    )?;
    let audio = AudioControl {
        link,
        clock: service.clock(),
        control: service.control(),
        tick_origin: 0,
    };
    let native = NativeBgm::attach(port.clone(), Some(sender), Some(audio.clone()))?;
    let bridge = native.bridge.clone();
    let owner = RetainedTitleSound::new(native, 0)?;
    owner.set_driver_activity(crate::bgm_bridge::DriverActivity::Stopped)?;
    wait_service_control(
        audio.detach_bgm_delivery(1, bridge.consumer_cut()?)?,
        "test title detach",
    )?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while port.status()?.session_generation != 2 || audio.bgm_delivery_overrun().is_some() {
        assert!(Instant::now() < deadline, "title driver did not reattach");
        std::thread::sleep(Duration::from_millis(2));
    }
    owner.publish(
        &lycoris_engine::world::audio::AudioPublication {
            sync: 1.0,
            ..Default::default()
        },
        Vec::new(),
        Vec::new(),
        None,
    )?;
    while audio.link.stats().consumed == 0 {
        assert!(
            Instant::now() < deadline,
            "title publication was not consumed"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(audio.link.generation(), 1);
    owner.stop()?;
    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.final_bgm_consumer.unwrap().attachment, 2);
    Ok(())
}

/// A controllable endpoint for lifecycle and queued-generation behavior;
/// no physical callback timing or endpoint latency is inferred from it.
#[derive(Default)]
struct EndpointProbe {
    generation: u64,
    origin: u64,
    cursor: u64,
    queued: Vec<StereoFrame>,
    submitted_generations: Vec<u64>,
    starts: usize,
    pauses: usize,
    resets: Vec<u64>,
    recover_to: u64,
    fail_reset: bool,
    fail_start: bool,
}

impl EndpointProbe {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            ..Self::default()
        }
    }
}

impl BlockSink for EndpointProbe {
    fn generation(&self) -> u64 {
        self.generation
    }
    fn cursor(&self) -> u64 {
        self.cursor
    }
    fn consumed_timeline_sample(&self) -> u64 {
        self.origin
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if generation != self.generation {
            return Err(io::Error::other("probe received stale generation"));
        }
        self.submitted_generations.push(generation);
        self.queued.extend_from_slice(block);
        self.cursor += block.len() as u64;
        Ok(SinkSubmit {
            timeline_frames: block.len(),
            device_frames: block.len(),
            clipped: 0,
        })
    }
    fn start(&mut self) -> io::Result<()> {
        if self.fail_start {
            return Err(io::Error::other("probe start failure"));
        }
        self.starts += 1;
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        self.pauses += 1;
        Ok(())
    }
    fn poll_loss(&mut self) -> Option<lycoris_audio::recovery::LossCause> {
        None
    }
    fn recover(&mut self, _: lycoris_audio::recovery::LossCause) -> io::Result<SinkGap> {
        self.reprime_at(self.recover_to)
    }
    fn reprime_at(&mut self, sample: u64) -> io::Result<SinkGap> {
        if self.fail_reset {
            return Err(io::Error::other("probe reset failure"));
        }
        let previous = self.generation;
        let discarded = self.queued.len() as u64;
        self.generation += 1;
        self.origin = sample;
        self.cursor = sample;
        self.queued.clear();
        self.resets.push(sample);
        Ok(SinkGap {
            generation_before: previous,
            generation_after: self.generation,
            timeline_sample_resumed_at: sample,
            device_frames_discarded: discarded,
            ..SinkGap::default()
        })
    }
    fn totals(&self) -> SinkTotals {
        SinkTotals::default()
    }
    fn device_rate(&self) -> u32 {
        48_000
    }
    fn playback_delay_micros(&self) -> u64 {
        0
    }
    fn describe(&self) -> String {
        "probe at 48000 Hz".to_owned()
    }
}

#[test]
fn committed_run_gets_its_predecessor_ack_without_waiting_for_device_playback() -> io::Result<()> {
    use crate::bgm_bridge::NativeBgm;
    use lycoris_audio::native_sound::NativeSoundDriver;
    use lycoris_engine::bgm_control::QualifiedBgmInit;
    use lycoris_engine::bgm_service::{BgmService, BgmServicePort};
    use lycoris_engine::native_sound::{NativeSoundProfile, RoomParameters};
    use std::{sync::Arc, time::Duration};

    let profile = NativeSoundProfile {
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    };
    let port = Arc::new(BgmService::new_with_sound(
        QualifiedBgmInit::usa_small_ring(false),
        Arc::new(NativeSoundDriver::new(profile, [false; RECORDING_LANES])?),
    )?);
    port.resume(port.cut()?)?;
    assert!(port.rebind_delivery(1)?.is_some());
    let (sender, source, link) = session_publication_channel(1);
    let service =
        AudioPlaybackService::start(ServiceConfig::default(), source, EndpointProbe::new(1))?;
    let audio = AudioControl {
        link,
        clock: service.clock(),
        control: service.control(),
        tick_origin: 0,
    };
    let native = NativeBgm::attach(port.clone(), Some(sender.clone()), Some(audio.clone()))?;
    // Keep the driver's wall clock off. Issue the exact credits ourselves,
    // and let the real bridge handle asynchronous delivery and ACKs.
    let publish = || -> io::Result<()> {
        let preparation = native.preparation_hold(false);
        let mut run = lycoris_engine::world::audio::AudioPublication {
            sync: 1.0,
            ..Default::default()
        };
        let committed = lycoris_engine::session::PlaybackSession::commit_retained_title_sound(
            port.as_ref(),
            &mut run,
            Vec::new(),
            Vec::new(),
            0,
        )?;
        drop(preparation);
        native.flush_prior(committed.batch.service_serial)?;
        sender.publish(&run)?;
        port.resume(committed.frozen.cut)?;
        native.finish_publication();
        Ok(())
    };
    for _ in 0..6 {
        publish()?;
    }
    let rendered = |tick| -> io::Result<()> {
        audio
            .control
            .effects_complete_after(tick)?
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)
    };
    rendered(6)?;
    // The device is pinned with six complete blocks. The picture waiter
    // must not generate a seventh while the next ordinary Run is blocked.
    assert!(audio.has_presentation_reserve());
    native.set_activity(crate::bgm_bridge::DriverActivity::WaitingForPicture);
    std::thread::sleep(Duration::from_millis(60));
    native.set_activity(crate::bgm_bridge::DriverActivity::Stopped);
    assert_eq!(port.status()?.cut.service_serial, 6);
    let _hold = audio.host_work();
    // No SAC source here: each credit occupies one of eight slots. Fill the
    // consumer first, then make the ninth ACK a prerequisite for tick 7.
    for _ in 0..8 {
        assert!(port.held_credit(6)?.is_some());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while port.status()?.last_acknowledged_service_serial < 14 {
        assert!(
            std::time::Instant::now() < deadline,
            "initial credits not retained"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(port.held_credit(6)?.is_some());
    publish()?;
    rendered(7)?;
    assert_eq!(port.status()?.last_acknowledged_service_serial, 15);
    assert_eq!(audio.host_audio_progress().frames, 800);
    assert_eq!(audio.link.stats().consumed, 7);
    assert!(audio.bgm_delivery_overrun().is_none());
    service.stop()?;
    service.join()?;
    Ok(())
}

#[test]
fn dual_lane_resume_restarts_both_streams_without_retiming_pcm() -> io::Result<()> {
    let mut sink = TrackSink::new(
        EndpointProbe::new(10),
        [Some(EndpointProbe::new(30)), None, None],
    );
    let pcm = [[1, -1], [2, -2]];
    sink.submit(10, &pcm)?;
    sink.submit_secondary(0, 10, &pcm)?;
    sink.start()?;
    sink.pause()?;
    sink.start()?;
    let secondary = sink.followers[0]
        .as_ref()
        .map(|follower| &follower.session)
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!((sink.primary.starts, secondary.starts), (2, 2));
    assert_eq!((sink.primary.pauses, secondary.pauses), (1, 1));
    assert_eq!(sink.primary.queued, pcm);
    assert_eq!(secondary.queued, pcm);
    assert_eq!((sink.primary.cursor, secondary.cursor), (2, 2));
    assert_eq!(secondary.submitted_generations, vec![30]);
    Ok(())
}

#[test]
fn dual_lane_seek_discards_both_queues_and_recovery_uses_one_resume_point() -> io::Result<()> {
    let mut sink = TrackSink::new(
        EndpointProbe::new(10),
        [Some(EndpointProbe::new(30)), None, None],
    );
    sink.submit(10, &[[1, 1]; 4])?;
    sink.submit_secondary(0, 10, &[[2, 2]; 4])?;
    sink.start()?;
    let gap = sink.reprime_at(800)?;
    assert_eq!(gap.timeline_sample_resumed_at, 800);
    assert!(!sink.followers[0].as_ref().unwrap().started);
    sink.submit(sink.generation(), &[[3, 3]; 2])?;
    sink.submit_secondary(0, sink.generation(), &[[4, 4]; 2])?;
    sink.start()?;
    let secondary = sink.followers[0]
        .as_ref()
        .map(|follower| &follower.session)
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(sink.primary.queued, [[3, 3]; 2]);
    assert_eq!(secondary.queued, [[4, 4]; 2]);
    assert_eq!((sink.primary.origin, secondary.origin), (800, 800));
    assert_eq!(secondary.submitted_generations, [30, 31]);
    assert_eq!(secondary.starts, 2);

    sink.primary.recover_to = 2_400;
    let gap = sink.recover(lycoris_audio::recovery::LossCause::Simulated)?;
    let secondary = sink.followers[0]
        .as_ref()
        .map(|follower| &follower.session)
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(gap.timeline_sample_resumed_at, 2_400);
    assert_eq!(secondary.resets, [800, 2_400]);
    assert_eq!(secondary.cursor, sink.primary.cursor);
    assert!(secondary.queued.is_empty());
    assert!(!sink.followers[0].as_ref().unwrap().started);
    Ok(())
}

#[test]
fn failed_secondary_reset_cannot_receive_new_time_pcm_or_stop_primary() -> io::Result<()> {
    let mut secondary = EndpointProbe::new(30);
    secondary.fail_reset = true;
    let mut sink = TrackSink::new(EndpointProbe::new(10), [Some(secondary), None, None]);
    sink.submit_secondary(0, 10, &[[1, 1]; 2])?;
    sink.start()?;
    sink.reprime_at(800)?;
    sink.submit(sink.generation(), &[[3, 3]; 2])?;
    sink.submit_secondary(0, sink.generation(), &[[4, 4]; 2])?;
    sink.start()?;
    let secondary = sink.followers[0]
        .as_ref()
        .map(|follower| &follower.session)
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(
        secondary.queued,
        [[1, 1]; 2],
        "new time never joins the old queue"
    );
    assert_eq!(secondary.starts, 1, "failed old transport stays paused");
    assert_eq!(sink.primary.queued, [[3, 3]; 2]);
    assert_eq!(sink.followers[0].as_ref().unwrap().dropped_frames, 2);
    assert_eq!(sink.followers[0].as_ref().unwrap().errors, 1);
    assert!(sink.describe().contains("probe reset failure"));
    Ok(())
}

#[test]
fn primary_start_failure_does_not_leave_secondary_playing_alone() {
    let mut primary = EndpointProbe::new(10);
    primary.fail_start = true;
    let mut sink = TrackSink::new(primary, [Some(EndpointProbe::new(30)), None, None]);
    assert!(sink.start().is_err());
    let Some(secondary) = sink.followers[0].as_ref().map(|follower| &follower.session) else {
        panic!("secondary absent")
    };
    assert_eq!((secondary.starts, secondary.pauses), (1, 1));
    assert!(!sink.followers[0].as_ref().unwrap().started);
}

#[test]
fn audio_off_is_a_named_refusal_not_a_silent_one() {
    let lane = AudioLane::attach_to_output(&AudioOptions::off(), 1, MediaOutputClient::detached());
    assert!(!lane.attached());
    let status = lane.status();
    assert_eq!(status.notes.len(), 1);
    assert!(status.notes[0].contains("--play-audio off"));
}

/// A snapshot load re-primes the lane's cold service at the restored tick
/// with no history. The restored session's next publication (its own
/// generation on the record) is stamped with the new one and accepted. The
/// lane has no sound service, so it names no music.
#[test]
fn a_snapshot_restore_accepts_the_next_publication() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(1);
    let service = AudioPlaybackService::start(
        ServiceConfig {
            block_frames: BLOCK_FRAMES,
            ..ServiceConfig::default()
        },
        source,
        EndpointProbe::new(1),
    )?;
    let mut lane = AudioLane::from_test_service(service, sender, link);
    let seek = lane
        .control_handle()
        .ok_or_else(|| io::Error::other("seeker absent"))?;
    let generation = seek.restore_snapshot(90_000, None)?;
    assert_eq!(generation, 2);
    let counters = lane.counters();
    assert_eq!(counters.state, "paused");
    assert_eq!(counters.diagnostics.snapshot_restores, 1);

    let mut publication = lycoris_engine::world::audio::AudioPublication {
        tick: 90_001,
        generation: 1,
        sync: 1.0,
        ..Default::default()
    };
    let sender = lane
        .sender()
        .ok_or_else(|| io::Error::other("sender absent"))?;
    sender.publish(&publication)?;
    assert_eq!(lane.published_bgm_bank()?, None);
    publication.tick = 90_002;
    sender.publish(&publication)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while lane.status().publication.consumed < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "restored publications were not consumed"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let publication_stats = lane.status().publication;
    assert_eq!(
        (
            publication_stats.published,
            publication_stats.requests_published,
            publication_stats.flushed_stale,
            publication_stats.generation,
        ),
        (2, 0, 0, 2)
    );
    drop(sender);
    lane.finish();
    let report = lane
        .test_service_report()
        .ok_or_else(|| io::Error::other("service report absent"))?;
    assert_eq!(report.final_generation, 2);
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.diagnostics.blocks_replayed_silently, 0);
    Ok(())
}

#[test]
fn pictures_wait_for_at_most_fifty_milliseconds_of_output_latency() {
    // A wired delay is followed exactly.
    assert_eq!(selectable_sample(48_000, 49_440, 30_000, 48_000), 48_000);
    // A 200 ms Bluetooth delay is followed for 50 ms; 150 ms moves forward.
    assert_eq!(selectable_sample(48_000, 57_600, 200_000, 48_000), 55_200);
    // Never past what the device has consumed.
    assert_eq!(selectable_sample(48_000, 50_000, 200_000, 48_000), 50_000);
}
