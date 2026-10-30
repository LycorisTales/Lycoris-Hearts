//! Playback service scheduling, clocks, seeks, generations, diagnostics and pause/resume. Tests use
//! a simulated bounded sink and never open an audio device. Source-backed cases require explicit
//! game paths.
use lycoris_audio::{
    bank::{SeBank, SeBankSet},
    bgm_schedule::{BgmInfo, BgmRequest},
    playback_service::{
        AssetEvent, AssetKey, AudioAssets, AudioPlaybackService, AudioRequestKind,
        AudioRequestSender, AudioRequestSource, BlockSink, FaultInjection, RecordedRequestSource,
        ServiceConfig, ServiceReport, ServiceState, SimulatedSink, SinkGap, SinkSubmit, SinkTotals,
        TickAudioRequest, TickAudioRequests, VoicePreparationState, asset_channel, channel_source,
        session_publication_channel,
    },
    recovery::LossCause,
    se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest},
    sequencer::{Diagnostic, PlaySe, SeParams},
    timeline::AudioTimeline,
    transport::StereoFrame,
    voice_schedule::{ScheduledVoice, VoiceRequest},
};
use lycoris_engine::world::audio::AudioPublication as EngineAudioPublication;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

// --- helpers ---------------------------------------------------------------

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn locked<T>(guard: &Mutex<T>) -> io::Result<std::sync::MutexGuard<'_, T>> {
    guard
        .lock()
        .map_err(|_| other("a test mutex was poisoned by a failing worker"))
}

/// `(generation, frames)`, in submission order.
type SubmissionLog = Arc<Mutex<Vec<(u64, Vec<StereoFrame>)>>>;

/// A sink that records every timeline frame it accepts, per generation.
///
/// It delegates to [`SimulatedSink`] and adds nothing to its behaviour: the
/// recording is how a test compares one run's blocks against another's sample
/// for sample.
struct RecordingSink {
    inner: SimulatedSink,
    log: SubmissionLog,
    start_leads: Arc<Mutex<Vec<u64>>>,
    secondary_log: Option<SubmissionLog>,
    reject_once_at: Option<u64>,
    forced_refusals: Arc<AtomicU64>,
}

impl RecordingSink {
    fn new(inner: SimulatedSink) -> (Self, SubmissionLog) {
        let log = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner,
                log: Arc::clone(&log),
                start_leads: Arc::new(Mutex::new(Vec::new())),
                secondary_log: None,
                reject_once_at: None,
                forced_refusals: Arc::new(AtomicU64::new(0)),
            },
            log,
        )
    }
}

impl BlockSink for RecordingSink {
    fn advance(&mut self) {
        self.inner.advance();
    }
    fn generation(&self) -> u64 {
        self.inner.generation()
    }
    fn cursor(&self) -> u64 {
        self.inner.cursor()
    }
    fn consumed_timeline_sample(&self) -> u64 {
        self.inner.consumed_timeline_sample()
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if self.reject_once_at == Some(self.inner.cursor()) {
            self.reject_once_at = None;
            self.forced_refusals.fetch_add(1, Ordering::Relaxed);
            return Ok(SinkSubmit::default());
        }
        let report = self.inner.submit(generation, block)?;
        if report.accepted()
            && let Ok(mut log) = self.log.lock()
        {
            log.push((generation, block.to_vec()));
        }
        Ok(report)
    }
    fn has_secondary(&self) -> bool {
        self.secondary_log.is_some()
    }
    fn submit_secondary(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<()> {
        if let Some(log) = &self.secondary_log {
            locked(log)?.push((generation, block.to_vec()));
        }
        Ok(())
    }
    fn start(&mut self) -> io::Result<()> {
        locked(&self.start_leads)?.push(
            self.inner
                .cursor()
                .saturating_sub(self.inner.consumed_timeline_sample()),
        );
        self.inner.start()
    }
    fn pause(&mut self) -> io::Result<()> {
        self.inner.pause()
    }
    fn finish(&mut self) -> io::Result<bool> {
        self.inner.finish()
    }
    fn drained(&self) -> io::Result<bool> {
        self.inner.drained()
    }
    fn poll_loss(&mut self) -> Option<LossCause> {
        self.inner.poll_loss()
    }
    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap> {
        self.inner.recover(cause)
    }
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        self.inner.reprime_at(timeline_sample)
    }
    fn totals(&self) -> SinkTotals {
        self.inner.totals()
    }
    fn device_rate(&self) -> u32 {
        self.inner.device_rate()
    }
    fn playback_delay_micros(&self) -> u64 {
        self.inner.playback_delay_micros()
    }
    fn frames_per_callback(&self) -> u64 {
        self.inner.frames_per_callback()
    }
    fn describe(&self) -> String {
        self.inner.describe()
    }
    fn take_reports(&mut self) -> Vec<Diagnostic> {
        self.inner.take_reports()
    }
}

/// A source whose batches the test thread hands over one at a time.
struct HandFedSource {
    inner: lycoris_audio::playback_service::ChannelRequestSource,
    /// Batches the source has released, so a test can wait for consumption.
    released: Arc<AtomicU64>,
}

impl AudioRequestSource for HandFedSource {
    fn next_tick(&mut self) -> Option<TickAudioRequests> {
        let batch = self.inner.next_tick()?;
        self.released.fetch_add(1, Ordering::Release);
        Some(batch)
    }
    fn finished(&self) -> bool {
        self.inner.finished()
    }
}

fn fast_config(block_frames: usize) -> ServiceConfig {
    ServiceConfig {
        block_frames,
        poll_interval: Duration::from_micros(200),
        ..ServiceConfig::default()
    }
}

fn play_se(id: u32) -> AudioRequestKind {
    AudioRequestKind::Se(AudioRequest::PlaySe(PlaySe {
        bank: 9,
        id,
        packed: 0,
        positional: false,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: 0x70,
            p7: 0x40,
            p8: 0,
        },
    }))
}

/// Wait for `predicate`, or fail with `what`.
fn wait_for(what: &str, mut predicate: impl FnMut() -> bool) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if predicate() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Err(other(format!("timed out waiting for {what}")))
}

// --- 1. request scheduling by tick ------------------------------------------

/// EOF can arrive before the prime threshold. Start only after actual PCM is
/// queued, then deliver every sample, including the partial final callback.
#[test]
fn short_sources_prime_before_start_and_drain_every_committed_frame() -> io::Result<()> {
    for ticks in [0u64, 1, 2, 4, 12] {
        let source = RecordedRequestSource::new(
            (0..ticks)
                .map(|tick| TickAudioRequests::empty(tick, 1))
                .collect(),
            ENGINE_TICK_RATE,
            1,
        )
        .free_running();
        let (sink, _) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?);
        let starts = Arc::clone(&sink.start_leads);
        let service =
            AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
        let report = service.join()?;
        let expected_starts = if ticks == 0 {
            Vec::new()
        } else {
            vec![ticks.min(4) * 800]
        };
        assert_eq!(*locked(&starts)?, expected_starts);
        assert_eq!(report.totals.rendered_frames, ticks * 800);
        assert_eq!(report.diagnostics.blocks_submitted, ticks);
        assert_eq!(report.totals.missing_frames, 0);
        assert_eq!(report.final_positions.sample, ticks * 800);
        if ticks == 1 {
            assert!(report.totals.completion_silence_frames > 0);
        }
    }
    Ok(())
}

/// Every published tick is rendered exactly once, in order, at the sample the
/// integer rational puts it at — and a request that arrives for a tick already
/// rendered is counted late instead of being played in the wrong place.
#[test]
fn requests_are_scheduled_by_the_tick_that_ran_them() -> io::Result<()> {
    let ticks = 120u64;
    let mut batches: Vec<TickAudioRequests> = (0..ticks)
        .map(|tick| TickAudioRequests {
            tick,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: if tick == 17 || tick == 80 {
                vec![TickAudioRequest {
                    tick,
                    order: 0,
                    kind: play_se(1),
                }]
            } else {
                Vec::new()
            },
        })
        .collect();
    // One request for a tick the schedule has long passed. It is late by
    // definition and must be counted as exactly that.
    batches.push(TickAudioRequests {
        tick: 5,
        generation: 1,
        sync_count: 1.0,
        pause: Default::default(),
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
        bgm_precommitted: false,
        requests: vec![TickAudioRequest {
            tick: 5,
            order: 1,
            kind: play_se(2),
        }],
    });

    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    let report = service.join()?;

    let submitted: Vec<&_> = report
        .ticks
        .iter()
        .filter(|record| !record.silent_replay)
        .collect();
    assert_eq!(submitted.len(), ticks as usize);
    for (index, record) in submitted.iter().enumerate() {
        assert_eq!(record.tick, index as u64);
        // 60/1 at 48 kHz is exactly 800 frames a tick, with no drift.
        assert_eq!(record.start_sample, index as u64 * 800);
        assert_eq!(record.frames, 800);
        assert_eq!(record.generation, 1);
    }
    assert_eq!(report.diagnostics.blocks_rendered, ticks);
    assert_eq!(report.diagnostics.timeline_frames_submitted, ticks * 800);
    assert_eq!(report.diagnostics.late_se, 1);
    // Lateness is not starvation and not an underrun.
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.diagnostics.late_bgm, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    Ok(())
}

// --- 2. the clock ------------------------------------------------------------

/// The published clock never goes backwards, its tick is the tick its sample
/// falls in, and it stays behind what has been submitted.
#[test]
fn the_published_clock_is_monotonic_and_maps_onto_ticks() -> io::Result<()> {
    let ticks = 200u64;
    let batches: Vec<TickAudioRequests> = (0..ticks)
        .map(|tick| TickAudioRequests::empty(tick, 1))
        .collect();
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(30);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    let clock = service.clock();
    assert_eq!(clock.sample_rate(), 48_000);

    let mut previous = clock.reading();
    let mut samples = 0u64;
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let reading = clock.reading();
        assert!(
            reading.playback_sample >= previous.playback_sample,
            "the audio clock went backwards: {} then {}",
            previous.playback_sample,
            reading.playback_sample
        );
        assert!(reading.tick >= previous.tick);
        // The tick is the one the sample falls in, and the fraction is inside it.
        assert_eq!(reading.tick, reading.playback_sample / 800);
        assert!((0.0..1.0).contains(&reading.tick_fraction));
        // Nothing is ever claimed audible that has not been handed over.
        assert!(reading.playback_sample <= reading.consumed_sample);
        previous = reading;
        samples += 1;
        if matches!(
            service.state(),
            ServiceState::Stopped | ServiceState::Failed
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(samples > 10, "the clock was sampled {samples} times");
    let report = service.join()?;
    // The uncertainty is stated, never zero: one modelled callback plus one
    // block, and it bounds a device-clock prediction only.
    assert!(report.final_clock.uncertainty_frames >= 800);
    assert_eq!(report.final_clock.sample_rate, 48_000);
    assert!(report.final_clock.playback_sample <= ticks * 800);
    Ok(())
}

// --- 4. generations ----------------------------------------------------------

/// Work from a generation the service has left behind is refused, never played
/// late; a seek that does not carry a new generation is refused too.
#[test]
fn a_stale_generation_is_refused_and_never_played() -> io::Result<()> {
    // The sink itself refuses a block rendered for another generation.
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let block = vec![[0i16; 2]; 800];
    assert!(sink.submit(sink.generation(), &block).is_ok());
    assert!(sink.submit(sink.generation() + 1, &block).is_err());
    assert!(sink.submit(0, &block).is_err());

    // The service refuses a batch from a generation it has left behind, and
    // counts the requests it did not schedule.
    let mut batches: Vec<TickAudioRequests> = (0..40)
        .map(|tick| TickAudioRequests::empty(tick, 1))
        .collect();
    batches.push(TickAudioRequests {
        tick: 40,
        generation: 7,
        sync_count: 1.0,
        pause: Default::default(),
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
        bgm_precommitted: false,
        requests: vec![
            TickAudioRequest {
                tick: 40,
                order: 0,
                kind: play_se(1),
            },
            TickAudioRequest {
                tick: 40,
                order: 1,
                kind: play_se(2),
            },
        ],
    });
    batches.extend((41..60).map(|tick| TickAudioRequests::empty(tick, 1)));
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    // A seek must carry a newer generation; reusing one is refused.
    service.seek(10, 1)?;
    wait_for("the refused seek to be counted", || {
        service.diagnostics().seeks_refused == 1
    })?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.stale_batches_refused, 1);
    assert_eq!(report.diagnostics.stale_requests_refused, 2);
    assert_eq!(report.diagnostics.seeks_refused, 1);
    assert_eq!(report.diagnostics.seeks, 0);
    // A refused batch is not a late one, and not silence.
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.final_generation, 1);
    Ok(())
}

// --- 5. counter separation ---------------------------------------------------

/// A stalled block producer becomes a **device underrun** and nothing else.
///
/// The fault is on the producer: it stops rendering for long enough that the
/// queue's lead is consumed. Nothing tells the counters what to say — the
/// device's own missing-frame count rises, the late counters do not, and the
/// starvation counter does not.
#[test]
fn a_stalled_producer_is_an_underrun_and_not_a_late_event() -> io::Result<()> {
    let batches: Vec<TickAudioRequests> = (0..90)
        .map(|tick| TickAudioRequests::empty(tick, 1))
        .collect();
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let config = ServiceConfig {
        faults: FaultInjection {
            // Long enough to outlast the eight-block priming lead.
            stall_after_tick: Some(20),
            stall_blocks: 60,
            clamp_queue_device_frames: None,
        },
        ..fast_config(800)
    };
    let service = AudioPlaybackService::start(config, AudioAssets::default(), source, sink)?;
    let report = service.join()?;

    assert_eq!(report.diagnostics.injected_faults, 1);
    assert!(
        report.totals.missing_frames > 0,
        "the stalled producer did not starve the modelled device"
    );
    assert_eq!(
        report.diagnostics.device_underrun_frames,
        report.totals.missing_frames
    );
    assert!(report.diagnostics.device_underrun_chunks > 0);
    // Three counters, and an underrun feeds neither of the other two.
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.late_bgm, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.diagnostics.device_gaps, 0);
    Ok(())
}

/// A clamped queue is backpressure, not loss: the block is retained and
/// submitted intact once room appears, so every tick still reaches the sink.
#[test]
fn backpressure_retains_the_block_rather_than_dropping_it() -> io::Result<()> {
    let ticks = 60u64;
    let batches: Vec<TickAudioRequests> = (0..ticks)
        .map(|tick| TickAudioRequests::empty(tick, 1))
        .collect();
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    // Room for two blocks only, against a lead bound of eight.
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    sink.clamp_queue_to = Some(1_600);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_rendered, ticks);
    assert_eq!(report.diagnostics.blocks_submitted, ticks);
    assert_eq!(report.diagnostics.timeline_frames_submitted, ticks * 800);
    assert!(
        report.diagnostics.backpressure_retries > 0,
        "the clamped queue never actually refused a block"
    );
    Ok(())
}

/// A minimal finite SE bank, using the same SEQW layout as `sequencer.rs`'s
/// synthetic fixtures: one instrument, one note and three audible ADPCM blocks.
fn retry_test_bank() -> io::Result<SeBank> {
    retry_test_bank_with_track([60, 4, 127, 0xb0, 0, 0x7f, 0])
}

fn retry_test_bank_with_track(track: [u8; 7]) -> io::Result<SeBank> {
    let mut bytes = vec![0u8; 0xb0];
    bytes[..4].copy_from_slice(b"SEQW");
    for (at, value) in [
        (0x04, 0x40u32), // WAV offset
        (0x14, 0x30),    // ADPCM bytes
        (0x20, u32::MAX),
        (0x24, 8),    // indexed bank's first record
        (0x28, 0x18), // sequence record size
        (0x34, 4),    // track offset relative to record + 0x0c
        (0x44, 0x70), // WAV block size
        (0x48, 0x40), // WAV header and instrument
        (0x4c, 0x20), // instrument bytes
        (0x54, 0x30), // ADPCM bytes
        (0x58, 0x0001_0001),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    // Tempo 75 advances one sequence tick on the first engine frame. A gate
    // of four avoids keying off before the first PCM block is rendered; the
    // three-block ADPCM body still finishes within that first PCM block.
    bytes[0x30..0x34].copy_from_slice(&[64, 1, 75, 1]); // priority/tracks/tempo/gate mode
    bytes[0x38..0x3f].copy_from_slice(&track);
    bytes[0x40..0x44].copy_from_slice(b"WAV ");
    bytes[0x60..0x62].copy_from_slice(&0x20u16.to_le_bytes());
    bytes[0x64..0x66].copy_from_slice(&(-1i16).to_le_bytes()); // final zone
    bytes[0x6c..0x72].copy_from_slice(&[0, 127, 0, 127, 64, 64]);
    for (index, block) in bytes[0x80..].as_chunks_mut::<16>().0.iter_mut().enumerate() {
        block.fill(0x77);
        block[0] = 0; // predictor 0, shift 0: audibly nonzero
        block[1] = u8::from(index == 2); // final block ends the sample
    }
    SeBank::load(9, "dual retry fixture", bytes)
}

#[test]
fn a_retried_primary_block_delivers_its_current_secondary_mix_exactly_once() -> io::Result<()> {
    let ticks = 8u64;
    // Exercise both an interior block and the final block before EOF/drain.
    for refused_tick in [1, ticks - 1] {
        let batches = (0..ticks)
            .map(|tick| {
                let mut kind = play_se(0);
                if let AudioRequestKind::Se(AudioRequest::PlaySe(request)) = &mut kind {
                    request.params.p6 = 32 + tick as u8 * 8;
                }
                TickAudioRequests {
                    tick,
                    generation: 1,
                    sync_count: 1.0,
                    pause: Default::default(),
                    bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
                    bgm_precommitted: false,
                    requests: vec![TickAudioRequest {
                        tick,
                        order: 0,
                        kind,
                    }],
                }
            })
            .collect();
        let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
        let (mut sink, primary) = RecordingSink::new(
            SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40),
        );
        let secondary = Arc::new(Mutex::new(Vec::new()));
        sink.secondary_log = Some(Arc::clone(&secondary));
        sink.reject_once_at = Some(refused_tick * 800);
        let refusals = Arc::clone(&sink.forced_refusals);
        let mut assets = AudioAssets::default();
        assets.banks.insert(retry_test_bank()?);
        let config = ServiceConfig {
            dual_voice_lane: true,
            ..fast_config(800)
        };
        let report = AudioPlaybackService::start(config, assets, source, sink)?.join()?;

        assert_eq!(refusals.load(Ordering::Relaxed), 1);
        assert!(report.diagnostics.backpressure_retries > 0);
        assert_eq!(report.diagnostics.blocks_rendered, ticks);
        assert_eq!(report.diagnostics.blocks_submitted, ticks);
        assert_eq!(report.diagnostics.timeline_frames_submitted, ticks * 800);
        let first = locked(&primary)?;
        let second = locked(&secondary)?;
        assert_eq!(first.len(), ticks as usize);
        for (tick, (generation, block)) in first.iter().enumerate() {
            let peak = block
                .iter()
                .flatten()
                .map(|sample| i32::from(*sample).abs())
                .max()
                .unwrap_or(0);
            assert_eq!(*generation, 1, "tick {tick}");
            assert_eq!(block.len(), 800, "tick {tick}");
            assert!(
                peak > 0,
                "tick {tick} must contain the fixture's audible SE"
            );
        }
        assert!(first.windows(2).all(|pair| pair[0].1 != pair[1].1));
        assert_eq!(
            *first, *second,
            "every accepted tick must keep its paired PCM"
        );
    }
    Ok(())
}

// --- 6. pause and resume -----------------------------------------------------

/// Pausing stops the clock and stops claiming anything is audible; resuming
/// continues from the same position with no gap and no lost tick.
#[test]
fn pause_holds_the_clock_and_resume_continues_from_it() -> io::Result<()> {
    let ticks = 240u64;
    let (sender, channel) = channel_source();
    let released = Arc::new(AtomicU64::new(0));
    let source = HandFedSource {
        inner: channel,
        released: Arc::clone(&released),
    };
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(10);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    let clock = service.clock();

    for batch in (0..120).map(|tick| TickAudioRequests::empty(tick, 1)) {
        sender.send(batch)?;
    }
    wait_for("the run to start playing", || {
        clock.position_frames().is_some_and(|frames| frames > 0)
    })?;

    service.pause()?;
    wait_for("the pause to take effect", || {
        matches!(service.state(), ServiceState::Paused)
    })?;
    // A paused service claims nothing is audible, and the position holds.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(clock.position_frames(), None);
    let held = clock.reading().playback_sample;
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(clock.reading().playback_sample, held);
    assert!(matches!(service.state(), ServiceState::Paused));

    service.resume()?;
    wait_for("the clock to move again", || {
        clock.reading().playback_sample > held
    })?;
    for batch in (120..ticks).map(|tick| TickAudioRequests::empty(tick, 1)) {
        sender.send(batch)?;
    }
    sender.close();
    let report = service.join()?;

    // Every tick was rendered once, in order, and the pause cost none of them.
    let rendered: Vec<u64> = report
        .ticks
        .iter()
        .filter(|record| !record.silent_replay)
        .map(|record| record.tick)
        .collect();
    assert_eq!(rendered, (0..ticks).collect::<Vec<_>>());
    assert_eq!(report.diagnostics.timeline_frames_submitted, ticks * 800);
    // A pause is not an outage: nothing was discarded and no gap was reported.
    assert_eq!(report.diagnostics.device_gaps, 0);
    assert_eq!(report.diagnostics.seeks, 0);
    assert!(!report.final_clock.playing);
    Ok(())
}

// --- 8. lazy residency ------------------------------------------------------

/// Batches over `0..ticks`, with each `(tick, kind)` placed on its own tick.
fn batches_with(ticks: u64, placed: &[(u64, AudioRequestKind)]) -> Vec<TickAudioRequests> {
    (0..ticks)
        .map(|tick| TickAudioRequests {
            tick,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: placed
                .iter()
                .filter(|(at, _)| *at == tick)
                .enumerate()
                .map(|(order, (at, kind))| TickAudioRequest {
                    tick: *at,
                    order,
                    kind: kind.clone(),
                })
                .collect(),
        })
        .collect()
}

/// The EE tick waits while IOP blocks continue. A named loader refusal
/// releases the set/play pair in original order.
#[test]
fn a_held_request_preserves_domain_order_without_displacing_ticks() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Bgm(25))?;
    let placed = vec![
        (
            10u64,
            AudioRequestKind::Bgm(BgmRequest::Set(BgmInfo {
                bank: 2,
                music: 25,
                volume: 25_000,
                field_08: 0,
                field_0c: 0,
                flags: 0,
            })),
        ),
        (11, AudioRequestKind::Bgm(BgmRequest::Play { bank: 2 })),
        (12, play_se(1)),
    ];
    let source =
        RecordedRequestSource::new(batches_with(40, &placed), ENGINE_TICK_RATE, 1).free_running();
    // Observe the held EE boundary at the actual rate. An overloaded 40x debug
    // sink can underrun past it before the test delivers its named refusal.
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let config = ServiceConfig {
        asset_hold_ticks: 120,
        ..fast_config(800)
    };
    let service = AudioPlaybackService::start_with_inbox(
        config,
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    wait_for("render to stop at the pending BGM set", || {
        service.clock().reading().tick == 10
    })?;
    delivery.send(AssetEvent::Unavailable {
        key: AssetKey::Bgm(25),
        reason: "test loader refusal".to_owned(),
    })?;
    let report = service.join()?;

    assert_eq!(report.diagnostics.assets_late, 0);
    assert_eq!(report.diagnostics.late_bgm, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert_eq!(report.diagnostics.assets_unavailable, 1);
    assert_eq!(report.final_positions.tick, 40);
    assert!(report.diagnostics.blocks_rendered >= 40);
    Ok(())
}

#[test]
fn cold_reconstruction_discards_history_and_resumes_identical_pcm() -> io::Result<()> {
    let target = 3;
    let total = 8;
    let batches = batches_with(
        total,
        &(0..total)
            .map(|tick| (tick, play_se(0)))
            .collect::<Vec<_>>(),
    );
    let make_assets = || -> io::Result<AudioAssets> {
        let mut assets = AudioAssets::default();
        assets.banks.insert(retry_test_bank()?);
        Ok(assets)
    };
    let make_sink = || -> io::Result<(RecordingSink, SubmissionLog)> {
        Ok(RecordingSink::new(
            SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40),
        ))
    };
    let (sink, reference) = make_sink()?;
    let uninterrupted =
        RecordedRequestSource::new(batches.clone(), ENGINE_TICK_RATE, 1).free_running();
    AudioPlaybackService::start(fast_config(800), make_assets()?, uninterrupted, sink)?.join()?;
    let (sender, source, _) = session_publication_channel(1);
    let (sink, restored) = make_sink()?;
    let service = AudioPlaybackService::start(fast_config(800), make_assets()?, source, sink)?;
    let control = service.control();
    let complete = control.reconstruct_until(target)?;
    for batch in batches.iter().take(target as usize) {
        sender.send_batch(batch.clone())?;
    }
    complete
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert!(
        locked(&restored)?.is_empty(),
        "historical PCM must never reach the sink"
    );
    assert_eq!(service.state(), ServiceState::Paused);
    for batch in batches.into_iter().skip(target as usize) {
        sender.send_batch(batch)?;
    }
    sender.close();
    control.resume()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_replayed_silently, target);
    assert_eq!(report.diagnostics.blocks_submitted, total - target);
    let expected = locked(&reference)?;
    let actual = locked(&restored)?;
    assert!(
        actual
            .iter()
            .flat_map(|(_, block)| block)
            .flatten()
            .any(|sample| *sample != 0)
    );
    assert_eq!(
        actual.iter().map(|(_, block)| block).collect::<Vec<_>>(),
        expected
            .iter()
            .skip(target as usize)
            .map(|(_, block)| block)
            .collect::<Vec<_>>()
    );
    Ok(())
}

fn looping_test_bank(wave: [u8; 3]) -> io::Result<SeBank> {
    let mut bytes = vec![0u8; 0xb0];
    bytes[..4].copy_from_slice(b"SEQW");
    for (at, value) in [
        (0x04, 0x40u32), // WAV offset
        (0x14, 0x30),    // ADPCM bytes
        (0x20, u32::MAX),
        (0x24, 8),    // indexed bank's first record
        (0x28, 0x18), // sequence record size
        (0x34, 4),    // track offset relative to record + 0x0c
        (0x44, 0x70), // WAV block size
        (0x48, 0x40), // WAV header and instrument
        (0x4c, 0x20), // instrument bytes
        (0x54, 0x30), // ADPCM bytes
        (0x58, 0x0001_0001),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    // Tempo 75 advances one sequence tick on the first engine frame. The
    // long note keeps this three-block ADPCM loop sounding across many Runs.
    bytes[0x30..0x34].copy_from_slice(&[64, 1, 75, 1]); // priority/tracks/tempo/gate mode
    bytes[0x38..0x3f].copy_from_slice(&[60, 127, 127, 0xb0, 0, 0x7f, 0]);
    bytes[0x40..0x44].copy_from_slice(b"WAV ");
    bytes[0x60..0x62].copy_from_slice(&0x20u16.to_le_bytes());
    bytes[0x64..0x66].copy_from_slice(&(-1i16).to_le_bytes()); // final zone
    bytes[0x6c..0x72].copy_from_slice(&[0, 127, 0, 127, 64, 64]);
    for (index, block) in bytes[0x80..].as_chunks_mut::<16>().0.iter_mut().enumerate() {
        block.fill(wave[index]);
        block[0] = 0; // predictor 0, shift 0: audibly nonzero
        block[1] = if index == 0 {
            4
        } else if index == 2 {
            3
        } else {
            0
        }; // final block repeats from the first block
    }
    SeBank::load(9, "dual retry fixture", bytes)
}

fn dual_voice_recording_sink() -> io::Result<(RecordingSink, SubmissionLog, SubmissionLog)> {
    let (mut sink, primary) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8192)?.with_consume_speed(40));
    let secondary = Arc::new(Mutex::new(Vec::new()));
    sink.secondary_log = Some(Arc::clone(&secondary));
    Ok((sink, primary, secondary))
}

fn keyed_voice_fixture() -> VoiceRequest {
    let mut voice = VoiceRequest::new(1, 1).unwrap();
    voice.key = 0x2123_4567;
    voice
}

fn keyed_voice_stop(tick: u64) -> TickAudioRequest {
    TickAudioRequest {
        tick,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::StopSe {
            key: 0x2123_4567,
            mask: 0x7fff_ffff,
            fade: 6,
        }),
    }
}

fn pause_voice_worker(service: &AudioPlaybackService) -> io::Result<()> {
    service.pause()?;
    wait_for("the voice worker pause acknowledgment", || {
        service.state() == ServiceState::Paused
    })
}

/// Keep the admitted publication prefix identical to the reference. Paused
/// intake is bounded by the ordinary lead, and future tick controls are part
/// of the semantic voice hash even when every control value is unchanged.
fn render_voice_prefix(
    service: &AudioPlaybackService,
    sender: &AudioRequestSender,
    generation: u64,
    from: u64,
    total: u64,
) -> io::Result<()> {
    let mut rendered = service.diagnostics().blocks_rendered;
    for tick in from..total {
        // The first Run already carries the re-emitted Stop and is fenced.
        if tick != from {
            sender.send(TickAudioRequests::empty(tick, generation))?;
        }
        service.resume()?;
        wait_for("exactly the next committed voice block", || {
            service.diagnostics().blocks_rendered > rendered
        })?;
        pause_voice_worker(service)?;
        rendered += 1;
        assert_eq!(
            service.diagnostics().blocks_rendered,
            rendered,
            "one-Run admission must not add an unrecorded IOP hold or future EE block"
        );
    }
    sender.close();
    service.resume()
}

/// An independently driven timeline receives the already resolved operation
/// order. Its PCM does not depend on service hold dispatch or source receipts.
fn assert_dual_voice_seek_continuation(
    report: &ServiceReport,
    primary: &SubmissionLog,
    secondary: &SubmissionLog,
    voice: VoiceRequest,
    admission: u64,
    target: u64,
    total: u64,
    first: &[u8],
    second: &[u8],
) -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(|error| other(error.to_string()))?;
    timeline
        .voice_library_mut()
        .insert(voice.alias, first.to_vec());
    timeline
        .arm_secondary_voice_lane()
        .insert(voice.alias, second.to_vec());
    timeline.submit_voice(ScheduledVoice {
        tick: admission,
        order: 0,
        request: voice,
    });
    timeline.submit_se(ScheduledRequest {
        tick: admission,
        order: 1,
        request: AudioRequest::StopSe {
            key: voice.key,
            mask: 0x7fff_ffff,
            fade: 6,
        },
    });
    let banks = SeBankSet::new();
    let mut raw_first = vec![0; 1600];
    let mut raw_second = vec![0; 1600];
    let mut expected_first = Vec::new();
    let mut expected_second = Vec::new();
    let mut expected_futures = Vec::new();
    for _ in 0..total {
        timeline.render_tick_dual(&banks, &mut raw_first, Some(&mut raw_second))?;
        expected_first.push(
            raw_first
                .chunks_exact(2)
                .map(|pair| [pair[0], pair[1]])
                .collect::<Vec<_>>(),
        );
        expected_second.push(
            raw_second
                .chunks_exact(2)
                .map(|pair| [pair[0], pair[1]])
                .collect::<Vec<_>>(),
        );
        expected_futures.push(timeline.voice_future_digest());
    }
    for (actual, expected) in [(primary, &expected_first), (secondary, &expected_second)] {
        let actual = locked(actual)?
            .iter()
            .filter(|(generation, _)| *generation == report.final_generation)
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            expected[target as usize..],
            "retained producer/hold ordering changed post-seek PCM"
        );
        assert!(actual.iter().flatten().any(|frame| *frame != [0, 0]));
    }
    assert_ne!(
        expected_first[admission as usize], expected_second[admission as usize],
        "the two physical source bodies must be distinct, audible PCM witnesses"
    );
    for tick in report
        .ticks
        .iter()
        .filter(|tick| tick.generation == report.final_generation && !tick.silent_replay)
    {
        if tick.tick >= admission {
            assert_eq!(
                tick.voice_future, expected_futures[tick.tick as usize],
                "native future at rendered tick{}",
                tick.tick
            );
        }
    }
    assert_eq!(report.final_positions.tick, total);
    assert_eq!(
        report.final_voice_future.digest,
        timeline.voice_future_digest()
    );
    assert!(report.final_voice_future.pending.is_empty() && report.final_voice_holds.is_empty());
    for lane in [
        &report.final_voice_future.primary,
        report.final_voice_future.secondary.as_ref().unwrap(),
    ] {
        assert!(
            lane.sources.is_empty() && lane.sequences.is_empty(),
            "zero landing must be followed by actual source retirement"
        );
    }
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    Ok(())
}

#[test]
fn held_voice_play_survives_seek_and_its_keyed_stop_cannot_overtake_either_lane() -> io::Result<()>
{
    let voice = keyed_voice_fixture();
    let first = looping_test_bank([0x77, 0x25, 0xb3])?.bytes().to_vec();
    let second = looping_test_bank([0x31, 0x43, 0x65])?.bytes().to_vec();
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(voice.alias))?;
    delivery.pending(AssetKey::VoiceSecondary(voice.alias))?;
    let (sender, source) = channel_source();
    let released = Arc::new(AtomicU64::new(0));
    let source = HandFedSource {
        inner: source,
        released: Arc::clone(&released),
    };
    let (sink, primary, secondary) = dual_voice_recording_sink()?;
    let service = AudioPlaybackService::start_with_inbox(
        fast_config(800),
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    for tick in 0..4 {
        let mut batch = TickAudioRequests::empty(tick, 1);
        if tick == 2 {
            batch.requests.push(TickAudioRequest {
                tick,
                order: 5,
                kind: AudioRequestKind::Voice(voice),
            });
        }
        if tick == 3 {
            batch.requests.push(keyed_voice_stop(tick));
        }
        sender.send(batch)?;
    }
    wait_for("both original producers to enter the held queue", || {
        released.load(Ordering::Acquire) == 4 && service.diagnostics().blocks_rendered >= 2
    })?;
    pause_voice_worker(&service)?;
    assert_eq!(service.diagnostics().blocks_rendered, 2);
    service.seek(3, 2)?;
    wait_for("the forward seek while both lanes are pending", || {
        service.diagnostics().seeks == 1
    })?;
    pause_voice_worker(&service)?;
    let mut batch = TickAudioRequests::empty(3, 2);
    batch.requests.push(keyed_voice_stop(3));
    sender.send(batch)?;
    wait_for("the destination Stop publication while paused", || {
        released.load(Ordering::Acquire) == 5
    })?;
    service.control().host_holds()?;
    delivery.send(AssetEvent::Voice {
        alias: voice.alias,
        container: first.clone(),
    })?;
    delivery.send(AssetEvent::VoiceSecondary {
        alias: voice.alias,
        container: second.clone(),
    })?;
    wait_for("both real preparation receipts at the destination", || {
        service.diagnostics().assets_loaded == 2
    })?;
    render_voice_prefix(&service, &sender, 2, 3, 14)?;
    let report = service.join()?;
    assert_eq!(report.final_generation, 2);
    assert_eq!(
        report.seeks[0].replayed_requests, 0,
        "an unresolved producer survives in its own held queue"
    );
    assert_eq!(
        report
            .voice_completion_receipts
            .iter()
            .filter(|receipt| matches!(receipt.state, VoicePreparationState::Ready { .. }))
            .map(|receipt| receipt.observed_tick)
            .collect::<Vec<_>>(),
        [3, 3]
    );
    assert_dual_voice_seek_continuation(
        &report, &primary, &secondary, voice, 3, 3, 14, &first, &second,
    )
}

fn in_game_pause_batches(total: u64, generation: u64, from: u64) -> Vec<TickAudioRequests> {
    let mut batches = batches_with(total, &[(0, play_se(0))]);
    for batch in &mut batches {
        batch.generation = generation;
        batch.pause = lycoris_engine::world::audio::InGameAudioPause {
            scene_held: (4..16).contains(&batch.tick),
            master_volume: if (4..12).contains(&batch.tick) {
                0x17ff
            } else {
                0x3fff
            },
        };
    }
    batches.into_iter().skip(from as usize).collect()
}

fn in_game_pause_assets() -> io::Result<AudioAssets> {
    let mut assets = AudioAssets::default();
    assets.banks.insert(looping_test_bank([0x77, 0x25, 0xb3])?);
    Ok(assets)
}

#[test]
fn a_seek_into_in_game_pause_reproduces_continuing_pcm() -> io::Result<()> {
    let total = 24;
    let target = 8;
    let make_sink = || -> io::Result<(RecordingSink, SubmissionLog)> {
        Ok(RecordingSink::new(
            SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40),
        ))
    };
    let (sink, reference) = make_sink()?;
    let source =
        RecordedRequestSource::new(in_game_pause_batches(total, 1, 0), ENGINE_TICK_RATE, 1)
            .free_running();
    AudioPlaybackService::start(fast_config(800), in_game_pause_assets()?, source, sink)?.join()?;

    let (sender, source) = channel_source();
    let (sink, restored) = make_sink()?;
    let service =
        AudioPlaybackService::start(fast_config(800), in_game_pause_assets()?, source, sink)?;
    for batch in in_game_pause_batches(18, 1, 0) {
        sender.send(batch)?;
    }
    wait_for("paused PCM to render before a backward seek", || {
        service.diagnostics().blocks_rendered >= 18
    })?;
    service.seek(target, 2)?;
    wait_for("the seek into pause to complete", || {
        service.diagnostics().seeks == 1
    })?;
    for batch in in_game_pause_batches(total, 2, target) {
        sender.send(batch)?;
    }
    sender.close();
    let report = service.join()?;
    let expected = locked(&reference)?;
    let actual = locked(&restored)?;
    assert_eq!(
        actual
            .iter()
            .filter(|(generation, _)| *generation == 2)
            .map(|(_, block)| block)
            .collect::<Vec<_>>(),
        expected
            .iter()
            .skip(target as usize)
            .map(|(_, block)| block)
            .collect::<Vec<_>>(),
    );
    for (_, block) in &expected[4..16] {
        assert!(
            block.iter().any(|frame| *frame != [0, 0]),
            "scene hold must continue existing SE"
        );
    }
    assert!(
        expected[4].1 != expected[5].1,
        "the loop must advance during scene hold"
    );
    assert_eq!(report.seeks[0].replayed_ticks, target);
    assert_eq!(report.seeks[0].replayed_requests, 1);
    Ok(())
}

// Bounded transport fixtures carry already-produced PCM. They qualify neither
// a retail SAC body nor a native decoder receipt; the source-owner tests do so.
fn native_transport_span(
    service_serial: u64,
    tick: u64,
    serial: u64,
    frames: usize,
) -> io::Result<lycoris_engine::bgm_source::BgmOutputSpan> {
    use lycoris_engine::bgm_source::{BgmOutputSpan, BgmToken};
    use lycoris_formats::sac::{pcm_window::OutputMarker, work};
    let identity = work::SourceIdentity {
        version: work::VERSION,
        bytes: 1024,
        sha256: [0x51; 32],
        table_hashes: [[0x11; 32], [0x22; 32], [0x33; 32]],
        profile_hash: [0x44; 32],
        model_offset: 0x20,
        model_bytes: 0x10,
        first_frame: 0x40,
        frame_count: 1,
        final_sequence: 0,
        final_samples: 1024,
        loop_sequence: u16::MAX,
        loop_samples: 0,
        loop_cursor: None,
        joint_stereo: false,
    };
    let pcm: Arc<[[i16; 2]]> = (0..frames)
        .map(|index| {
            let seed = index as i32 + serial as i32 * 97;
            [
                ((seed * 13) % 10000 - 5000) as i16,
                ((seed * 23) % 14000 - 7000) as i16,
            ]
        })
        .collect::<Vec<_>>()
        .into();
    let source_frame_start = (serial - 1) * 1024;
    let ring_before = (source_frame_start * 4 % work::RING_BYTES as u64) as u32;
    let span = BgmOutputSpan {
        token: BgmToken {
            reset_id: 1,
            source_incarnation: 1,
            slot_incarnation: 1,
            request_serial: 1,
        },
        source_identity: identity.clone(),
        ee_tick: tick,
        iop_frame: service_serial,
        service_serial,
        span_serial: serial,
        source_rate: 48000,
        ring_before,
        ring_after: ((ring_before as usize + frames * 4) % work::RING_BYTES) as u32,
        source_frame_start,
        sha256: work::pcm_hash(&pcm),
        pcm,
        provenance: vec![work::PcmOrigin {
            origin: Some(work::FrameOrigin {
                identity,
                serial,
                sequence: 0,
                loop_cycle: 0,
                marker: OutputMarker::Ordinary,
            }),
            start: 0,
            frames: frames as u16,
        }],
    };
    span.validate()?;
    Ok(span)
}

fn native_transport_batch(
    attachment: u64,
    serial: u64,
    tick: u64,
    output: Vec<lycoris_engine::bgm_source::BgmOutputSpan>,
) -> io::Result<lycoris_engine::bgm_service::BgmCommittedBatch> {
    use lycoris_engine::bgm_control::{
        BgmController, BgmEffect, BgmOrigin, QualifiedBgmInit, StampedBgmEffect,
    };
    use lycoris_engine::bgm_source::{BgmBoundary, BgmBoundaryKind};
    let mut control = BgmController::new(QualifiedBgmInit::usa_small_ring(false))
        .map_err(|error| other(error.to_string()))?
        .snapshot();
    // Source PCM is already latched. Register 0 must not apply another gain.
    control.register = 0;
    control.next_serial = serial + 1;
    control.last_boundary = BgmBoundary {
        ee_tick: tick,
        iop_frame: serial,
        service_serial: serial,
        kind: BgmBoundaryKind::Service,
    };
    control
        .validate()
        .map_err(|error| other(error.to_string()))?;
    Ok(lycoris_engine::bgm_service::BgmCommittedBatch {
        session_generation: attachment,
        ee_tick: tick,
        service_serial: serial,
        effects: Arc::from([StampedBgmEffect {
            effect_serial: serial,
            origin: BgmOrigin {
                tick,
                ..Default::default()
            },
            boundary: control.last_boundary,
            token: None,
            effect: BgmEffect::Register { register: 0 },
        }]),
        control,
        output: output.into(),
        sound_output: None,
    })
}

fn native_transport_publication(
    generation: u64,
    batch: lycoris_engine::bgm_service::BgmCommittedBatch,
) -> EngineAudioPublication {
    EngineAudioPublication {
        tick: batch.ee_tick,
        generation,
        sync: 1.0,
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::NativeCommitted(batch),
        ..Default::default()
    }
}

fn native_master_pcm(pcm: &[[i16; 2]]) -> Vec<[i16; 2]> {
    pcm.iter()
        .map(|frame| frame.map(|sample| ((i32::from(sample) * 0x7ffe) >> 15) as i16))
        .collect()
}

fn constant_native_transport_batch(
    serial: u64,
    tick: u64,
) -> io::Result<lycoris_engine::bgm_service::BgmCommittedBatch> {
    let mut span = native_transport_span(serial, tick, serial, 800)?;
    span.pcm = Arc::from(vec![[1200, -900]; 800]);
    span.sha256 = lycoris_formats::sac::work::pcm_hash(&span.pcm);
    native_transport_batch(9, serial, tick, vec![span])
}

/// A callback advances only when the fixture explicitly consumes submitted
/// PCM. Wall time cannot choose source credits or silently eat the test's lead.
struct ControlledBgmSink {
    pcm: SubmissionLog,
    consumed: Arc<AtomicU64>,
    cursor: u64,
    generation: u64,
}

impl BlockSink for ControlledBgmSink {
    fn generation(&self) -> u64 {
        self.generation
    }
    fn cursor(&self) -> u64 {
        self.cursor
    }
    fn consumed_timeline_sample(&self) -> u64 {
        self.consumed.load(Ordering::Acquire).min(self.cursor)
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if generation != self.generation {
            return Err(other("controlled BGM sink received a stale generation"));
        }
        if self.cursor - self.consumed_timeline_sample() + block.len() as u64 > 8192 {
            return Ok(SinkSubmit::default());
        }
        locked(&self.pcm)?.push((generation, block.to_vec()));
        self.cursor += block.len() as u64;
        Ok(SinkSubmit {
            timeline_frames: block.len(),
            device_frames: block.len(),
            clipped: 0,
        })
    }
    fn start(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn poll_loss(&mut self) -> Option<LossCause> {
        None
    }
    fn recover(&mut self, _cause: LossCause) -> io::Result<SinkGap> {
        Err(other("controlled BGM fixture has no device loss"))
    }
    fn reprime_at(&mut self, sample: u64) -> io::Result<SinkGap> {
        let before = self.generation;
        let left = self.consumed_timeline_sample();
        self.generation += 1;
        self.cursor = sample;
        self.consumed.store(sample, Ordering::Release);
        Ok(SinkGap {
            generation_before: before,
            generation_after: self.generation,
            timeline_sample_left: left,
            timeline_sample_resumed_at: sample,
            rate_before: 48000,
            rate_after: 48000,
            ..Default::default()
        })
    }
    fn totals(&self) -> SinkTotals {
        let consumed = self.consumed_timeline_sample();
        SinkTotals {
            output_frames: consumed,
            rendered_frames: consumed,
            ..Default::default()
        }
    }
    fn device_rate(&self) -> u32 {
        48000
    }
    fn playback_delay_micros(&self) -> u64 {
        0
    }
    fn frames_per_callback(&self) -> u64 {
        800
    }
    fn describe(&self) -> String {
        "fixture-controlled native BGM callback".into()
    }
}

fn controlled_bgm_sink() -> (ControlledBgmSink, SubmissionLog, Arc<AtomicU64>) {
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let consumed = Arc::new(AtomicU64::new(0));
    (
        ControlledBgmSink {
            pcm: Arc::clone(&pcm),
            consumed: Arc::clone(&consumed),
            cursor: 0,
            generation: 1,
        },
        pcm,
        consumed,
    )
}

#[test]
fn native_bgm_worker_slow_host_holds_preserve_constant_pcm_without_inserted_zero_blocks()
-> io::Result<()> {
    use lycoris_audio::bgm_output::BgmDeliveryDisposition;
    use lycoris_formats::sac::work;
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            prime_blocks: 1,
            lead_blocks: 1,
            ..fast_config(800)
        },
        AudioAssets::default(),
        source,
        sink,
    )?;
    let control = service.control();
    control.set_host_hold(true);
    let mut first = native_transport_span(1, 0, 1, 800)?;
    first.pcm = Arc::from(vec![[1200, -900]; 800]);
    first.sha256 = work::pcm_hash(&first.pcm);
    let expected = native_master_pcm(&first.pcm);
    sender.publish(&native_transport_publication(
        77,
        native_transport_batch(9, 1, 0, vec![first])?,
    ))?;
    wait_for("the first constant native PCM block", || {
        locked(&pcm).is_ok_and(|p| p.len() == 1)
    })?;
    for serial in 2..=6 {
        consumed.store((serial - 1) * 800, Ordering::Release);
        // Deliberately leave physical delivery empty for more than one field.
        // The old host path inserted an 800-frame zero block in this interval.
        std::thread::sleep(Duration::from_millis(35));
        assert_eq!(locked(&pcm)?.len(), (serial - 1) as usize);
        assert_eq!(service.diagnostics().blocks_rendered, serial - 1);
        let mut span = native_transport_span(serial, 20, serial, 800)?;
        span.pcm = Arc::from(vec![[1200, -900]; 800]);
        span.sha256 = work::pcm_hash(&span.pcm);
        let batch = native_transport_batch(9, serial, 20, vec![span])?;
        let receipt = sender
            .publish_bgm_service(&batch)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| other(e.to_string()))??;
        assert_eq!(receipt.disposition, BgmDeliveryDisposition::Accepted);
        wait_for("the next qualified native hold PCM", || {
            locked(&pcm).is_ok_and(|p| p.len() == serial as usize)
        })?;
        assert_eq!(
            sender
                .publish_bgm_service(&batch)?
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| other(e.to_string()))??
                .disposition,
            BgmDeliveryDisposition::Duplicate
        );
        assert!(locked(&pcm)?.iter().all(|(_, block)| *block == expected));
        assert_eq!(
            link.last_submitted_tick(),
            Some(0),
            "fixed output never publishes an EE Run"
        );
    }
    assert!(control.bgm_delivery_overrun().is_none());
    let holds = control.host_holds()?;
    assert_eq!(holds.iter().map(|hold| hold.frames).sum::<u64>(), 4000);
    control.set_host_hold(false);
    control.stop()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_rendered, 6);
    assert_eq!(report.totals.missing_frames, 0);
    let future = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (
            future.cut.service_serial,
            future.cut.span_serial,
            future.consumed_source_frames
        ),
        (6, 6, 4800)
    );
    assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    Ok(())
}

// These are source-delivery transport fixtures. They do not qualify a retail
// driver or generate an extra source credit inside the playback worker.
fn startup_sound_transport_batch(
    serial: u64,
    tick: u64,
) -> io::Result<lycoris_engine::bgm_service::BgmCommittedBatch> {
    use lycoris_engine::native_sound::{
        NativeSoundControl, NativeSoundPcm, NativeSoundProfile, RoomParameters,
    };
    use lycoris_formats::sac::work;
    let mut batch = constant_native_transport_batch(serial, tick)?;
    batch.control.sound = Some(NativeSoundControl::new(NativeSoundProfile {
        libsd_sha256: [0; 32],
        driver_sha256: [[0; 32]; 3],
        room_table_sha256: [0; 32],
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    }));
    let pcm: Arc<[[i16; 2]]> = (0..800)
        .map(|frame| {
            let serial = serial as i16;
            [100 + serial + frame % 7, -200 - serial - frame % 11]
        })
        .collect::<Vec<_>>()
        .into();
    batch.sound_output = Some(NativeSoundPcm {
        service_serial: serial,
        ee_tick: tick,
        iop_frame: serial,
        sha256: work::pcm_hash(&pcm),
        pcm,
        alternate_sha256: None,
        alternate_pcm: None,
        speech_pcm: None,
        sounding_se: 1,
        sounding_voice: 1,
        writes: Arc::from([]),
    });
    Ok(batch)
}

fn startup_sound_expected(
    batch: &lycoris_engine::bgm_service::BgmCommittedBatch,
) -> io::Result<Vec<StereoFrame>> {
    let sound = batch
        .sound_output
        .as_ref()
        .ok_or_else(|| other("sound fixture absent"))?;
    let music = batch
        .output
        .first()
        .ok_or_else(|| other("music fixture absent"))?;
    let mixed: Vec<_> = sound
        .pcm
        .iter()
        .zip(music.pcm.iter())
        .map(|(sound, music)| [sound[0] + music[0], sound[1] + music[1]])
        .collect();
    Ok(native_master_pcm(&mixed))
}

#[test]
fn native_sound_startup_hold_primes_and_drains_before_the_first_ordinary_watermark()
-> io::Result<()> {
    use lycoris_audio::bgm_output::BgmDeliveryDisposition;
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            prime_blocks: 3,
            lead_blocks: 5,
            ..fast_config(800)
        },
        AudioAssets::default(),
        source,
        sink,
    )?;
    let control = service.control();
    let mut expected = Vec::new();
    // No host_work flag or EE watermark exists during initial visual warming.
    // More than both bounded delivery queues' capacities must still drain.
    for serial in 1..=24 {
        if serial > 3 {
            consumed.store((serial - 3) * 800, Ordering::Release);
        }
        if serial == 4 {
            pause_voice_worker(&service)?;
        }
        let batch = startup_sound_transport_batch(serial, 0)?;
        expected.push(startup_sound_expected(&batch)?);
        let receipt = sender
            .publish_bgm_service(&batch)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| other(e.to_string()))??;
        assert_eq!(receipt.disposition, BgmDeliveryDisposition::Accepted);
        if serial == 4 {
            assert!(control.is_paused());
            assert_eq!(locked(&pcm)?.len(), 3, "Pause cannot render startup PCM");
            assert_eq!(
                control.host_holds()?.iter().map(|h| h.frames).sum::<u64>(),
                2400
            );
            control.resume()?;
        }
        wait_for("credited source startup PCM", || {
            locked(&pcm).is_ok_and(|rows| rows.len() == serial as usize)
        })?;
        assert_eq!(locked(&pcm)?.last().map(|row| &row.1), expected.last());
        assert_eq!(
            link.last_submitted_tick(),
            None,
            "held delivery is not an EE Run"
        );
        assert_eq!(service.clock().reading().tick, 0);
        assert!(receipt.retained_spans <= 8);
        assert!(receipt.retained_pcm_bytes <= 64 * 1024);
        assert!((locked(&pcm)?.len() as u64 * 800) - consumed.load(Ordering::Acquire) <= 2400);
        if serial < 3 {
            assert_eq!(service.state(), ServiceState::Priming);
        } else {
            wait_for("configured native startup prime", || {
                service.state() == ServiceState::Running
            })?;
        }
    }
    assert!(control.bgm_delivery_overrun().is_none());
    assert_eq!(
        control.host_holds()?.iter().map(|h| h.frames).sum::<u64>(),
        24 * 800
    );
    consumed.store(24 * 800, Ordering::Release);
    std::thread::sleep(Duration::from_millis(35));
    assert_eq!(
        locked(&pcm)?.len(),
        24,
        "an empty source credit interval generates no PCM"
    );

    // The first finite ordinary watermark closes the automatic startup hold.
    let ordinary = startup_sound_transport_batch(25, 0)?;
    expected.push(startup_sound_expected(&ordinary)?);
    sender.publish(&native_transport_publication(77, ordinary))?;
    wait_for("first finite ordinary source watermark", || {
        locked(&pcm).is_ok_and(|rows| rows.len() == 25)
    })?;
    assert_eq!(link.last_submitted_tick(), Some(0));
    consumed.store(25 * 800, Ordering::Release);
    let later = startup_sound_transport_batch(26, 0)?;
    sender
        .publish_bgm_service(&later)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| other(e.to_string()))??;
    std::thread::sleep(Duration::from_millis(35));
    assert_eq!(
        locked(&pcm)?.len(),
        25,
        "later fixed output needs explicit host work"
    );
    assert_eq!(
        control.host_holds()?.iter().map(|h| h.frames).sum::<u64>(),
        24 * 800
    );
    control.set_host_hold(true);
    expected.push(startup_sound_expected(&later)?);
    wait_for("explicit post-startup source hold", || {
        locked(&pcm).is_ok_and(|rows| rows.len() == 26)
    })?;
    control.set_host_hold(false);
    control.stop()?;
    let report = service.join()?;
    assert_eq!(
        report.final_positions.tick, 1,
        "only the ordinary watermark advanced EE time"
    );
    assert_eq!(report.final_positions.sample, 800);
    assert_eq!(report.diagnostics.blocks_rendered, 26);
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|row| row.1.clone())
            .collect::<Vec<_>>(),
        expected
    );
    let future = report
        .final_bgm_consumer
        .ok_or_else(|| other("native owner absent"))?;
    assert_eq!(
        (future.cut.service_serial, future.consumed_source_frames),
        (26, 26 * 800)
    );
    assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    Ok(())
}
