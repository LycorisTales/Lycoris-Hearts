//! Playback service scheduling, clocks, seeks, generations, diagnostics and pause/resume. Tests use
//! a simulated bounded sink and never open an audio device. Source-backed cases require explicit
//! game paths.
use lycoris_audio::{
    bank::{SeBank, SeBankSet},
    bgm_schedule::{
        BgmInfo, BgmRequest, BgmSource, BgmStream, MUSIC_MASTER_VOLUME,
        NATIVE_BGM_EE_ADMISSION_RUNS, NATIVE_SAC_FRESH_START_FRAMES, PLAYBACK_RAMP_TARGET,
        music_disk_index, music_volume_register,
    },
    playback_service::{
        AssetEvent, AssetKey, AudioAssets, AudioPlaybackService, AudioRequestKind,
        AudioRequestSender, AudioRequestSource, BlockSink, FaultInjection, RecordedRequestSource,
        ServiceConfig, ServiceReport, ServiceState, SimulatedSink, SinkGap, SinkSubmit, SinkTotals,
        TickAudioRequest, TickAudioRequests, VoicePreparationState, asset_channel, channel_source,
        session_publication_channel,
    },
    recovery::LossCause,
    sac_playback::PreparedSac,
    se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest},
    sequencer::{Diagnostic, PlaySe, SeParams},
    timeline::AudioTimeline,
    transport::StereoFrame,
    voice_schedule::{ScheduledVoice, VoiceRequest},
};
use lycoris_engine::world::audio::AudioPublication as EngineAudioPublication;
use lycoris_formats::{
    sac::decoder,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{
    io,
    path::PathBuf,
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

/// Five BGM commands: select/play music 0 at tick 3, stop/select music 25 at tick 19, then play at
/// tick 20.
fn bgm_757_2() -> io::Result<Vec<(u64, usize, BgmRequest)>> {
    let mut out = Vec::new();
    for (order, (tick, opcode, argument, operands)) in [
        (3u64, 0x70u8, 2u8, vec![1_638_400_000i64, 0]),
        (3, 0x71, 2, vec![]),
        (19, 0x72, 2, vec![15]),
        (19, 0x70, 2, vec![1_638_400_025, 0]),
        (20, 0x71, 2, vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let request = BgmRequest::decode(opcode, argument, &operands)
            .ok_or_else(|| other("a 757/2 BGM command did not decode"))?;
        out.push((tick, order, request));
    }
    Ok(out)
}

/// One batch per tick over `ticks`, carrying the 757/2 BGM commands.
fn bgm_batches(ticks: u64, generation: u64, from: u64) -> io::Result<Vec<TickAudioRequests>> {
    let commands = bgm_757_2()?;
    let mut batches = Vec::new();
    for tick in from..ticks {
        let requests = commands
            .iter()
            .filter(|(at, _, _)| *at == tick)
            .map(|(at, order, request)| TickAudioRequest {
                tick: *at,
                order: *order,
                kind: AudioRequestKind::Bgm(*request),
            })
            .collect();
        batches.push(TickAudioRequests {
            tick,
            generation,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests,
        });
    }
    Ok(batches)
}

fn usa_release() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .or_else(|| std::env::var_os("LYCORIS_USA_FOLDER"))
        .map(PathBuf::from)
}

fn retail_iso() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
}

fn sac_tables(iso: &std::path::Path) -> io::Result<decoder::Tables> {
    let [pass1, idct, pass3] = lycoris_audio::sac_tables::extract_payloads(iso)?;
    lycoris_audio::sac_tables::from_payloads(&pass1, &idct, &pass3)
}

/// Music 25 from disc file 66, with script volume 25000 and header gain 12402.
fn music_25_assets() -> io::Result<Option<AudioAssets>> {
    let (Some(game), Some(iso)) = (usa_release(), retail_iso()) else {
        return Ok(None);
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk =
        lycoris_core::DiskIndex(music_disk_index(25).ok_or_else(|| other("music 25 has no disk"))?);
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    let tables = Arc::new(sac_tables(&iso)?);
    Ok(Some(AudioAssets {
        bgm: vec![(25, PreparedSac::new(Arc::from(bytes), tables)?)],
        ..AudioAssets::default()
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

#[test]
fn zero_prime_still_starts_with_a_real_block() -> io::Result<()> {
    let source =
        RecordedRequestSource::new(vec![TickAudioRequests::empty(0, 1)], ENGINE_TICK_RATE, 1)
            .free_running();
    let (sink, _) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?);
    let starts = Arc::clone(&sink.start_leads);
    let config = ServiceConfig {
        prime_blocks: 0,
        ..fast_config(800)
    };
    let report =
        AudioPlaybackService::start(config, AudioAssets::default(), source, sink)?.join()?;
    assert_eq!(*locked(&starts)?, vec![800]);
    assert_eq!(report.totals.rendered_frames, 800);
    assert_eq!(report.totals.missing_frames, 0);
    Ok(())
}

#[test]
fn a_queue_smaller_than_one_block_is_refused_without_starting_empty() -> io::Result<()> {
    let source =
        RecordedRequestSource::new(vec![TickAudioRequests::empty(0, 1)], ENGINE_TICK_RATE, 1)
            .free_running();
    let (sink, _) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 799)?);
    let starts = Arc::clone(&sink.start_leads);
    let result =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?.join();
    assert!(result.is_err());
    assert!(locked(&starts)?.is_empty());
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

/// The 757/2 BGM request commits at tick 20, then sounds after the native SAC
/// admission interval and the source's own quiet prefix.
///
/// Decode the immediate source PCM independently of the service, prefix it by
/// the two EE Runs plus fresh-ring model, and apply the core-1 master manually.
/// Compare every emitted sample and keep pre-master source RMS separate from
/// post-master mixed RMS/peak. Request timing remains distinct from audible PCM.
#[test]
fn the_757_2_bgm_starts_on_the_tick_that_committed_it() -> io::Result<()> {
    let Some(assets) = music_25_assets()? else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let prepared = assets
        .bgm
        .iter()
        .find(|(music, _)| *music == 25)
        .map(|(_, prepared)| prepared)
        .ok_or_else(|| other("music 25 was not prepared"))?;
    let register = music_volume_register(25_000, MUSIC_MASTER_VOLUME);
    let mut immediate = BgmStream::start(
        BgmSource {
            music: 25,
            input: prepared.input().as_ref(),
            tables: prepared.tables().as_ref(),
        },
        register,
        PLAYBACK_RAMP_TARGET,
    )?;
    let mut source_pcm = vec![[0i16; 2]; 60 * 800];
    assert_eq!(immediate.read_into(&mut source_pcm)?, source_pcm.len());
    let admission = NATIVE_BGM_EE_ADMISSION_RUNS * 800 + NATIVE_SAC_FRESH_START_FRAMES;
    let expected_blocks: Vec<(u32, u32, i32, Vec<StereoFrame>)> = (0usize..40)
        .map(|relative_tick| {
            let output_start = relative_tick as u64 * 800;
            let mut source_energy = 0u64;
            let mut mixed_energy = 0u64;
            let mut mixed_peak = 0i32;
            let mut expected_pcm = vec![[0i16; 2]; 800];
            for (frame, target) in expected_pcm.iter_mut().enumerate() {
                let source_frame = output_start
                    .checked_add(frame as u64)
                    .and_then(|frame| frame.checked_sub(admission))
                    .and_then(|frame| source_pcm.get(frame as usize))
                    .copied()
                    .unwrap_or([0; 2]);
                for (target, sample) in target.iter_mut().zip(source_frame) {
                    let raw = i32::from(sample);
                    source_energy += (i64::from(raw) * i64::from(raw)) as u64;
                    // Native fixed-volume master 0x3fff applies 0x7ffe/32768
                    // after the source sum; negative PCM uses arithmetic shift.
                    let mixed = (raw * 0x7ffe) >> 15;
                    *target = mixed as i16;
                    mixed_peak = mixed_peak.max(mixed.abs());
                    mixed_energy += (i64::from(mixed) * i64::from(mixed)) as u64;
                }
            }
            (
                (source_energy / 1_600).isqrt() as u32,
                (mixed_energy / 1_600).isqrt() as u32,
                mixed_peak,
                expected_pcm,
            )
        })
        .collect();
    let first_source_block = expected_blocks
        .iter()
        .position(|(source_rms, _, _, _)| *source_rms > 0)
        .ok_or_else(|| other("music 25 stayed silent after native admission"))?;
    let expected_first_sounding = 20 + first_source_block as u64;
    drop(immediate);

    let source =
        RecordedRequestSource::new(bgm_batches(60, 1, 0)?, ENGINE_TICK_RATE, 1).free_running();
    let (sink, submitted_pcm) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(20));
    let service = AudioPlaybackService::start(fast_config(800), assets, source, sink)?;
    let report = service.join()?;

    let first_sounding = report
        .ticks
        .iter()
        .find(|record| record.bgm_rms > 0)
        .map(|record| record.tick);
    assert_eq!(first_sounding, Some(expected_first_sounding));
    let submitted_pcm = locked(&submitted_pcm)?;
    assert_eq!(submitted_pcm.len(), 60);
    for (relative_tick, (expected_source_rms, expected_mix_rms, expected_peak, expected_pcm)) in
        expected_blocks.iter().enumerate()
    {
        let tick = 20 + relative_tick as u64;
        let record = report
            .ticks
            .iter()
            .find(|record| record.tick == tick)
            .ok_or_else(|| other(format!("service report omitted tick {tick}")))?;
        assert_eq!(
            record.bgm_rms, *expected_source_rms,
            "BGM RMS differed at tick {tick}"
        );
        assert_eq!(
            record.mix_rms, *expected_mix_rms,
            "mixed RMS differed at tick {tick}"
        );
        assert_eq!(
            record.mix_peak, *expected_peak,
            "mixed peak differed at tick {tick}"
        );
        assert_eq!(record.clipped, 0, "mix clipped at tick {tick}");
        let (generation, actual_pcm) = &submitted_pcm[tick as usize];
        assert_eq!(*generation, 1);
        assert_eq!(
            actual_pcm, expected_pcm,
            "mixed PCM differed at tick {tick}"
        );
    }
    assert_eq!(report.final_positions.bgm_music, Some(25));
    // Script volume 25000 gives register 12500 and header gain 12402.
    assert_eq!(report.final_positions.bgm_register, 12_500);
    assert_eq!(report.final_positions.bgm_gain, 12_402);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.diagnostics.late_bgm, 0);
    Ok(())
}

/// Native BGM admission delays only the BGM lane. An SE requested while the
/// fresh SAC stream is still silent remains sample-identical to a no-BGM
/// control and sounds on its authored tick.
#[test]
fn bgm_admission_does_not_delay_a_concurrent_se() -> io::Result<()> {
    let Some(mut bgm_assets) = music_25_assets()? else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    bgm_assets.banks.insert(retry_test_bank()?);
    let mut control_assets = AudioAssets::default();
    control_assets.banks.insert(retry_test_bank()?);

    let se_tick = 25u64;
    let mut with_bgm = bgm_batches(60, 1, 0)?;
    with_bgm[se_tick as usize].requests.push(TickAudioRequest {
        tick: se_tick,
        order: 99,
        kind: play_se(0),
    });
    let without_bgm: Vec<TickAudioRequests> = (0..60)
        .map(|tick| TickAudioRequests {
            tick,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: if tick == se_tick {
                vec![TickAudioRequest {
                    tick,
                    order: 99,
                    kind: play_se(0),
                }]
            } else {
                Vec::new()
            },
        })
        .collect();

    let (bgm_sink, bgm_log) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40));
    AudioPlaybackService::start(
        fast_config(800),
        bgm_assets,
        RecordedRequestSource::new(with_bgm, ENGINE_TICK_RATE, 1).free_running(),
        bgm_sink,
    )?
    .join()?;
    let (control_sink, control_log) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40));
    AudioPlaybackService::start(
        fast_config(800),
        control_assets,
        RecordedRequestSource::new(without_bgm, ENGINE_TICK_RATE, 1).free_running(),
        control_sink,
    )?
    .join()?;

    let bgm = locked(&bgm_log)?;
    let control = locked(&control_log)?;
    assert_eq!(bgm.len(), 60);
    assert_eq!(control.len(), 60);
    // Tick 20 starts BGM admission; music 25 remains admitted through tick 32.
    for tick in 20usize..33 {
        assert_eq!(bgm[tick].1, control[tick].1, "mix differed at tick {tick}");
    }
    assert!(
        control[se_tick as usize]
            .1
            .iter()
            .any(|frame| *frame != [0; 2]),
        "the concurrent SE fixture did not sound"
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

// --- 3. seek re-priming ------------------------------------------------------

/// After a seek, the blocks the service submits are the blocks an uninterrupted
/// run submitted from that tick — sample for sample, on the real music-25
/// stream, which is the only source here whose state a wrong replay would
/// change.
#[test]
fn a_seek_re_primes_and_reproduces_a_fresh_run() -> io::Result<()> {
    let (Some(first), Some(second)) = (music_25_assets()?, music_25_assets()?) else {
        println!("skipped: the USA release and the retail ISO are both needed here");
        return Ok(());
    };
    let ticks = 300u64;
    let destination = 100u64;

    // --- the uninterrupted run -------------------------------------------
    let source =
        RecordedRequestSource::new(bgm_batches(ticks, 1, 0)?, ENGINE_TICK_RATE, 1).free_running();
    let (sink, straight_log) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(30));
    let straight = AudioPlaybackService::start(fast_config(800), first, source, sink)?;
    let straight = straight.join()?;
    assert_eq!(straight.diagnostics.blocks_submitted, ticks);

    // --- the run that seeks ------------------------------------------------
    let (sender, channel) = channel_source();
    let released = Arc::new(AtomicU64::new(0));
    let source = HandFedSource {
        inner: channel,
        released: Arc::clone(&released),
    };
    let (sink, seeking_log) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(30));
    let config = ServiceConfig {
        stop_when_source_finishes: true,
        ..fast_config(800)
    };
    let service = AudioPlaybackService::start(config, second, source, sink)?;
    for batch in bgm_batches(150, 1, 0)? {
        sender.send(batch)?;
    }
    wait_for("the first generation to be consumed", || {
        released.load(Ordering::Acquire) >= 150
    })?;
    // The session's own seek: a new generation is what invalidates the old
    // requests and the PCM still queued for them.
    service.seek(destination, 2)?;
    wait_for("the seek to complete", || service.diagnostics().seeks == 1)?;
    for batch in bgm_batches(ticks, 2, destination)? {
        sender.send(batch)?;
    }
    sender.close();
    let seeking = service.join()?;

    // --- the blocks -------------------------------------------------------
    let straight_frames: Vec<StereoFrame> = locked(&straight_log)?
        .iter()
        .flat_map(|(_, block)| block.iter().copied())
        .collect();
    let seeking_frames: Vec<StereoFrame> = locked(&seeking_log)?
        .iter()
        .filter(|(generation, _)| *generation == 2)
        .flat_map(|(_, block)| block.iter().copied())
        .collect();
    let from = (destination * 800) as usize;
    assert_eq!(straight_frames.len(), (ticks * 800) as usize);
    assert_eq!(seeking_frames.len(), straight_frames.len() - from);
    assert!(
        seeking_frames == straight_frames[from..],
        "the block sequence after a seek is not the uninterrupted run's"
    );
    // The BGM really was sounding across the join, so this compared audio and
    // not two runs of silence.
    assert!(seeking_frames.iter().any(|frame| frame != &[0, 0]));

    // --- the seek's own report --------------------------------------------
    let record = seeking
        .seeks
        .first()
        .copied()
        .ok_or_else(|| other("the run reported no seek"))?;
    assert_eq!(record.target_tick, destination);
    assert!(record.backwards);
    // Checkpoints land every 120 ticks, so a seek to 100 replays from 0.
    assert_eq!(record.from_tick, 0);
    assert_eq!(record.replayed_ticks, destination);
    assert_eq!(record.replayed_requests, 5);
    assert_eq!(record.generation_before, 1);
    assert_eq!(record.generation_after, 2);
    assert_eq!(record.gap.timeline_sample_resumed_at, destination * 800);
    assert_eq!(record.gap.generation_after, 2);
    assert!(record.gap_frames > 0, "a backward seek leaves a stated gap");
    assert_eq!(
        record.gap_frames,
        record
            .gap
            .timeline_sample_left
            .abs_diff(record.gap.timeline_sample_resumed_at)
    );
    assert_eq!(seeking.diagnostics.seeks, 1);
    assert_eq!(seeking.diagnostics.blocks_replayed_silently, destination);
    assert_eq!(seeking.final_generation, 2);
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

/// A late request is **only** a late request: no device missed a frame because
/// of it and nothing was filled with silence.
#[test]
fn a_late_request_is_not_an_underrun() -> io::Result<()> {
    let mut batches: Vec<TickAudioRequests> = (0..90)
        .map(|tick| TickAudioRequests::empty(tick, 1))
        .collect();
    for tick in [3u64, 11, 40] {
        batches.push(TickAudioRequests {
            tick,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: vec![TickAudioRequest {
                tick,
                order: 0,
                kind: play_se(1),
            }],
        });
    }
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    // This is a counter-separation contract at the actual playback rate.
    // A 40x wall-clock sink imposes a 0.417 ms debug deadline per 800-frame block.
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    let report = service.join()?;

    assert_eq!(report.diagnostics.late_se, 3);
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.diagnostics.device_underrun_frames, 0);
    assert_eq!(report.diagnostics.device_underrun_chunks, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.diagnostics.device_gaps, 0);
    // Starvation's own arm is covered where a source can actually run out:
    // `tests/timeline.rs` renders a real stream past its end.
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
fn strict_native_lfo_reaches_nonzero_pcm_without_an_accuracy_gap() -> io::Result<()> {
    // Depth127 is applied by the real Csm LFO before strict PCM submission.
    let bank = retry_test_bank_with_track([0xb0, 0, 0x01, 127, 60, 4, 127])?;
    let mut assets = AudioAssets::default();
    assets.banks.insert(bank);
    let source = RecordedRequestSource::new(
        vec![TickAudioRequests {
            tick: 0,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: vec![TickAudioRequest {
                tick: 0,
                order: 0,
                kind: play_se(0),
            }],
        }],
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
    let (sink, accepted) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?);
    let mut config = fast_config(800);
    config.accuracy_strict = true;
    let service = AudioPlaybackService::start(config, assets, source, sink)?;
    let control = service.control();
    service.join()?;
    assert_eq!(control.unsupported(), None);
    let submitted = locked(&accepted)?;
    assert!(
        submitted
            .iter()
            .flat_map(|(_, frames)| frames)
            .any(|frame| frame[0] != 0 || frame[1] != 0),
        "native LFO voice did not reach audible strict PCM"
    );
    Ok(())
}

#[test]
fn strict_wet_voice_stops_before_pcm_submit() -> io::Result<()> {
    // A full wet send reaches a real note body; zero-send and no-zone paths
    // are deliberately outside this guard.
    let bank = retry_test_bank_with_track([0xb0, 0, 0x5b, 0x7f, 60, 4, 127])?;
    let mut assets = AudioAssets::default();
    assets.banks.insert(bank);
    let source = RecordedRequestSource::new(
        vec![TickAudioRequests {
            tick: 0,
            generation: 1,
            sync_count: 1.0,
            pause: Default::default(),
            bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
            bgm_precommitted: false,
            requests: vec![TickAudioRequest {
                tick: 0,
                order: 0,
                kind: play_se(0),
            }],
        }],
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
    let (sink, accepted) = RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?);
    let mut config = fast_config(800);
    config.accuracy_strict = true;
    let service = AudioPlaybackService::start(config, assets, source, sink)?;
    let control = service.control();
    let error = service
        .join()
        .expect_err("strict wet voice must stop the service");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    let fault = control
        .unsupported()
        .expect("typed audio fault was not published");
    assert_eq!(fault.finding, "MA05");
    assert_eq!(fault.tick, 0);
    assert!(
        locked(&accepted)?.is_empty(),
        "unfaithful PCM reached the sink"
    );
    Ok(())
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

// --- 10. the session publication adapter -------------------------------------

/// One engine publication carrying one BGM set, so the adapter has something
/// with a request count to move.
fn publication(tick: u64, generation: u64, requests: usize) -> EngineAudioPublication {
    EngineAudioPublication {
        tick,
        generation,
        sync: 1.0,
        requests: (0..requests)
            .map(|order| lycoris_engine::world::audio::AudioRequestRecord {
                tick,
                generation,
                order,
                kind: lycoris_engine::world::audio::AudioRequestKind::BgmPlay { bank: 2 },
            })
            .collect(),
        camp_settings_opening_order: None,
        pause: Default::default(),
        bgm_dispatch: lycoris_engine::bgm_service::BgmDispatch::LegacyRequests,
        state: lycoris_engine::world::audio::AudioState::default(),
    }
}

/// Publications advance a tick watermark. A batch closes its tick; repeated or out-of-order
/// publications are dropped and counted.
#[test]
fn the_publication_adapter_releases_ticks_in_order_and_counts_the_rest() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(1);
    for tick in [0u64, 1, 2] {
        sender.publish(&publication(tick, 1, 1))?;
    }
    // A repeat of tick 1 and a step backwards to tick 0, then a live tick 3.
    sender.publish(&publication(1, 1, 4))?;
    sender.publish(&publication(0, 1, 2))?;
    sender.publish(&publication(3, 1, 1))?;

    let mut released = Vec::new();
    while let Some(batch) = source.next_tick() {
        released.push((batch.tick, batch.generation, batch.requests.len()));
    }
    assert_eq!(
        released,
        vec![(0, 1, 1), (1, 1, 1), (2, 1, 1), (3, 1, 1)],
        "only the in-order batches reach the service"
    );
    let stats = link.stats();
    assert_eq!(stats.published, 6);
    assert_eq!(stats.consumed, 4);
    assert_eq!(stats.out_of_order, 2, "the repeat and the step backwards");
    assert_eq!(stats.flushed_on_seek, 0, "no seek happened");
    assert_eq!(stats.requests_consumed, 4);
    assert_eq!(stats.requests_published, 10);
    assert_eq!(stats.generation, 1);
    assert_eq!(stats.last_tick, 3);
    Ok(())
}

/// A seek starts a new generation, and everything still queued for the old one
/// is flushed rather than played late.
///
/// The tick watermark restarts with the generation, so the destination may be
/// **behind** what the old generation had already released — which is what a
/// backwards seek is.
#[test]
fn a_seek_flushes_the_old_generation_and_restarts_the_watermark() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(1);
    for tick in 0..4u64 {
        sender.publish(&publication(tick, 1, 1))?;
    }
    assert!(source.next_tick().is_some_and(|batch| batch.tick == 0));

    // Three Runs of generation 1 are still queued when the seek lands.
    assert!(link.begin_generation(2), "generation 2 is newer than 1");
    assert!(
        !link.begin_generation(2),
        "a seek reusing a generation is refused; that is what a new generation is for"
    );
    for tick in 1..3u64 {
        sender.publish(&publication(tick, 2, 1))?;
    }

    let mut released = Vec::new();
    while let Some(batch) = source.next_tick() {
        released.push((batch.tick, batch.generation));
    }
    assert_eq!(
        released,
        vec![(1, 2), (2, 2)],
        "the destination's own Runs play; the three queued for generation 1 do not"
    );
    let stats = link.stats();
    assert_eq!(stats.flushed_on_seek, 3);
    assert_eq!(stats.requests_flushed, 3);
    assert_eq!(stats.out_of_order, 0, "a flush is not a disorder");
    assert_eq!(stats.consumed, 3, "tick 0, then the two after the seek");
    assert_eq!(stats.generation, 2);
    Ok(())
}

/// A publication carrying a generation the transport never announced is adopted
/// and counted, because the producer has already moved on: refusing it would
/// drop live audio, and playing it silently would hide the fact.
#[test]
fn a_newer_generation_is_adopted_and_counted() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(1);
    sender.publish(&publication(9, 1, 0))?;
    sender.publish(&publication(2, 5, 0))?;
    let first = source
        .next_tick()
        .map(|batch| (batch.tick, batch.generation));
    let second = source
        .next_tick()
        .map(|batch| (batch.tick, batch.generation));
    assert_eq!(first, Some((9, 1)));
    assert_eq!(
        second,
        Some((2, 5)),
        "the watermark restarts with the generation, so tick 2 is not out of order"
    );
    let stats = link.stats();
    assert_eq!(stats.generations_adopted, 1);
    assert_eq!(stats.generation, 5);
    assert_eq!(stats.out_of_order, 0);
    Ok(())
}

/// The adapter is finished only once it has both been closed **and** handed
/// over everything it holds. Closing a channel with Runs still in it must not
/// lose them.
#[test]
fn a_closed_adapter_still_drains_what_it_holds() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(1);
    for tick in 0..3u64 {
        sender.publish(&publication(tick, 1, 0))?;
    }
    sender.close();
    assert!(source.finished(), "the producer said it was done");
    let mut drained = 0;
    while source.next_tick().is_some() {
        drained += 1;
    }
    assert_eq!(drained, 3);
    assert!(link.stats().closed);
    Ok(())
}

/// The service takes the adapter as its source and renders every published tick
/// exactly once, with the seek flush leaving nothing of the old generation
/// behind.
#[test]
fn the_service_runs_on_the_publication_adapter() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(1);
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(20);
    let service =
        AudioPlaybackService::start(fast_config(800), AudioAssets::default(), source, sink)?;
    for tick in 0..90u64 {
        sender.publish(&publication(tick, 1, 0))?;
    }
    wait_for("the adapter to be drained", || link.stats().consumed == 90)?;
    sender.close();
    let report = service.join()?;
    let rendered: Vec<u64> = report
        .ticks
        .iter()
        .filter(|record| !record.silent_replay)
        .map(|record| record.tick)
        .collect();
    assert_eq!(rendered, (0..90).collect::<Vec<_>>());
    // The adapter dropped nothing, so the service refused nothing either.
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(link.stats().out_of_order, 0);
    assert_eq!(link.stats().flushed_on_seek, 0);
    Ok(())
}

/// The seek token is the adapter's own counter, not the engine's.
///
/// `PlaybackSession::seek` reports the generation it was already running under
/// — only `invalidate` moves it — so the application cannot pass that on: the
/// service refuses a seek that is not newer, and the first attached run
/// measured exactly that refusal. `next_generation` is the token, and a batch
/// published after the seek carries it because the sender stamps each batch
/// with the later of the engine's token and the adapter's.
#[test]
fn the_seek_token_is_the_adapters_and_stamps_the_batches_after_it() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(1);
    // The engine's own generation never moves across a seek.
    sender.publish(&publication(10, 1, 0))?;
    assert_eq!(link.generation(), 1);
    assert_eq!(link.next_generation(), 2);
    assert!(link.begin_generation(link.next_generation()));
    assert_eq!(link.generation(), 2);
    // The session still reports generation 1; the batch is stamped 2.
    sender.publish(&publication(5, 1, 0))?;

    let released: Vec<(u64, u64)> = std::iter::from_fn(|| source.next_tick())
        .map(|batch| (batch.tick, batch.generation))
        .collect();
    assert_eq!(
        released,
        vec![(5, 2)],
        "the pre-seek batch is flushed and the post-seek one carries the new token"
    );
    assert_eq!(link.stats().flushed_on_seek, 1);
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

fn voice_request(alias: u32) -> AudioRequestKind {
    AudioRequestKind::Voice(VoiceRequest {
        base: alias / 1000,
        page_voice: alias % 1000,
        alias,
        key: 0x2000_0000,
        params: lycoris_audio::voice_schedule::voice_play_se(-1).params,
    })
}

/// An asset that lands before the tick that needs it is never late.
///
/// This is the whole claim of the lazy path: the deadline is the request's own
/// tick, and a loader that meets it costs the run nothing. The counter that
/// would say otherwise reads zero, the three late-event counters — a different
/// fault — read zero, and every tick still renders once, in order.
#[test]
fn an_asset_delivered_before_its_tick_is_not_late() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(340_201_001))?;
    delivery.send(AssetEvent::Voice {
        alias: 340_201_001,
        container: vec![0u8; 64],
    })?;
    let source = RecordedRequestSource::new(
        batches_with(40, &[(10, voice_request(340_201_001))]),
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service = AudioPlaybackService::start_with_inbox(
        fast_config(800),
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    let report = service.join()?;

    assert_eq!(report.diagnostics.assets_loaded, 1);
    assert_eq!(report.diagnostics.assets_late, 0, "it was resident in time");
    assert_eq!(report.diagnostics.assets_late_ticks, 0);
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert_eq!(report.diagnostics.assets_unavailable, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    let rendered: Vec<u64> = report
        .ticks
        .iter()
        .filter(|record| !record.silent_replay)
        .map(|record| record.tick)
        .collect();
    assert_eq!(rendered, (0..40).collect::<Vec<_>>());
    assert!(
        report
            .notes
            .iter()
            .all(|note| note.code != "audio.asset-late")
    );
    Ok(())
}

/// A pending asset retains its original committed EE tick while IOP PCM
/// production continues to keep the device supplied.
#[test]
fn a_pending_asset_keeps_its_original_tick_until_delivery() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(340_201_001))?;
    let source = RecordedRequestSource::new(
        batches_with(40, &[(10, voice_request(340_201_001))]),
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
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
    wait_for("render to stop at the pending voice tick", || {
        service.clock().reading().tick == 10
    })?;
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(service.clock().reading().tick, 10);
    delivery.send(AssetEvent::Voice {
        alias: 340_201_001,
        container: vec![0; 64],
    })?;
    let report = service.join()?;

    assert_eq!(report.diagnostics.assets_late, 0);
    assert_eq!(report.diagnostics.assets_late_ticks, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.late_bgm, 0);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.final_positions.tick, 40);
    assert!(
        report.diagnostics.blocks_rendered >= 40,
        "host IOP holds may render additional PCM blocks without EE ticks"
    );
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "audio.worker.asset-wait"),
        "the run report names the real wait"
    );
    Ok(())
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
fn a_pending_asset_that_never_arrives_fails_without_rendering_its_tick() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Bgm(25))?;
    let source = RecordedRequestSource::new(
        batches_with(
            1,
            &[(
                0,
                AudioRequestKind::Bgm(BgmRequest::Set(BgmInfo {
                    bank: 2,
                    music: 25,
                    volume: 25_000,
                    field_08: 0,
                    field_0c: 0,
                    flags: 0,
                })),
            )],
        ),
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let service = AudioPlaybackService::start_with_inbox(
        ServiceConfig {
            asset_hold_ticks: 1,
            ..fast_config(800)
        },
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    let result = service.join();
    assert!(
        result.is_err_and(|error| error.kind() == io::ErrorKind::TimedOut
            && error.to_string().contains("committed tick 0"))
    );
    Ok(())
}

#[test]
fn an_asset_wait_renders_iop_blocks_without_displacing_engine_requests() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(340_201_001))?;
    let source = RecordedRequestSource::new(
        batches_with(25, &[(10, voice_request(340_201_001))]),
        ENGINE_TICK_RATE,
        1,
    )
    .free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    let service = AudioPlaybackService::start_with_inbox(
        fast_config(800),
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    wait_for("the asset to block tick 10", || {
        service.clock().reading().tick == 10
    })?;
    std::thread::sleep(Duration::from_millis(250));
    assert!(service.diagnostics().blocks_rendered > 10);
    assert_eq!(service.clock().reading().tick, 10);
    delivery.send(AssetEvent::Unavailable {
        key: AssetKey::Voice(340_201_001),
        reason: "test late refusal".to_owned(),
    })?;
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 25);
    assert_eq!(
        report.diagnostics.device_underrun_frames,
        report.totals.missing_frames
    );
    assert_eq!(report.diagnostics.assets_late, 0);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert!(report.queued_timeline_frames > 25 * 800);
    Ok(())
}

/// An asset a loader says will never arrive releases its holds at once and is
/// refused by name, not by silence.
#[test]
fn an_unavailable_asset_is_refused_by_name() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Bgm(25))?;
    delivery.send(AssetEvent::Unavailable {
        key: AssetKey::Bgm(25),
        reason: "the three reference tables were not supplied".to_owned(),
    })?;
    let source =
        RecordedRequestSource::new(batches_with(20, &[]), ENGINE_TICK_RATE, 1).free_running();
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service = AudioPlaybackService::start_with_inbox(
        fast_config(800),
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.assets_unavailable, 1);
    assert_eq!(report.diagnostics.assets_loaded, 0);
    assert_eq!(report.diagnostics.assets_late, 0);
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "audio.asset-unavailable")
    );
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

fn host_hold_test_bank() -> io::Result<SeBank> {
    looping_test_bank([0x77; 3])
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

#[test]
fn admitted_voice_replays_its_original_producer_and_fences_a_new_stop_before_admission()
-> io::Result<()> {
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
    for tick in 0..6 {
        sender.send(TickAudioRequests::empty(tick, 1))?;
    }
    wait_for("the six committed empty blocks", || {
        service.diagnostics().blocks_rendered == 6
    })?;
    pause_voice_worker(&service)?;
    let mut batch = TickAudioRequests::empty(6, 1);
    batch.requests.push(TickAudioRequest {
        tick: 4,
        order: 5,
        kind: AudioRequestKind::Voice(voice),
    });
    batch.requests.push(keyed_voice_stop(5));
    sender.send(batch)?;
    wait_for("the late original Play4 and Stop5 producers", || {
        released.load(Ordering::Acquire) == 7
    })?;
    // The source counter increments during batch polling. A control reply on
    // the next outer pass fences the actual construction of both holds.
    service.control().host_holds()?;
    delivery.send(AssetEvent::Voice {
        alias: voice.alias,
        container: first.clone(),
    })?;
    delivery.send(AssetEvent::VoiceSecondary {
        alias: voice.alias,
        container: second.clone(),
    })?;
    wait_for("source admission actually observed at6", || {
        service.diagnostics().assets_loaded == 2
    })?;
    sender.send(TickAudioRequests::empty(7, 1))?;
    service.resume()?;
    wait_for("the admitted pair to produce two blocks", || {
        service.diagnostics().blocks_rendered == 8
    })?;
    pause_voice_worker(&service)?;
    service.seek(5, 2)?;
    wait_for("backward seek between producer4 and admission6", || {
        service.diagnostics().seeks == 1
    })?;
    pause_voice_worker(&service)?;
    let mut batch = TickAudioRequests::empty(5, 2);
    batch.requests.push(keyed_voice_stop(5));
    sender.send(batch)?;
    wait_for("the new Stop5 publication after the seek", || {
        released.load(Ordering::Acquire) == 9
    })?;
    service.control().host_holds()?;
    render_voice_prefix(&service, &sender, 2, 5, 14)?;
    let report = service.join()?;
    assert_eq!(
        report.seeks[0].replayed_requests, 1,
        "producer4 retains the true future admission6"
    );
    assert_eq!(
        report
            .voice_completion_receipts
            .iter()
            .filter(|receipt| matches!(receipt.state, VoicePreparationState::Ready { .. }))
            .map(|receipt| receipt.observed_tick)
            .collect::<Vec<_>>(),
        [6, 6]
    );
    assert!(
        report.diagnostics.assets_late >= 2,
        "the original producer displacement stays explicit"
    );
    assert_dual_voice_seek_continuation(
        &report, &primary, &secondary, voice, 6, 5, 14, &first, &second,
    )
}

#[test]
fn a_partial_dual_completion_survives_repeated_seeks_without_early_readiness_or_deadlock()
-> io::Result<()> {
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
    wait_for("the original dual Play to wait at2", || {
        released.load(Ordering::Acquire) == 4 && service.diagnostics().blocks_rendered >= 2
    })?;
    pause_voice_worker(&service)?;
    service.seek(4, 2)?;
    wait_for("the first seek to4", || service.diagnostics().seeks == 1)?;
    pause_voice_worker(&service)?;
    delivery.send(AssetEvent::VoiceSecondary {
        alias: voice.alias,
        container: second.clone(),
    })?;
    wait_for("only secondary completion observed at4", || {
        service.diagnostics().assets_loaded == 1
    })?;
    service.seek(3, 3)?;
    wait_for("the backward seek before that completion", || {
        service.diagnostics().seeks == 2
    })?;
    pause_voice_worker(&service)?;
    delivery.send(AssetEvent::Voice {
        alias: voice.alias,
        container: first.clone(),
    })?;
    wait_for("late primary completion observed at3", || {
        service.diagnostics().assets_loaded == 2
    })?;
    let mut batch = TickAudioRequests::empty(3, 3);
    batch.requests.push(keyed_voice_stop(3));
    sender.send(batch)?;
    wait_for("the repeated-seek destination Stop publication", || {
        released.load(Ordering::Acquire) == 5
    })?;
    service.control().host_holds()?;
    render_voice_prefix(&service, &sender, 3, 3, 14)?;
    let report = service.join()?;
    assert_eq!(report.final_generation, 3);
    let ready = report
        .voice_completion_receipts
        .iter()
        .filter(|receipt| matches!(receipt.state, VoicePreparationState::Ready { .. }))
        .map(|receipt| (receipt.key, receipt.observed_tick))
        .collect::<Vec<_>>();
    assert_eq!(
        ready,
        [
            (AssetKey::VoiceSecondary(voice.alias), 4),
            (AssetKey::Voice(voice.alias), 3)
        ]
    );
    assert_dual_voice_seek_continuation(
        &report, &primary, &secondary, voice, 4, 3, 14, &first, &second,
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
fn already_issued_se_and_voice_commands_execute_during_in_game_pause() -> io::Result<()> {
    let voice = VoiceRequest::new(340_201, 1).ok_or_else(|| other("voice alias overflow"))?;
    let bank = looping_test_bank([0x77, 0x25, 0xb3])?;
    let mut assets = AudioAssets::default();
    assets.voices.push((voice.alias, bank.bytes().to_vec()));
    assets.banks.insert(bank);
    let mut batches = batches_with(12, &[(6, play_se(0)), (7, AudioRequestKind::Voice(voice))]);
    for batch in &mut batches {
        batch.pause = lycoris_engine::world::audio::InGameAudioPause {
            scene_held: true,
            master_volume: 0x17ff,
        };
    }
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let (sink, pcm) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40));
    let report = AudioPlaybackService::start(fast_config(800), assets, source, sink)?.join()?;
    assert_eq!(report.diagnostics.blocks_submitted, 12);
    assert_eq!(report.ticks[5].mix_rms, 0);
    assert!(
        report.ticks[6].se_rms > 0,
        "an already-issued SE must reach the IOP during pause"
    );
    assert!(
        report.ticks[7].voice_rms > 0,
        "an already-issued dialogue must reach the IOP during pause"
    );
    assert!(
        report.ticks[8].voice_rms > 0,
        "dialogue playback must continue after its paused start"
    );
    let pcm = locked(&pcm)?;
    assert!(pcm[6].1.iter().any(|frame| *frame != [0, 0]));
    assert!(pcm[7].1.iter().any(|frame| *frame != [0, 0]));
    Ok(())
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

#[test]
fn cold_reconstruction_into_in_game_pause_preserves_duck_and_source_position() -> io::Result<()> {
    let total = 24;
    let target = 8;
    let batches = in_game_pause_batches(total, 1, 0);
    let make_sink = || -> io::Result<(RecordingSink, SubmissionLog)> {
        Ok(RecordingSink::new(
            SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40),
        ))
    };
    let (sink, reference) = make_sink()?;
    let source = RecordedRequestSource::new(batches.clone(), ENGINE_TICK_RATE, 1).free_running();
    AudioPlaybackService::start(fast_config(800), in_game_pause_assets()?, source, sink)?.join()?;

    let (sender, source, _) = session_publication_channel(1);
    let (sink, reconstructed) = make_sink()?;
    let service =
        AudioPlaybackService::start(fast_config(800), in_game_pause_assets()?, source, sink)?;
    let complete = service.control().reconstruct_until(target)?;
    for batch in batches.iter().take(target as usize) {
        sender.send_batch(batch.clone())?;
    }
    complete
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert!(locked(&reconstructed)?.is_empty());
    for batch in batches.into_iter().skip(target as usize) {
        sender.send_batch(batch)?;
    }
    sender.close();
    service.resume()?;
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_replayed_silently, target);
    assert_eq!(report.diagnostics.blocks_submitted, total - target);
    assert_eq!(
        locked(&reconstructed)?
            .iter()
            .map(|(_, block)| block)
            .collect::<Vec<_>>(),
        locked(&reference)?
            .iter()
            .skip(target as usize)
            .map(|(_, block)| block)
            .collect::<Vec<_>>(),
    );
    Ok(())
}

#[test]
fn host_loading_keeps_existing_pcm_and_restores_its_held_boundary() -> io::Result<()> {
    let target = 5u64; // More than the four-block startup prime.
    let make_assets = || -> io::Result<AudioAssets> {
        let mut assets = AudioAssets::default();
        assets.banks.insert(host_hold_test_bank()?);
        Ok(assets)
    };
    let make_sink = || -> io::Result<(RecordingSink, SubmissionLog)> {
        Ok(RecordingSink::new(SimulatedSink::try_new(
            48_000, 48_000, 16_384,
        )?))
    };
    let history = batches_with(target, &[(0, play_se(0))]);
    let (sender, source, _) = session_publication_channel(1);
    let (sink, live_pcm) = make_sink()?;
    let service = AudioPlaybackService::start(fast_config(800), make_assets()?, source, sink)?;
    let control = service.control();
    control.set_host_hold(true);
    for batch in history.iter().cloned() {
        sender.send_batch(batch)?;
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if control
            .host_holds()?
            .iter()
            .map(|hold| hold.frames)
            .sum::<u64>()
            >= 3_200
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err(other("host PCM continuation did not begin after priming"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    control.pause()?;
    let holds = control.host_holds()?;
    assert!(holds.iter().all(|hold| hold.tick == target));
    let hold_frames = holds.iter().map(|hold| hold.frames).sum::<u64>();
    assert!(hold_frames >= 3_200);
    assert!(
        service.clock().reading().playback_sample <= target * 800,
        "physical continuation must not advance the held picture clock"
    );
    assert!(
        service.clock().reading().lead_frames <= 3 * 800,
        "held PCM must not fill the ordinary eight-block lookahead before resume"
    );
    control.set_host_hold(false);
    let held_blocks = (hold_frames / 800) as usize;
    assert!(
        locked(&live_pcm)?
            .iter()
            .skip(target as usize)
            .flat_map(|(_, block)| block)
            .flatten()
            .any(|sample| *sample != 0),
        "loading must continue existing sound, not synthesize silence"
    );

    let (restore_sender, restore_source, _) = session_publication_channel(1);
    let (sink, restored_pcm) = make_sink()?;
    let restored =
        AudioPlaybackService::start(fast_config(800), make_assets()?, restore_source, sink)?;
    let completed = restored.control().reconstruct_with_holds(target, holds)?;
    for batch in history {
        restore_sender.send_batch(batch)?;
    }
    completed
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert!(locked(&restored_pcm)?.is_empty());
    for batch in batches_with(8, &[]).into_iter().skip(target as usize) {
        sender.send_batch(batch.clone())?;
        restore_sender.send_batch(batch)?;
    }
    sender.close();
    restore_sender.close();
    control.resume()?;
    restored.resume()?;
    service.join()?;
    restored.join()?;
    let live = locked(&live_pcm)?;
    let loaded = locked(&restored_pcm)?;
    assert_eq!(
        live.iter()
            .skip(target as usize + held_blocks)
            .map(|(_, block)| block)
            .collect::<Vec<_>>(),
        loaded.iter().map(|(_, block)| block).collect::<Vec<_>>(),
        "saved host-continuation PCM state must resume exactly"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets and LYCORIS_USA_ISO"]
fn lazy_music_residency_covers_the_native_catalog_and_reuses_ids() -> io::Result<()> {
    let Some(mut assets) = music_25_assets()? else {
        return Err(other("requires USA source and LYCORIS_USA_ISO"));
    };
    let prepared = assets.bgm.remove(0).1;
    let (delivery, inbox) = asset_channel();
    let count = lycoris_audio::bgm_schedule::MUSIC_COUNT;
    // Shared valid codec input isolates residency from differences between songs.
    // Fill every native ID, then revisit it: neither operation may spend a
    // session-lifetime admission counter. The final ID must actually sound.
    for music in (1..=count).chain(1..=count) {
        delivery.send(AssetEvent::Bgm {
            music,
            prepared: prepared.clone(),
        })?;
    }
    let set = BgmRequest::decode(0x70, 2, &[1_638_400_000 + i64::from(count), 0])
        .ok_or_else(|| other("set did not decode"))?;
    let batches = batches_with(
        100,
        &[
            (0, AudioRequestKind::Bgm(set)),
            (1, AudioRequestKind::Bgm(BgmRequest::Play { bank: 2 })),
        ],
    );
    let source = RecordedRequestSource::new(batches, ENGINE_TICK_RATE, 1).free_running();
    let (sink, pcm) =
        RecordingSink::new(SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40));
    let report = AudioPlaybackService::start_with_inbox(
        fast_config(800),
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?
    .join()?;
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert_eq!(report.diagnostics.assets_loaded, u64::from(count));
    assert!(
        locked(&pcm)?
            .iter()
            .flat_map(|(_, block)| block)
            .flatten()
            .any(|x| *x != 0),
        "last catalog entry must decode audible PCM after earlier music deliveries"
    );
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

#[test]
fn native_bgm_worker_host_hold_retains_prime_reserve_of_exact_committed_pcm() -> io::Result<()> {
    check_native_bgm_host_hold_reserve(HostHoldReserve::Preparation)
}

#[test]
fn native_bgm_presentation_hold_bounds_fixed_picture_audio_and_preserves_pcm() -> io::Result<()> {
    check_native_bgm_host_hold_reserve(HostHoldReserve::Realtime)
}

#[test]
fn native_bgm_pending_live_asset_uses_short_reserve_without_an_explicit_host_hold() -> io::Result<()>
{
    check_native_bgm_host_hold_reserve(HostHoldReserve::PendingAsset)
}

#[derive(Clone, Copy)]
enum HostHoldReserve {
    Preparation,
    Realtime,
    PendingAsset,
}

fn check_native_bgm_host_hold_reserve(mode: HostHoldReserve) -> io::Result<()> {
    let mut expected = Vec::new();
    let (delivery, inbox) = asset_channel();
    let pending_asset = matches!(mode, HostHoldReserve::PendingAsset);
    if pending_asset {
        delivery.pending(AssetKey::Voice(340_201_001))?;
    }
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start_with_inbox(
        ServiceConfig {
            generation: 77,
            prime_blocks: 4,
            lead_blocks: 8,
            ..fast_config(800)
        },
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    let control = service.control();
    control.set_host_hold(true);
    // Initial priming needs ordinary publications to make those EE ticks
    // available; fixed-EE holds are eligible once the endpoint has started.
    for serial in 1..=4 {
        let span = native_transport_span(serial, serial - 1, serial, 800)?;
        expected.push(native_master_pcm(&span.pcm));
        sender.publish(&native_transport_publication(
            77,
            native_transport_batch(9, serial, serial - 1, vec![span])?,
        ))?;
    }
    wait_for("the native startup reserve", || {
        locked(&pcm).is_ok_and(|p| p.len() == 4)
    })?;
    match mode {
        HostHoldReserve::Preparation => {}
        HostHoldReserve::Realtime => control.set_realtime_host_hold(),
        HostHoldReserve::PendingAsset => control.set_host_hold(false),
    }
    let held_tick = if pending_asset { 4 } else { 3 };
    let next = (5..=8)
        .map(|serial| native_transport_span(5, held_tick, serial, 800))
        .collect::<io::Result<Vec<_>>>()?;
    expected.extend(next.iter().map(|span| native_master_pcm(&span.pcm)));
    let batch = native_transport_batch(9, 5, held_tick, next)?;
    if pending_asset {
        let mut publication = TickAudioRequests::empty(held_tick, 77);
        publication.bgm_dispatch = lycoris_engine::bgm_service::BgmDispatch::NativeCommitted(batch);
        publication.requests.push(TickAudioRequest {
            tick: held_tick,
            order: 0,
            kind: voice_request(340_201_001),
        });
        sender.send_batch(publication)?;
    } else {
        let receipt = sender
            .publish_bgm_service(&batch)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| other(e.to_string()))??;
        assert_eq!(
            receipt.disposition,
            lycoris_audio::bgm_output::BgmDeliveryDisposition::Accepted
        );
    }
    let reserve_blocks = if matches!(mode, HostHoldReserve::Preparation) {
        4
    } else {
        2
    };
    for callback in 1..=8 - reserve_blocks {
        consumed.store(callback * 800, Ordering::Release);
        // Already queued ordinary audio drains naturally; no submitted sound
        // is truncated when the short presentation fence starts.
        let submitted_blocks = (callback + reserve_blocks).max(4);
        wait_for(
            "the held native reserve to refill before another callback",
            || locked(&pcm).is_ok_and(|p| p.len() == submitted_blocks as usize),
        )?;
        let submitted = locked(&pcm)?.len() as u64 * 800;
        assert_eq!(
            submitted - consumed.load(Ordering::Acquire),
            (submitted_blocks - callback) * 800
        );
        assert!(submitted - consumed.load(Ordering::Acquire) <= 6400);
    }
    assert_eq!(link.last_submitted_tick(), Some(held_tick));
    assert!(control.bgm_delivery_overrun().is_none());
    control.stop()?;
    let report = service.join()?;
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(report.totals.missing_frames, 0);
    let music = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (
            music.cut.service_serial,
            music.cut.span_serial,
            music.consumed_source_frames
        ),
        (5, 8, 6400)
    );
    assert!(music.pending.is_empty() && music.staged.is_empty() && music.overrun.is_none());
    Ok(())
}

#[test]
fn native_bgm_worker_full_ready_capacity_is_retained_across_pause_then_consumed_in_order()
-> io::Result<()> {
    use lycoris_audio::bgm_output::BgmDeliveryDisposition;
    let first = native_transport_batch(
        9,
        1,
        0,
        (1..=8)
            .map(|serial| native_transport_span(1, 0, serial, 100))
            .collect::<io::Result<Vec<_>>>()?,
    )?;
    let second = native_transport_batch(9, 2, 20, vec![native_transport_span(2, 20, 9, 800)?])?;
    let (sender, source, _) = session_publication_channel(77);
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
    pause_voice_worker(&service)?;
    let control = service.control();
    assert!(control.is_paused());
    assert_eq!(
        sender
            .publish_bgm_service(&first)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| other(e.to_string()))??
            .disposition,
        BgmDeliveryDisposition::Accepted
    );
    let pending = sender.publish_bgm_service(&second)?;
    std::thread::sleep(Duration::from_millis(35));
    assert!(matches!(
        pending.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    assert!(control.bgm_delivery_overrun().is_none());
    assert!(locked(&pcm)?.is_empty());
    sender.publish(&native_transport_publication(77, first.clone()))?;
    control.set_host_hold(true);
    service.resume()?;
    assert_eq!(
        pending
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| other(e.to_string()))??
            .disposition,
        BgmDeliveryDisposition::Accepted
    );
    wait_for("the capacity-releasing first PCM block", || {
        locked(&pcm).is_ok_and(|p| p.len() == 1)
    })?;
    consumed.store(800, Ordering::Release);
    wait_for("the retained post-pause PCM block", || {
        locked(&pcm).is_ok_and(|p| p.len() == 2)
    })?;
    control.set_host_hold(false);
    control.stop()?;
    let report = service.join()?;
    let first_pcm: Vec<_> = first
        .output
        .iter()
        .flat_map(|s| s.pcm.iter().copied())
        .collect();
    assert_eq!(locked(&pcm)?[0].1, native_master_pcm(&first_pcm));
    assert_eq!(locked(&pcm)?[1].1, native_master_pcm(&second.output[0].pcm));
    let future = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (
            future.cut.service_serial,
            future.cut.span_serial,
            future.consumed_source_frames
        ),
        (2, 9, 1600)
    );
    assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    Ok(())
}

#[test]
fn native_bgm_worker_ordinary_only_asset_hold_reads_past_lead_and_resumes_exact_pcm()
-> io::Result<()> {
    use lycoris_engine::bgm_service::BgmDispatch;
    let voice = keyed_voice_fixture();
    let body = looping_test_bank([0x77, 0x25, 0xb3])?.bytes().to_vec();
    let banks = SeBankSet::default();
    let mut reference = AudioTimeline::engine_default().map_err(|e| other(e.to_string()))?;
    reference
        .voice_library_mut()
        .insert(voice.alias, body.clone());
    reference.submit_voice(ScheduledVoice {
        tick: 1,
        order: 5,
        request: voice,
    });
    let AudioRequestKind::Se(stop) = keyed_voice_stop(2).kind else {
        unreachable!()
    };
    reference.submit_se(ScheduledRequest {
        tick: 2,
        order: 0,
        request: stop,
    });
    let mut expected = Vec::new();
    for serial in 1..=15 {
        reference.commit_bgm(&constant_native_transport_batch(serial, serial - 1)?, 9)?;
        let mut raw = [0i16; 1600];
        if (2..=6).contains(&serial) {
            reference.render_host_hold_dual(&banks, &mut raw, None)?;
        } else {
            reference.render_tick(&banks, &mut raw)?;
        }
        expected.push(
            raw.chunks_exact(2)
                .map(|p| [p[0], p[1]])
                .collect::<Vec<_>>(),
        );
    }
    assert!(
        expected[..6]
            .iter()
            .all(|block| *block == native_master_pcm(&vec![[1200, -900]; 800]))
    );
    assert_ne!(
        expected[6], expected[5],
        "the prepared voice must start on resume"
    );

    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(voice.alias))?;
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start_with_inbox(
        ServiceConfig {
            generation: 77,
            prime_blocks: 1,
            lead_blocks: 1,
            ..fast_config(800)
        },
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    for serial in 1..=6 {
        let tick = serial - 1;
        let mut batch = TickAudioRequests::empty(tick, 77);
        batch.bgm_dispatch =
            BgmDispatch::NativeCommitted(constant_native_transport_batch(serial, tick)?);
        if tick == 1 {
            batch.requests.push(TickAudioRequest {
                tick,
                order: 5,
                kind: AudioRequestKind::Voice(voice),
            });
        } else if tick == 2 {
            batch.requests.push(keyed_voice_stop(tick));
        }
        if serial > 1 {
            consumed.store((serial - 1) * 800, Ordering::Release);
        }
        sender.send_batch(batch)?;
        wait_for("ordinary-only native PCM beyond the held EE lead", || {
            locked(&pcm).is_ok_and(|p| p.len() == serial as usize)
        })?;
    }
    assert_eq!(
        link.stats().consumed,
        6,
        "no independent fixed-EE lane is supplied by this fixture"
    );
    assert_eq!(
        service
            .control()
            .host_holds()?
            .iter()
            .map(|hold| hold.frames)
            .sum::<u64>(),
        4000
    );
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        expected[..6]
    );
    assert!(service.control().bgm_delivery_overrun().is_none());
    delivery.send(AssetEvent::Voice {
        alias: voice.alias,
        container: body,
    })?;
    for serial in 7..=15 {
        let tick = serial - 1;
        let mut batch = TickAudioRequests::empty(tick, 77);
        batch.bgm_dispatch =
            BgmDispatch::NativeCommitted(constant_native_transport_batch(serial, tick)?);
        consumed.store((serial - 1) * 800, Ordering::Release);
        sender.send_batch(batch)?;
        wait_for(
            "ordinary-only native resume and retained keyed fade",
            || locked(&pcm).is_ok_and(|p| p.len() == serial as usize),
        )?;
    }
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(service.control().bgm_delivery_overrun().is_none());
    service.control().stop()?;
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 10);
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert_eq!(
        report.diagnostics.assets_late, 0,
        "the held producer ticks were not displaced"
    );
    assert!(
        report
            .ticks
            .iter()
            .filter(|t| t.tick >= 1 && t.voice_rms != 0)
            .count()
            >= 5
    );
    assert!(report.final_voice_holds.is_empty() && report.final_voice_future.pending.is_empty());
    assert!(report.final_voice_future.primary.sources.is_empty());
    assert_eq!(report.final_voice_future.primary.sounding, 0);
    let music = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (music.cut.service_serial, music.consumed_source_frames),
        (15, 12000)
    );
    assert!(music.pending.is_empty() && music.staged.is_empty() && music.overrun.is_none());
    Ok(())
}

#[test]
fn native_bgm_worker_ordinary_future_budget_retains_play_stop_and_next_envelope() -> io::Result<()>
{
    use lycoris_audio::{bgm_output::BgmDeliveryOverrunReason, playback_service::ASSET_HOLD_LIMIT};
    use lycoris_engine::bgm_service::BgmDispatch;
    let voice = keyed_voice_fixture();
    let body = looping_test_bank([0x77, 0x25, 0xb3])?.bytes().to_vec();
    let (delivery, inbox) = asset_channel();
    delivery.pending(AssetKey::Voice(voice.alias))?;
    let (sender, source, _) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let mut assets = AudioAssets::default();
    assets.banks.insert(host_hold_test_bank()?);
    let service = AudioPlaybackService::start_with_inbox(
        ServiceConfig {
            generation: 77,
            prime_blocks: 1,
            lead_blocks: 1,
            ..fast_config(800)
        },
        assets,
        Some(inbox),
        source,
        sink,
    )?;
    for serial in 1..=3 {
        let tick = serial - 1;
        let mut batch = TickAudioRequests::empty(tick, 77);
        batch.bgm_dispatch =
            BgmDispatch::NativeCommitted(constant_native_transport_batch(serial, tick)?);
        if tick == 1 {
            batch.requests.push(TickAudioRequest {
                tick,
                order: 5,
                kind: AudioRequestKind::Voice(voice),
            });
        } else if tick == 2 {
            // These ordinary SE operations are held at their real tick by the
            // unrelated voice admission. They occupy the actual future queue.
            for order in 0..ASSET_HOLD_LIMIT {
                batch.requests.push(TickAudioRequest {
                    tick,
                    order,
                    kind: AudioRequestKind::Se(AudioRequest::Stack {
                        pushed: false,
                        fade: 0,
                    }),
                });
            }
            let mut stop = keyed_voice_stop(tick);
            stop.order = ASSET_HOLD_LIMIT;
            batch.requests.push(stop);
        }
        if serial > 1 {
            consumed.store((serial - 1) * 800, Ordering::Release);
        }
        sender.send_batch(batch)?;
        wait_for("the native budget fixture's admitted prefix", || {
            locked(&pcm).is_ok_and(|p| p.len() == serial as usize)
        })?;
    }
    let mut retained = TickAudioRequests::empty(3, 77);
    retained.bgm_dispatch = BgmDispatch::NativeCommitted(constant_native_transport_batch(4, 3)?);
    retained.requests.push(TickAudioRequest {
        tick: 3,
        order: 0,
        kind: play_se(0),
    });
    sender.send_batch(retained)?;
    wait_for("bounded ordinary future refusal", || {
        service.control().bgm_delivery_overrun().is_some()
    })?;
    assert_eq!(
        service.control().bgm_delivery_overrun().unwrap().reason,
        BgmDeliveryOverrunReason::ProducerDetached
    );
    assert_eq!(
        service.diagnostics().assets_refused,
        0,
        "ordinary requests remain retained"
    );
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        vec![native_master_pcm(&vec![[1200, -900]; 800]); 3]
    );
    delivery.send(AssetEvent::Voice {
        alias: voice.alias,
        container: body,
    })?;
    for tick in 4..=9 {
        let mut batch = TickAudioRequests::empty(tick, 77);
        batch.bgm_dispatch =
            BgmDispatch::NativeCommitted(constant_native_transport_batch(tick + 1, tick)?);
        sender.send_batch(batch)?;
    }
    sender.close();
    consumed.store(u64::MAX, Ordering::Release);
    wait_for("ordinary EE resume after the scoped music refusal", || {
        matches!(
            service.state(),
            ServiceState::Stopped | ServiceState::Failed
        )
    })?;
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 10);
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert!(report.final_voice_holds.is_empty() && report.final_voice_future.pending.is_empty());
    assert!(report.final_voice_future.primary.sources.is_empty());
    assert_eq!(report.final_voice_future.primary.sounding, 0);
    assert!(
        report.ticks.iter().any(|t| t.tick == 1 && t.voice_rms != 0),
        "the retained Play must execute"
    );
    assert!(
        report.ticks.iter().any(|t| t.tick == 3 && t.se_rms != 0),
        "the refused bypass envelope must execute at its original tick"
    );
    assert_eq!(
        report.ticks.iter().filter(|t| t.tick == 2).count(),
        1,
        "the retained Stop tick executes once after its predecessor"
    );
    let music = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (music.cut.service_serial, music.consumed_source_frames),
        (3, 2400)
    );
    assert!(music.overrun.is_some());
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "audio.bgm.delivery_overrun"
                && note.detail.contains("before ordinary tick 3"))
    );
    Ok(())
}

#[test]
fn native_bgm_worker_orders_fixed_held_before_missing_normal_without_moving_ee() -> io::Result<()> {
    use lycoris_audio::bgm_output::BgmDeliveryDisposition;
    let first = native_transport_batch(9, 1, 0, vec![native_transport_span(1, 0, 1, 800)?])?;
    let held = native_transport_batch(9, 2, 0, vec![native_transport_span(2, 0, 2, 800)?])?;
    let next = native_transport_batch(9, 3, 1, Vec::new())?;
    let (sender, source, link) = session_publication_channel(77);
    let (mut sink, primary) = RecordingSink::new(SimulatedSink::try_new(48000, 48000, 8192)?);
    let secondary = Arc::new(Mutex::new(Vec::new()));
    sink.secondary_log = Some(Arc::clone(&secondary));
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            ..fast_config(800)
        },
        AudioAssets::default(),
        source,
        sink,
    )?;
    pause_voice_worker(&service)?;
    for disposition in [
        BgmDeliveryDisposition::Accepted,
        BgmDeliveryDisposition::Duplicate,
    ] {
        let receipt = sender
            .publish_bgm_service(&held)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| other(error.to_string()))??;
        assert_eq!(receipt.disposition, disposition);
        assert_eq!(
            receipt.span_serial, 0,
            "held credit 2 is retained before normal credit 1"
        );
    }
    assert_eq!(link.stats().published, 0);
    assert_eq!(link.last_submitted_tick(), None);
    assert_eq!(service.diagnostics().blocks_rendered, 0);
    assert_eq!(service.clock().reading().tick, 0);
    assert!(locked(&primary)?.is_empty());
    sender.publish(&native_transport_publication(77, first.clone()))?;
    sender.publish(&native_transport_publication(77, next))?;
    service.resume()?;
    sender.close();
    let report = service.join()?;
    let recorded = locked(&primary)?;
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].1, native_master_pcm(&first.output[0].pcm));
    assert_eq!(recorded[1].1, native_master_pcm(&held.output[0].pcm));
    assert_eq!(*recorded, *locked(&secondary)?);
    assert_eq!(report.diagnostics.blocks_rendered, 2);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    let future = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (
            future.attachment,
            future.cut.service_serial,
            future.cut.span_serial
        ),
        (9, 3, 2)
    );
    assert_eq!(future.consumed_source_frames, 1600);
    assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    Ok(())
}

#[test]
fn native_bgm_worker_cold_prefix_is_bounded_silent_and_resumes_the_next_dma_read() -> io::Result<()>
{
    use lycoris_audio::bgm_output::{BgmConsumerCut, BgmDeliveryDisposition};
    let first = native_transport_batch(9, 1, 0, vec![native_transport_span(1, 0, 1, 800)?])?;
    let held = native_transport_batch(9, 2, 0, vec![native_transport_span(2, 0, 2, 800)?])?;
    let second = native_transport_batch(9, 3, 1, vec![native_transport_span(3, 1, 3, 800)?])?;
    let next = native_transport_batch(9, 4, 2, vec![native_transport_span(4, 2, 4, 800)?])?;
    let (sender, source, _) = session_publication_channel(77);
    let (sink, pcm) = RecordingSink::new(SimulatedSink::try_new(48000, 48000, 8192)?);
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            ..fast_config(800)
        },
        AudioAssets::default(),
        source,
        sink,
    )?;
    let control = service.control();
    control
        .begin_bgm_reconstruction(9, 1)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    let missing = control
        .commit_bgm(held.clone())?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))?;
    assert!(missing.is_err_and(|error| error.kind() == io::ErrorKind::InvalidData));
    let ordinary_complete = control.reconstruct_until(2)?;
    for original in [&first, &held, &second] {
        assert_eq!(
            sender
                .publish_bgm_service(original)?
                .recv_timeout(Duration::from_secs(5))
                .map_err(|error| other(error.to_string()))??
                .disposition,
            BgmDeliveryDisposition::Accepted
        );
    }
    // Both ordinary markers arrive after all 3 source credits: the first is a
    // nonadjacent duplicate and carries no retained PCM history.
    sender.publish_reconstruction_after_bgm(&native_transport_publication(77, first), None)?;
    sender.publish_reconstruction_after_bgm(&native_transport_publication(77, second), None)?;
    ordinary_complete
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    let cut = BgmConsumerCut {
        ee_tick: 1,
        service_serial: 3,
        span_serial: 3,
    };
    control
        .finish_bgm_reconstruction(9, cut)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    assert!(
        locked(&pcm)?.is_empty(),
        "all historical DMA output is discarded before resume"
    );
    let stale = native_transport_batch(8, 4, 2, Vec::new())?;
    assert_eq!(
        sender
            .publish_bgm_service(&stale)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| other(error.to_string()))??
            .disposition,
        BgmDeliveryDisposition::Discarded
    );
    sender.publish(&native_transport_publication(77, next.clone()))?;
    service.resume()?;
    sender.close();
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_replayed_silently, 2);
    assert_eq!(report.diagnostics.blocks_submitted, 1);
    let pcm = locked(&pcm)?;
    assert_eq!(pcm.len(), 1);
    assert_eq!(pcm[0].1, native_master_pcm(&next.output[0].pcm));
    let future = report.final_bgm_consumer.unwrap();
    assert_eq!(
        (
            future.cut.service_serial,
            future.cut.span_serial,
            future.consumed_source_frames
        ),
        (4, 4, 3200)
    );
    assert!(
        future.pending.is_empty()
            && future.staged.is_empty()
            && future.reconstruction_target.is_none()
    );
    Ok(())
}

#[test]
fn native_bgm_worker_delivery_overrun_preserves_both_voice_lanes_and_ordinary_se_pcm()
-> io::Result<()> {
    use lycoris_audio::bgm_output::{BgmDeliveryDisposition, BgmDeliveryOverrunReason};
    use lycoris_engine::bgm_service::BgmDispatch;
    let voice = keyed_voice_fixture();
    let primary_body = looping_test_bank([0x77, 0x25, 0xb3])?.bytes().to_vec();
    let secondary_body = looping_test_bank([0x31, 0x43, 0x65])?.bytes().to_vec();
    let mut assets = AudioAssets::default();
    assets.banks.insert(host_hold_test_bank()?);
    assets.voices.push((voice.alias, primary_body.clone()));
    assets
        .voices_secondary
        .push((voice.alias, secondary_body.clone()));
    let reference_banks = assets.banks.clone();
    let mut reference =
        AudioTimeline::engine_default().map_err(|error| other(error.to_string()))?;
    reference
        .voice_library_mut()
        .insert(voice.alias, primary_body);
    reference
        .arm_secondary_voice_lane()
        .insert(voice.alias, secondary_body);
    let AudioRequestKind::Se(se) = play_se(0) else {
        unreachable!()
    };
    reference.submit_se(ScheduledRequest {
        tick: 0,
        order: 0,
        request: se.clone(),
    });
    reference.submit_voice(ScheduledVoice {
        tick: 0,
        order: 1,
        request: voice,
    });
    let mut expected_primary = Vec::new();
    let mut expected_secondary = Vec::new();
    for _ in 0..4 {
        let mut primary = [0i16; 1600];
        let mut secondary = primary;
        reference.render_tick_dual(&reference_banks, &mut primary, Some(&mut secondary))?;
        expected_primary.push(primary.as_chunks::<2>().0.to_vec());
        expected_secondary.push(secondary.as_chunks::<2>().0.to_vec());
    }
    let (sender, source, _) = session_publication_channel(77);
    let (mut sink, primary) = RecordingSink::new(SimulatedSink::try_new(48000, 48000, 8192)?);
    let secondary = Arc::new(Mutex::new(Vec::new()));
    sink.secondary_log = Some(Arc::clone(&secondary));
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            ..fast_config(800)
        },
        assets,
        source,
        sink,
    )?;
    pause_voice_worker(&service)?;
    sender
        .publish_bgm_service(&native_transport_batch(9, 1, 0, Vec::new())?)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| other(error.to_string()))??;
    for serial in 2..=10 {
        // Exercise explicit immediate admission refusal here. The live
        // service lane instead retains a full-capacity delivery until ready
        // PCM can render, including across a frozen host pause.
        let receipt = service
            .control()
            .commit_bgm(native_transport_batch(
                9,
                serial,
                0,
                vec![native_transport_span(serial, 0, serial - 1, 1024)?],
            )?)?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| other(error.to_string()))??;
        assert_eq!(
            receipt.disposition,
            if serial == 10 {
                BgmDeliveryDisposition::DeliveryOverrun
            } else {
                BgmDeliveryDisposition::Accepted
            }
        );
    }
    assert_eq!(
        service.control().bgm_delivery_overrun().unwrap().reason,
        BgmDeliveryOverrunReason::Capacity
    );
    assert!(service.control().unsupported().is_none());
    for tick in 0..4 {
        let mut ordinary = TickAudioRequests::empty(tick, 77);
        ordinary.bgm_dispatch =
            BgmDispatch::NativeCommitted(native_transport_batch(9, 11 + tick, tick, Vec::new())?);
        if tick == 0 {
            ordinary.requests = vec![
                TickAudioRequest {
                    tick,
                    order: 0,
                    kind: AudioRequestKind::Se(se.clone()),
                },
                TickAudioRequest {
                    tick,
                    order: 1,
                    kind: AudioRequestKind::Voice(voice),
                },
            ];
        }
        sender.send_batch(ordinary)?;
    }
    service.resume()?;
    sender.close();
    let report = service.join()?;
    assert_eq!(report.diagnostics.blocks_rendered, 4);
    assert_eq!(report.diagnostics.starvation_frames_bgm, 0);
    assert!(report.ticks.iter().all(|tick| tick.bgm_rms == 0));
    assert!(
        report
            .ticks
            .iter()
            .any(|tick| tick.se_rms > 0 && tick.voice_rms > 0)
    );
    assert_eq!(
        locked(&primary)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        expected_primary
    );
    assert_eq!(
        locked(&secondary)?
            .iter()
            .map(|(_, block)| block.clone())
            .collect::<Vec<_>>(),
        expected_secondary
    );
    assert_eq!(
        report.final_voice_future.digest,
        reference.voice_future_inspection().digest
    );
    let future = report.final_bgm_consumer.unwrap();
    assert_eq!(
        future.cut.service_serial, 9,
        "refused source credits never become physical admission receipts"
    );
    assert_eq!(future.consumed_source_frames, 0);
    assert_eq!(
        future.overrun.unwrap().reason,
        BgmDeliveryOverrunReason::Capacity
    );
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

#[test]
fn unqualified_legacy_hold_still_requires_its_first_ordinary_watermark() -> io::Result<()> {
    let (sender, source, link) = session_publication_channel(77);
    let (sink, pcm, _) = controlled_bgm_sink();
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
    let first = constant_native_transport_batch(1, 0)?;
    sender
        .publish_bgm_service(&first)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| other(e.to_string()))??;
    std::thread::sleep(Duration::from_millis(35));
    assert!(locked(&pcm)?.is_empty());
    assert_eq!(service.state(), ServiceState::Priming);
    assert_eq!(link.last_submitted_tick(), None);
    sender.publish(&native_transport_publication(77, first.clone()))?;
    wait_for("legacy ordinary priming watermark", || {
        locked(&pcm).is_ok_and(|rows| rows.len() == 1)
    })?;
    control.set_host_hold(false);
    control.stop()?;
    let report = service.join()?;
    assert_eq!(locked(&pcm)?[0].1, native_master_pcm(&first.output[0].pcm));
    assert_eq!(report.final_positions.tick, 1);
    Ok(())
}

#[test]
fn source_sound_delivery_rebind_resumes_after_detachment() -> io::Result<()> {
    use lycoris_audio::bgm_output::BgmConsumerCut;
    let (sender, source, _) = session_publication_channel(77);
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
    sender.publish(&native_transport_publication(
        77,
        startup_sound_transport_batch(1, 0)?,
    ))?;
    wait_for("source sound clock playing", || {
        service.clock().reading().playing
    })?;
    consumed.store(800, Ordering::Release);
    let cut = BgmConsumerCut {
        ee_tick: 0,
        service_serial: 1,
        span_serial: 1,
    };
    control
        .detach_bgm_delivery(9, cut)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| other(e.to_string()))??;
    // The qualified sound owner waits for the host's rebind, silent.
    std::thread::sleep(Duration::from_millis(100));
    assert_ne!(service.state(), ServiceState::Failed);
    assert!(control.bgm_delivery_overrun().is_some());
    assert_eq!(locked(&pcm)?.len(), 1, "no zero block while detached");
    control
        .rebind_bgm_delivery(10, cut, 1)?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| other(e.to_string()))??;
    assert!(control.bgm_delivery_overrun().is_none());
    let mut next = startup_sound_transport_batch(2, 1)?;
    next.session_generation = 10;
    sender.publish(&native_transport_publication(77, next))?;
    wait_for("the rebound epoch renders", || {
        locked(&pcm).is_ok_and(|blocks| blocks.len() >= 2)
    })?;
    assert_ne!(service.state(), ServiceState::Failed);
    assert!(service.failure().is_none());
    Ok(())
}

#[test]
fn source_sound_delivery_detachment_closes_the_clock_and_retains_the_exact_failure()
-> io::Result<()> {
    use lycoris_audio::bgm_output::BgmConsumerCut;
    let (sender, source, _) = session_publication_channel(77);
    let (sink, pcm, consumed) = controlled_bgm_sink();
    let service = AudioPlaybackService::start(
        ServiceConfig {
            generation: 77,
            prime_blocks: 1,
            lead_blocks: 1,
            // No host rebinds here: the explicit failure follows at once.
            bgm_rebind_wait: Duration::ZERO,
            ..fast_config(800)
        },
        AudioAssets::default(),
        source,
        sink,
    )?;
    let control = service.control();
    let first = startup_sound_transport_batch(1, 0)?;
    sender.publish(&native_transport_publication(77, first))?;
    wait_for("source sound clock playing", || {
        service.clock().reading().playing
    })?;
    consumed.store(800, Ordering::Release);
    wait_for("accepted physical position", || {
        service.clock().reading().playback_sample == 800
    })?;
    let before = service.clock().reading();
    assert_eq!(before.generation, 77);
    assert!(before.playing);
    assert_eq!(locked(&pcm)?.len(), 1);
    control
        .detach_bgm_delivery(
            9,
            BgmConsumerCut {
                ee_tick: 0,
                service_serial: 1,
                span_serial: 1,
            },
        )?
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| other(e.to_string()))??;
    wait_for("failed physical source delivery", || {
        service.state() == ServiceState::Failed
    })?;
    let after = service.clock().reading();
    assert!(!after.playing);
    assert_eq!(service.clock().position_frames(), None);
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.playback_sample, before.playback_sample);
    assert_eq!(after.uncertainty_frames, before.uncertainty_frames);
    assert_eq!(
        locked(&pcm)?.len(),
        1,
        "failure produces no zero or duplicate block"
    );
    let failure = service
        .failure()
        .ok_or_else(|| other("physical failure not published"))?;
    assert_eq!(failure.kind, io::ErrorKind::ConnectionAborted);
    assert!(failure.message.contains("ProducerDetached"));
    assert!(
        control.unsupported().is_none(),
        "physical failure is not an accuracy refusal"
    );
    let error = service
        .join()
        .expect_err("retained physical failure must remain explicit");
    assert_eq!(error.kind(), failure.kind);
    assert_eq!(error.to_string(), failure.message);
    Ok(())
}

#[test]
fn closed_held_only_sound_prefix_drains_every_credit_even_below_the_prime_threshold()
-> io::Result<()> {
    for prefix in [1u64, 4] {
        let (sender, source, link) = session_publication_channel(77);
        let (sink, pcm, consumed) = controlled_bgm_sink();
        let service = AudioPlaybackService::start(
            ServiceConfig {
                generation: 77,
                prime_blocks: 6,
                lead_blocks: 6,
                ..fast_config(800)
            },
            AudioAssets::default(),
            source,
            sink,
        )?;
        let mut completions = Vec::new();
        let mut expected = Vec::new();
        for serial in 1..=prefix {
            let batch = startup_sound_transport_batch(serial, 0)?;
            expected.push(startup_sound_expected(&batch)?);
            completions.push(sender.publish_bgm_service(&batch)?);
        }
        sender.close();
        for completion in completions {
            let receipt = completion
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| other(e.to_string()))??;
            assert_eq!(
                receipt.disposition,
                lycoris_audio::bgm_output::BgmDeliveryDisposition::Accepted
            );
        }
        wait_for("closed held-only source prefix", || {
            locked(&pcm).is_ok_and(|rows| rows.len() == prefix as usize)
        })?;
        consumed.store(prefix * 800, Ordering::Release);
        wait_for("held-only source drain", || {
            service.state() == ServiceState::Stopped
        })?;
        assert!(service.failure().is_none());
        assert!(!service.clock().reading().playing);
        assert_eq!(link.last_submitted_tick(), None);
        let report = service.join()?;
        assert_eq!(report.final_positions.tick, 0);
        assert_eq!(report.final_positions.sample, 0);
        assert_eq!(report.diagnostics.blocks_rendered, prefix);
        assert_eq!(report.diagnostics.timeline_frames_submitted, prefix * 800);
        assert_eq!(report.totals.rendered_frames, prefix * 800);
        assert_eq!(report.totals.discarded_frames, 0);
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
            (prefix, prefix * 800)
        );
        assert!(future.pending.is_empty() && future.staged.is_empty() && future.overrun.is_none());
    }
    Ok(())
}

#[test]
fn closed_sound_prefix_rejects_a_promised_ordinary_tick_without_its_source_credit() -> io::Result<()>
{
    let (sender, source, _) = session_publication_channel(77);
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
    let first = startup_sound_transport_batch(1, 1)?;
    let expected = startup_sound_expected(&first)?;
    // This publication promises tick1, but its only credit fills tick0.
    sender.publish(&native_transport_publication(77, first))?;
    sender.close();
    wait_for(
        "first complete sound credit before the missing terminal credit",
        || locked(&pcm).is_ok_and(|rows| rows.len() == 1),
    )?;
    consumed.store(800, Ordering::Release);
    wait_for("incomplete promised native sound prefix", || {
        service.state() == ServiceState::Failed
    })?;
    assert!(!service.clock().reading().playing);
    assert_eq!(
        locked(&pcm)?
            .iter()
            .map(|row| row.1.clone())
            .collect::<Vec<_>>(),
        vec![expected]
    );
    assert_eq!(service.diagnostics().blocks_rendered, 1);
    let failure = service
        .failure()
        .ok_or_else(|| other("missing-credit failure absent"))?;
    assert_eq!(failure.kind, io::ErrorKind::UnexpectedEof);
    assert!(failure.message.contains("EE tick 1"));
    let error = service
        .join()
        .expect_err("a promised source credit cannot be synthesized");
    assert_eq!(error.kind(), failure.kind);
    assert_eq!(error.to_string(), failure.message);
    Ok(())
}
