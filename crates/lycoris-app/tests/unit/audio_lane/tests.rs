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
    let mut sink = DualLaneSink::new(EndpointProbe::new(10), Some(EndpointProbe::new(30)));
    let pcm = [[1, -1], [2, -2]];
    sink.submit(10, &pcm)?;
    sink.submit_secondary(10, &pcm)?;
    sink.start()?;
    sink.pause()?;
    sink.start()?;
    let secondary = sink
        .secondary
        .as_ref()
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
    let mut sink = DualLaneSink::new(EndpointProbe::new(10), Some(EndpointProbe::new(30)));
    sink.submit(10, &[[1, 1]; 4])?;
    sink.submit_secondary(10, &[[2, 2]; 4])?;
    sink.start()?;
    let gap = sink.reprime_at(800)?;
    assert_eq!(gap.timeline_sample_resumed_at, 800);
    assert!(!sink.secondary_started);
    sink.submit(sink.generation(), &[[3, 3]; 2])?;
    sink.submit_secondary(sink.generation(), &[[4, 4]; 2])?;
    sink.start()?;
    let secondary = sink
        .secondary
        .as_ref()
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(sink.primary.queued, [[3, 3]; 2]);
    assert_eq!(secondary.queued, [[4, 4]; 2]);
    assert_eq!((sink.primary.origin, secondary.origin), (800, 800));
    assert_eq!(secondary.submitted_generations, [30, 31]);
    assert_eq!(secondary.starts, 2);

    sink.primary.recover_to = 2_400;
    let gap = sink.recover(lycoris_audio::recovery::LossCause::Simulated)?;
    let secondary = sink
        .secondary
        .as_ref()
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(gap.timeline_sample_resumed_at, 2_400);
    assert_eq!(secondary.resets, [800, 2_400]);
    assert_eq!(secondary.cursor, sink.primary.cursor);
    assert!(secondary.queued.is_empty());
    assert!(!sink.secondary_started);
    Ok(())
}

#[test]
fn failed_secondary_reset_cannot_receive_new_time_pcm_or_stop_primary() -> io::Result<()> {
    let mut secondary = EndpointProbe::new(30);
    secondary.fail_reset = true;
    let mut sink = DualLaneSink::new(EndpointProbe::new(10), Some(secondary));
    sink.submit_secondary(10, &[[1, 1]; 2])?;
    sink.start()?;
    sink.reprime_at(800)?;
    sink.submit(sink.generation(), &[[3, 3]; 2])?;
    sink.submit_secondary(sink.generation(), &[[4, 4]; 2])?;
    sink.start()?;
    let secondary = sink
        .secondary
        .as_ref()
        .ok_or_else(|| io::Error::other("secondary absent"))?;
    assert_eq!(
        secondary.queued,
        [[1, 1]; 2],
        "new time never joins the old queue"
    );
    assert_eq!(secondary.starts, 1, "failed old transport stays paused");
    assert_eq!(sink.primary.queued, [[3, 3]; 2]);
    assert_eq!(sink.secondary_dropped_frames, 2);
    assert_eq!(sink.secondary_errors, 1);
    assert!(sink.describe().contains("probe reset failure"));
    Ok(())
}

#[test]
fn primary_start_failure_does_not_leave_secondary_playing_alone() {
    let mut primary = EndpointProbe::new(10);
    primary.fail_start = true;
    let mut sink = DualLaneSink::new(primary, Some(EndpointProbe::new(30)));
    assert!(sink.start().is_err());
    let Some(secondary) = sink.secondary.as_ref() else {
        panic!("secondary absent")
    };
    assert_eq!((secondary.starts, secondary.pauses), (1, 1));
    assert!(!sink.secondary_started);
}

#[test]
fn a_detached_lane_attaches_nothing_and_says_why() {
    let lane = AudioLane::detached("no device".to_owned());
    assert!(!lane.attached());
    assert!(!lane.master());
    assert!(lane.timeline().is_none());
    assert!(lane.sender().is_none());
    let status = lane.status();
    assert!(!status.attached);
    assert_eq!(status.notes, vec!["no device".to_owned()]);
}

#[test]
fn audio_off_is_a_named_refusal_not_a_silent_one() {
    let request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        // The dual-voice lane is off in these fixtures (disabled by default).
        voice_source_2: None,
        primary_voice_source: None,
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

#[test]
fn a_voice_comparison_only_agrees_on_an_equal_span() {
    let equal = VoiceComparison {
        tick: 40,
        alias: 340_201_001,
        session_hold_ticks: 21,
        service_first_tick: 40,
        service_last_tick: 60,
        service_span_ticks: 21,
        service_voiced_ticks: 21,
        silent: false,
    };
    assert!(equal.agrees());
    let short = VoiceComparison {
        service_last_tick: 59,
        service_span_ticks: 20,
        service_voiced_ticks: 20,
        ..equal
    };
    assert!(!short.agrees(), "one Run apart is still a disagreement");
    let gapped = VoiceComparison {
        service_voiced_ticks: 20,
        ..equal
    };
    assert!(
        !gapped.agrees(),
        "a gap inside the span is its own fault, not a rounding note"
    );
    let silent = VoiceComparison {
        service_span_ticks: 0,
        service_voiced_ticks: 0,
        silent: true,
        ..equal
    };
    assert!(!silent.agrees());
}
