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
        }
    }

    fn with_loss(mut self) -> Self {
        self.loss = Some(LossCause::Simulated);
        self
    }
}

impl BlockSink for FakeSink {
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

#[test]
fn menu_child_close_and_equal_listener_reset_preserve_paused_caller_queue() -> io::Result<()> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 4096),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    assert!(event.submit(1, &[[1200, -600]; 1024])?.accepted());
    event.start()?;
    event.pause()?;
    let caller_selector = client.selector();
    let caller_position = event.consumed_timeline_sample();
    let child_facts = Arc::new(FakeFacts::default());
    let (child_client, config) = client.menu_child(MediaOutputConfig::default())?;
    {
        let mut child = lock_core(child_client.shared()?)?;
        child.config = Some(config.clone());
        child.endpoint.device_rate = 48_000;
        child.sink = Some(Box::new(FakeSink::new(Arc::clone(&child_facts), 4096)));
    }
    let (mut menu, _) = child_client.event_sink(config, 1)?;
    let preview = client.preview_settings(&AudioSettings {
        mute: true,
        ..AudioSettings::default()
    })?;
    assert!(menu.submit(1, &[[500, 500]; 800])?.accepted());
    menu.start()?;
    assert!(menu.finish()?);
    drop(menu);
    drop(child_client);
    client.restore_preview(preview)?;
    client.set_live_settings(&AudioSettings::default())?;
    assert_eq!(client.selector(), caller_selector);
    assert_eq!(event.cursor(), 1024);
    assert_eq!(event.consumed_timeline_sample(), caller_position);
    assert_eq!(facts.finishes.load(Ordering::Relaxed), 0);
    assert_eq!(facts.pause_calls.load(Ordering::Relaxed), 1);
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
    assert!(
        child_facts
            .samples
            .lock()
            .unwrap()
            .iter()
            .all(|frame| *frame == [0, 0])
    );
    event.start()?;
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 2);
    assert!(event.submit(1, &[[600, -300]; 800])?.accepted());
    assert!(event.finish()?);
    assert!(event.drained()?);
    assert_eq!(event.consumed_timeline_sample(), 1824);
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
fn movie_mix_preserves_event_clock_and_unconsumed_tail() -> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), MEDIA_QUEUE_FRAMES),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    assert!(event.submit(1, &[[100, -100]; 1_600])?.accepted());
    event.start()?; // consumes 480 event frames
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    assert!(matches!(client.selector(), MediaSelector::Event { .. }));
    // A restored movie can start far beyond the event route's local origin.
    let block = movie_frames_block(7, 96_000, 800, 20, MovieAudioCodec::Sac, true);
    assert_eq!(
        client.submit_movie(&block)?,
        MovieSubmit::Accepted { frames: 800 }
    );
    assert_eq!(&facts.samples.lock().unwrap()[1_600..], &[[120, -120]; 800]);
    assert_eq!(event.consumed_timeline_sample(), 960);
    // Event 515/6's on-memory BGM: the lane keeps producing BGM/SE/voice while
    // the movie owns the endpoint, and that PCM is summed under the movie.
    assert!(event.submit(1, &[[300, -300]; 800])?.accepted());
    let block = movie_frames_block(7, 96_800, 800, 20, MovieAudioCodec::Sac, true);
    assert_eq!(
        client.submit_movie(&block)?,
        MovieSubmit::Accepted { frames: 800 }
    );
    assert_eq!(
        &facts.samples.lock().unwrap()[2_400..2_720],
        &[[120, -120]; 320]
    );
    assert_eq!(&facts.samples.lock().unwrap()[2_720..], &[[320, -320]; 480]);
    assert!(client.finish_movie(7)?);
    assert_eq!(event.consumed_timeline_sample(), 2_080);
    assert!(client.release_movie(7)?);
    assert_eq!(&facts.samples.lock().unwrap()[3_200..], &[[300, -300]; 320]);
    assert_eq!(event.cursor(), 2_400);
    let counters = client.counters();
    assert_eq!(counters.event_frames_submitted, 2_400);
    assert_eq!(counters.event_frames_mixed, 1_600);
    Ok(())
}

#[test]
fn event_reprime_discards_old_pcm_before_movie_mix() -> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), MEDIA_QUEUE_FRAMES),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    let (mut event, _) = client.event_sink(MediaOutputConfig::default(), 1)?;
    assert!(event.submit(1, &[[100, -100]; 800])?.accepted());
    let gap = event.reprime_at(8_000)?;
    assert!(
        event
            .submit(gap.generation_after, &[[300, -300]; 800])?
            .accepted()
    );
    client.claim_movie_with_config(1, MediaOutputConfig::default())?;
    assert_eq!(
        client.submit_movie(&movie_block(1, 0, 20))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    assert_eq!(
        facts.samples.lock().unwrap().last().copied(),
        Some([320, -320])
    );
    Ok(())
}

#[test]
fn a_queue_that_cannot_hold_the_engine_prime_fails_instead_of_buffering_forever()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(facts, MAX_MEDIA_BLOCK_FRAMES),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(2, MediaOutputConfig::default())?;
    let first = movie_frames_block(2, 0, MAX_MEDIA_BLOCK_FRAMES, 1, MovieAudioCodec::Pcm, false);
    assert!(matches!(
        client.submit_movie(&first)?,
        MovieSubmit::Accepted { .. }
    ));
    let second = movie_frames_block(
        2,
        MAX_MEDIA_BLOCK_FRAMES as u64,
        MAX_MEDIA_BLOCK_FRAMES,
        2,
        MovieAudioCodec::Pcm,
        false,
    );
    let error = client.submit_movie(&second);
    assert!(error.is_err());
    assert_eq!(client.counters().movie_prime_failures, 1);
    Ok(())
}

#[test]
fn mute_and_volume_share_one_post_decode_stage_for_movie_and_event()
-> Result<(), Box<dyn std::error::Error>> {
    let muted_facts = Arc::new(FakeFacts::default());
    let muted_config = MediaOutputConfig {
        mute: true,
        ..MediaOutputConfig::default()
    };
    let muted = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&muted_facts), 8),
        muted_config.clone(),
    );
    let muted_client = muted.client();
    muted_client.claim_movie_with_config(1, muted_config)?;
    let _ = muted_client.submit_movie(&movie_block(1, 0, 1000))?;
    let muted_samples = muted_facts
        .samples
        .lock()
        .map_err(|_| io::Error::other("fake sample state poisoned"))?;
    assert_eq!(muted_samples.as_slice(), &[[0, 0]]);
    drop(muted_samples);

    let volume_facts = Arc::new(FakeFacts::default());
    let volume_config = MediaOutputConfig {
        volume: 64,
        ..MediaOutputConfig::default()
    };
    let volume = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&volume_facts), 8),
        volume_config.clone(),
    );
    let volume_client = volume.client();
    let (mut event, _) = volume_client.event_sink(volume_config, 1)?;
    let _ = event.submit(1, &[[1000, -1000]])?;
    let volume_samples = volume_facts
        .samples
        .lock()
        .map_err(|_| io::Error::other("fake sample state poisoned"))?;
    assert_eq!(volume_samples.as_slice(), &[[500, -500]]);
    Ok(())
}

#[test]
fn pause_and_release_make_old_movie_work_ineligible() -> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 8),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(4, MediaOutputConfig::default())?;
    assert!(client.pause_movie(4)?);
    assert_eq!(
        client.submit_movie(&movie_block(4, 0, 1))?,
        MovieSubmit::Paused
    );
    assert!(client.resume_movie(4)?);
    assert_eq!(
        client.submit_movie(&movie_block(4, 0, 1))?,
        MovieSubmit::Accepted { frames: 1 }
    );
    assert!(client.finish_movie(4)?);
    assert!(client.movie_drained(4)?);
    assert!(client.release_movie(4)?);
    assert_eq!(
        client.submit_movie(&movie_block(4, 1, 2))?,
        MovieSubmit::StaleEpoch
    );
    assert_eq!(client.counters().paused_movie_blocks, 1);
    assert_eq!(facts.finishes.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn movie_pause_resume_issues_device_commands_only_on_transitions()
-> Result<(), Box<dyn std::error::Error>> {
    let facts = Arc::new(FakeFacts::default());
    let output = MediaOutput::with_sink(
        FakeSink::new(Arc::clone(&facts), 4_096),
        MediaOutputConfig::default(),
    );
    let client = output.client();
    client.claim_movie_with_config(7, MediaOutputConfig::default())?;
    let pauses = facts.pause_calls.load(Ordering::Relaxed);
    for _ in 0..10 {
        assert!(client.resume_movie(7)?);
    }
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 0);
    for _ in 0..10 {
        assert!(client.pause_movie(7)?);
    }
    assert_eq!(facts.pause_calls.load(Ordering::Relaxed), pauses + 1);
    assert_eq!(
        client.submit_movie(&movie_block(7, 0, 1))?,
        MovieSubmit::Paused
    );
    assert!(client.resume_movie(7)?);
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 0);
    assert_eq!(
        client.submit_movie(&movie_frames_block(
            7,
            0,
            1_024,
            1,
            MovieAudioCodec::Sac,
            true
        ))?,
        MovieSubmit::Accepted { frames: 1_024 }
    );
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
    for _ in 0..10 {
        assert!(client.resume_movie(7)?);
    }
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 1);
    assert!(client.pause_movie(7)?);
    assert!(client.resume_movie(7)?);
    assert!(client.resume_movie(7)?);
    assert_eq!(facts.start_calls.load(Ordering::Relaxed), 2);
    assert_eq!(facts.pause_calls.load(Ordering::Relaxed), pauses + 2);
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

/// The dump is the only evidence a headless run can give about audibility,
/// so its arithmetic and its container are asserted rather than trusted:
/// it retains exactly the requested window, it measures the samples it
/// retained, and it writes a 16-bit stereo 48 kHz RIFF whose data chunk is
/// four bytes per frame. `DumpState` is exercised directly because the
/// process-wide arming is once-only by design.
#[test]
fn the_submitted_audio_dump_retains_a_bounded_window_and_measures_it()
-> Result<(), Box<dyn std::error::Error>> {
    let directory =
        std::env::temp_dir().join(format!("lycoris-movie-audio-dump-{}", std::process::id()));
    let path = directory.join("submitted.wav");
    let _ = std::fs::remove_file(&path);
    let mut state = DumpState {
        path: path.clone(),
        route: DumpRoute::Movie,
        skip_frames: 2,
        skipped: 0,
        capacity_frames: 6,
        frames: Vec::new(),
        written: false,
        square_sum: 0,
        peak: 0,
    };
    // Only the movie route is captured under `DumpRoute::Movie`.
    assert!(state.route.accepts(MediaSelector::Movie { epoch: 1 }));
    assert!(!state.route.accepts(MediaSelector::Event { token: 1 }));
    assert!(!state.route.accepts(MediaSelector::None));
    assert!(DumpRoute::Both.accepts(MediaSelector::Event { token: 1 }));
    // The first two frames fall inside the skip and are not measured.
    state.push(&[[900, -900], [-900, 900]]);
    assert_eq!(state.frames.len(), 0);
    assert_eq!(state.peak, 0);
    state.push(&[[0, 0], [3, -4]]);
    assert_eq!(state.peak, 4);
    assert_eq!(state.frames.len(), 2);
    assert!(!state.written, "an unfilled capture is not written yet");
    // Eight more frames offered into four remaining slots: the window is
    // the bound, and filling it writes the file exactly once.
    state.push(&[[i16::MIN, 100]; 8]);
    assert_eq!(state.frames.len(), 6);
    assert_eq!(state.peak, 32_768);
    assert!(state.written);
    let expected = f64::sqrt((9.0 + 16.0 + 4.0 * (32_768.0 * 32_768.0 + 10_000.0)) / 12.0);
    assert!((state.rms() - expected).abs() < 0.01, "{}", state.rms());

    let bytes = std::fs::read(&path)?;
    assert_eq!(bytes.len(), 44 + 6 * 4);
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2);
    assert_eq!(
        u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        48_000
    );
    assert_eq!(u16::from_le_bytes([bytes[34], bytes[35]]), 16);
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(
        u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]),
        24
    );
    assert_eq!(&bytes[44..48], &[0, 0, 0, 0]);
    assert_eq!(
        &bytes[48..52],
        &3i16.to_le_bytes()[..]
            .iter()
            .chain((-4i16).to_le_bytes().iter())
            .copied()
            .collect::<Vec<_>>()[..]
    );
    // A second write is a no-op rather than a truncated second file.
    let modified = std::fs::metadata(&path)?.len();
    state.push(&[[1, 1]; 4]);
    state.write();
    assert_eq!(std::fs::metadata(&path)?.len(), modified);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&directory);
    Ok(())
}

/// An unarmed process must not pay for the tap and must not create a file.
#[test]
fn an_unarmed_dump_captures_nothing() {
    assert_eq!(DUMP_ARMED.load(Ordering::Relaxed), 0);
    capture_submitted(MediaSelector::Movie { epoch: 1 }, &[[1, 1]; 4]);
    assert!(flush_audio_dump().is_none());
}
