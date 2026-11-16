use super::*;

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
    let request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        speaker_angles: None,
        // The recording tracks are off in these fixtures.
        recording: None,
        primary_voice_source: None,
        primary_voice_plan: Default::default(),
        dual_voice_wait: false,
        game_path: PathBuf::from("."),
        file: 757,
        script: 2,
        mode: 1,
        seed: 0,
        fast_seed: Some(0),
        current_character: crate::playback::DEFAULT_CURRENT_CHARACTER,
        widescreen: false,
        world_clock_start_ticks: crate::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: Some(1),
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        session_seed: None,
        field_entry: None,
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        preload_trigger_map: true,
        starting_map: None,
        debug_block: false,
        // A recorded audio-lane harness has no window and no pad.
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
    };
    let lane = AudioLane::attach_to_output(
        &request,
        &AudioOptions::off(),
        1,
        MediaOutputClient::detached(),
    );
    assert!(!lane.attached());
    let status = lane.status();
    assert_eq!(status.notes.len(), 1);
    assert!(status.notes[0].contains("--play-audio off"));
}

/// A snapshot load re-primes the lane's cold service at the restored tick
/// with no history. The restored session's next publication (its own
/// generation on the record) is stamped with the new one and accepted, and
/// the legacy music its logical state says is playing is started again once.
#[test]
fn a_snapshot_restore_accepts_the_next_publication_and_restarts_legacy_music() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(1);
    let service = AudioPlaybackService::start(
        ServiceConfig {
            block_frames: BLOCK_FRAMES,
            ..ServiceConfig::default()
        },
        AudioAssets::default(),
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
    publication.state.bgm_playing_bank = Some(0);
    publication.state.bgm[0].staged_music = Some(7);
    publication.state.bgm[0].staged_volume = 100;
    publication.state.bgm[0].committed = true;
    let sender = lane
        .sender()
        .ok_or_else(|| io::Error::other("sender absent"))?;
    sender.publish(&publication)?;
    assert_eq!(lane.published_bgm_bank()?, Some(0));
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
        (2, 2, 0, 2),
        "only the first publication restarts the music"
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
