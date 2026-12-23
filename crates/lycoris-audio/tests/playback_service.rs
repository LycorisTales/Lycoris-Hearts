//! Playback service scheduling, clocks, restores, generations, diagnostics and pause/resume. Tests use
//! a simulated bounded sink and never open an audio device.
use lycoris_audio::{
    playback_service::{
        AudioPlaybackService, AudioRequestKind, AudioRequestSource, BlockSink, FaultInjection,
        RecordedRequestSource, ServiceConfig, ServiceState, SimulatedSink, SinkGap, SinkSubmit,
        SinkTotals, TickAudioRequest, TickAudioRequests, channel_source,
        session_publication_channel,
    },
    recovery::LossCause,
    se_schedule::{AudioRequest, ENGINE_TICK_RATE},
    sequencer::{Diagnostic, PlaySe, SeParams},
    transport::StereoFrame,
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
/// Delegates to [`SimulatedSink`] with optional backpressure and route loss.
struct RecordingSink {
    loss: Arc<Mutex<Option<LossCause>>>,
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
                loss: Arc::default(),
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
    fn has_secondary(&self, lane: usize) -> bool {
        lane == 0 && self.secondary_log.is_some()
    }
    fn submit_secondary(
        &mut self,
        lane: usize,
        generation: u64,
        block: &[StereoFrame],
    ) -> io::Result<()> {
        if lane == 0
            && let Some(log) = &self.secondary_log
        {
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
        self.loss
            .lock()
            .ok()?
            .take()
            .or_else(|| self.inner.poll_loss())
    }
    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap> {
        if cause == LossCause::Stalled {
            // A long reopen outlasts the worker's committed native PCM.
            return self.inner.reprime_at(self.inner.cursor() + 48_000);
        }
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

#[test]
fn route_loss_while_paused_and_stall_after_resume_keep_the_worker_alive() -> io::Result<()> {
    let (sender, source, _) = session_publication_channel(1);
    let (sink, _) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?);
    let loss = Arc::clone(&sink.loss);
    let starts = Arc::clone(&sink.start_leads);
    for tick in 1..=90 {
        sender.publish(&native_transport_publication(
            1,
            startup_sound_transport_batch(tick, tick)?,
        ))?;
    }
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    wait_for("initial playback", || {
        service.state() == ServiceState::Running
    })?;
    service.pause()?;
    wait_for("pause", || service.state() == ServiceState::Paused)?;
    *locked(&loss)? = Some(LossCause::Reported(
        lycoris_audio::device::DeviceLoss::Rerouted,
    ));
    wait_for("paused recovery", || {
        service.diagnostics().device_gaps == 1 && service.state() == ServiceState::Paused
    })?;
    assert_eq!(locked(&starts)?.len(), 1);
    service.resume()?;
    wait_for("resumed playback", || {
        service.state() == ServiceState::Running
    })?;
    *locked(&loss)? = Some(LossCause::Stalled);
    wait_for("second recovery", || {
        service.diagnostics().device_gaps == 2 && service.state() == ServiceState::Running
    })?;
    assert_eq!(locked(&starts)?.len(), 3);
    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.recoveries[0].cause, "stream_rerouted");
    assert_eq!(report.recoveries[1].cause, "stream_stalled");
    assert_eq!(report.diagnostics.blocks_replayed_silently, 0);
    assert!(
        report
            .final_bgm_consumer
            .is_some_and(|bgm| bgm.overrun.is_none())
    );
    Ok(())
}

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
        let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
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
/// rendered is counted late. The lane has no sound service, so its requests
/// are dropped with one note.
#[test]
fn requests_are_scheduled_by_the_tick_that_ran_them() -> io::Result<()> {
    let ticks = 120u64;
    let mut batches: Vec<TickAudioRequests> = (0..ticks)
        .map(|tick| TickAudioRequests {
            kh2_sounds: Vec::new(),
            kh2_voices: Vec::new(),
            tick,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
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
        kh2_sounds: Vec::new(),
        kh2_voices: Vec::new(),
        tick: 5,
        generation: 1,
        sync_count: 1.0,
        pause: Default::default(),
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
        requests: vec![TickAudioRequest {
            tick: 5,
            order: 1,
            kind: play_se(2),
        }],
    });

    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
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
    // Lateness is not an underrun.
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(
        report
            .notes
            .iter()
            .filter(|note| note.code == "audio.sound.no_service")
            .count(),
        1
    );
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
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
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
/// late; a snapshot restore that does not carry a new generation is refused
/// too.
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
        kh2_sounds: Vec::new(),
        kh2_voices: Vec::new(),
        tick: 40,
        generation: 7,
        sync_count: 1.0,
        pause: Default::default(),
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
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
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    // A snapshot restore must carry a newer generation; reusing one is refused.
    let _refused = service.control().restore_snapshot(10, 1, None)?;
    wait_for("the refused restore to be counted", || {
        service.diagnostics().restores_refused == 1
    })?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.stale_batches_refused, 1);
    assert_eq!(report.diagnostics.stale_requests_refused, 2);
    assert_eq!(report.diagnostics.restores_refused, 1);
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    // A refused batch is not a late one.
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.final_generation, 1);
    Ok(())
}

// --- 5. counter separation ---------------------------------------------------

/// A stalled block producer becomes a **device underrun** and nothing else.
///
/// The fault is on the producer: it stops rendering for long enough that the
/// queue's lead is consumed. Nothing tells the counters what to say — the
/// device's own missing-frame count rises and the late counters do not.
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
    let service = AudioPlaybackService::start(config, source, sink)?;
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
    // An underrun feeds no other counter.
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.device_gaps, 0);
    Ok(())
}

/// A device whose consumed position and missing-frame count the test sets.
#[derive(Clone, Default)]
struct HandDevice {
    cursor: Arc<AtomicU64>,
    consumed: Arc<AtomicU64>,
    missing: Arc<AtomicU64>,
}

impl BlockSink for HandDevice {
    fn generation(&self) -> u64 {
        1
    }
    fn cursor(&self) -> u64 {
        self.cursor.load(Ordering::Acquire)
    }
    fn consumed_timeline_sample(&self) -> u64 {
        self.consumed.load(Ordering::Acquire)
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if generation != 1 {
            return Err(other("the hand-driven device has one generation"));
        }
        self.cursor.fetch_add(block.len() as u64, Ordering::AcqRel);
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
        Err(other("the hand-driven device is never lost"))
    }
    fn reprime_at(&mut self, _timeline_sample: u64) -> io::Result<SinkGap> {
        Err(other("the hand-driven device is never re-primed"))
    }
    fn totals(&self) -> SinkTotals {
        SinkTotals {
            missing_frames: self.missing.load(Ordering::Acquire),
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
        "hand-driven test device".to_owned()
    }
}

/// A lean queue is not a producer stall; a wait that cost the device frames is.
///
/// After a load or a field entry the queue settles at the live host-hold
/// reserve, so between two on-time publications it routinely holds under one
/// block. Such a tick with no underrun must not count as a stall.
#[test]
fn a_lean_queue_is_not_a_producer_stall_but_a_starved_wait_is() -> io::Result<()> {
    let device = HandDevice::default();
    let (sender, source) = channel_source();
    let service = AudioPlaybackService::start(fast_config(800), source, device.clone())?;
    // Four blocks prime and start the device.
    for tick in 0..4 {
        sender.send(TickAudioRequests::empty(tick, 1))?;
    }
    wait_for("the prime", || service.diagnostics().blocks_submitted == 4)?;
    wait_for("the device start", || {
        matches!(service.state(), ServiceState::Running)
    })?;

    // 600 of 3,200 frames left: under one block while tick 4 is unpublished.
    device.consumed.store(2_600, Ordering::Release);
    std::thread::sleep(Duration::from_millis(50));
    sender.send(TickAudioRequests::empty(4, 1))?;
    wait_for("tick 4", || service.diagnostics().blocks_submitted == 5)?;
    assert_eq!(service.diagnostics().producer_stalls, 0);

    // The queue runs dry and the device misses one 480-frame callback before
    // tick 5 arrives.
    device.consumed.store(4_000, Ordering::Release);
    std::thread::sleep(Duration::from_millis(50));
    device.missing.store(480, Ordering::Release);
    sender.send(TickAudioRequests::empty(5, 1))?;
    wait_for("tick 5", || service.diagnostics().blocks_submitted == 6)?;
    assert_eq!(service.diagnostics().producer_stalls, 1);

    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.producer_stalls, 1);
    drop(sender);
    Ok(())
}

/// A clamped queue is backpressure, not loss: the block is kept and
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
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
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
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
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
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    assert!(!report.final_clock.playing);
    Ok(())
}

fn pause_voice_worker(service: &AudioPlaybackService) -> io::Result<()> {
    service.pause()?;
    wait_for("the voice worker pause acknowledgment", || {
        service.state() == ServiceState::Paused
    })
}

// Bounded transport fixtures carry already-produced PCM. They test neither
// a disc SAC body nor sound-driver decoding; the sound service tests do that.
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
        model_offset: 0x20,
        model_bytes: 0x10,
        first_frame: 0x40,
        final_sequence: 0,
        final_samples: 1024,
        loop_sequence: u16::MAX,
        loop_samples: 0,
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
    native_transport_batch(9, serial, tick, vec![span])
}

/// A callback advances only when the fixture explicitly consumes submitted
/// PCM. Wall time cannot choose source credits or silently eat the test's lead.
struct ControlledBgmSink {
    pcm: SubmissionLog,
    consumed: Arc<AtomicU64>,
    cursor: u64,
    generation: u64,
    // Callback frame count and delay in microseconds, when simulating
    // a device reporting the first sample in its most recent callback.
    callback: Option<(u64, u64)>,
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
        self.callback.map_or(0, |(_, delay)| delay)
    }
    fn playback_anchor(&self) -> (u64, u64) {
        let consumed = self.consumed_timeline_sample();
        self.callback.map_or((consumed, 0), |(frames, delay)| {
            (consumed.saturating_sub(frames), delay)
        })
    }
    fn frames_per_callback(&self) -> u64 {
        self.callback.map_or(800, |(frames, _)| frames)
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
            callback: None,
        },
        pcm,
        consumed,
    )
}

#[test]
fn native_bgm_worker_slow_host_holds_preserve_constant_pcm_without_inserted_zero_blocks()
-> io::Result<()> {
    use lycoris_audio::bgm_output::BgmDeliveryDisposition;
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            prime_blocks: 1,
            lead_blocks: 1,
            ..fast_config(800)
        },
        source,
        sink,
    )?;
    let control = service.control();
    control.set_host_hold(true);
    let mut first = native_transport_span(1, 0, 1, 800)?;
    first.pcm = Arc::from(vec![[1200, -900]; 800]);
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
    assert_eq!(control.host_audio_progress().frames, 4000);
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

// These are sound-delivery transport fixtures. They do not test the game's
// driver or generate an extra source credit inside the playback worker.
fn startup_sound_transport_batch(
    serial: u64,
    tick: u64,
) -> io::Result<lycoris_engine::bgm_service::BgmCommittedBatch> {
    use lycoris_engine::native_sound::{
        NativeSoundControl, NativeSoundPcm, NativeSoundProfile, RoomParameters,
    };
    let mut batch = constant_native_transport_batch(serial, tick)?;
    batch.control.sound = Some(NativeSoundControl::new(NativeSoundProfile {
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
        pcm,
        alternate_pcm: Default::default(),
        speech_pcm: None,
        felt_pcm: None,
        sounding_se: 1,
        sounding_voice: 1,
        writes: Arc::from([]),
    });
    Ok(batch)
}

#[test]
fn held_sound_cannot_fill_all_eight_slots_ahead_of_an_ordinary_credit() -> io::Result<()> {
    let (sender, source, _) = session_publication_channel(1);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            prime_blocks: 1,
            ..fast_config(800)
        },
        source,
        sink,
    )?;
    let control = service.control();
    control.set_host_hold(true);
    let sound = |serial, tick| -> io::Result<_> {
        let mut batch = startup_sound_transport_batch(serial, tick)?;
        batch.output = Arc::from([]);
        Ok(batch)
    };
    sender.publish(&native_transport_publication(1, sound(1, 1)?))?;
    wait_for("first sound block", || {
        locked(&pcm).is_ok_and(|p| p.len() == 1)
    })?;

    // The fixed delivery channel can overtake a Run in the ordinary channel.
    // Eight 3200-byte sound blocks plus the missing Run would require nine slots.
    let mut replies = Vec::new();
    for serial in 3..=10 {
        replies.push(sender.publish_bgm_service(&sound(serial, 2)?)?);
    }
    let last = replies.pop().unwrap();
    assert!(matches!(
        last.recv_timeout(Duration::from_millis(100)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    sender.publish(&native_transport_publication(1, sound(2, 2)?))?;
    consumed.store(8000, Ordering::Release);
    for reply in replies.into_iter().chain([last]) {
        let receipt = reply
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)??;
        assert_eq!(
            receipt.disposition,
            lycoris_audio::bgm_output::BgmDeliveryDisposition::Accepted
        );
        assert!(receipt.retained_spans <= 8);
    }
    wait_for("all ten sound blocks", || {
        locked(&pcm).is_ok_and(|p| p.len() == 10)
    })?;
    assert!(control.bgm_delivery_overrun().is_none());
    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.final_bgm_consumer.unwrap().cut.service_serial, 10);
    Ok(())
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
        source,
        sink,
    )?;
    let control = service.control();
    let mut expected = Vec::new();
    // No host_work flag or published EE tick exists during initial visual warming.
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
            assert_eq!(control.host_audio_progress().frames, 2400);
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
    assert_eq!(control.host_audio_progress().frames, 24 * 800);
    consumed.store(24 * 800, Ordering::Release);
    std::thread::sleep(Duration::from_millis(35));
    assert_eq!(
        locked(&pcm)?.len(),
        24,
        "an empty source credit interval generates no PCM"
    );

    // The first ordinary publication closes the automatic startup hold.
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
    assert_eq!(control.host_audio_progress().frames, 24 * 800);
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

#[test]
fn resumed_run_waiting_on_fixed_receipts_recovers_at_sixty_hz() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(1);
    let (mut sink, pcm, consumed) = controlled_bgm_sink();
    sink.callback = Some((1024, 37_104));
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let control = service.control();
    let mut expected = Vec::new();
    for tick in 1..=6 {
        let batch = startup_sound_transport_batch(tick, tick)?;
        expected.push(startup_sound_expected(&batch)?);
        sender.publish(&native_transport_publication(1, batch))?;
    }
    wait_for("six ordinary blocks", || {
        service.diagnostics().blocks_submitted == 6
    })?;
    pause_voice_worker(&service)?;
    control.set_realtime_host_hold();
    // Three credits during the initial mailbox stall. Each has two music
    // spans and one sound body. The last one needs a render before its ACK.
    let mut send_fixed = |serial| -> io::Result<_> {
        let mut batch = startup_sound_transport_batch(serial, 6)?;
        expected.push(startup_sound_expected(&batch)?);
        let first = 7 + (serial - 7) * 2;
        let mut spans = Vec::new();
        for id in first..=first + 1 {
            let mut part = native_transport_span(serial, 6, id, 400)?;
            part.pcm = Arc::from(vec![[1200, -900]; 400]);
            spans.push(part);
        }
        batch.output = spans.into();
        sender.publish_bgm_service(&batch)
    };
    for serial in 7..=8 {
        let ack = send_fixed(serial)?
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)??;
        assert_eq!(ack.retained_spans, 3 * (serial as usize - 6));
    }
    let receipt = send_fixed(9)?;
    control.resume()?;
    // Tick zero is already past. Its completion fences one worker pass
    // independently of wall time and simulated device consumption.
    let pass = || -> io::Result<()> {
        control
            .effects_complete_after(0)?
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)
    };
    pass()?;
    assert!(matches!(
        receipt.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    // No Run may enter the ordinary channel until its predecessor is ACKed.
    // The pinned physical device has 4800 frames queued, below the normal
    // 6400-frame limit but well above the 1824-frame live hold reserve.
    let waiting = control.waiting_for_predecessor();
    pass()?;
    pass()?;
    let ack = receipt
        .try_recv()
        .expect("Run still waiting for a device callback")?;
    drop(waiting);
    assert_eq!(ack.service_serial, 9);
    assert_eq!(ack.retained_spans, 6);
    assert_eq!(link.stats().consumed, 6);
    assert_eq!(control.host_audio_progress().frames, 800);
    control.set_host_hold(false);
    // One ordinary publication per 1/60 s. Drive the endpoint in discrete
    // 1024-frame callbacks, rather than coupling its demand to a Run.
    for tick in 7..=126 {
        let serial = tick + 3;
        let mut batch = startup_sound_transport_batch(serial, tick)?;
        let mut part = native_transport_span(serial, tick, serial + 3, 800)?;
        part.pcm = Arc::from(vec![[1200, -900]; 800]);
        batch.output = Arc::from([part]);
        expected.push(startup_sound_expected(&batch)?);
        consumed.store((tick - 6) * 800 / 1024 * 1024, Ordering::Release);
        sender.publish(&native_transport_publication(1, batch))?;
        pass()?;
        pass()?;
        assert_eq!(service.diagnostics().blocks_submitted, tick + 1);
    }
    assert_eq!(control.host_audio_progress().frames, 800);
    assert!(control.bgm_delivery_overrun().is_none());
    sender.close();
    consumed.store(129 * 800, Ordering::Release);
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 127);
    assert_eq!(report.final_bgm_consumer.unwrap().cut.service_serial, 129);
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|r| r.1.clone())
            .collect::<Vec<_>>(),
        expected
    );
    Ok(())
}

#[test]
fn resumed_native_playback_advances_pending_runs_under_pcm_pressure() -> io::Result<()> {
    // Both a tight queue and the normal gameplay lead must recover.
    for lead in [3, ServiceConfig::default().lead_blocks] {
        check_resumed_playback(lead)?;
    }
    Ok(())
}

fn check_resumed_playback(lead_blocks: usize) -> io::Result<()> {
    // Keep the device moving through many 1024/800 phase alignments.
    const CALLBACKS: u64 = 306;
    const RUNS: u64 = 3 + (CALLBACKS * 1024).div_ceil(800);
    let (sender, source, link) = session_publication_channel(1);
    let (mut sink, pcm, consumed) = controlled_bgm_sink();
    sink.callback = Some((1024, 37_104));
    let service = AudioPlaybackService::start(
        ServiceConfig {
            prime_blocks: 3,
            lead_blocks,
            ..fast_config(800)
        },
        source,
        sink,
    )?;
    let control = service.control();
    let mut expected = Vec::new();
    let mut later = std::collections::VecDeque::new();
    let mut next_span = 1;
    for serial in 1..=RUNS + 3 {
        let tick = match serial {
            1..=3 => serial,
            4..=6 => 3,
            _ => serial - 3,
        };
        let mut batch = startup_sound_transport_batch(serial, tick)?;
        expected.push(startup_sound_expected(&batch)?);
        // A SAC boundary splits every fourth music block. Four contiguous
        // credits require nine slots: five music spans and four sound blocks.
        let pieces = if serial % 4 == 0 { 2 } else { 1 };
        let mut spans = Vec::new();
        for _ in 0..pieces {
            let mut span = native_transport_span(serial, tick, next_span, 800 / pieces)?;
            span.pcm = Arc::from(vec![[1200, -900]; 800 / pieces]);
            spans.push(span);
            next_span += 1;
        }
        batch.output = spans.into();
        if (4..=6).contains(&serial) {
            let receipt = sender
                .publish_bgm_service(&batch)?
                .recv_timeout(Duration::from_secs(3))
                .map_err(io::Error::other)??;
            assert_eq!(
                receipt.disposition,
                lycoris_audio::bgm_output::BgmDeliveryDisposition::Accepted
            );
            assert!(receipt.retained_spans <= 8);
            if serial == 6 {
                assert_eq!(receipt.retained_spans, 7);
            }
        } else if tick == 4 {
            let mut run = lycoris_audio::playback_service::session_batch(
                &native_transport_publication(1, batch),
            );
            run.requests.push(TickAudioRequest {
                tick,
                order: 0,
                kind: play_se(1),
            });
            sender.send_batch(run)?;
        } else if tick <= 8 {
            sender.publish(&native_transport_publication(1, batch))?;
        } else {
            later.push_back(batch);
        }
        if serial == 3 {
            wait_for("the three-block device prime", || {
                service.state() == ServiceState::Running
            })?;
            pause_voice_worker(&service)?;
        }
    }

    // Tick 4 is already in the worker when the host signals a presentation
    // hold. Its PCM cannot fit until an earlier credit has been rendered.
    wait_for("the pending ordinary tick", || link.stats().consumed >= 4)?;
    control.set_realtime_host_hold();
    control.resume()?;
    let clock = service.clock();
    for callback in 1..=CALLBACKS {
        let played = callback * 1024;
        consumed.store(played, Ordering::Release);
        let target = 3 + played.div_ceil(800);
        wait_for("ordinary playback to refill the device", || {
            (service.diagnostics().blocks_submitted >= target
                && clock.reading().consumed_sample == played + 800)
                || control.host_audio_progress().frames > 0
        })?;
        assert_eq!(
            control.host_audio_progress().frames,
            0,
            "callback {callback} consumed a held block with a Run waiting"
        );
        // The first picture is tick 1. Subtract the current callback and
        // the device delay from physical time, with no extra held interval.
        let reading = clock.reading();
        assert_eq!(
            reading.playback_sample,
            800 + played.saturating_sub(1024 + 1780)
        );
        // Only publish what the picture worker's two-tick lookahead and
        // six-slot mailbox would allow at this logical playback position.
        while later
            .front()
            .is_some_and(|next| next.ee_tick <= reading.tick + 8)
        {
            sender.publish(&native_transport_publication(1, later.pop_front().unwrap()))?;
        }
    }
    assert!(later.is_empty());

    // All Runs have rendered. Only the remaining three physical
    // blocks can drain as held PCM, with no silent, lost or repeated sample.
    for tail in 1..=3 {
        consumed.store((CALLBACKS + tail) * 1024, Ordering::Release);
        wait_for("remaining physical block", || {
            service.diagnostics().blocks_submitted >= RUNS + tail
        })?;
    }
    assert_eq!(control.host_audio_progress().frames, 3 * 800);
    assert!(control.bgm_delivery_overrun().is_none());
    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, RUNS + 1);
    assert_eq!(link.stats().requests_consumed, 1);
    assert_eq!(report.diagnostics.late_se, 0);
    assert!(
        report
            .ticks
            .iter()
            .take(RUNS as usize)
            .map(|row| row.tick)
            .eq(1..=RUNS)
    );
    assert_eq!(
        report.final_bgm_consumer.unwrap().cut.service_serial,
        RUNS + 3
    );
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|row| row.1.clone())
            .collect::<Vec<_>>(),
        expected
    );
    Ok(())
}

#[test]
fn split_first_run_drains_multiple_credits_and_reaches_eof_without_a_host_hold() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(1);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let control = service.control();
    pause_voice_worker(&service)?;
    let mut expected = Vec::new();
    for serial in 1..=4 {
        let batch = startup_sound_transport_batch(serial, 0)?;
        expected.push(startup_sound_expected(&batch)?);
        let receipt = sender
            .publish_bgm_service(&batch)?
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)??;
        assert_eq!(receipt.retained_spans, 2 * serial as usize);
    }
    // The full queue needs two renders to fit this three-slot credit. The
    // first must apply the Run's controls, even though its PCM comes last.
    let mut batch = startup_sound_transport_batch(5, 1)?;
    expected.push(startup_sound_expected(&batch)?);
    let mut pieces = Vec::new();
    for span in 5..=6 {
        let mut part = native_transport_span(5, 1, span, 400)?;
        part.pcm = Arc::from(vec![[1200, -900]; 400]);
        pieces.push(part);
    }
    batch.output = pieces.into();
    sender.publish(&native_transport_publication(1, batch))?;
    sender.close();
    wait_for("the paused first Run", || link.stats().consumed == 1)?;
    assert!(locked(&pcm)?.is_empty());
    consumed.store(5 * 800, Ordering::Release);
    control.resume()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !matches!(
        service.state(),
        ServiceState::Stopped | ServiceState::Failed
    ) {
        assert!(Instant::now() < deadline, "deferred PCM blocked EOF");
        std::thread::sleep(Duration::from_millis(1));
    }
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 2);
    assert_eq!(report.final_bgm_consumer.unwrap().cut.service_serial, 5);
    assert_eq!(control.host_audio_progress().frames, 4 * 800);
    assert_eq!(
        report.ticks.iter().map(|r| r.tick).collect::<Vec<_>>(),
        [1, 2, 2, 2, 2]
    );
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|r| r.1.clone())
            .collect::<Vec<_>>(),
        expected
    );
    Ok(())
}

#[test]
fn first_native_update_names_its_own_samples_and_drains_exactly_once() -> io::Result<()> {
    let (sender, source, _) = session_publication_channel(1);
    let (sink, pcm) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(5));
    for tick in 1..=16 {
        sender.publish(&native_transport_publication(
            1,
            startup_sound_transport_batch(tick, tick)?,
        ))?;
    }
    sender.close();
    let report = AudioPlaybackService::start(fast_config(800), source, sink)?.join()?;
    assert_eq!(report.ticks.len(), 16);
    assert_eq!(locked(&pcm)?.len(), 16);
    for (index, record) in report.ticks.iter().enumerate() {
        let tick = index as u64 + 1;
        assert_eq!((record.tick, record.start_sample), (tick, tick * 800));
    }
    assert_eq!(report.final_clock.playback_sample, 17 * 800);
    assert_eq!(report.diagnostics.timeline_frames_submitted, 16 * 800);
    Ok(())
}

/// A refused primary block is offered again with the recording lane's block
/// kept beside it, so both lanes receive every tick exactly once.
#[test]
fn a_retried_primary_block_delivers_its_current_secondary_mix_exactly_once() -> io::Result<()> {
    let ticks = 8u64;
    // Exercise both an interior block and the final block before EOF/drain.
    for refused_tick in [1, ticks - 1] {
        let (sender, source, _link) = session_publication_channel(1);
        let (mut sink, primary) = RecordingSink::new(
            SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40),
        );
        let secondary = Arc::new(Mutex::new(Vec::new()));
        sink.secondary_log = Some(Arc::clone(&secondary));
        sink.reject_once_at = Some(refused_tick * 800);
        let refusals = Arc::clone(&sink.forced_refusals);
        let config = ServiceConfig {
            voice_lanes: [true, false, false],
            ..fast_config(800)
        };
        let service = AudioPlaybackService::start(config, source, sink)?;
        let mut expected_first = Vec::new();
        let mut expected_second = Vec::new();
        for tick in 0..ticks {
            let mut batch = startup_sound_transport_batch(tick + 1, tick)?;
            let other: Arc<[[i16; 2]]> =
                Arc::from(vec![[300 + tick as i16, -400 - tick as i16]; 800]);
            let mixed: Vec<_> = other
                .iter()
                .zip(batch.output[0].pcm.iter())
                .map(|(sound, music)| [sound[0] + music[0], sound[1] + music[1]])
                .collect();
            expected_first.push(startup_sound_expected(&batch)?);
            expected_second.push(native_master_pcm(&mixed));
            if let Some(body) = batch.sound_output.as_mut() {
                body.alternate_pcm[0] = Some(other);
            }
            sender.publish(&native_transport_publication(1, batch))?;
        }
        sender.close();
        let report = service.join()?;

        assert_eq!(refusals.load(Ordering::Relaxed), 1);
        assert!(report.diagnostics.backpressure_retries > 0);
        assert_eq!(report.diagnostics.blocks_rendered, ticks);
        assert_eq!(report.diagnostics.blocks_submitted, ticks);
        assert_eq!(report.diagnostics.timeline_frames_submitted, ticks * 800);
        let blocks = |log: &SubmissionLog| -> io::Result<Vec<Vec<StereoFrame>>> {
            Ok(locked(log)?.iter().map(|row| row.1.clone()).collect())
        };
        assert_eq!(blocks(&primary)?, expected_first);
        assert_eq!(
            blocks(&secondary)?,
            expected_second,
            "every accepted tick must keep its paired PCM"
        );
        assert!(expected_first.windows(2).all(|pair| pair[0] != pair[1]));
    }
    Ok(())
}

// --- 9. snapshot restores ------------------------------------------------------

#[test]
fn consecutive_event_skips_keep_the_native_audio_worker_receiving() -> io::Result<()> {
    use lycoris_audio::bgm_output::BgmConsumerCut;
    let (sender, source, link) = session_publication_channel(1);
    let (sink, pcm, _) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let control = service.control();
    for (index, saved) in [2365, 6769].into_iter().enumerate() {
        control.pause()?;
        let generation = link.next_generation();
        assert!(link.begin_snapshot_generation(generation, saved));
        let cut = BgmConsumerCut {
            ee_tick: saved,
            service_serial: saved,
            span_serial: saved,
        };
        control
            .restore_snapshot(saved, generation, Some((9, cut)))?
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)??;
        // The controlled endpoint never drains the previous generation.
        for tick in saved + 1..=saved + 6 {
            sender.publish(&native_transport_publication(
                generation,
                startup_sound_transport_batch(tick, tick)?,
            ))?;
        }
        control.resume()?;
        wait_for("restored event PCM", || {
            locked(&pcm).is_ok_and(|rows| rows.len() == (index + 1) * 6)
        })?;
    }
    service.stop()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.snapshot_restores, 2);
    assert_eq!(report.final_bgm_consumer.unwrap().cut.service_serial, 6775);
    Ok(())
}

#[test]
fn a_queue_smaller_than_one_block_still_fails_startup() -> io::Result<()> {
    let source =
        RecordedRequestSource::new(vec![TickAudioRequests::empty(0, 1)], ENGINE_TICK_RATE, 1)
            .free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 512)?;
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let error = service
        .join()
        .err()
        .ok_or_else(|| other("undersized queue accepted"))?;
    assert!(
        error
            .to_string()
            .contains("audio queue cannot hold one timeline block"),
        "{error}"
    );
    Ok(())
}

#[test]
fn restored_native_output_starts_at_the_next_published_picture() -> io::Result<()> {
    use lycoris_audio::bgm_output::BgmConsumerCut;
    let (sender, source, link) = session_publication_channel(1);
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(5);
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let control = service.control();
    let generation = link.next_generation();
    let saved = 1_000;
    assert!(link.begin_snapshot_generation(generation, saved));
    let cut = BgmConsumerCut {
        ee_tick: saved,
        service_serial: 20,
        span_serial: 20,
    };
    control
        .restore_snapshot(saved, generation, Some((9, cut)))?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert_eq!(service.clock().reading().tick, saved);
    for offset in 1..=6 {
        sender.publish(&native_transport_publication(
            generation,
            startup_sound_transport_batch(20 + offset, saved + offset)?,
        ))?;
    }
    sender.close();
    control.resume()?;
    let report = service.join()?;
    assert_eq!(report.ticks.len(), 6);
    for (index, row) in report.ticks.iter().enumerate() {
        let tick = saved + 1 + index as u64;
        assert_eq!((row.tick, row.start_sample), (tick, tick * 800));
    }
    assert_eq!(report.final_clock.playback_sample, (saved + 7) * 800);
    Ok(())
}

/// A snapshot load re-primes a cold service at the saved tick with no history:
/// nothing before it is rendered or replayed, however late the tick is, and the
/// restored session's next batch is accepted under the new generation and
/// rendered at its own sample.
#[test]
fn a_cold_service_restored_at_a_saved_tick_accepts_the_next_batch() -> io::Result<()> {
    // Past the old replay cap: a restore replays nothing.
    const SAVED: u64 = 2_000_000;
    let (sender, source, link) = session_publication_channel(1);
    let (sink, log) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40));
    let service = AudioPlaybackService::start(fast_config(800), source, sink)?;
    let control = service.control();
    let generation = link.next_generation();
    assert!(link.begin_snapshot_generation(generation, SAVED));
    control
        .restore_snapshot(SAVED, generation, None)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert_eq!(service.state(), ServiceState::Paused);
    let reading = service.clock().reading();
    assert_eq!((reading.generation, reading.tick), (generation, SAVED));
    assert!(!reading.playing);
    // A restore must carry a newer generation.
    assert!(
        control
            .restore_snapshot(SAVED, generation, None)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| other(error.to_string()))?
            .is_err()
    );

    for tick in SAVED + 1..=SAVED + 6 {
        let mut batch = TickAudioRequests::empty(tick, generation);
        if tick == SAVED + 1 {
            batch.requests.push(TickAudioRequest {
                tick,
                order: 0,
                kind: play_se(0),
            });
        }
        sender.send_batch(batch)?;
    }
    sender.close();
    control.resume()?;
    let report = service.join()?;

    assert_eq!(report.final_generation, generation);
    assert_eq!(report.diagnostics.snapshot_restores, 1);
    assert_eq!(report.diagnostics.restores_refused, 1);
    assert_eq!(report.diagnostics.blocks_replayed_silently, 0);
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    let stats = link.stats();
    assert_eq!((stats.consumed, stats.flushed_stale), (6, 0));
    // The restored tick renders first, then the restored session's own Runs, each at the sample its tick names.
    let rendered: Vec<(u64, u64)> = report
        .ticks
        .iter()
        .filter(|record| !record.silent_replay)
        .map(|record| (record.tick, record.start_sample))
        .collect();
    assert_eq!(
        rendered,
        (SAVED..=SAVED + 6)
            .map(|tick| (tick, tick * 800))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.final_positions.tick, SAVED + 7);
    // This lane has no sound service: its request is dropped and noted once.
    assert!(
        locked(&log)?
            .iter()
            .flat_map(|(_, block)| block)
            .flatten()
            .all(|sample| *sample == 0)
    );
    assert_eq!(
        report
            .notes
            .iter()
            .filter(|note| note.code == "audio.sound.no_service")
            .count(),
        1
    );
    Ok(())
}

/// With a sound service, the restored engine continues its service credits
/// after the saved cut under a new attachment. The cold consumer is
/// placed at that cut, so the next credit is accepted and its PCM — music and
/// sound alike — plays as the continuation; the sound lane adopts the
/// IOP ordinal of its first body.
#[test]
fn a_restored_native_cut_accepts_the_next_credit_and_plays_its_pcm() -> io::Result<()> {
    use lycoris_audio::playback_service::BgmConsumerCut;
    const SAVED: u64 = 1_500_000;
    let (sender, source, link) = session_publication_channel(1);
    let (sink, pcm, _consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            prime_blocks: 1,
            lead_blocks: 2,
            ..fast_config(800)
        },
        source,
        sink,
    )?;
    let control = service.control();
    let cut = BgmConsumerCut {
        ee_tick: SAVED,
        service_serial: 40,
        span_serial: 40,
    };
    let generation = link.next_generation();
    assert!(link.begin_snapshot_generation(generation, SAVED));
    control
        .restore_snapshot(SAVED, generation, Some((9, cut)))?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    let restored = |serial: u64, tick: u64| -> io::Result<_> {
        let mut batch = startup_sound_transport_batch(serial, tick)?;
        if let Some(body) = batch.sound_output.as_mut() {
            body.iop_frame = 70_000 + serial;
        }
        Ok(batch)
    };
    let first = restored(41, SAVED + 1)?;
    let second = restored(42, SAVED + 2)?;
    let expected = vec![
        startup_sound_expected(&first)?,
        startup_sound_expected(&second)?,
    ];
    // The session generation on the record is the session's own; the sender
    // stamps the restored generation.
    sender.publish(&native_transport_publication(1, first))?;
    control.resume()?;
    wait_for("the restored credit's PCM", || {
        locked(&pcm).is_ok_and(|rows| rows.len() == 1)
    })?;
    sender.publish(&native_transport_publication(1, second))?;
    wait_for("the next credit's PCM", || {
        locked(&pcm).is_ok_and(|rows| rows.len() == 2)
    })?;
    assert!(control.bgm_delivery_overrun().is_none());
    control.stop()?;
    let report = service.join()?;
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|row| row.1.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(report.diagnostics.snapshot_restores, 1);
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.diagnostics.blocks_replayed_silently, 0);
    assert_eq!(report.final_generation, generation);
    let future = report
        .final_bgm_consumer
        .ok_or_else(|| other("native owner absent"))?;
    assert_eq!(future.attachment, 9);
    assert_eq!(
        (future.cut.service_serial, future.cut.span_serial),
        (42, 42)
    );
    assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    let state = link
        .published_bgm_state()?
        .ok_or_else(|| other("restored music owner unobserved"))?;
    assert_eq!(state.generation, generation);
    Ok(())
}
