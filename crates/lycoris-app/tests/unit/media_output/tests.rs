use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};

#[derive(Default)]
struct FakeFacts {
    samples: Mutex<Vec<StereoFrame>>,
    recoveries: AtomicUsize,
    finishes: AtomicUsize,
    starts: AtomicUsize,
    start_calls: AtomicUsize,
    pause_calls: AtomicUsize,
    first_start_queued: AtomicUsize,
    missing_frames: AtomicUsize,
    underrun_chunks: AtomicUsize,
    fail_recovery: AtomicBool,
    loss_pending: AtomicBool,
    rebases: AtomicUsize,
    /// Model the endpoint taking everything queued on the next advance.
    drain_on_advance: AtomicBool,
    switches: Mutex<Vec<Option<String>>>,
    fail_switch: AtomicBool,
}

struct FakeSink {
    facts: Arc<FakeFacts>,
    generation: u64,
    cursor: u64,
    consumed: u64,
    capacity: usize,
    queued: usize,
    started: bool,
    paused: bool,
    finished: bool,
    loss: Option<LossCause>,
    rebase: bool,
}

impl FakeSink {
    fn new(facts: Arc<FakeFacts>, capacity: usize) -> Self {
        Self {
            facts,
            generation: 1,
            cursor: 0,
            consumed: 0,
            capacity,
            queued: 0,
            started: false,
            paused: false,
            finished: false,
            loss: None,
            rebase: false,
        }
    }

    fn with_rebase(mut self) -> Self {
        self.rebase = true;
        self
    }

    fn with_loss(mut self) -> Self {
        self.loss = Some(LossCause::Simulated);
        self
    }
}

impl BlockSink for FakeSink {
    fn advance(&mut self) {
        if self.facts.drain_on_advance.load(Ordering::Relaxed) {
            self.consumed = self.cursor;
            self.queued = 0;
        }
    }

    fn can_rebase(&self) -> bool {
        self.rebase
    }

    fn rebase(&mut self, timeline_sample: u64) -> io::Result<()> {
        if !self.rebase {
            return Err(io::Error::other("fake sink cannot renumber"));
        }
        self.facts.rebases.fetch_add(1, Ordering::Relaxed);
        self.consumed = self.consumed + timeline_sample - self.cursor;
        self.cursor = timeline_sample;
        Ok(())
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn consumed_timeline_sample(&self) -> u64 {
        self.consumed
    }

    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if generation != self.generation {
            return Err(io::Error::other("fake stale generation"));
        }
        if self.queued.saturating_add(block.len()) > self.capacity {
            return Ok(SinkSubmit::default());
        }
        self.facts
            .samples
            .lock()
            .map_err(|_| io::Error::other("fake sample state poisoned"))?
            .extend_from_slice(block);
        self.queued += block.len();
        self.cursor += block.len() as u64;
        Ok(SinkSubmit {
            timeline_frames: block.len(),
            device_frames: block.len(),
            clipped: 0,
        })
    }

    fn start(&mut self) -> io::Result<()> {
        self.facts.start_calls.fetch_add(1, Ordering::Relaxed);
        if !self.started {
            self.facts.starts.fetch_add(1, Ordering::Relaxed);
            self.facts
                .first_start_queued
                .store(self.queued, Ordering::Relaxed);
            // Model the first 10 ms endpoint callback immediately. A
            // correctly primed route has more than these 480 frames ready.
            let asked = 480usize;
            let taken = asked.min(self.queued);
            self.queued -= taken;
            self.consumed = self.consumed.saturating_add(taken as u64);
            let missing = asked - taken;
            if missing != 0 && !self.finished {
                self.facts
                    .missing_frames
                    .fetch_add(missing, Ordering::Relaxed);
                self.facts.underrun_chunks.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.started = true;
        self.paused = false;
        Ok(())
    }

    fn pause(&mut self) -> io::Result<()> {
        self.facts.pause_calls.fetch_add(1, Ordering::Relaxed);
        self.paused = true;
        Ok(())
    }

    fn finish(&mut self) -> io::Result<bool> {
        self.facts.finishes.fetch_add(1, Ordering::Relaxed);
        self.finished = true;
        self.consumed = self.cursor;
        self.queued = 0;
        Ok(true)
    }

    fn poll_loss(&mut self) -> Option<LossCause> {
        self.loss.take().or_else(|| {
            self.facts
                .loss_pending
                .swap(false, Ordering::Relaxed)
                .then_some(LossCause::Simulated)
        })
    }

    fn recover(&mut self, _cause: LossCause) -> io::Result<SinkGap> {
        self.facts.recoveries.fetch_add(1, Ordering::Relaxed);
        if self.facts.fail_recovery.load(Ordering::Relaxed) {
            return Err(io::Error::other("fake device recovery failed"));
        }
        self.reprime_at(self.consumed)
    }

    fn switch_device(&mut self, device: Option<Arc<str>>) -> io::Result<SinkGap> {
        if self.facts.fail_switch.load(Ordering::Relaxed) {
            return Err(io::Error::other("fake device would not open"));
        }
        self.facts
            .switches
            .lock()
            .map_err(|_| io::Error::other("fake switch state poisoned"))?
            .push(device.as_deref().map(str::to_owned));
        self.reprime_at(self.consumed)
    }

    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        let before = self.generation;
        self.generation += 1;
        self.cursor = timeline_sample;
        self.consumed = timeline_sample;
        self.queued = 0;
        self.started = false;
        self.paused = false;
        self.finished = false;
        Ok(SinkGap {
            generation_before: before,
            generation_after: self.generation,
            timeline_sample_left: timeline_sample,
            timeline_sample_resumed_at: timeline_sample,
            device_frames_discarded: 0,
            rate_before: 48_000,
            rate_after: 48_000,
            reopen_attempts: 1,
            outage_micros: 0,
        })
    }

    fn totals(&self) -> SinkTotals {
        SinkTotals {
            rendered_frames: self.consumed,
            missing_frames: self.facts.missing_frames.load(Ordering::Relaxed) as u64,
            underrun_chunks: self.facts.underrun_chunks.load(Ordering::Relaxed) as u64,
            ..SinkTotals::default()
        }
    }

    fn device_rate(&self) -> u32 {
        48_000
    }

    fn playback_delay_micros(&self) -> u64 {
        0
    }

    fn describe(&self) -> String {
        "fake shared sink".to_owned()
    }
}

/// Output Device applies live: an idle output switches at once; a playing
/// one waits for its owner's audio thread, which takes the switch as a loss
/// and resumes from the gap. A device that will not open keeps the sound on
/// the output that is playing.
#[test]
fn output_device_switches_live_and_a_failed_device_keeps_the_sound() -> io::Result<()> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 4096),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.switch_device(Some("Speakers"))?;
    assert_eq!(
        *facts.switches.lock().unwrap(),
        [Some("Speakers".to_owned())]
    );
    assert_eq!(client.effective_device_name()?, Some("Speakers".to_owned()));

    let config = client.effective_config()?;
    let (mut event, _) = client.event_sink(config, 1)?;
    assert!(event.submit(1, &[[1, 1]])?.accepted());
    client.switch_device(Some("Headphones"))?;
    assert_eq!(
        facts.switches.lock().unwrap().len(),
        1,
        "the owner switches"
    );
    assert_eq!(event.poll_loss(), Some(LossCause::DeviceChanged));
    let gap = event.recover(LossCause::DeviceChanged)?;
    assert_eq!((gap.generation_before, gap.generation_after), (1, 2));
    assert_eq!(
        facts.switches.lock().unwrap().last(),
        Some(&Some("Headphones".to_owned()))
    );
    assert_eq!(
        client.effective_device_name()?,
        Some("Headphones".to_owned())
    );
    assert_eq!(event.poll_loss(), None);
    assert!(event.submit(2, &[[2, 2]])?.accepted());

    facts.fail_switch.store(true, Ordering::Relaxed);
    client.switch_device(Some("Missing"))?;
    assert_eq!(event.poll_loss(), Some(LossCause::DeviceChanged));
    event.recover(LossCause::DeviceChanged)?;
    assert_eq!(
        client.effective_device_name()?,
        Some("Headphones".to_owned())
    );
    assert!(
        client
            .endpoint()?
            .note
            .is_some_and(|note| note.contains("Missing"))
    );
    assert_eq!(event.poll_loss(), None);
    Ok(())
}

fn movie_block(epoch: u64, start_sample: u64, value: i16) -> MovieAudioBlock {
    movie_frames_block(epoch, start_sample, 1, value, MovieAudioCodec::Pcm, false)
}

#[test]
fn listener_preview_and_rollback_preserve_event_position_and_completion() -> io::Result<()> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 4096),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    let selector = client.selector();
    let mut settings = AudioSettings {
        mute: true,
        ..AudioSettings::default()
    };
    let original = client.preview_settings(&settings)?;
    assert!(event.submit(1, &[[1000, -500]])?.accepted());
    assert_eq!(event.cursor(), 1);
    settings.mute = false;
    settings.enabled = false;
    client.set_live_settings(&settings)?;
    assert!(event.submit(1, &[[1000, -500]])?.accepted());
    settings.enabled = true;
    settings.volume = 0.5;
    client.set_live_settings(&settings)?;
    assert!(event.submit(1, &[[1000, -500]])?.accepted());
    client.restore_preview(original)?;
    assert!(event.submit(1, &[[1000, -500]])?.accepted());
    assert_eq!(
        &*facts.samples.lock().unwrap(),
        &[[0, 0], [0, 0], [500, -250], [1000, -500]]
    );
    assert_eq!(event.cursor(), 4);
    assert_eq!(event.generation(), 1);
    assert_eq!(client.selector(), selector);
    assert_eq!(facts.pause_calls.load(Ordering::Relaxed), 0);
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 0);
    assert!(event.finish()?);
    assert!(event.drained()?);
    assert_eq!(event.consumed_timeline_sample(), 4);
    Ok(())
}

fn movie_frames_block(
    epoch: u64,
    start_sample: u64,
    frames: usize,
    value: i16,
    codec: MovieAudioCodec,
    source_primed: bool,
) -> MovieAudioBlock {
    MovieAudioBlock {
        epoch,
        codec,
        start_sample,
        pts: None,
        source_primed,
        frames: vec![[value, -value]; frames].into_boxed_slice(),
    }
}

#[test]
fn pcm_starts_at_the_exact_0x14000_engine_prime_without_a_first_callback_underrun()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), MEDIA_QUEUE_FRAMES),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(5, MediaOutputConfig::default())?;
    for block_index in 0..10u64 {
        let start = block_index * MAX_MEDIA_BLOCK_FRAMES as u64;
        assert_eq!(
            client.submit_movie(&movie_frames_block(
                5,
                start,
                MAX_MEDIA_BLOCK_FRAMES,
                7,
                MovieAudioCodec::Pcm,
                block_index == 9,
            ))?,
            MovieSubmit::Accepted {
                frames: MAX_MEDIA_BLOCK_FRAMES
            }
        );
        assert_eq!(
            facts.starts.load(Ordering::Relaxed),
            usize::from(block_index == 9),
            "PCM output may start only on the tenth 2,048-frame block"
        );
    }
    assert_eq!(
        facts.first_start_queued.load(Ordering::Relaxed),
        PCM_MOVIE_PRIME_FRAMES as usize
    );
    let counters = client.counters();
    assert_eq!(counters.device_missing_frames, 0);
    assert_eq!(counters.device_underrun_chunks, 0);
    Ok(())
}

#[test]
fn sac_starts_only_after_the_ordered_0x4800_compressed_byte_signal()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), MEDIA_QUEUE_FRAMES),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    for block_index in 0..3u64 {
        let start = block_index * 1_024;
        let submitted = client.submit_movie(&movie_frames_block(
            7,
            start,
            1_024,
            5,
            MovieAudioCodec::Sac,
            false,
        ))?;
        assert_eq!(submitted, MovieSubmit::Accepted { frames: 1_024 });
        assert_eq!(facts.starts.load(Ordering::Relaxed), 0);
    }
    assert_eq!(
        client.submit_movie(&movie_frames_block(
            7,
            3_072,
            1_024,
            6,
            MovieAudioCodec::Sac,
            true,
        ))?,
        MovieSubmit::Accepted { frames: 1_024 }
    );
    assert_eq!(facts.starts.load(Ordering::Relaxed), 1);
    assert_eq!(facts.first_start_queued.load(Ordering::Relaxed), 4_096);
    assert_eq!(client.counters().device_missing_frames, 0);
    Ok(())
}

#[test]
fn cancelled_movie_preparation_preserves_the_running_event_queue()
-> Result<(), Box<dyn std::error::Error>> {
    for empty_eof in [false, true] {
        let facts = Arc::new(FakeFacts::default());
        let output = MediaOutput::with_sink(
            FakeSink::new(Arc::clone(&facts), 4_096),
            MediaOutputConfig::default(),
        );
        let client = output.client();
        let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
        assert!(event.submit(1, &[[11, -11]; 1_024])?.accepted());
        event.start()?;
        client.claim_movie_with_config(7, MediaOutputConfig::default())?;
        assert!(client.pause_movie(7)?, "pause owns a still-preparing epoch");
        assert_eq!(
            client.submit_movie(&movie_block(7, 0, 22))?,
            MovieSubmit::Paused
        );
        assert_eq!(
            facts.pause_calls.load(Ordering::Relaxed),
            0,
            "pausing a pending movie must not pause the running event endpoint"
        );
        assert!(client.resume_movie(7)?);
        assert!(client.release_movie(7)?);
        assert_eq!(facts.starts.load(Ordering::Relaxed), 1);
        event.pause()?;
        event.start()?;
        assert_eq!(facts.starts.load(Ordering::Relaxed), 1);
        assert_eq!(client.counters().device_missing_frames, 0);
        if empty_eof {
            assert!(event.finish()?);
            assert_eq!(facts.first_start_queued.load(Ordering::Relaxed), 1_024);
        } else {
            event.pause()?;
            assert!(event.submit(1, &[[33, -33]; 1_024])?.accepted());
            assert_eq!(facts.starts.load(Ordering::Relaxed), 1);
            event.start()?;
            assert_eq!(facts.first_start_queued.load(Ordering::Relaxed), 1_024);
            assert!(event.finish()?);
        }
        assert_eq!(facts.starts.load(Ordering::Relaxed), 1);
        assert_eq!(client.counters().device_missing_frames, 0);
        assert_eq!(client.counters().device_underrun_chunks, 0);
        assert!(event.drained()?);
    }
    Ok(())
}

#[test]
#[ignore = "opens a real 48 kHz audio device with muted PCM"]
fn two_paused_event_skips_after_movie_handoff_prime_the_real_ring() -> io::Result<()> {
    let device = DeviceSession::open(SessionConfig {
        requested_device_rate: Some(48_000),
        queue_frames: MEDIA_QUEUE_FRAMES,
        block_frames: MAX_MEDIA_BLOCK_FRAMES,
        mute: true,
        ..Default::default()
    })?;
    let output = MediaOutput::with_sink(device, MediaOutputConfig::default());
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    let pcm = [[0; 2]; 800];
    assert!(event.submit(1, &pcm)?.accepted());
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    assert_eq!(
        client.submit_movie(&movie_frames_block(
            7,
            0,
            800,
            0,
            MovieAudioCodec::Pcm,
            false
        ))?,
        MovieSubmit::Accepted { frames: 800 }
    );
    event.pause()?;
    assert!(client.release_movie(7)?);
    for tick in [2365, 6769] {
        let generation = event.generation();
        // One block already queued. Leave only 768 physical slots free.
        for _ in 1..40 {
            assert!(event.submit(generation, &pcm)?.accepted());
        }
        assert_eq!(event.cursor() - event.consumed_timeline_sample(), 32_000);
        event.reprime_at(tick * 800)?;
        event.pause()?;
        assert_eq!(event.generation(), generation + 1);
        assert_eq!(event.cursor(), tick * 800);
        assert_eq!(event.consumed_timeline_sample(), event.cursor());
        assert!(event.submit(generation + 1, &pcm)?.accepted());
    }
    event.start()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while event.consumed_timeline_sample() == 6769 * 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "restored output never advanced"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    event.pause()
}

#[test]
fn event_movie_event_switch_refuses_stale_blocks_and_restores_the_event()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 16),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    assert!(event.submit(1, &[[11, -11]])?.accepted());
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    assert!(event.submit(1, &[[99, -99]])?.accepted());
    assert_eq!(
        client.submit_movie(&movie_block(6, 0, 88))?,
        MovieSubmit::StaleEpoch
    );
    assert_eq!(
        client.submit_movie(&movie_block(7, 0, 22))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    assert!(client.release_movie(7)?);
    assert_eq!(
        client.submit_movie(&movie_block(7, 1, 77))?,
        MovieSubmit::StaleEpoch
    );
    assert!(event.submit(1, &[[33, -33]])?.accepted());
    let samples = facts
        .samples
        .lock()
        .map_err(|_| io::Error::other("fake sample state poisoned"))?;
    // The fake records submissions, including PCM replaced at ownership
    // handoff. The movie sample mixes with the unconsumed first event sample.
    assert_eq!(
        samples.as_slice(),
        &[
            [11, -11],
            [99, -99],
            [33, -33],
            [11, -11],
            [99, -99],
            [33, -33]
        ]
    );
    let counters = client.counters();
    assert_eq!(counters.event_frames_mixed, 1);
    assert_eq!(counters.stale_movie_blocks, 2);
    Ok(())
}

#[test]
fn movie_submission_reports_backpressure_without_consuming_the_block()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), PCM_MOVIE_PRIME_FRAMES as usize),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(3, MediaOutputConfig::default())?;
    for block_index in 0..10u64 {
        let start = block_index * MAX_MEDIA_BLOCK_FRAMES as u64;
        assert!(matches!(
            client.submit_movie(&movie_frames_block(
                3,
                start,
                MAX_MEDIA_BLOCK_FRAMES,
                9,
                MovieAudioCodec::Pcm,
                block_index == 9,
            ))?,
            MovieSubmit::Accepted { .. }
        ));
    }
    assert_eq!(
        client.submit_movie(&movie_frames_block(
            3,
            PCM_MOVIE_PRIME_FRAMES,
            MAX_MEDIA_BLOCK_FRAMES,
            10,
            MovieAudioCodec::Pcm,
            true,
        ))?,
        MovieSubmit::Backpressure
    );
    assert_eq!(client.counters().movie_blocks_backpressured, 1);
    assert_eq!(client.counters().movie_prime_failures, 0);
    Ok(())
}

#[test]
fn a_finished_movie_hands_its_stream_back_to_the_running_event_audio()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), MEDIA_QUEUE_FRAMES).with_rebase(),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    assert!(event.submit(1, &[[100, -100]; 1_600])?.accepted());
    event.start()?; // consumes 480 event frames
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    let block = movie_frames_block(7, 96_000, 800, 20, MovieAudioCodec::Sac, true);
    assert_eq!(
        client.submit_movie(&block)?,
        MovieSubmit::Accepted { frames: 800 }
    );
    assert!(event.submit(1, &[[300, -300]; 800])?.accepted());
    let block = movie_frames_block(7, 96_800, 800, 20, MovieAudioCodec::Sac, true);
    assert_eq!(
        client.submit_movie(&block)?,
        MovieSubmit::Accepted { frames: 800 }
    );
    let (starts, pauses) = (
        facts.start_calls.load(Ordering::Relaxed),
        facts.pause_calls.load(Ordering::Relaxed),
    );
    // No completion marker: the event audio after the final movie sample
    // follows it in the same stream.
    assert!(client.finish_movie(7)?);
    assert_eq!(facts.finishes.load(Ordering::Relaxed), 0);
    assert_eq!(&facts.samples.lock().unwrap()[3_200..], &[[300, -300]; 320]);
    assert!(!client.movie_drained(7)?);
    facts.drain_on_advance.store(true, Ordering::Relaxed);
    assert!(client.movie_drained(7)?);
    // The handover renumbers the stream in event samples. Nothing pauses,
    // re-primes, restarts or is submitted twice.
    assert!(client.release_movie(7)?);
    assert!(matches!(
        client.selector(),
        MediaSelector::Event { token: 1 }
    ));
    assert_eq!(facts.rebases.load(Ordering::Relaxed), 1);
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), starts);
    assert_eq!(facts.pause_calls.load(Ordering::Relaxed), pauses);
    assert_eq!(facts.recoveries.load(Ordering::Relaxed), 0);
    assert_eq!(event.consumed_timeline_sample(), 2_400);
    assert!(event.submit(1, &[[33, -33]])?.accepted());
    let samples = facts.samples.lock().unwrap();
    assert_eq!(samples.len(), 3_521);
    assert_eq!(samples[3_520], [33, -33]);
    drop(samples);
    assert_eq!(event.cursor(), 2_401);
    assert_eq!(client.counters().event_frames_mixed, 1_600);
    Ok(())
}

#[test]
fn movie_recovery_reprimes_running_and_paused_routes_before_restart()
-> Result<(), Box<dyn std::error::Error>> {
    for paused in [false, true] {
        let facts = Arc::new(FakeFacts::default());
        let output = MediaOutput::with_sink(
            FakeSink::new(Arc::clone(&facts), 4_096),
            MediaOutputConfig::default(),
        );
        let client = output.client();
        client.claim_movie_with_config(7, MediaOutputConfig::default())?;
        assert_eq!(
            client.submit_movie(&movie_frames_block(
                7,
                0,
                1_024,
                100,
                MovieAudioCodec::Sac,
                true
            ))?,
            MovieSubmit::Accepted { frames: 1_024 }
        );
        assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
        if paused {
            assert!(client.pause_movie(7)?);
        }
        facts.loss_pending.store(true, Ordering::Relaxed);
        if paused {
            assert_eq!(
                client.submit_movie(&movie_block(7, 1_024, 1))?,
                MovieSubmit::Paused
            );
            assert!(client.resume_movie(7)?);
            assert_eq!(client.counters().device_recoveries, 1);
            assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
            assert!(client.resume_movie(7)?);
            assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
        }
        assert_eq!(
            client.submit_movie(&movie_frames_block(
                7,
                1_024,
                1_024,
                200,
                MovieAudioCodec::Sac,
                true
            ))?,
            MovieSubmit::Accepted { frames: 1_024 }
        );
        assert_eq!(facts.start_calls.load(Ordering::Relaxed), 2);
        assert_eq!(facts.first_start_queued.load(Ordering::Relaxed), 1_024);
        assert_eq!(client.counters().device_recoveries, 1);
        assert_eq!(client.counters().device_missing_frames, 0);
        assert!(client.finish_movie(7)?);
        assert!(client.movie_drained(7)?);
    }
    Ok(())
}

#[test]
fn reported_device_loss_recovers_once_and_failure_is_explicit()
-> Result<(), Box<dyn std::error::Error>> {
    let recovered = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&recovered), 8).with_loss(),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(8, MediaOutputConfig::default())?;
    assert_eq!(
        client.submit_movie(&movie_block(8, 0, 7))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    assert_eq!(recovered.recoveries.load(Ordering::Relaxed), 1);
    assert_eq!(client.counters().device_recoveries, 1);

    let failed = Arc::new(FakeFacts::default());
    failed.fail_recovery.store(true, Ordering::Relaxed);
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&failed), 8).with_loss(),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(9, MediaOutputConfig::default())?;
    let error = client.submit_movie(&movie_block(9, 0, 7));
    assert!(error.is_err());
    assert_eq!(client.counters().device_failures, 1);
    Ok(())
}

#[test]
fn a_sac_movie_waits_for_the_current_music_to_clear_then_stays_started()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 16),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    let block = |start, value| movie_frames_block(7, start, 1, value, MovieAudioCodec::Sac, true);
    // Music is current: the audio decoder does not start the SAC stream.
    client.set_music_current(true)?;
    assert_eq!(
        client.submit_movie(&block(0, 22))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    // No music: the stream starts, and stays started when music returns.
    client.set_music_current(false)?;
    assert_eq!(
        client.submit_movie(&block(1, 33))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    client.set_music_current(true)?;
    assert_eq!(
        client.submit_movie(&block(2, 44))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    let samples = facts
        .samples
        .lock()
        .map_err(|_| io::Error::other("fake sample state poisoned"))?;
    assert_eq!(samples.as_slice(), &[[0, 0], [33, -33], [44, -44]]);
    assert_eq!(client.counters().sac_movie_frames_held, 1);
    Ok(())
}
