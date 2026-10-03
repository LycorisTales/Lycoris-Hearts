//! Authored development-event voice tails through the production portable codec.
//! This is a voice-only physical projection, not a historical story continuation
//! or a full game/movie/dissolve media capture. The normal-game recorder and the
//! audio crate's SE-survival/full-mix tests supply those complementary checks.
use super::*;
use crate::lycostate::LycoState;
use lycoris_audio::{
    bank::SeBankSet,
    playback_service::{
        AudioAssets, AudioPlaybackService, AudioRequestKind as PhysicalRequest, BlockSink,
        HostAudioHold, ServiceConfig, ServiceReport, ServiceState, SimulatedSink, SinkGap,
        SinkSubmit, SinkTotals, TickAudioRequests, session_batch, session_publication_channel,
    },
    recovery::LossCause,
    se_schedule::{AudioRequest as SeRequest, ScheduledRequest},
    timeline::{AudioTimeline, VoiceFutureInspection},
    transport::StereoFrame,
    voice_schedule::{ScheduledVoice, VoiceStarted, VoiceStreamInspection},
};
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    game_state::SeedSource,
    message::MessageSnapshot,
    pad::{CROSS, Ps2PadState},
    session::{ReplayTranscript, RunOutcome},
    world::audio::AudioPublication,
};
use lycoris_session_assets::{SourceAssets, voice_source::SecondaryVoiceSource};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FILE: u16 = 500;
const SCRIPT: u16 = 4;
const MAP: u32 = 165;
const BASE: u32 = 10301;
const RUN_LIMIT: u64 = 4_096;
const BLOCK_FRAMES: usize = 800;
const RAMP: [i16; 6] = [106, 85, 64, 43, 22, 0];
const EVD_HASH: &str = "afddff398c0423bf6f88263beae2bb1c06765d3870d33b9f70c9ce8690ad2d9d";
const RMF_HASH: &str = "fcec8bd7e62e14f1ac2792bc7e7399b21a94b4c20b3279717607e4fb3a079567";
const PROJECTION: &str = "Voice plus every SeStop in original order; native sync/pause; prequalified real USA/Japan bodies; no BGM or SE plays";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn json_file(path: &Path, value: &Value) -> io::Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(value)?)
}

fn projection(publication: &AudioPublication) -> TickAudioRequests {
    let mut batch = session_batch(publication);
    // Preserve EVERY stop, including all-SE and keyed forms. The shared adapter
    // owns packed keys/params, and each original request keeps its tick/order.
    batch.requests.retain(|request| {
        matches!(
            request.kind,
            PhysicalRequest::Voice(_) | PhysicalRequest::Se(SeRequest::StopSe { .. })
        )
    });
    batch
}

#[derive(Clone, PartialEq)]
struct EngineBoundary {
    tick: u64,
    digest: String,
    world_digest: String,
    map: Option<u32>,
    event_file: Option<i32>,
    live_scripts: Vec<(u32, Option<usize>)>,
    origin_script: Option<u32>,
    rmf_hash: Option<String>,
    packet_hash: Option<String>,
    message: MessageSnapshot,
    audio: AudioPublication,
    pad: Ps2PadState,
}

fn engine_boundary(
    session: &mut PlaybackSession,
    outcome: &RunOutcome,
    pad: Ps2PadState,
) -> io::Result<EngineBoundary> {
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("Run published no picture"))?;
    assert_eq!(lease.snapshot().tick, outcome.tick);
    let world = session.world();
    Ok(EngineBoundary {
        tick: outcome.tick.0,
        digest: outcome.digest.clone(),
        world_digest: world.seeded_digest("playtest-voice-native-future".into()),
        map: world.map.displayed,
        event_file: world.event_file,
        live_scripts: session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| (slot.script_number, slot.cursor.0))
            .collect(),
        origin_script: world.talk.origin_script,
        rmf_hash: world.talk.message_asset.as_ref().and_then(|asset| {
            asset
                .resource_bytes
                .as_ref()
                .map(|bytes| Sha256::digest_hex(bytes))
        }),
        packet_hash: world
            .talk
            .packet_bytes
            .as_ref()
            .map(|bytes| Sha256::digest_hex(bytes)),
        message: world.talk.snapshot.clone(),
        audio: outcome.audio.clone(),
        pad,
    })
}

fn boundary_report(boundary: &EngineBoundary) -> Value {
    json!({"tick": boundary.tick, "digest": boundary.digest, "world_digest": boundary.world_digest,
        "map": boundary.map, "event_file": boundary.event_file, "live_scripts": boundary.live_scripts,
        "origin_script": boundary.origin_script, "rmf_sha256": boundary.rmf_hash,
        "packet_sha256": boundary.packet_hash, "packet": boundary.message.packet,
        "page": boundary.message.page, "window_open": boundary.message.window_open(),
        "ended": boundary.message.ended, "waiting": boundary.message.waiting,
        "wait_remaining": boundary.message.wait_remaining, "wait_flags": boundary.message.wait_flags,
        "revealed": boundary.message.revealed, "total": boundary.message.total,
        "pad": {"held": boundary.pad.held, "pressed": boundary.pad.pressed,
            "released": boundary.pad.released, "sticks": boundary.pad.sticks},
        "sync": boundary.audio.sync, "pause": format!("{:?}", boundary.audio.pause),
        "logical_voice": format!("{:?}", boundary.audio.state.voice),
        "audio_requests": format!("{:?}", boundary.audio.requests)})
}

fn lane_report(lane: &VoiceStreamInspection) -> Value {
    json!({"sounding": lane.sounding, "source_index_capacity": lane.source_index_capacity,
        "sources": lane.sources.iter().map(|source| json!({"alias": source.alias,
            "bank": source.bank, "sha256": hex(&source.identity)})).collect::<Vec<_>>(),
        "admissions": format!("{:?}", lane.admissions),
        "sequences": lane.sequences.iter().map(|(slot, sequence)| json!({
            "slot": slot, "bank": sequence.bank, "key": sequence.key,
            "volume": sequence.volume, "stopping": sequence.stopping,
            "native": format!("{sequence:?}")})).collect::<Vec<_>>()})
}

fn future_report(future: &VoiceFutureInspection) -> Value {
    json!({"next_tick": future.next_tick, "sample": future.sample,
        "digest": hex(&future.digest), "pending": format!("{:?}", future.pending),
        "primary": lane_report(&future.primary),
        "secondary": future.secondary.as_ref().map(lane_report)})
}

#[derive(Clone)]
struct PhysicalBlock {
    primary: Vec<StereoFrame>,
    secondary: Vec<StereoFrame>,
    future: VoiceFutureInspection,
}

fn nonzero(block: &[StereoFrame]) -> bool {
    block.iter().flatten().any(|sample| *sample != 0)
}

struct Bodies {
    primary: SecondaryVoiceSource,
    secondary: SecondaryVoiceSource,
    // Reference preparation only. Every cold service reopens both actual sources.
    containers: BTreeMap<u32, (Vec<u8>, Vec<u8>)>,
}

impl Bodies {
    fn open(request: &PlayRequest) -> io::Result<Self> {
        let secondary_path = request
            .voice_source_2
            .as_ref()
            .ok_or_else(|| io::Error::other("Japan voice source required"))?;
        let primary = SecondaryVoiceSource::open(&request.game_path)?;
        let secondary = SecondaryVoiceSource::open(secondary_path)?;
        assert_eq!(primary.build()?, GameBuild::Usa);
        assert_eq!(secondary.build()?, GameBuild::Japan);
        Ok(Self {
            primary,
            secondary,
            containers: BTreeMap::new(),
        })
    }

    fn prepare(&mut self, batch: &TickAudioRequests, shadow: &mut Shadow) -> io::Result<()> {
        for record in &batch.requests {
            let PhysicalRequest::Voice(voice) = record.kind else {
                continue;
            };
            if !self.containers.contains_key(&voice.alias) {
                let primary = self
                    .primary
                    .take_container(voice.alias)?
                    .ok_or_else(|| io::Error::other(format!("USA body {} missing", voice.alias)))?;
                let secondary = self.secondary.take_container(voice.alias)?.ok_or_else(|| {
                    io::Error::other(format!("Japan body {} missing", voice.alias))
                })?;
                assert_ne!(
                    Sha256::digest_hex(&primary),
                    Sha256::digest_hex(&secondary),
                    "dual evidence must contain distinct real language bodies"
                );
                shadow
                    .timeline
                    .voice_library_mut()
                    .insert(voice.alias, primary.clone());
                shadow
                    .timeline
                    .arm_secondary_voice_lane()
                    .insert(voice.alias, secondary.clone());
                self.containers.insert(voice.alias, (primary, secondary));
            }
        }
        Ok(())
    }

    fn reference_shadow(&self) -> io::Result<Shadow> {
        let mut shadow = Shadow::new()?;
        for (&alias, (primary, secondary)) in &self.containers {
            shadow
                .timeline
                .voice_library_mut()
                .insert(alias, primary.clone());
            shadow
                .timeline
                .arm_secondary_voice_lane()
                .insert(alias, secondary.clone());
        }
        Ok(shadow)
    }

    fn fresh_assets(&self, request: &PlayRequest) -> io::Result<AudioAssets> {
        let mut fresh = Self::open(request)?;
        let mut assets = AudioAssets::default();
        for (&alias, expected) in &self.containers {
            let primary = fresh
                .primary
                .take_container(alias)?
                .ok_or_else(|| io::Error::other(format!("cold USA body {alias} missing")))?;
            let secondary = fresh
                .secondary
                .take_container(alias)?
                .ok_or_else(|| io::Error::other(format!("cold Japan body {alias} missing")))?;
            assert_eq!(primary, expected.0, "cold USA source body changed");
            assert_eq!(secondary, expected.1, "cold Japan source body changed");
            assets.voices.push((alias, primary));
            assets.voices_secondary.push((alias, secondary));
        }
        Ok(assets)
    }
}

struct Shadow {
    timeline: AudioTimeline<'static>,
    banks: SeBankSet,
    primary: Vec<i16>,
    secondary: Vec<i16>,
}

impl Shadow {
    fn new() -> io::Result<Self> {
        let mut timeline =
            AudioTimeline::engine_default().map_err(|error| io::Error::other(error.to_string()))?;
        timeline.arm_secondary_voice_lane();
        timeline.set_accuracy_strict(true);
        Ok(Self {
            timeline,
            banks: SeBankSet::new(),
            primary: vec![0; BLOCK_FRAMES * 2],
            secondary: vec![0; BLOCK_FRAMES * 2],
        })
    }

    fn result(&self) -> PhysicalBlock {
        PhysicalBlock {
            primary: self
                .primary
                .chunks_exact(2)
                .map(|pair| [pair[0], pair[1]])
                .collect(),
            secondary: self
                .secondary
                .chunks_exact(2)
                .map(|pair| [pair[0], pair[1]])
                .collect(),
            future: self.timeline.voice_future_inspection(),
        }
    }

    fn render(&mut self, batch: &TickAudioRequests) -> io::Result<PhysicalBlock> {
        assert_eq!(batch.tick, self.timeline.clock().tick());
        assert!(
            self.timeline
                .submit_tick_state(batch.tick, batch.sync_count, batch.pause)
        );
        for record in &batch.requests {
            match &record.kind {
                PhysicalRequest::Voice(request) => assert!(
                    self.timeline
                        .submit_voice(ScheduledVoice {
                            tick: record.tick,
                            order: record.order,
                            request: *request
                        })
                        .is_none()
                ),
                PhysicalRequest::Se(request @ SeRequest::StopSe { .. }) => {
                    assert!(
                        self.timeline
                            .submit_se(ScheduledRequest {
                                tick: record.tick,
                                order: record.order,
                                request: request.clone()
                            })
                            .is_none()
                    );
                }
                _ => panic!("physical projection admitted another audio domain"),
            }
        }
        self.timeline.render_tick_dual(
            &self.banks,
            &mut self.primary,
            Some(&mut self.secondary),
        )?;
        Ok(self.result())
    }

    fn hold(&mut self) -> io::Result<PhysicalBlock> {
        self.timeline.render_host_hold_dual(
            &self.banks,
            &mut self.primary,
            Some(&mut self.secondary),
        )?;
        Ok(self.result())
    }
}

fn volume(lane: &VoiceStreamInspection, voice: VoiceStarted) -> Option<(i16, bool)> {
    lane.sequences
        .iter()
        .find(|(slot, sequence)| *slot == voice.slot && sequence.bank == voice.bank)
        .map(|(_, sequence)| (sequence.volume, sequence.stopping))
}

fn complete_dissolve(session: &mut PlaybackSession) {
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        // This is an explicit headless capture acknowledgment, retained by the
        // normal transcript. It does not invent a game-rendered dissolve image.
        session.set_dissolve_capture_ready(frame.id);
    }
}

#[derive(Clone)]
struct SavedTail {
    label: &'static str,
    path: PathBuf,
    tick: u64,
    holds: Vec<HostAudioHold>,
    physical: VoiceFutureInspection,
}

fn save_tail(
    output: &Path,
    label: &'static str,
    request: &PlayRequest,
    transcript: ReplayTranscript,
    holds: Vec<HostAudioHold>,
    physical: VoiceFutureInspection,
) -> io::Result<SavedTail> {
    let tick = transcript.target_tick;
    let path = output.join(format!("{label}-tick{tick}.lycostate"));
    let hold_rows: Vec<_> = holds.iter().map(|hold| (hold.tick, hold.frames)).collect();
    let state = LycoState::capture(
        request,
        transcript,
        json!({
            "fixture": "authored development event500/4 from executed DebugR2 initializer",
            "media_schema": "playtest_voice_headless_media_v1", "projection": PROJECTION,
            "audio_holds": hold_rows, "physical_reference": future_report(&physical),
            "full_game_media_capture": false,
        }),
    )?;
    LycoState::write(&path, &state)?;
    Ok(SavedTail {
        label,
        path,
        tick,
        holds,
        physical,
    })
}

type PcmLog = Arc<Mutex<Vec<(u64, Vec<StereoFrame>)>>>;

struct RecordingSink {
    inner: SimulatedSink,
    primary: PcmLog,
    secondary: PcmLog,
}

impl RecordingSink {
    fn new() -> io::Result<(Self, PcmLog, PcmLog)> {
        let primary = Arc::new(Mutex::new(Vec::new()));
        let secondary = Arc::new(Mutex::new(Vec::new()));
        let inner = SimulatedSink::try_new(48_000, 48_000, 8192)?.with_consume_speed(40);
        Ok((
            Self {
                inner,
                primary: Arc::clone(&primary),
                secondary: Arc::clone(&secondary),
            },
            primary,
            secondary,
        ))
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
        let report = self.inner.submit(generation, block)?;
        if report.accepted() {
            self.primary
                .lock()
                .unwrap()
                .push((generation, block.to_vec()));
        }
        Ok(report)
    }
    fn has_secondary(&self) -> bool {
        true
    }
    fn submit_secondary(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<()> {
        self.secondary
            .lock()
            .unwrap()
            .push((generation, block.to_vec()));
        Ok(())
    }
    fn start(&mut self) -> io::Result<()> {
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
    fn reprime_at(&mut self, sample: u64) -> io::Result<SinkGap> {
        self.inner.reprime_at(sample)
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
}

fn service_config() -> ServiceConfig {
    ServiceConfig {
        prime_blocks: 1,
        lead_blocks: 2,
        poll_interval: Duration::from_micros(200),
        dual_voice_lane: true,
        accuracy_strict: true,
        tick_record_limit: RUN_LIMIT as usize + 32,
        request_log_limit: RUN_LIMIT as usize * 8,
        ..ServiceConfig::default()
    }
}

fn wait_for(service: &AudioPlaybackService, count: u64, silent: bool) -> io::Result<()> {
    let started = Instant::now();
    loop {
        let diagnostics = service.diagnostics();
        let reached = if silent {
            diagnostics.blocks_replayed_silently
        } else {
            diagnostics.blocks_submitted
        };
        if reached >= count {
            assert_eq!(reached, count, "one-Run audio admission window grew");
            return Ok(());
        }
        if matches!(
            service.state(),
            ServiceState::Failed | ServiceState::Stopped
        ) || started.elapsed() > Duration::from_secs(10)
        {
            return Err(io::Error::other(format!(
                "audio progress stalled: count={count} silent={silent} state={:?} diagnostics={diagnostics:?}",
                service.state()
            )));
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn assert_service(report: &ServiceReport, expected: &[PhysicalBlock]) {
    assert_eq!(
        report.ticks.len(),
        expected.len(),
        "every projected audio block must be retained"
    );
    for (tick, block) in report.ticks.iter().zip(expected) {
        assert_eq!(tick.tick + 1, block.future.next_tick);
        assert_eq!(
            tick.voice_future, block.future.digest,
            "physical future after tick{} differs",
            tick.tick
        );
    }
    assert_eq!(report.final_voice_future, expected.last().unwrap().future);
    assert_eq!(report.diagnostics.late_voice, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.diagnostics.stale_requests_refused, 0);
    assert_eq!(report.diagnostics.assets_refused, 0);
    assert_eq!(report.diagnostics.assets_unavailable, 0);
    assert_eq!(report.diagnostics.assets_late, 0);
    assert_eq!(report.diagnostics.request_log_dropped, 0);
}

fn pcm_report(log: &PcmLog) -> Value {
    let log = log.lock().unwrap();
    let mut hash = Sha256::new();
    let mut frames = 0;
    for (_, block) in log.iter() {
        frames += block.len();
        for sample in block.iter().flatten() {
            hash.update(&sample.to_le_bytes());
        }
    }
    json!({"frames": frames, "blocks": log.len(), "sha256_s16le_stereo": hash.finish_hex(),
        "generations": log.iter().map(|(generation, _)| *generation).collect::<std::collections::BTreeSet<_>>()})
}

fn assert_pcm(primary: &PcmLog, secondary: &PcmLog, expected: &[PhysicalBlock]) {
    let primary = primary.lock().unwrap();
    let secondary = secondary.lock().unwrap();
    assert_eq!(primary.len(), expected.len());
    assert_eq!(secondary.len(), expected.len());
    for (index, ((left, right), expected)) in primary
        .iter()
        .zip(secondary.iter())
        .zip(expected)
        .enumerate()
    {
        assert_eq!(left.1, expected.primary, "USA PCM block{index}");
        assert_eq!(right.1, expected.secondary, "Japan PCM block{index}");
    }
}

fn references(
    bodies: &Bodies,
    batches: &[TickAudioRequests],
    holds: &[HostAudioHold],
) -> io::Result<Vec<PhysicalBlock>> {
    let mut shadow = bodies.reference_shadow()?;
    let mut blocks = Vec::new();
    for batch in batches {
        for hold in holds.iter().filter(|hold| hold.tick == batch.tick) {
            assert_eq!(hold.frames % BLOCK_FRAMES as u64, 0);
            for _ in 0..hold.frames / BLOCK_FRAMES as u64 {
                shadow.hold()?;
            }
        }
        blocks.push(shadow.render(batch)?);
    }
    // A saved hold can follow the last published Run without advancing EE time.
    let final_tick = shadow.timeline.clock().tick();
    for hold in holds.iter().filter(|hold| hold.tick == final_tick) {
        for _ in 0..hold.frames / BLOCK_FRAMES as u64 {
            shadow.hold()?;
        }
    }
    Ok(blocks)
}

fn voice_request() -> io::Result<PlayRequest> {
    let mut request = real_native_title_request()?;
    let (mut assets, build, _) = SourceAssets::open(&request.game_path)?;
    assert_eq!(build, GameBuild::Usa);
    let evd = assets
        .payload(false, u32::from(FILE), u32::from(SCRIPT))?
        .ok_or_else(|| io::Error::other("authored500/4 EVD missing"))?;
    assert_eq!(Sha256::digest_hex(&evd), EVD_HASH);
    request.session_seed = Some(crate::game::verification_event_seed(&assets, FILE, SCRIPT)?);
    request.field_entry = Some(SeedSource::DebugR2);
    request.file = u32::from(FILE);
    request.script = u32::from(SCRIPT);
    request.mode = 1;
    request.starting_map = None;
    request.seed = 806_703;
    request.fast_seed = None;
    request.accuracy_preview = true;
    request.voice_source_2 = Some(PathBuf::from(
        std::env::var_os("LYCORIS_JAPAN_ISO")
            .ok_or_else(|| io::Error::other("LYCORIS_JAPAN_ISO required for real second lane"))?,
    ));
    request.dual_voice_wait = false;
    Ok(request)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA, LYCORIS_JAPAN_ISO and LYCORIS_APP_TEST_OUTPUT"]
fn source_native_rmf_exit_dual_voice_tails_cold_state_and_held_pcm_match() -> io::Result<()> {
    let request = voice_request()?;
    let output = PathBuf::from(
        std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
            .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT required"))?,
    )
    .join(format!("playtest-voice-{}", std::process::id()));
    std::fs::create_dir_all(&output)?;
    json_file(
        &output.join("launch.json"),
        &json!({"development_event": [FILE, SCRIPT],
        "historical_story_continuation": false, "initializer": "executed DebugR2",
        "seed": format!("{:?}", request.session_seed), "accuracy_preview": request.accuracy_preview,
        "projection": PROJECTION, "evd_sha256": EVD_HASH, "rmf_sha256": RMF_HASH,
        "usa_source": request.game_path, "japan_source": request.voice_source_2}),
    )?;

    let (mut live, _) = start_session(&request, || false)?;
    let mut bodies = Bodies::open(&request)?;
    let mut shadow = Shadow::new()?;
    let mut batches = vec![TickAudioRequests::empty(0, 1)];
    let mut physical = vec![shadow.render(&batches[0])?];
    let mut boundaries: Vec<EngineBoundary> = Vec::new();
    let mut pad = Ps2PadState::default();
    let mut confirmations = Vec::new();
    let mut selected_alias = None;
    let mut outgoing = None;
    let mut stop_tick = None;
    let mut saved = Vec::new();
    let mut retirement = None;
    for tick in 1..=RUN_LIMIT {
        let previous = boundaries.last();
        let prior_pcm = physical.last().unwrap();
        let revealing_live_body = previous.is_some_and(|boundary| {
            selected_alias.is_some()
                && boundary.audio.state.voice.audible()
                && !boundary.message.waiting
                && !boundary.message.ended
                && boundary.message.skip_lock == 0
                && prior_pcm.future.primary.sounding > 0
                && prior_pcm.future.secondary.as_ref().unwrap().sounding > 0
                && nonzero(&prior_pcm.primary)
                && nonzero(&prior_pcm.secondary)
        });
        let confirm = stop_tick.is_none()
            && pad.held & CROSS == 0
            && previous.is_some_and(|boundary| {
                boundary.message.window_open()
                    && ((boundary.message.waiting && boundary.message.wait_flags & 1 != 0)
                        || revealing_live_body)
            });
        // Ordinary pad confirmations can advance preceding unvoiced pages.
        // The accepted stop below additionally requires BOTH actual bodies to
        // be sounding at the original source RmfExit transition.
        pad.sample(true, if confirm { CROSS } else { 0 }, [128; 4], [0; 12]);
        if confirm {
            confirmations.push(tick);
        }
        live.set_pad_state(pad);
        let outcome = match live.run() {
            Ok(outcome) => outcome,
            Err(error) => {
                json_file(
                    &output.join("launch-blocker.json"),
                    &json!({"tick_requested": tick,
                    "error": error.to_string(), "preceding_boundary": previous.map(boundary_report),
                    "preceding_physical": future_report(&prior_pcm.future),
                    "live_scripts": live.interpreter().slots().iter().filter(|slot| slot.live())
                        .map(|slot| (slot.script_number, slot.cursor.0)).collect::<Vec<_>>() }),
                )?;
                return Err(error);
            }
        };
        assert!(outcome.publication_refused.is_none());
        let boundary = engine_boundary(&mut live, &outcome, pad)?;
        let batch = projection(&outcome.audio);
        for record in &batch.requests {
            if let PhysicalRequest::Voice(voice) = record.kind
                && stop_tick.is_none()
            {
                assert_eq!(
                    voice.base, BASE,
                    "development event emitted a different authored owner"
                );
                assert!((BASE * 1000 + 1..=BASE * 1000 + 25).contains(&voice.alias));
                assert_eq!(boundary.map, Some(MAP));
                assert_eq!(boundary.event_file, Some(i32::from(FILE)));
                assert_eq!(boundary.origin_script, Some(u32::from(SCRIPT)));
                assert_eq!(boundary.rmf_hash.as_deref(), Some(RMF_HASH));
                selected_alias = Some(voice.alias);
            }
        }
        bodies.prepare(&batch, &mut shadow)?;
        let before = &physical.last().unwrap().future;
        let native_exit = previous.is_some_and(|boundary| {
            boundary.message.ended
                && boundary.message.window_open()
                && boundary.rmf_hash.as_deref() == Some(RMF_HASH)
        }) && !boundary.message.window_open()
            && batch.requests.iter().any(|record| {
                matches!(
                    record.kind,
                    PhysicalRequest::Se(SeRequest::StopSe {
                        key: 0x2000_0000,
                        mask: 0x7000_0000,
                        fade: 6
                    })
                )
            });
        if stop_tick.is_none()
            && native_exit
            && let Some(alias) = selected_alias
        {
            let secondary = before.secondary.as_ref().unwrap();
            let primary_voice = before
                .primary
                .admissions
                .iter()
                .find(|voice| voice.alias == alias)
                .copied();
            let secondary_voice = secondary
                .admissions
                .iter()
                .find(|voice| voice.alias == alias)
                .copied();
            if let (Some(primary_voice), Some(secondary_voice)) = (primary_voice, secondary_voice)
                && before.primary.sounding > 0
                && secondary.sounding > 0
                && nonzero(&physical.last().unwrap().primary)
                && nonzero(&physical.last().unwrap().secondary)
            {
                assert_eq!(volume(&before.primary, primary_voice), Some((127, false)));
                assert_eq!(volume(secondary, secondary_voice), Some((127, false)));
                assert!(
                    confirmations
                        .last()
                        .is_some_and(|confirm| tick.saturating_sub(*confirm) <= 3),
                    "RmfExit must follow a recorded physical confirmation during the live body"
                );
                stop_tick = Some(tick);
                outgoing = Some((primary_voice, secondary_voice));
                json_file(
                    &output.join("native-exit.json"),
                    &json!({"before": previous.map(boundary_report),
                    "after": boundary_report(&boundary), "physical_before": future_report(before),
                    "confirmed_ticks": confirmations, "outgoing_alias": alias}),
                )?;
            }
        }
        batches.push(batch);
        physical.push(shadow.render(batches.last().unwrap())?);
        boundaries.push(boundary);
        if let (Some(stop), Some((left, right))) = (stop_tick, outgoing) {
            let step = tick - stop;
            let future = &physical.last().unwrap().future;
            let secondary = future.secondary.as_ref().unwrap();
            if step < 6 {
                assert_eq!(
                    volume(&future.primary, left),
                    Some((RAMP[step as usize], true)),
                    "USA native fade frame{}",
                    step + 1
                );
                assert_eq!(
                    volume(secondary, right),
                    Some((RAMP[step as usize], true)),
                    "Japan native fade frame{}",
                    step + 1
                );
                if step == 2 || step == 5 {
                    saved.push(save_tail(
                        &output,
                        if step == 2 {
                            "middle-tail"
                        } else {
                            "zero-before-retire"
                        },
                        &request,
                        live.export_replay_transcript(),
                        Vec::new(),
                        future.clone(),
                    )?);
                }
                if step == 0 {
                    // These two real IOP render calls are a declared headless
                    // media fixture. The EE transcript remains at this exact
                    // native Run; the later cold service must consume the
                    // stored hold count, not wait on fresh wall-time arrivals.
                    let mut held = bodies.reference_shadow()?;
                    for batch in &batches {
                        held.render(batch)?;
                    }
                    let first_hold = held.hold()?;
                    let second_hold = held.hold()?;
                    assert_eq!(volume(&first_hold.future.primary, left), Some((85, true)));
                    assert_eq!(
                        volume(first_hold.future.secondary.as_ref().unwrap(), right),
                        Some((85, true))
                    );
                    assert_eq!(volume(&second_hold.future.primary, left), Some((64, true)));
                    assert_eq!(
                        volume(second_hold.future.secondary.as_ref().unwrap(), right),
                        Some((64, true))
                    );
                    saved.push(save_tail(
                        &output,
                        "headless-two-iop-holds",
                        &request,
                        live.export_replay_transcript(),
                        vec![HostAudioHold {
                            tick: tick + 1,
                            frames: (BLOCK_FRAMES * 2) as u64,
                        }],
                        second_hold.future,
                    )?);
                }
            } else if step == 6 {
                assert_eq!(
                    volume(&future.primary, left),
                    None,
                    "USA sequence retires one frame AFTER zero landing"
                );
                assert_eq!(
                    volume(secondary, right),
                    None,
                    "Japan sequence retires one frame AFTER zero landing"
                );
                retirement = Some(tick);
            }
            let sources_gone = !future
                .primary
                .sources
                .iter()
                .any(|source| source.alias == left.alias)
                && !secondary
                    .sources
                    .iter()
                    .any(|source| source.alias == right.alias);
            if step >= 12 && sources_gone {
                break;
            }
        }
        complete_dissolve(&mut live);
        if outcome.movie.state.active_id.is_some() || !outcome.movie.requests.is_empty() {
            json_file(
                &output.join("movie-blocker.json"),
                &json!({"boundary": boundary_report(boundaries.last().unwrap()),
                "movie": format!("{:?}", outcome.movie), "reason": "requires actual host movie media; fixture will not invent completion"}),
            )?;
            return Err(io::Error::other(
                "authored voice launch requires actual movie media; inspect movie-blocker.json",
            ));
        }
    }
    json_file(
        &output.join("source-boundaries.json"),
        &json!({"projection": PROJECTION,
        "boundaries": boundaries.iter().zip(physical.iter().skip(1)).map(|(boundary, block)| json!({
            "engine": boundary_report(boundary), "physical": future_report(&block.future),
            "usa_nonzero": nonzero(&block.primary), "japan_nonzero": nonzero(&block.secondary)
        })).collect::<Vec<_>>(), "preview_limitations": live.world().preview_limitations.counts()}),
    )?;
    assert!(
        stop_tick.is_some(),
        "no authored RmfExit cut BOTH live bodies; inspect {}",
        output.display()
    );
    assert_eq!(saved.len(), 3, "middle/zero/held states are mandatory");
    assert!(retirement.is_some());
    let (left, right) = outgoing.unwrap();
    let final_future = &physical.last().unwrap().future;
    assert!(
        !final_future
            .primary
            .sources
            .iter()
            .any(|source| source.alias == left.alias)
    );
    assert!(
        !final_future
            .secondary
            .as_ref()
            .unwrap()
            .sources
            .iter()
            .any(|source| source.alias == right.alias)
    );
    assert!(
        !live
            .world()
            .preview_limitations
            .counts()
            .keys()
            .any(|key| key.starts_with("MA07:"))
    );
    drop(live);

    // The normal, fresh worker is checked against the independently rendered
    // native timeline, with exactly ONE publication admitted per acknowledgment.
    let (sender, source, _) = session_publication_channel(1);
    let (sink, primary, secondary) = RecordingSink::new()?;
    let service = AudioPlaybackService::start(
        service_config(),
        bodies.fresh_assets(&request)?,
        source,
        sink,
    )?;
    for (index, batch) in batches.iter().enumerate() {
        sender.send_batch(batch.clone())?;
        wait_for(&service, index as u64 + 1, false)?;
    }
    sender.close();
    let report = service.join()?;
    assert_service(&report, &physical);
    assert_pcm(&primary, &secondary, &physical);
    let reference_receipt = json!({"usa": pcm_report(&primary), "japan": pcm_report(&secondary),
        "final_future": future_report(&report.final_voice_future)});
    drop(primary);
    drop(secondary);
    let mut results = Vec::new();
    for saved in saved {
        // Strict production executable/source/seed/transcript/digest validation.
        // No identity rewrite, historic state import, edited transcript, direct
        // Talk start, synthetic request, World clone or native flag override.
        let state = LycoState::read(&saved.path)?;
        let (restored_request, _) = state.restore_request(Some(&request.game_path))?;
        assert_eq!(restored_request.voice_source_2, request.voice_source_2);
        let held_rows: Vec<(u64, u64)> =
            serde_json::from_value(state.media()["audio_holds"].clone())?;
        let holds: Vec<_> = held_rows
            .into_iter()
            .map(|(tick, frames)| HostAudioHold { tick, frames })
            .collect();
        assert_eq!(holds, saved.holds);
        let (mut cold, _) = start_session(&restored_request, || false)?;
        cold.install_replay_transcript(state.transcript()?)?;
        let mut cold_batches = vec![TickAudioRequests::empty(0, 1)];
        for expected in &boundaries {
            let outcome = if expected.tick <= saved.tick {
                cold.replay_transcript_step()?
            } else {
                complete_dissolve(&mut cold);
                cold.set_pad_state(expected.pad);
                cold.run()?
            };
            let actual = engine_boundary(&mut cold, &outcome, expected.pad)?;
            assert!(
                actual == *expected,
                "cold engine {} tick{} differs: {}",
                saved.label,
                expected.tick,
                boundary_report(&actual)
            );
            cold_batches.push(projection(&outcome.audio));
            if expected.tick == saved.tick {
                assert_eq!(cold.last_digest(), state.saved_digest());
                assert!(cold.replay_transcript_target().is_none());
            }
        }
        assert_eq!(
            cold_batches, batches,
            "cold original Voice/SeStop producer order changed"
        );
        drop(cold);
        let expected = references(&bodies, &cold_batches, &holds)?;
        let destination = saved.tick + 1;
        let (sender, source, _) = session_publication_channel(1);
        let (sink, primary, secondary) = RecordingSink::new()?;
        let service = AudioPlaybackService::start(
            service_config(),
            bodies.fresh_assets(&restored_request)?,
            source,
            sink,
        )?;
        let control = service.control();
        let complete = control.reconstruct_with_holds(destination, holds.clone())?;
        for (index, batch) in cold_batches.iter().take(destination as usize).enumerate() {
            sender.send_batch(batch.clone())?;
            wait_for(&service, index as u64 + 1, true)?;
        }
        complete
            .recv_timeout(Duration::from_secs(10))
            .map_err(|error| io::Error::other(error.to_string()))??;
        assert_eq!(service.state(), ServiceState::Paused);
        assert!(
            primary.lock().unwrap().is_empty() && secondary.lock().unwrap().is_empty(),
            "neither physical lane may emit historical PCM during reconstruction"
        );
        control.stop()?;
        let paused = service.join()?;
        assert_eq!(
            paused.final_voice_future, saved.physical,
            "{} did not cold-reconstruct both source/sequence/mixer futures",
            saved.label
        );
        assert_eq!(paused.diagnostics.blocks_replayed_silently, destination);
        // Prefix TickRecords precede the saved destination hold, just as in the
        // real service. Detailed final inspection includes those held frames.
        for record in &paused.ticks {
            let index = record.tick as usize;
            assert_eq!(record.voice_future, physical[index].future.digest);
        }
        drop(sender);

        let (sender, source, _) = session_publication_channel(1);
        let (sink, primary, secondary) = RecordingSink::new()?;
        let service = AudioPlaybackService::start(
            service_config(),
            bodies.fresh_assets(&restored_request)?,
            source,
            sink,
        )?;
        let control = service.control();
        let complete = control.reconstruct_with_holds(destination, holds)?;
        for (index, batch) in cold_batches.iter().take(destination as usize).enumerate() {
            sender.send_batch(batch.clone())?;
            wait_for(&service, index as u64 + 1, true)?;
        }
        complete
            .recv_timeout(Duration::from_secs(10))
            .map_err(|error| io::Error::other(error.to_string()))??;
        assert!(primary.lock().unwrap().is_empty() && secondary.lock().unwrap().is_empty());
        control.resume()?;
        for (index, batch) in cold_batches.iter().skip(destination as usize).enumerate() {
            sender.send_batch(batch.clone())?;
            wait_for(&service, index as u64 + 1, false)?;
        }
        sender.close();
        let report = service.join()?;
        assert_service(&report, &expected);
        assert_pcm(&primary, &secondary, &expected[destination as usize..]);
        if saved.label != "zero-before-retire" {
            assert!(
                expected[destination as usize..]
                    .iter()
                    .any(|block| nonzero(&block.primary))
            );
            assert!(
                expected[destination as usize..]
                    .iter()
                    .any(|block| nonzero(&block.secondary))
            );
        }
        results.push(json!({"label": saved.label, "state": saved.path, "saved_tick": state.saved_tick(),
            "saved_digest": state.saved_digest(), "engine_runs_compared": boundaries.len(),
            "silent_prefix_blocks": report.diagnostics.blocks_replayed_silently,
            "saved_physical": future_report(&saved.physical), "usa": pcm_report(&primary),
            "japan": pcm_report(&secondary), "final_future": future_report(&report.final_voice_future)}));
    }
    json_file(
        &output.join("cold-replay-results.json"),
        &json!({"projection": PROJECTION,
        "historical_story_continuation": false, "full_game_media_capture": false,
        "native_ramp": RAMP, "stop_tick": stop_tick, "retired_tick": retirement,
        "normal_reference": reference_receipt, "states": results,
        "per_run_production_engine_digest_and_audio_equal": true,
        "both_lanes_exact_future_and_subsequent_pcm_equal": true}),
    )?;
    eprintln!(
        "PLAYTEST_VOICE_ACCEPT output={} ticks={}",
        output.display(),
        boundaries.len()
    );
    Ok(())
}
