//! Offline SE synthesis: render one sequence record, or every SE request of an
//! event trace, through the shared `lycoris-audio` sequencer and mixer.
//!
//! Both commands read their source read-only and refuse to overwrite an output.
//! Rendering happens here, on the command's own thread, never in a device
//! callback. The live mixer and offline renderer share the same synthesis path.
//!
//! BGM is deliberately not rendered. `0x70`-`0x73` reach the SAC path
//! (`lycoris sac-decode`/`sac-play`); this command reports them so a trace's
//! sound timeline is complete without inventing a second decoder.
use lycoris_audio::{
    bank::{SeBank, SeBankSet, SoundIndex},
    mixer::{DEFAULT_BLOCK_FRAMES, Mixer, RenderStats},
    se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest, SeSchedule},
    sequencer::{PlaySe, SeParams, Synth, VoiceEvent},
};
use lycoris_core::DiskIndex;
use lycoris_formats::{
    seqw::{KEEP_SE_DISK, MapSlot, SOUND_KINDS, Seqw, map_bank},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

/// Bytes any one container may occupy.
const BANK_LIMIT: u64 = 64 * 1024 * 1024;

const EVENT_SE_SLOT: i32 = 9;

const KEEP_SE_SLOT: i32 = 0;
/// A map archive's SEQW is uploaded as SE bank 8.
const MAP_SE_SLOT: i32 = 8;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// `--bank keep`, `--bank map:<id>` or `--bank kind:<k>/<alias>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BankSpec {
    Keep,
    Map(u32),
    Kind { kind: u32, alias: u32 },
}

impl BankSpec {
    fn parse(text: &str) -> io::Result<Self> {
        if text == "keep" {
            return Ok(Self::Keep);
        }
        if let Some(rest) = text.strip_prefix("map:") {
            let map = rest
                .parse::<u32>()
                .map_err(|_| invalid("--bank map:<id> needs a decimal map number"))?;
            return Ok(Self::Map(map));
        }
        if let Some(rest) = text.strip_prefix("kind:") {
            let (kind, alias) = rest
                .split_once('/')
                .ok_or_else(|| invalid("--bank kind:<k>/<file> needs a slash"))?;
            return Ok(Self::Kind {
                kind: kind
                    .parse::<u32>()
                    .map_err(|_| invalid("--bank kind:<k> needs a decimal kind"))?,
                alias: alias
                    .parse::<u32>()
                    .map_err(|_| invalid("--bank kind:<k>/<file> needs a decimal alias"))?,
            });
        }
        Err(invalid("--bank must be keep, map:<id> or kind:<k>/<file>"))
    }
    fn slot(self) -> i32 {
        match self {
            Self::Keep => KEEP_SE_SLOT,
            Self::Map(_) => MAP_SE_SLOT,
            Self::Kind { .. } => EVENT_SE_SLOT,
        }
    }
    fn label(self) -> String {
        match self {
            Self::Keep => "keep".into(),
            Self::Map(map) => format!("map:{map}"),
            Self::Kind { kind, alias } => format!("kind:{kind}/{alias}"),
        }
    }
}

/// Read one bank's container bytes from a read-only source.
fn read_bank(
    source: &dyn lycoris_formats::source::AssetSource,
    spec: BankSpec,
) -> io::Result<Vec<u8>> {
    match spec {
        BankSpec::Keep => {
            let disk = DiskIndex(KEEP_SE_DISK);
            let size = source.size(disk)?;
            if size > BANK_LIMIT {
                return Err(invalid("keep-SE bank exceeds the byte budget"));
            }
            source.read_range(disk, 0, size)
        }
        BankSpec::Map(map) => match map_bank(source, map, BANK_LIMIT as usize)? {
            MapSlot::Bank(bytes) => Ok(bytes),
            MapSlot::Absent => Err(invalid("that map has no SEQW slot")),
            MapSlot::NotABank => Err(invalid("that map's slot 9 is not a sound bank")),
        },
        BankSpec::Kind { kind, alias } => {
            let table = SOUND_KINDS
                .iter()
                .find(|entry| entry.kind == kind)
                .ok_or_else(|| invalid("no such GetSoundDatas kind"))?;
            let index = SoundIndex::load(source, 8 * 1024 * 1024)?;
            let table = index.table(table)?;
            let slot = table.slot_of(alias)?;
            let disk_bytes = source.size(table.disk())?;
            let range = table
                .span(slot, disk_bytes)?
                .ok_or_else(|| invalid("that sound entry is an empty slot"))?;
            let length = range.end - range.start;
            if length == 0 || length > BANK_LIMIT {
                return Err(invalid("sound entry is empty or exceeds the byte budget"));
            }
            source.read_range(table.disk(), range.start, length)
        }
    }
}

// --- WAV output -------------------------------------------------------------

/// Stereo 16-bit RIFF header for a known frame count at 48 kHz.
fn wav_header(frames: usize) -> io::Result<[u8; 44]> {
    let bytes = frames
        .checked_mul(4)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .ok_or_else(|| invalid("render exceeds the RIFF limit"))?;
    let size = bytes
        .checked_add(36)
        .ok_or_else(|| invalid("render exceeds the RIFF limit"))?;
    let rate = 48_000u32;
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&size.to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&2u16.to_le_bytes());
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&(rate * 4).to_le_bytes());
    header[32..34].copy_from_slice(&4u16.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&bytes.to_le_bytes());
    Ok(header)
}

/// Never overwrites: `create_new` is the whole policy.
fn write_new(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<std::fs::File>) -> io::Result<()>,
) -> io::Result<()> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut writer = BufWriter::new(file);
    write(&mut writer)?;
    writer.flush()
}

fn write_wav(path: &Path, pcm: &[i16]) -> io::Result<()> {
    let header = wav_header(pcm.len() / 2)?;
    write_new(path, |writer| {
        writer.write_all(&header)?;
        for sample in pcm {
            writer.write_all(&sample.to_le_bytes())?;
        }
        Ok(())
    })
}

fn write_report(path: &Path, report: &Value) -> io::Result<()> {
    write_new(path, |writer| {
        serde_json::to_writer_pretty(&mut *writer, report).map_err(io::Error::other)?;
        writer.write_all(b"\n")
    })
}

fn pcm_bytes(pcm: &[i16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pcm.len() * 2);
    for sample in pcm {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

// --- the render loop --------------------------------------------------------

/// One tick's measured output, so a report can describe the audio without
/// carrying the PCM.
#[derive(Debug, Clone, Copy, Default)]
struct TickRow {
    tick: u64,
    frames: usize,
    sounding: usize,
    peak: i32,
    clipped: usize,
    rms: u32,
}

impl TickRow {
    fn from_stats(tick: u64, stats: RenderStats) -> Self {
        let samples = (stats.frames * 2).max(1) as u64;
        Self {
            tick,
            frames: stats.frames,
            sounding: stats.sounding,
            peak: stats.peak,
            clipped: stats.clipped,
            rms: (stats.energy / samples).isqrt() as u32,
        }
    }
    fn to_json(self) -> Value {
        json!({
            "tick": self.tick,
            "frames": self.frames,
            "sounding_voices": self.sounding,
            "peak": self.peak,
            "clipped": self.clipped,
            "rms": self.rms
        })
    }
}

/// Everything one render produced.
struct Render {
    pcm: Vec<i16>,
    ticks: Vec<TickRow>,
    events: RenderEvents,
    diagnostics: Vec<Value>,
    /// The first key-ons, with everything `Csm_` resolved for them. This is
    /// what makes a report checkable without keeping the PCM.
    key_ons: Vec<Value>,
}

#[derive(Debug, Default, Clone, Copy)]
struct RenderEvents {
    key_ons: usize,
    key_offs: usize,
    stolen: usize,
    dropped: usize,
    retunes: usize,
    relevels: usize,
    sequence_ends: usize,
}

impl RenderEvents {
    fn observe(&mut self, events: &[VoiceEvent]) {
        for event in events {
            match event {
                VoiceEvent::KeyOn { .. } => self.key_ons += 1,
                VoiceEvent::KeyOff { .. } => self.key_offs += 1,
                VoiceEvent::Stolen { .. } => self.stolen += 1,
                VoiceEvent::Dropped { .. } => self.dropped += 1,
                VoiceEvent::Retune { .. } => self.retunes += 1,
                VoiceEvent::Relevel { .. } => self.relevels += 1,
                VoiceEvent::SequenceEnd { .. } => self.sequence_ends += 1,
            }
        }
    }
    fn to_json(self) -> Value {
        json!({
            "key_on": self.key_ons,
            "key_off": self.key_offs,
            "stolen": self.stolen,
            "dropped": self.dropped,
            "retune": self.retunes,
            "relevel": self.relevels,
            "sequence_end": self.sequence_ends
        })
    }
}

/// Run the driver for `ticks` engine frames, applying whatever the schedule
/// makes due, and render each frame's 800 samples.
fn run(
    banks: &SeBankSet,
    synth: &mut Synth,
    schedule: &mut SeSchedule,
    ticks: u64,
    stop_when_silent: bool,
) -> io::Result<Render> {
    let mut mixer = Mixer::new(lycoris_audio::sequencer::VOICE_COUNT, DEFAULT_BLOCK_FRAMES);
    let mut block = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    let mut render = Render {
        pcm: Vec::new(),
        ticks: Vec::new(),
        events: RenderEvents::default(),
        diagnostics: Vec::new(),
        key_ons: Vec::new(),
    };
    let mut dropped_reasons: Vec<Value> = Vec::new();
    for tick in 0..ticks {
        // Requests push events of their own — a stop keys off live voices — so
        // the frame's event buffer is cleared before them, not inside `frame`.
        synth.begin_frame();
        let due: Vec<ScheduledRequest> = schedule.due(tick).to_vec();
        for entry in &due {
            match &entry.request {
                AudioRequest::PlaySe(request) => {
                    let started = synth.play_se(banks, request)?;
                    if started.is_none() {
                        dropped_reasons.push(json!({
                            "tick": tick,
                            "reason": "PlaySe started no sequence",
                            "bank": request.bank,
                            "id": request.id
                        }));
                    }
                }
                AudioRequest::StopSe { key, mask, fade } => {
                    let matched = synth.stop_se(*key, *mask, *fade);
                    dropped_reasons.push(json!({
                        "tick": tick,
                        "reason": "StopSe matched by key",
                        "key": format!("{key:#010x}"),
                        "mask": format!("{mask:#010x}"),
                        "fade": fade,
                        "matched": matched
                    }));
                }
                other => dropped_reasons.push(json!({
                    "tick": tick,
                    "reason": "audio request is reported, not rendered here",
                    "opcode": format!("{:#04x}", other.opcode())
                })),
            }
        }
        let events = synth.frame(banks).to_vec();
        render.events.observe(&events);
        for event in &events {
            match event {
                VoiceEvent::Dropped {
                    sequence,
                    track,
                    note,
                    reason,
                } => dropped_reasons.push(json!({
                    "tick": tick,
                    "reason": format!("note dropped: {reason:?}"),
                    "sequence": sequence,
                    "track": track,
                    "note": note
                })),
                VoiceEvent::KeyOn {
                    voice,
                    sequence,
                    track,
                    note,
                    velocity,
                    program,
                    zone_offset,
                    key,
                } if render.key_ons.len() < 32 => render.key_ons.push(json!({
                    "tick": tick,
                    "voice": voice,
                    "sequence": sequence,
                    "track": track,
                    "note": note,
                    "velocity": velocity,
                    "program": format!("{program:#06x}"),
                    "zone_offset": zone_offset,
                    "body_bank": key.body_bank,
                    "body_offset": key.body_start,
                    "pitch": key.pitch,
                    "pitch_hz": lycoris_audio::voice::pitch_to_hz(key.pitch),
                    "adsr1": format!("{:#06x}", key.adsr1),
                    "adsr2": format!("{:#06x}", key.adsr2),
                    "voll": key.voll,
                    "volr": key.volr
                })),
                _ => {}
            }
        }
        mixer.apply(&events);
        let frames = usize::try_from(schedule.frames_in_tick(tick).unwrap_or(0))
            .map_err(|_| invalid("tick frame count overflowed"))?;
        let frames = frames.min(DEFAULT_BLOCK_FRAMES);
        let stats = mixer.render(banks, synth, &mut block[..frames * 2]);
        render.pcm.extend_from_slice(&block[..frames * 2]);
        render.ticks.push(TickRow::from_stats(tick, stats));
        if stop_when_silent
            && synth.playing() == 0
            && mixer.sounding() == 0
            && schedule.pending().is_empty()
            && tick > 0
        {
            break;
        }
    }
    for diagnostic in synth.take_diagnostics() {
        render.diagnostics.push(json!({
            "code": diagnostic.code,
            "detail": diagnostic.detail
        }));
    }
    render.diagnostics.extend(dropped_reasons);
    Ok(render)
}

fn summary(render: &Render) -> Value {
    let peak = render.ticks.iter().map(|row| row.peak).max().unwrap_or(0);
    let clipped: usize = render.ticks.iter().map(|row| row.clipped).sum();
    let sounding = render.ticks.iter().filter(|row| row.sounding > 0).count();
    json!({
        "frames": render.pcm.len() / 2,
        "sample_rate": 48000,
        "channels": 2,
        "seconds": (render.pcm.len() / 2) as f64 / 48000.0,
        "peak": peak,
        "clipped_samples": clipped,
        "ticks_with_a_sounding_voice": sounding,
        "pcm_sha256": lycoris_core::sha256::Sha256::digest_hex(&pcm_bytes(&render.pcm)),
        "events": render.events.to_json(),
        "key_ons": render.key_ons,
        "per_tick": render.ticks.iter().map(|row| row.to_json()).collect::<Vec<_>>(),
        "diagnostics": render.diagnostics
    })
}

// --- se-render --------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn render(
    game_path: PathBuf,
    bank: String,
    id: u32,
    output: PathBuf,
    packed: Option<String>,
    ticks: u64,
    p6: u8,
    p7: u8,
    p8: i16,
    report: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    if ticks == 0 || ticks > 100_000 {
        return Err(invalid("--ticks must be 1..100000").into());
    }
    let spec = BankSpec::parse(&bank)?;
    let packed = match packed.as_deref() {
        Some(text) => u32::from_str_radix(text.trim_start_matches("0x"), 16)
            .map_err(|_| invalid("--packed must be hexadecimal"))?,
        None => 0,
    };
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;
    let bytes = read_bank(source.as_ref(), spec)?;
    source.validate_revision(&revision)?;

    let container = Seqw::parse(&bytes)?;
    let record = container.sequence_record(usize::try_from(id)?)?;
    let record_json = json!({
        "id": record.id,
        "offset": record.offset,
        "field_04": record.field_04,
        "type": record.field_06,
        "priority": record.field_08,
        "track_count": record.track_count,
        "tempo": record.tempo,
        "gate_is_delta": record.gate_is_delta(),
        "tick_increment": lycoris_audio::sequencer::tick_increment(
            record.tempo,
            lycoris_audio::sequencer::DEFAULT_RETIME
        )
    });
    drop(container);

    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(spec.slot(), spec.label(), bytes)?);

    let mut synth = Synth::new();
    let mut schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    schedule.submit(ScheduledRequest {
        tick: 0,
        order: 0,
        request: AudioRequest::PlaySe(PlaySe {
            bank: spec.slot(),
            id,
            packed,
            positional: false,
            spatial: None,
            params: SeParams { p5: 0, p6, p7, p8 },
        }),
    });
    let rendered = run(&banks, &mut synth, &mut schedule, ticks, true)?;
    write_wav(&output, &rendered.pcm)?;

    let value = json!({
        "tool": "se-render",
        "build": format!("{:?}", identity.build),
        "source_revision": lycoris_validation::capture::provenance_sha256(&revision)?,
        "bank": spec.label(),
        "bank_slot": spec.slot(),
        "sound_id": id,
        "packed": format!("{packed:#010x}"),
        "params": {"p5": 0, "p6": p6, "p7": p7, "p8": p8},
        "ticks_requested": ticks,
        "record": record_json,
        "output": output.display().to_string(),
        "render": summary(&rendered)
    });
    println!(
        "{} id {id}: {} frames, peak {}, {} key-ons, {} dropped notes",
        spec.label(),
        rendered.pcm.len() / 2,
        rendered.ticks.iter().map(|row| row.peak).max().unwrap_or(0),
        rendered.events.key_ons,
        rendered.events.dropped
    );
    match report {
        Some(path) => write_report(&path, &value)?,
        None => println!("{}", serde_json::to_string_pretty(&value)?),
    }
    Ok(())
}

// --- se-trace-render --------------------------------------------------------

/// One audio command taken out of an `event-trace` report.
struct TraceCommand {
    tick: u64,
    order: usize,
    opcode: u8,
    argument: u8,
    operands: Vec<i64>,
    name: String,
}

fn read_trace(path: &Path) -> io::Result<(Value, Vec<TraceCommand>)> {
    let bytes = std::fs::read(path)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let commands = parse_trace_commands(&document)
        .ok_or_else(|| invalid("event trace has no commands array"))??;
    Ok((document, commands))
}

/// The audio commands of an `event-trace` document, or `None` when it carries
/// no command array at all — which is what a `session-run` report looks like.
fn parse_trace_commands(document: &Value) -> Option<io::Result<Vec<TraceCommand>>> {
    let commands = document.get("commands").and_then(Value::as_array)?;
    Some(collect_trace_commands(commands))
}

fn collect_trace_commands(commands: &[Value]) -> io::Result<Vec<TraceCommand>> {
    let mut audio = Vec::new();
    for (order, entry) in commands.iter().enumerate() {
        if entry.get("family").and_then(Value::as_str) != Some("audio") {
            continue;
        }
        let opcode = entry
            .get("opcode")
            .and_then(Value::as_u64)
            .ok_or_else(|| invalid("audio command has no opcode"))?;
        audio.push(TraceCommand {
            tick: entry.get("tick").and_then(Value::as_u64).unwrap_or(0),
            order,
            opcode: u8::try_from(opcode).map_err(|_| invalid("opcode out of range"))?,
            argument: entry
                .get("argument")
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
                .unwrap_or(0),
            operands: entry
                .get("operands")
                .and_then(Value::as_array)
                .map(|values| values.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default(),
            name: entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        });
    }
    Ok(audio)
}

fn decode_play_se(command: &TraceCommand) -> io::Result<PlaySe> {
    let word0 = *command
        .operands
        .first()
        .ok_or_else(|| invalid("play_sound_effect has no first operand"))? as u32;
    let id = *command
        .operands
        .get(1)
        .ok_or_else(|| invalid("play_sound_effect has no id operand"))? as u32;
    let third = command.operands.get(2).copied().unwrap_or(0) as u32;
    let five_bit = (word0 >> 16) & 0x1f;
    let bank = if five_bit < 0x10 {
        five_bit as i32
    } else {
        five_bit as i32 - 32
    };

    let p7 = if command.argument >> 6 == 0 {
        (command.operands.get(3).copied().unwrap_or(0x40) as u32 & 0xffff) as u16 as i16
    } else {
        0x40
    };
    Ok(PlaySe {
        bank,
        id,

        packed: 0x8000_0000 | (((word0 >> 21) & 7) << 28) | (word0 >> 24),

        positional: matches!(command.argument >> 6, 1 | 2),
        spatial: None,
        params: SeParams {
            p5: (third >> 16) as i32,
            p6: (third & 0xff) as u8,
            p7: p7.clamp(0, 0x7f) as u8,
            p8: (word0 & 0xffff) as u16 as i16,
        },
    })
}

fn decode_stop_se(command: &TraceCommand) -> (u32, u32, u32) {
    let word0 = command.operands.first().copied().unwrap_or(0) as u32;
    let word1 = command.operands.get(1).copied().unwrap_or(0) as u32;
    let (key, mask) = lycoris_engine::world::audio::stop_se_key(
        command.argument,
        word0,
        word1,
        lycoris_engine::world::audio::ScriptIdentity::default(),
    );
    (key, mask, word0 & 0xffff)
}

pub fn trace_render(
    game_path: PathBuf,
    trace: PathBuf,
    ticks: u64,
    output: PathBuf,
    report: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    if ticks == 0 || ticks > 100_000 {
        return Err(invalid("--ticks must be 1..100000").into());
    }
    let (document, commands) = read_trace(&trace)?;
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;

    let mut banks = SeBankSet::new();
    let mut loads: Vec<Value> = Vec::new();
    let mut reported: Vec<Value> = Vec::new();
    let mut schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let mut late: Vec<Value> = Vec::new();

    for command in &commands {
        if command.tick >= ticks {
            reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{:#04x}", command.opcode),
                "name": command.name,
                "status": "outside the rendered tick window"
            }));
            continue;
        }
        let request = match command.opcode {
            0x75 => AudioRequest::PlaySe(decode_play_se(command)?),
            0x76 => {
                let (key, mask, fade) = decode_stop_se(command);
                AudioRequest::StopSe { key, mask, fade }
            }
            0x74 => {
                let alias = command.operands.first().copied().unwrap_or(0) as u32;
                let slot = command.argument & 0x1f;
                match slot {
                    9 => {
                        let spec = BankSpec::Kind { kind: 5, alias };
                        match read_bank(source.as_ref(), spec) {
                            Ok(bytes) => {
                                let bank = SeBank::load(EVENT_SE_SLOT, spec.label(), bytes)?;
                                loads.push(json!({
                                    "tick": command.tick,
                                    "slot": EVENT_SE_SLOT,
                                    "alias": alias,
                                    "programs": bank.programs().len(),
                                    "status": "loaded"
                                }));
                                banks.insert(bank);
                            }
                            Err(error) => loads.push(json!({
                                "tick": command.tick,
                                "slot": EVENT_SE_SLOT,
                                "alias": alias,
                                "status": format!("unresolved: {error}")
                            })),
                        }
                    }
                    31 => loads.push(json!({
                        "tick": command.tick,
                        "kind": "page-voice base",
                        "alias": alias,
                        "voice_base": u64::from(alias) * 1000,
                        "status": "recorded; no page voice is requested in this window"
                    })),
                    other => loads.push(json!({
                        "tick": command.tick,
                        "mode": other,
                        "alias": alias,
                        "status": "battle-voice or no-op load, not modelled"
                    })),
                }
                AudioRequest::LoadBank {
                    slot: i32::from(slot),
                    alias,
                }
            }
            0x70..=0x73 => AudioRequest::Bgm {
                opcode: command.opcode,
                operands: command.operands.clone(),
            },
            0x78..=0x7a => AudioRequest::Positional {
                opcode: command.opcode,
                operands: command.operands.clone(),
            },
            other => AudioRequest::Other {
                opcode: other,
                operands: command.operands.clone(),
            },
        };
        if !request.rendered_here() {
            let note = match request {
                AudioRequest::Bgm { .. } => "BGM: the SAC path renders this, not se-trace-render",
                AudioRequest::Positional { .. } => {
                    "listener / field / stack SE: calc3 d volume is not decoded"
                }
                AudioRequest::LoadBank { .. } => "bank residency, applied before the render",
                _ => "no transcribed operand layout",
            };
            reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{:#04x}", command.opcode),
                "name": command.name,
                "operands": command.operands,
                "status": "reported, not rendered",
                "note": note
            }));
        }
        if let Some(record) = schedule.submit(ScheduledRequest {
            tick: command.tick,
            order: command.order,
            request,
        }) {
            late.push(json!({
                "tick": record.request.tick,
                "reached": record.reached,
                "behind_ticks": record.behind
            }));
        }
    }
    source.validate_revision(&revision)?;

    let mut synth = Synth::new();
    let rendered = run(&banks, &mut synth, &mut schedule, ticks, false)?;
    write_wav(&output, &rendered.pcm)?;

    let value = json!({
        "tool": "se-trace-render",
        "build": format!("{:?}", identity.build),
        "source_revision": lycoris_validation::capture::provenance_sha256(&revision)?,
        "trace": trace.display().to_string(),
        "event": document.get("event").cloned().unwrap_or(Value::Null),
        "script": document.get("script").cloned().unwrap_or(Value::Null),
        "ticks": ticks,
        "audio_commands": commands.len(),
        "bank_loads": loads,
        "reported_not_rendered": reported,
        "late_requests": late,
        "output": output.display().to_string(),
        "render": summary(&rendered)
    });
    println!(
        "trace {} script {}: {} audio commands, {} frames, peak {}, {} key-ons",
        document.get("event").cloned().unwrap_or(Value::Null),
        document.get("script").cloned().unwrap_or(Value::Null),
        commands.len(),
        rendered.pcm.len() / 2,
        rendered.ticks.iter().map(|row| row.peak).max().unwrap_or(0),
        rendered.events.key_ons
    );
    write_report(&report, &value)?;
    Ok(())
}

// --- audio-trace-render -----------------------------------------------------
//
// The audio trace: the same trace, with BGM and dialogue voice on the SE
// timeline instead of only reported beside it. Rendering still happens here, on
// this command's own thread, never in a device callback; `--device` adds a
// muted transport/device lifecycle pass over the finished PCM.

fn parse_voice_spec(text: &str) -> io::Result<(u64, u32)> {
    let (tick, page) = text
        .split_once(':')
        .ok_or_else(|| invalid("--voice needs TICK:PAGE"))?;
    Ok((
        tick.parse::<u64>()
            .map_err(|_| invalid("--voice TICK must be a decimal tick"))?,
        page.parse::<u32>()
            .map_err(|_| invalid("--voice PAGE must be a decimal page voice"))?,
    ))
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("table reference exceeds its declared size"));
    }
    Ok(bytes)
}

/// The three original SAC reference tables, in the `sac-decode` order.
fn read_sac_tables(tables: &[PathBuf]) -> io::Result<lycoris_formats::sac::decoder::Tables> {
    use lycoris_formats::sac::{decoder, idct, pass1, pass3};
    let [first, second, third] = tables else {
        return Err(invalid("BGM needs the three original SAC table files"));
    };
    Ok(decoder::Tables {
        pass1: pass1::Tables::from_static_reference(&read_bounded(first, 4400)?)?,
        idct: idct::Tables::from_static_reference(&read_bounded(second, 4144)?)?,
        pass3: pass3::Tables::from_static_reference(&read_bounded(third, 2208)?)?,
    })
}

/// Push finished PCM through the bounded transport into the default device with
/// every sample muted, and report the same counters `sac-playback-lifecycle`
/// reports: block cadence, missing frames and matching completion generations.
///
/// The PCM is rendered before this runs. The callback here reads a queue and
/// nothing else — no decode, no allocation, no file — which is the contract the
/// plan's section 3 states and this pass demonstrates rather than asserts.
fn device_dry_run(frames: usize, block_frames: usize, timeout_seconds: u64) -> io::Result<Value> {
    use lycoris_audio::{
        device::OutputDevice,
        transport::{self, StereoFrame},
    };
    use std::{
        sync::atomic::Ordering,
        thread,
        time::{Duration, Instant},
    };

    let (mut producer, consumer, control) = transport::channel(8192)
        .map_err(|error| io::Error::other(format!("audio transport: {error:?}")))?;
    let generation = control.generation();
    let block_frames = block_frames.max(1);
    let device = OutputDevice::open_default(48_000, consumer)?;
    let metadata = json!({
        "name": device.metadata.name,
        "sample_rate": device.metadata.sample_rate,
        "channels": device.metadata.channels,
        "sample_format": format!("{:?}", device.metadata.sample_format)
    });
    let stats = std::sync::Arc::clone(&device.stats);
    let started = Instant::now();
    let deadline = Duration::from_secs(timeout_seconds.clamp(1, 3600));
    let worker = thread::Builder::new()
        .name("audio-timeline-dry-run".to_owned())
        .spawn(move || -> io::Result<u64> {
            // Muted: the dry run must never be audible.
            let block = vec![[0i16; 2]; block_frames];
            let mut pushed = 0u64;
            let mut remaining = frames;
            while remaining > 0 {
                let take = remaining.min(block_frames);
                let chunk: &[StereoFrame] = &block[..take];
                loop {
                    match producer.try_push(generation, chunk) {
                        Ok(()) => break,
                        Err(transport::Error::Full { .. }) => {
                            if started.elapsed() >= deadline {
                                return Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "audio dry run could not drain the queue",
                                ));
                            }
                            thread::sleep(Duration::from_millis(1));
                        }
                        Err(error) => {
                            return Err(io::Error::other(format!("audio transport: {error:?}")));
                        }
                    }
                }
                pushed += take as u64;
                remaining -= take;
            }
            loop {
                match producer.finish(generation) {
                    Ok(()) => return Ok(pushed),
                    Err(transport::Error::Full { .. }) => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => {
                        return Err(io::Error::other(format!("audio transport: {error:?}")));
                    }
                }
            }
        })?;
    device.start()?;
    let pushed = worker
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("audio dry-run worker panicked")))?;
    // Wait for the completion marker, then for its predicted playback fence.
    loop {
        if stats.errors.load(Ordering::Relaxed) != 0 {
            return Err(io::Error::other("audio output device reported an error"));
        }
        if stats.completion_generation.load(Ordering::Acquire) == generation.value() {
            break;
        }
        if started.elapsed() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio dry run did not complete inside its budget",
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
    device.wait_for_drain(generation, deadline.saturating_sub(started.elapsed()))?;
    let rendered = stats.rendered_frames.load(Ordering::Relaxed);
    let missing = stats.missing_frames.load(Ordering::Relaxed);
    let discarded = stats.discarded_frames.load(Ordering::Relaxed);
    let callbacks = stats.callbacks.load(Ordering::Relaxed);
    let errors = stats.errors.load(Ordering::Relaxed);
    let completion = stats.completion_generation.load(Ordering::Acquire);
    let drained = stats.drained_generation.load(Ordering::Acquire);
    let silence = stats.completion_silence_frames.load(Ordering::Relaxed);
    let observations = stats.timestamp_observations.load(Ordering::Relaxed);
    let invalid_timestamps = stats.invalid_timestamps.load(Ordering::Relaxed);
    let delay = stats.playback_delay_micros.load(Ordering::Relaxed);
    device.pause()?;
    drop(device);
    if pushed != rendered || missing != 0 || discarded != 0 || errors != 0 {
        return Err(io::Error::other(
            "muted audio dry run lost, discarded or duplicated frames",
        ));
    }
    if completion != generation.value() || drained != generation.value() {
        return Err(io::Error::other(
            "completion or drain belongs to another generation",
        ));
    }
    Ok(json!({
        "muted": true,
        "device": metadata,
        "block_frames": block_frames,
        "generation": generation.value(),
        "completion_generation": completion,
        "drained_generation": drained,
        "queued_frames": pushed,
        "rendered_frames": rendered,
        "missing_frames": missing,
        "discarded_frames": discarded,
        "callbacks": callbacks,
        "errors": errors,
        "completion_silence_frames": silence,
        "timestamp_observations": observations,
        "invalid_timestamps": invalid_timestamps,
        "last_predicted_playback_delay_micros": delay,
        "note": "a predicted device-clock drain, not a physical speaker measurement"
    }))
}

/// Render one event trace's SE, BGM and dialogue voice onto one timeline.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn trace_render_audio(
    game_path: PathBuf,
    trace: PathBuf,
    ticks: u64,
    tables: Vec<PathBuf>,
    voices: Vec<String>,
    output: Option<PathBuf>,
    report: PathBuf,
    device: bool,
    device_timeout_seconds: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_audio::{
        bgm_schedule::{
            BgmRequest, BgmSource, MUSIC_MASTER_VOLUME, PLAYBACK_RAMP_TARGET, ScheduledBgm,
            music_disk_index, music_volume_register, stream_header_gain,
        },
        sac_playback::PreparedSac,
        timeline::AudioTimeline,
        voice_schedule::{ScheduledVoice, VOICE_KIND, VoiceRequest},
    };
    use lycoris_formats::sac::EncodedStream;
    use std::sync::Arc;

    if ticks == 0 || ticks > 100_000 {
        return Err(invalid("--ticks must be 1..100000").into());
    }
    let (document, commands) = read_trace(&trace)?;
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;

    // --- decode every audio command onto its own schedule -------------------
    let mut banks = SeBankSet::new();
    let mut loads: Vec<Value> = Vec::new();
    let mut reported: Vec<Value> = Vec::new();
    let mut se_requests: Vec<ScheduledRequest> = Vec::new();
    let mut bgm_requests: Vec<ScheduledBgm> = Vec::new();
    let mut bgm_events: Vec<Value> = Vec::new();
    let mut wanted_music: Vec<u32> = Vec::new();
    let mut voice_base: Option<u32> = None;

    for command in &commands {
        if command.tick >= ticks {
            reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{:#04x}", command.opcode),
                "name": command.name,
                "status": "outside the rendered tick window"
            }));
            continue;
        }
        match command.opcode {
            0x75 => se_requests.push(ScheduledRequest {
                tick: command.tick,
                order: command.order,
                request: AudioRequest::PlaySe(decode_play_se(command)?),
            }),
            0x76 => {
                let (key, mask, fade) = decode_stop_se(command);
                se_requests.push(ScheduledRequest {
                    tick: command.tick,
                    order: command.order,
                    request: AudioRequest::StopSe { key, mask, fade },
                });
            }
            0x74 => {
                let alias = command.operands.first().copied().unwrap_or(0) as u32;
                let slot = command.argument & 0x1f;
                match slot {
                    9 => {
                        let spec = BankSpec::Kind { kind: 5, alias };
                        match read_bank(source.as_ref(), spec) {
                            Ok(bytes) => {
                                let bank = SeBank::load(EVENT_SE_SLOT, spec.label(), bytes)?;
                                loads.push(json!({
                                    "tick": command.tick,
                                    "slot": EVENT_SE_SLOT,
                                    "alias": alias,
                                    "programs": bank.programs().len(),
                                    "status": "loaded"
                                }));
                                banks.insert(bank);
                            }
                            Err(error) => loads.push(json!({
                                "tick": command.tick,
                                "slot": EVENT_SE_SLOT,
                                "alias": alias,
                                "status": format!("unresolved: {error}")
                            })),
                        }
                    }
                    31 => {
                        voice_base = Some(alias);
                        loads.push(json!({
                            "tick": command.tick,
                            "kind": "page-voice base",
                            "alias": alias,
                            "voice_base": u64::from(alias) * 1000,
                            "status": "recorded"
                        }));
                    }
                    other => loads.push(json!({
                        "tick": command.tick,
                        "mode": other,
                        "alias": alias,
                        "status": "battle-voice or no-op load, not modelled"
                    })),
                }
            }
            0x70..=0x73 => {
                let request =
                    BgmRequest::decode(command.opcode, command.argument, &command.operands)
                        .ok_or_else(|| invalid("a BGM command's operands are too short"))?;
                if let BgmRequest::Set(info) = request
                    && info.music != 0
                    && !wanted_music.contains(&info.music)
                {
                    wanted_music.push(info.music);
                }
                bgm_events.push(json!({
                    "tick": command.tick,
                    "sample": u64::from(command.tick as u32) * 800,
                    "opcode": format!("{:#04x}", command.opcode),
                    "name": command.name,
                    "argument": command.argument,
                    "operands": command.operands,
                    "decoded": format!("{request:?}")
                }));
                bgm_requests.push(ScheduledBgm {
                    tick: command.tick,
                    order: command.order,
                    request,
                });
            }
            other => reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{other:#04x}"),
                "name": command.name,
                "operands": command.operands,
                "status": "reported, not rendered",
                "note": "listener / field / stack SE: calc3 d volume is not decoded"
            })),
        }
    }

    // --- prepare the BGM inputs the schedule can reach ----------------------
    let mut prepared: Vec<(u32, PreparedSac)> = Vec::new();
    let mut music_rows: Vec<Value> = Vec::new();
    let tables = if tables.is_empty() && wanted_music.is_empty() {
        None
    } else if tables.is_empty() {
        Some(lycoris_audio::sac_tables::from_game(&game_path)?)
    } else {
        Some(Arc::new(read_sac_tables(&tables)?))
    };
    for music in &wanted_music {
        let Some(disk) = music_disk_index(*music) else {
            music_rows.push(json!({
                "music": music,
                "status": "outside InitMusicList's 134 rows"
            }));
            continue;
        };
        let index = DiskIndex(disk);
        let Some(tables) = tables.as_ref() else {
            music_rows.push(json!({
                "music": music,
                "disk": disk,
                "status": "not prepared: SAC reference tables unavailable"
            }));
            continue;
        };
        let size = source.size(index)?;
        if size > 128 * 1024 * 1024 {
            return Err(invalid("a BGM stream exceeds the input budget").into());
        }
        let bytes = source.read_range(index, 0, size)?;
        let stream = EncodedStream::parse(&bytes)?;
        let entry = stream.loop_entry()?;
        music_rows.push(json!({
            "music": music,
            "disk": disk,
            "bytes": size,
            "final_sequence": stream.final_sequence(),
            "final_frame_samples": stream.final_frame_samples()?,
            "joint_stereo": stream.joint_stereo(),
            "loop_sequence": entry.as_ref().map(|entry| entry.sequence),
            "loop_sample_offset": entry.as_ref().map(|entry| entry.sample_offset),
            "status": "prepared"
        }));
        prepared.push((
            *music,
            PreparedSac::new(Arc::from(bytes), Arc::clone(tables))?,
        ));
    }

    // --- resolve the operator-supplied page voices --------------------------
    let mut voice_rows: Vec<Value> = Vec::new();
    let mut voice_requests: Vec<(ScheduledVoice, Vec<u8>)> = Vec::new();
    for (order, spec) in voices.iter().enumerate() {
        let (tick, page) = parse_voice_spec(spec)?;
        let Some(base) = voice_base else {
            voice_rows.push(json!({
                "tick": tick,
                "page_voice": page,
                "status": "refused: the trace set no page-voice base"
            }));
            continue;
        };
        let Some(request) = VoiceRequest::new(base, page) else {
            voice_rows.push(json!({
                "tick": tick,
                "page_voice": page,
                "status": "refused: the alias overflowed"
            }));
            continue;
        };
        match read_bank(
            source.as_ref(),
            BankSpec::Kind {
                kind: VOICE_KIND,
                alias: request.alias,
            },
        ) {
            Ok(bytes) => {
                voice_rows.push(json!({
                    "tick": tick,
                    "page_voice": page,
                    "alias": request.alias,
                    "bytes": bytes.len(),
                    "status": "prepared",
                    "origin": "operator supplied; the script requests no page voice here"
                }));
                voice_requests.push((
                    ScheduledVoice {
                        tick,
                        order,
                        request,
                    },
                    bytes,
                ));
            }
            Err(error) => voice_rows.push(json!({
                "tick": tick,
                "page_voice": page,
                "alias": request.alias,
                "status": format!("unresolved: {error}")
            })),
        }
    }
    source.validate_revision(&revision)?;

    // --- build the timeline -------------------------------------------------
    let mut timeline = AudioTimeline::engine_default().map_err(io::Error::other)?;
    for (music, asset) in &prepared {
        timeline.bgm_library_mut().insert(BgmSource {
            music: *music,
            input: asset.input(),
            tables: asset.tables(),
        });
    }
    for (entry, bytes) in &voice_requests {
        timeline
            .voice_library_mut()
            .insert(entry.request.alias, bytes.clone());
    }
    let mut late: Vec<Value> = Vec::new();
    for request in se_requests {
        let tick = request.tick;
        if let Some(record) = timeline.submit_se(request) {
            late.push(json!({
                "source": "se",
                "tick": tick,
                "reached": record.reached,
                "behind_ticks": record.behind
            }));
        }
    }
    for request in &bgm_requests {
        if let Some(record) = timeline.submit_bgm(*request) {
            late.push(json!({
                "source": "bgm",
                "tick": request.tick,
                "reached": record.reached,
                "behind_ticks": record.behind
            }));
        }
    }
    for (entry, _) in &voice_requests {
        if let Some(record) = timeline.submit_voice(*entry) {
            late.push(json!({
                "source": "voice",
                "tick": entry.tick,
                "reached": record.reached,
                "behind_ticks": record.behind
            }));
        }
    }

    // --- render -------------------------------------------------------------
    let mut block = vec![0i16; lycoris_audio::mixer::DEFAULT_BLOCK_FRAMES * 2];
    let mut pcm: Vec<i16> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut key_ons: Vec<Value> = Vec::new();
    let mut bgm_start: Option<Value> = None;
    let mut peak = 0i32;
    let mut clipped = 0usize;
    let mut mid_checkpoint = None;
    for tick in 0..ticks {
        let previous = timeline.positions().bgm_music;
        let row = timeline.render_tick(&banks, &mut block)?;
        let frames = row.frames;
        pcm.extend_from_slice(&block[..frames * 2]);
        let positions = timeline.positions();
        if previous.is_none()
            && let Some(music) = positions.bgm_music
        {
            bgm_start = Some(json!({
                "tick": tick,
                "sample": row.start_sample,
                "music": music,
                "disk": music_disk_index(music),
                "bank": timeline.bgm_state().playing(),
                "script_volume": timeline.bgm_state().bank(2).map(|record| record.volume),
                "change_music_volume_register": positions.bgm_register,
                "sac_header_gain": positions.bgm_gain
            }));
        }
        for event in timeline.se_events() {
            if let VoiceEvent::KeyOn {
                voice,
                sequence,
                track,
                note,
                velocity,
                program,
                zone_offset,
                key,
            } = event
                && key_ons.len() < 64
            {
                key_ons.push(json!({
                    "source": "se",
                    "tick": tick,
                    "voice": voice,
                    "sequence": sequence,
                    "track": track,
                    "note": note,
                    "velocity": velocity,
                    "program": format!("{program:#06x}"),
                    "zone_offset": zone_offset,
                    "pitch": key.pitch,
                    "pitch_hz": lycoris_audio::voice::pitch_to_hz(key.pitch),
                    "voll": key.voll,
                    "volr": key.volr
                }));
            }
        }
        for event in timeline.voices().events() {
            if let VoiceEvent::KeyOn {
                note,
                velocity,
                program,
                key,
                ..
            } = event
                && key_ons.len() < 96
            {
                key_ons.push(json!({
                    "source": "voice",
                    "tick": tick,
                    "note": note,
                    "velocity": velocity,
                    "program": format!("{program:#06x}"),
                    "pitch": key.pitch,
                    "pitch_hz": lycoris_audio::voice::pitch_to_hz(key.pitch),
                    "voll": key.voll,
                    "volr": key.volr
                }));
            }
        }
        peak = peak.max(row.mix.peak);
        clipped += row.mix.clipped;
        rows.push(json!({
            "tick": tick,
            "sample": row.start_sample,
            "frames": frames,
            "se_rms": row.se.rms(),
            "voice_rms": row.voice.rms(),
            "bgm_rms": row.bgm.rms(),
            "mix_rms": row.mix.rms(),
            "se_peak": row.se.peak,
            "voice_peak": row.voice.peak,
            "bgm_peak": row.bgm.peak,
            "mix_peak": row.mix.peak,
            "sounding_se_voices": row.se.sounding,
            "sounding_voice_voices": row.voice.sounding,
            "clipped": row.mix.clipped,
            "bgm_starved_frames": row.bgm_starved_frames
        }));
        if tick + 1 == ticks / 2 {
            mid_checkpoint = Some(json!({
                "tick": positions.tick,
                "sample": positions.sample,
                "bgm_music": positions.bgm_music,
                "bgm_sample": positions.bgm_sample,
                "bgm_gain": positions.bgm_gain,
                "bgm_register": positions.bgm_register,
                "se_sequences": positions.se_sequences,
                "voice_alias": positions.voice_alias
            }));
        }
    }
    let diagnostics = timeline.diagnostics();
    let mut notes: Vec<Value> = timeline
        .take_reports()
        .into_iter()
        .map(|entry| json!({"code": entry.code, "detail": entry.detail}))
        .collect();
    notes.truncate(256);

    if let Some(path) = output.as_ref() {
        write_wav(path, &pcm)?;
    }
    let device_report = if device {
        Some(device_dry_run(
            pcm.len() / 2,
            lycoris_audio::mixer::DEFAULT_BLOCK_FRAMES,
            device_timeout_seconds,
        )?)
    } else {
        None
    };

    let positions = timeline.positions();
    let value = json!({
        "tool": "audio-trace-render",
        "build": format!("{:?}", identity.build),
        "source_revision": lycoris_validation::capture::provenance_sha256(&revision)?,
        "trace": trace.display().to_string(),
        "event": document.get("event").cloned().unwrap_or(Value::Null),
        "script": document.get("script").cloned().unwrap_or(Value::Null),
        "ticks": ticks,
        "sample_rate": 48000,
        "channels": 2,
        "audio_commands": commands.len(),
        "bank_loads": loads,
        "bgm": {
            "commands": bgm_events,
            "music": music_rows,
            "started": bgm_start,
            "master_volume": MUSIC_MASTER_VOLUME,
            "playback_ramp": PLAYBACK_RAMP_TARGET,
            "register_for_script_volume_25000":
                music_volume_register(25_000, MUSIC_MASTER_VOLUME),
            "header_gain_for_script_volume_25000": stream_header_gain(
                music_volume_register(25_000, MUSIC_MASTER_VOLUME),
                PLAYBACK_RAMP_TARGET
            ),
            "playing_bank": timeline.bgm_state().playing(),
            "bank2_owns_music": timeline.bgm_state().bank2_owns()
        },
        "voice": {
            "page_voice_base": voice_base.map(|base| u64::from(base) * 1000),
            "requests_from_the_script": 0,
            "operator_supplied": voice_rows,
            "started": timeline.voices().started(),
            "cut_by_a_later_line": timeline.voices().cut()
        },
        "reported_not_rendered": reported,
        "late_requests": late,
        "diagnostics": {
            "late_se": diagnostics.late_se,
            "late_bgm": diagnostics.late_bgm,
            "late_voice": diagnostics.late_voice,
            "starvation_frames_bgm": diagnostics.starvation_frames_bgm,
            "device_underrun_frames": diagnostics.device_underrun_frames,
            "voice_pool_over_capacity": diagnostics.voice_pool_over_capacity,
            "bgm_music_unavailable": diagnostics.bgm_music_unavailable,
            "voice_alias_unavailable": diagnostics.voice_alias_unavailable,
            "note": "late events, source starvation and device underruns are three \
                     separate counters and none is derived from another"
        },
        "notes": notes,
        "key_ons": key_ons,
        "checkpoint_at_half_way": mid_checkpoint,
        "final_positions": {
            "tick": positions.tick,
            "sample": positions.sample,
            "bgm_music": positions.bgm_music,
            "bgm_sample": positions.bgm_sample,
            "bgm_gain": positions.bgm_gain,
            "bgm_register": positions.bgm_register,
            "se_sequences": positions.se_sequences,
            "voice_alias": positions.voice_alias
        },
        "render": {
            "frames": pcm.len() / 2,
            "seconds": (pcm.len() / 2) as f64 / 48000.0,
            "peak": peak,
            "clipped_samples": clipped,
            "pcm_sha256": lycoris_core::sha256::Sha256::digest_hex(&pcm_bytes(&pcm)),
            "output": output.as_ref().map(|path| path.display().to_string()),
            "per_tick": rows
        },
        "device": device_report
    });
    println!(
        "trace {} script {}: {} audio commands, {} frames, peak {}, BGM {}, voices {}",
        document.get("event").cloned().unwrap_or(Value::Null),
        document.get("script").cloned().unwrap_or(Value::Null),
        commands.len(),
        pcm.len() / 2,
        peak,
        positions
            .bgm_music
            .map_or("none".to_owned(), |music| music.to_string()),
        timeline.voices().started()
    );
    write_report(&report, &value)?;
    Ok(())
}

/// Timeline frames per block: one 60 Hz engine tick at 48 kHz.
const PROBE_BLOCK_FRAMES: usize = 800;
/// Device frames queued before the stream is started.
const PROBE_PRIME_FRAMES: u64 = 4_096;
/// Per-callback timestamp observations kept. Ten seconds of 10 ms callbacks is
/// a thousand; this is generous and fixed.
const PROBE_TIMESTAMP_CAPACITY: usize = 16_384;

/// The probe's own "timeline": a deterministic 1 kHz stereo tone at a quarter
/// of full scale, rendered per block. It is converted for real and muted after
/// conversion, so the run exercises the converter's arithmetic and pace without
/// ever being audible.
fn probe_block(start_sample: u64, frames: usize, block: &mut Vec<[i16; 2]>) {
    block.clear();
    for offset in 0..frames {
        let index = (start_sample + offset as u64) as f64;
        let phase = std::f64::consts::TAU * 1_000.0 * index / 48_000.0;
        let value = (8_192.0 * phase.sin()).round() as i16;
        block.push([value, -value]);
    }
}

fn timestamp_report(samples: &[lycoris_audio::device::TimestampSample], rate: u32) -> Value {
    let summary = lycoris_audio::device::summarise_timestamps(samples, rate);
    json!({
        "observations": summary.observations,
        "invalid": summary.invalid,
        "callback_regressions": summary.callback_regressions,
        "playback_regressions": summary.playback_regressions,
        "playback_minus_callback_micros": {
            "min": summary.delay_min_micros,
            "median": summary.delay_median_micros,
            "max": summary.delay_max_micros
        },
        "span_micros": summary.span_micros,
        "implied_rate_hz": summary.implied_rate_hz,
        "rate_deviation_ppm": summary.rate_deviation_ppm,
        "steady_rate_hz": summary.steady_rate_hz,
        "steady_deviation_ppm": summary.steady_deviation_ppm,
        "write_lead_frames": {
            "min": summary.lead_min_frames,
            "max": summary.lead_max_frames
        },
        "measures": "the callback instant is WASAPI's IAudioClock::get position QPC snapshot, and playback is that instant plus (frames written - device position)/rate plus IAudioClient::GetStreamLatency",
        "does_not_measure": "any latency downstream of the WASAPI endpoint buffer: the link, the \
                             sink's own buffering, the DAC and the speaker."
    })
}

fn generation_report(
    generation: u64,
    rate: u32,
    stats: &lycoris_audio::device::DeviceStats,
) -> Value {
    use std::sync::atomic::Ordering;
    let samples = stats.timestamp_samples();
    json!({
        "session_generation": generation,
        "device_rate": rate,
        "callbacks": stats.callbacks.load(Ordering::Relaxed),
        "output_frames": stats.output_frames.load(Ordering::Relaxed),
        "rendered_frames": stats.rendered_frames.load(Ordering::Relaxed),
        "missing_frames": stats.missing_frames.load(Ordering::Relaxed),
        "discarded_frames": stats.discarded_frames.load(Ordering::Relaxed),
        "underrun_chunks": stats.underrun_chunks.load(Ordering::Relaxed),
        "completion_silence_frames": stats.completion_silence_frames.load(Ordering::Relaxed),
        "errors": stats.errors.load(Ordering::Relaxed),
        "timestamps": timestamp_report(&samples, rate)
    })
}

/// `lycoris audio-device-probe --rate <hz> --seconds <s> [--simulate-loss-at <s>]`.
#[allow(clippy::too_many_lines)]
pub fn device_probe(
    rate: u32,
    seconds: u64,
    simulate_loss_at: Option<u64>,
    report: Option<PathBuf>,
) -> io::Result<()> {
    use lycoris_audio::recovery::{
        DeviceSession, LossCause, RecoveryPolicy, Resume, SessionConfig,
    };
    use std::{
        sync::atomic::Ordering,
        thread,
        time::{Duration, Instant},
    };

    let seconds = seconds.clamp(1, 600);
    let timeline_rate = 48_000u64;
    let total_frames = seconds * timeline_rate;
    let loss_sample = simulate_loss_at.map(|at| at.min(seconds) * timeline_rate);
    let config = SessionConfig {
        timeline_rate: 48_000,
        requested_device_rate: Some(rate),
        queue_frames: 8_192,
        block_frames: PROBE_BLOCK_FRAMES,
        timestamp_capacity: PROBE_TIMESTAMP_CAPACITY,
        // The point of --rate is to test that rate; settling for another one
        // would make the report say something it did not measure.
        allow_rate_fallback: false,
        mute: true,
        volume: lycoris_audio::recovery::UNITY_VOLUME,

        device_name: None,
        policy: RecoveryPolicy::default(),
    };
    let mut session = match DeviceSession::open(config) {
        Ok(session) => session,
        Err(error) => {
            // A refusal is a result, not a crash: record which rate the device
            // would not give and stop.
            let value = json!({
                "requested_rate": rate,
                "seconds": seconds,
                "opened": false,
                "refusal": error.to_string(),
                "note": "the device refused this rate; nothing was converted or played"
            });
            println!("audio-device-probe {rate} Hz refused: {error}");
            if let Some(path) = report.as_ref() {
                write_report(path, &value)?;
            } else {
                println!("{value}");
            }
            return Ok(());
        }
    };
    let device_rate = session.device_rate();
    let device = json!({
        "name": session.device_name().unwrap_or("unknown"),
        "requested_rate": rate,
        "sample_rate": device_rate,
        "sample_format": session
            .sample_format()
            .map_or("unknown".to_owned(), |format| format!("{format:?}")),
        "channels": 2
    });
    let ratio = session.ratio();
    let converter = json!({
        "up": ratio.up(),
        "down": ratio.down(),
        "identity": session.converter().is_identity(),
        "taps_per_phase": lycoris_audio::resample::TAPS_PER_PHASE,
        "group_delay_timeline_frames": session.converter().group_delay_frames(),
        "state_bytes": session.converter().state_bytes()
    });

    let deadline = Duration::from_secs(seconds * 4 + 30);
    let started = Instant::now();
    let mut block = Vec::with_capacity(PROBE_BLOCK_FRAMES);
    let mut generations = Vec::new();
    let mut gap_reports = Vec::new();
    let mut recovered = false;
    let mut converter_clipped = 0usize;
    let mut submitted_timeline_frames = 0u64;
    // Timeline frames still owed. A recovery moves the position forward but
    // does not change what is left to play: the skipped span is reported, not
    // re-rendered and not replaced by silence.
    let mut remaining = total_frames;

    // Prime before starting: the queue must not be empty when the device asks.
    while session.device_frames_submitted() < PROBE_PRIME_FRAMES && remaining > 0 {
        let frames = PROBE_BLOCK_FRAMES.min(remaining as usize);
        probe_block(session.cursor(), frames, &mut block);
        let generation = session.session_generation();
        let submitted = session.submit(generation, &block)?;
        if !submitted.accepted() {
            break;
        }
        converter_clipped += submitted.clipped;
        submitted_timeline_frames += submitted.timeline_frames as u64;
        remaining -= submitted.timeline_frames as u64;
    }
    session.start()?;
    while remaining > 0 {
        if started.elapsed() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio device probe exceeded its budget",
            ));
        }

        if let Some(cause) = session.poll() {
            let rate = session.device_rate();
            if let Some(stats) = session.stats() {
                generations.push(generation_report(
                    session.session_generation(),
                    rate,
                    &stats,
                ));
            }
            let gap = session.recover(cause, Resume::RealTime)?;
            gap_reports.push(gap_json(&gap));
            session.start()?;
            continue;
        }
        // The simulated one: close and reopen the stream deliberately.
        if let Some(at) = loss_sample
            && !recovered
            && session.cursor() >= at
        {
            recovered = true;
            let rate = session.device_rate();
            if let Some(stats) = session.stats() {
                generations.push(generation_report(
                    session.session_generation(),
                    rate,
                    &stats,
                ));
            }
            let gap = session.recover(LossCause::Simulated, Resume::RealTime)?;
            gap_reports.push(gap_json(&gap));
            session.start()?;
            continue;
        }
        let frames = PROBE_BLOCK_FRAMES.min(remaining as usize);
        probe_block(session.cursor(), frames, &mut block);
        let generation = session.session_generation();
        let submitted = session.submit(generation, &block)?;
        if submitted.accepted() {
            converter_clipped += submitted.clipped;
            submitted_timeline_frames += submitted.timeline_frames as u64;
            remaining -= submitted.timeline_frames as u64;
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
    // A block rendered for another generation must be refused, not played late.
    let stale_generation_refused = session
        .submit(session.session_generation() + 1, &block)
        .is_err()
        && session
            .submit(session.session_generation().saturating_sub(1), &block)
            .is_err();
    loop {
        match session.finish() {
            Ok(()) => break,
            Err(lycoris_audio::transport::Error::Full { .. }) => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(io::Error::other(format!("audio transport: {error:?}"))),
        }
        if started.elapsed() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio device probe could not publish its end marker",
            ));
        }
    }
    let stats = session
        .stats()
        .ok_or_else(|| io::Error::other("audio device probe lost its device"))?;
    let transport_generation = session.transport_generation().unwrap_or_default();
    loop {
        if stats.completion_generation.load(Ordering::Acquire) == transport_generation {
            break;
        }
        if started.elapsed() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio device probe did not reach its end marker",
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
    session.wait_for_drain(deadline.saturating_sub(started.elapsed()))?;
    generations.push(generation_report(
        session.session_generation(),
        session.device_rate(),
        &stats,
    ));
    let totals = session.totals();
    let diagnostics: Vec<Value> = session
        .take_reports()
        .into_iter()
        .map(|diagnostic| json!({"code": diagnostic.code, "detail": diagnostic.detail}))
        .collect();
    session.pause()?;
    drop(session);

    let value = json!({
        "scope": "muted device-rate conversion, loss and recovery on one CPAL stream; \
                  no audible output and no physical latency measurement",
        "opened": true,
        "muted": true,
        "mute_point": "after conversion, before the queue",
        "seconds": seconds,
        "device": device,
        "converter": converter,
        "block_frames": PROBE_BLOCK_FRAMES,
        "prime_device_frames": PROBE_PRIME_FRAMES,
        "simulate_loss_at_seconds": simulate_loss_at,
        "submitted_timeline_frames": submitted_timeline_frames,
        "converter_clipped_samples": converter_clipped,
        "session_generations": generations.len(),
        "stale_generation_refused": stale_generation_refused,
        "totals": {
            "callbacks": totals.callbacks,
            "output_frames": totals.output_frames,
            "rendered_frames": totals.rendered_frames,
            "missing_frames": totals.missing_frames,
            "discarded_frames": totals.discarded_frames,
            "underrun_chunks": totals.underrun_chunks,
            "completion_silence_frames": totals.completion_silence_frames,
            "errors": totals.errors
        },
        "generations": generations,
        "recovery_gaps": gap_reports,
        "diagnostics": diagnostics,
        "counter_policy": "device underruns, timeline starvation and late events are three \
                           separate counters; a recovery gap is a fourth and is never silence \
                           this port added"
    });
    println!(
        "audio-device-probe {} Hz: {} callbacks, {} frames, {} missing, {} generations, {} gaps",
        device_rate,
        totals.callbacks,
        totals.rendered_frames,
        totals.missing_frames,
        generations.len(),
        gap_reports.len()
    );
    if let Some(path) = report.as_ref() {
        write_report(path, &value)?;
    } else {
        println!("{value}");
    }
    if totals.missing_frames != 0 || totals.errors != 0 {
        return Err(io::Error::other(
            "muted device probe underran or reported a device error",
        ));
    }
    Ok(())
}

fn gap_json(gap: &lycoris_audio::recovery::DeviceGap) -> Value {
    json!({
        "cause": gap.cause.label(),
        "generation_before": gap.generation_before,
        "generation_after": gap.generation_after,
        "timeline_sample_lost_from": gap.timeline_sample_lost_from,
        "timeline_sample_resumed_at": gap.timeline_sample_resumed_at,
        "timeline_frames_missed": gap.timeline_frames_missed,
        "device_frames_discarded": gap.device_frames_discarded,
        "rate_before": gap.rate_before,
        "rate_after": gap.rate_after,
        "reopen_attempts": gap.reopen_attempts,
        "outage_micros": gap.outage_micros,
        "note": "the missed span is reported, never filled with silence"
    })
}

// --- audio-service-run ------------------------------------------------------
//
// The audio service end to end: a recorded request stream, replayed at the
// engine's own rate into `lycoris_audio::playback_service::AudioPlaybackService`,
// which owns the timeline, the converter and a muted `DeviceSession` on its own
// worker. This command decodes the trace and paces it; it renders nothing
// itself, and the callback still only drains the queue.

/// Timeline frames per block: one 60 Hz engine tick at 48 kHz.
const SERVICE_BLOCK_FRAMES: usize = 800;
/// Per-callback timestamp observations kept for the clock's own report.
const SERVICE_TIMESTAMP_CAPACITY: usize = 65_536;

/// Offline consumer of the service's accepted PCM. No timing, resampling or
/// device counters are manufactured: its cursor is a file position only.
struct ServiceWavSink<W: Write + Send> {
    writer: W,
    /// The second voice lane's writer, for the dual-language export. It
    /// receives the same tick's block from the same render, so the two files
    /// are the same length by construction and differ only where the voice
    /// does.
    secondary: Option<W>,
    secondary_frames: u64,
    frames: u64,
    expected_frames: u64,
    started: bool,
    finished: bool,
}

impl<W: Write + Send> ServiceWavSink<W> {
    fn new(mut writer: W, frames: usize) -> io::Result<Self> {
        writer.write_all(&wav_header(frames)?)?;
        Ok(Self {
            writer,
            secondary: None,
            secondary_frames: 0,
            frames: 0,
            expected_frames: frames as u64,
            started: false,
            finished: false,
        })
    }

    fn with_secondary(mut self, mut writer: W, frames: usize) -> io::Result<Self> {
        writer.write_all(&wav_header(frames)?)?;
        self.secondary = Some(writer);
        Ok(self)
    }
}

impl<W: Write + Send> lycoris_audio::playback_service::BlockSink for ServiceWavSink<W> {
    fn generation(&self) -> u64 {
        1
    }
    fn cursor(&self) -> u64 {
        self.frames
    }
    fn consumed_timeline_sample(&self) -> u64 {
        if self.started { self.frames } else { 0 }
    }
    fn submit(
        &mut self,
        generation: u64,
        block: &[lycoris_audio::transport::StereoFrame],
    ) -> io::Result<lycoris_audio::playback_service::SinkSubmit> {
        let end = self
            .frames
            .checked_add(block.len() as u64)
            .ok_or_else(|| invalid("WAV frame count overflow"))?;
        if generation != 1 || self.finished || end > self.expected_frames {
            return Err(invalid(
                "WAV submission is stale, finished, or exceeds the declared sample span",
            ));
        }
        for [left, right] in block {
            self.writer.write_all(&left.to_le_bytes())?;
            self.writer.write_all(&right.to_le_bytes())?;
        }
        self.frames = end;
        Ok(lycoris_audio::playback_service::SinkSubmit {
            timeline_frames: block.len(),
            device_frames: 0,
            clipped: 0,
        })
    }
    fn submit_secondary(
        &mut self,
        generation: u64,
        block: &[lycoris_audio::transport::StereoFrame],
    ) -> io::Result<()> {
        let Some(writer) = self.secondary.as_mut() else {
            return Ok(());
        };
        let end = self
            .secondary_frames
            .checked_add(block.len() as u64)
            .ok_or_else(|| invalid("second-lane WAV frame count overflow"))?;
        if generation != 1 || self.finished || end > self.expected_frames {
            return Err(invalid(
                "second-lane WAV submission is stale, finished, or exceeds its sample span",
            ));
        }
        for [left, right] in block {
            writer.write_all(&left.to_le_bytes())?;
            writer.write_all(&right.to_le_bytes())?;
        }
        self.secondary_frames = end;
        Ok(())
    }
    fn has_secondary(&self) -> bool {
        self.secondary.is_some()
    }
    fn start(&mut self) -> io::Result<()> {
        self.started = true;
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn finish(&mut self) -> io::Result<bool> {
        if self.frames != self.expected_frames {
            return Err(invalid("WAV stream ended before its declared sample span"));
        }
        self.writer.flush()?;
        if let Some(writer) = self.secondary.as_mut() {
            if self.secondary_frames != self.expected_frames {
                return Err(invalid(
                    "the second-lane WAV ended before its declared sample span",
                ));
            }
            writer.flush()?;
        }
        self.finished = true;
        Ok(true)
    }
    fn drained(&self) -> io::Result<bool> {
        Ok(self.finished)
    }
    fn poll_loss(&mut self) -> Option<lycoris_audio::recovery::LossCause> {
        None
    }
    fn recover(
        &mut self,
        _cause: lycoris_audio::recovery::LossCause,
    ) -> io::Result<lycoris_audio::playback_service::SinkGap> {
        Err(invalid("a WAV export has no device to recover"))
    }
    fn reprime_at(&mut self, _sample: u64) -> io::Result<lycoris_audio::playback_service::SinkGap> {
        Err(invalid("a WAV export is an uninterrupted timeline"))
    }
    fn totals(&self) -> lycoris_audio::playback_service::SinkTotals {
        Default::default()
    }
    fn device_rate(&self) -> u32 {
        48_000
    }
    fn playback_delay_micros(&self) -> u64 {
        0
    }
    fn frames_per_callback(&self) -> u64 {
        0
    }
    fn describe(&self) -> String {
        "offline stereo 48 kHz PCM16 WAV; no device".to_owned()
    }
}

fn wav_file_sha256(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut input = std::fs::File::open(path)?;
    let mut hash = lycoris_core::sha256::Sha256::new();
    let mut bytes = [0u8; 65_536];
    loop {
        let count = input.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(hash.finish_hex())
}

/// The handshake a seek needs between the request stream and the service.
///
/// The session bumps its generation, replays, and only then emits Runs again;
/// a stream that released the new generation's Runs before the service had
/// taken the seek would have them refused as stale. The source therefore stops
/// at the boundary, announces the destination, and waits.
#[derive(Default)]
struct SeekGate {
    /// The generation waiting to start, or zero.
    pending_generation: std::sync::atomic::AtomicU64,
    pending_tick: std::sync::atomic::AtomicU64,
    /// The generation the service has finished seeking to.
    done_generation: std::sync::atomic::AtomicU64,
    /// Nanoseconds the stream spent waiting, so pacing stays honest.
    waited_nanos: std::sync::atomic::AtomicU64,
}

/// The recorded request stream, released at the engine's own rate.
///
/// Emission `i` is due at `ceil(i * 1e9 / 60)` ns — `session::TickRate`'s own
/// deadline rule — counted over *emissions*, not ticks, because a session that
/// seeks keeps running at 60 Hz across the seek and its destination tick is
/// simply the next Run it publishes.
struct TraceRequestStream {
    batches: Vec<lycoris_audio::playback_service::TickAudioRequests>,
    next: usize,
    started: Option<std::time::Instant>,
    released_generation: u64,
    gate: std::sync::Arc<SeekGate>,
    free_running: bool,
}

impl lycoris_audio::playback_service::AudioRequestSource for TraceRequestStream {
    fn next_tick(&mut self) -> Option<lycoris_audio::playback_service::TickAudioRequests> {
        use std::sync::atomic::Ordering;
        let batch = self.batches.get(self.next)?;
        if batch.generation != self.released_generation {
            // A new generation: hold the stream until the service has sought.
            if self.gate.done_generation.load(Ordering::Acquire) < batch.generation {
                self.gate.pending_tick.store(batch.tick, Ordering::Relaxed);
                self.gate
                    .pending_generation
                    .store(batch.generation, Ordering::Release);
                return None;
            }
            self.released_generation = batch.generation;
            // The wait was the service's, not the world's: give the pacing
            // clock the time back so the stream stays at 60 Hz afterwards.
            let waited = self.gate.waited_nanos.load(Ordering::Acquire);
            if let Some(started) = self.started {
                self.started = Some(started + std::time::Duration::from_nanos(waited));
            }
        }
        let started = match self.started {
            Some(started) => started,
            None => {
                let now = std::time::Instant::now();
                self.started = Some(now);
                now
            }
        };
        let due = (self.next as u128)
            .saturating_mul(1_000_000_000)
            .div_ceil(u128::from(lycoris_audio::se_schedule::ENGINE_TICK_RATE));
        if !self.free_running && started.elapsed().as_nanos() < due {
            return None;
        }
        self.next += 1;
        self.batches.get(self.next - 1).cloned()
    }
    fn finished(&self) -> bool {
        self.next >= self.batches.len()
    }
}

fn sink_gap_json(gap: &lycoris_audio::playback_service::SinkGap) -> Value {
    json!({
        "generation_before": gap.generation_before,
        "generation_after": gap.generation_after,
        "timeline_sample_left": gap.timeline_sample_left,
        "timeline_sample_resumed_at": gap.timeline_sample_resumed_at,
        "device_frames_discarded": gap.device_frames_discarded,
        "rate_before": gap.rate_before,
        "rate_after": gap.rate_after,
        "reopen_attempts": gap.reopen_attempts,
        "outage_micros": gap.outage_micros
    })
}

fn clock_json(reading: &lycoris_audio::playback_service::AudioClockReading) -> Value {
    json!({
        "generation": reading.generation,
        "consumed_sample": reading.consumed_sample,
        "playback_sample": reading.playback_sample,
        "tick": reading.tick,
        "tick_fraction": reading.tick_fraction,
        "uncertainty_frames": reading.uncertainty_frames,
        "lead_frames": reading.lead_frames,
        "playback_delay_micros": reading.playback_delay_micros,
        "playing": reading.playing
    })
}

// --- a frozen session report's own audio stream -----------------------------

/// One record out of a `session-run` report's `audio.requests` array, back in
/// the engine's own type.
///
/// `session_commands::audio_request_json` writes the published shape; this is that writer read
/// backwards, field for field. It exists so `audio-service-run` can replay a
/// **frozen** request stream — the one a session actually published — instead of
/// only an `event-trace`'s raw commands.
struct SessionAudioRecord {
    tick: u64,
    order: usize,
    kind: lycoris_engine::world::audio::AudioRequestKind,
}

fn hex_field(entry: &Value, name: &str) -> u32 {
    let Some(text) = entry.get(name).and_then(Value::as_str) else {
        return entry
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
    };
    let text = text.trim_start_matches("0x");
    u32::from_str_radix(text, 16).unwrap_or(0)
}

fn u32_field(entry: &Value, name: &str) -> u32 {
    entry
        .get(name)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

fn i32_field(entry: &Value, name: &str) -> i32 {
    entry
        .get(name)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(0)
}

fn se_params(entry: &Value) -> lycoris_engine::world::audio::SeParams {
    lycoris_engine::world::audio::SeParams {
        p5: i32_field(entry, "p5"),
        p6: u32_field(entry, "p6") as u8,
        p7: u32_field(entry, "p7") as u8,
        p8: i32_field(entry, "p8") as i16,
    }
}

fn session_packed(packed: u32, p8: i16) -> u32 {
    if packed & 0x8000_0000 != 0 {
        return packed;
    }
    let word0 = packed | u32::from(p8 as u16 & 0xff);
    lycoris_engine::world::audio::play_se_packed(
        word0,
        lycoris_engine::world::audio::ScriptIdentity::default(),
    )
}

/// Read a `session-run` report's `audio.requests`. `None` when the document has
/// no such array, which is what an `event-trace` looks like.
fn read_session_audio(document: &Value) -> Option<Vec<SessionAudioRecord>> {
    use lycoris_engine::world::audio::AudioRequestKind as Kind;
    let entries = document
        .get("audio")
        .and_then(|audio| audio.get("requests"))
        .and_then(Value::as_array)?;
    let mut records = Vec::new();
    for entry in entries {
        let tick = entry.get("tick").and_then(Value::as_u64).unwrap_or(0);
        let order = entry
            .get("order")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let bank = entry
            .get("bank")
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(0);
        let kind = match entry.get("kind").and_then(Value::as_str)? {
            "se_play" => {
                let params = se_params(entry);
                Kind::SePlay {
                    bank,
                    id: u32_field(entry, "id"),
                    packed: session_packed(hex_field(entry, "packed"), params.p8),
                    positional: entry
                        .get("positional")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    spatial: entry.get("spatial").and_then(|v| {
                        Some(lycoris_engine::world::audio::SpatialVolume {
                            token: v.get("token")?.as_u64()?,
                            left: v.get("left")?.as_i64()? as i16,
                            right: v.get("right")?.as_i64()? as i16,
                            reverb: v.get("reverb").and_then(Value::as_u64).unwrap_or(0) as u8,
                        })
                    }),
                    params,
                }
            }
            "se_spatial" => Kind::SeSpatial(lycoris_engine::world::audio::SpatialVolume {
                token: entry.get("token")?.as_u64()?,
                left: entry.get("left")?.as_i64()? as i16,
                right: entry.get("right")?.as_i64()? as i16,
                reverb: entry.get("reverb").and_then(Value::as_u64).unwrap_or(0) as u8,
            }),
            "se_stop" => Kind::SeStop {
                key: hex_field(entry, "key"),
                mask: hex_field(entry, "mask"),
                fade: u32_field(entry, "fade"),
            },
            "se_stack" => Kind::SeStack {
                pushed: entry.get("pushed")?.as_bool()?,
                fade: u32_field(entry, "fade"),
            },
            "load_bank" => Kind::LoadBank {
                slot: i32_field(entry, "slot"),
                alias: u32_field(entry, "alias"),
            },
            "voice_base" => Kind::VoiceBase {
                word: u32_field(entry, "word"),
                base: u32_field(entry, "base"),
            },
            "bgm_set" => Kind::BgmSet {
                bank,
                music: u32_field(entry, "music"),
                volume: i32_field(entry, "volume"),
                field_08: u32_field(entry, "field_08"),
                field_0c: u32_field(entry, "field_0c"),
                flags: u32_field(entry, "flags"),
            },
            "bgm_play" => Kind::BgmPlay { bank },
            "bgm_stop" => Kind::BgmStop {
                bank,
                fade: u32_field(entry, "fade"),
            },
            "bgm_pause" => Kind::BgmPause {
                bank,
                fade: u32_field(entry, "fade"),
            },
            "bgm_volume" => Kind::BgmVolume {
                bank,
                volume: i32_field(entry, "volume"),
                time: i32_field(entry, "time"),
            },
            "voice" => Kind::Voice {
                base_word: u32_field(entry, "base_word"),
                page_voice: u32_field(entry, "page_voice"),
                alias: u32_field(entry, "alias"),
                key: hex_field(entry, "key"),
                params: se_params(entry),
            },
            _ => continue,
        };
        records.push(SessionAudioRecord { tick, order, kind });
    }
    Some(records)
}

/// `lycoris audio-service-run --game-path <src> --trace <event-trace> --ticks <n>`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn service_run(
    game_path: PathBuf,
    trace: PathBuf,
    ticks: u64,
    tables: Vec<PathBuf>,
    rate: Option<u32>,
    seek_at: Option<u64>,
    seek_to: Option<u64>,
    wav: Option<PathBuf>,
    voice_source_2: Option<PathBuf>,
    wav_2: Option<PathBuf>,
    report: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_audio::{
        bgm_schedule::{BgmRequest, music_disk_index},
        playback_service::{
            AudioAssets, AudioPlaybackService, AudioRequestKind, ServiceConfig, TickAudioRequest,
            TickAudioRequests,
        },
        recovery::{RecoveryPolicy, SessionConfig},
        sac_playback::PreparedSac,
    };
    use lycoris_formats::sac::EncodedStream;
    use std::{
        sync::{Arc, atomic::Ordering},
        thread,
        time::{Duration, Instant},
    };

    if ticks == 0 || ticks > 100_000 {
        return Err(invalid("--ticks must be 1..100000").into());
    }
    if wav_2.is_some() && (wav.is_none() || voice_source_2.is_none()) {
        return Err(invalid(
            "--wav-2 exports the second voice lane and needs both --wav and --voice-source-2",
        )
        .into());
    }
    if wav.is_some() && (rate.is_some() || seek_at.is_some() || seek_to.is_some()) {
        return Err(invalid(
            "--wav exports one uninterrupted 48 kHz stream; omit --rate and seek options",
        )
        .into());
    }
    match (seek_at, seek_to) {
        (Some(at), Some(to)) if at >= ticks || to >= at => {
            return Err(invalid("--seek-at must be inside the window and after --seek-to").into());
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(invalid("--seek-at and --seek-to go together").into());
        }
        _ => {}
    }

    let bytes = std::fs::read(&trace)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let commands = parse_trace_commands(&document)
        .transpose()?
        .unwrap_or_default();
    // A `session-run` report holds no raw command stream, but it does hold the
    // typed records the session published. Replay
    // those instead: it is the same contract the application's own lane feeds
    // this service, so a frozen report is a corpus and not just a listing.
    let session_records = if commands.is_empty() {
        let records = read_session_audio(&document).ok_or_else(|| {
            invalid(
                "that report holds neither audio commands nor an audio.requests array; \
                 audio-service-run takes an event-trace or a session-run report",
            )
        })?;
        if records.is_empty() {
            return Err(invalid("that session report published no audio requests").into());
        }
        Some(records)
    } else {
        None
    };
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;

    // --- decode the trace into per-tick requests ---------------------------
    let mut banks = SeBankSet::new();
    let mut loads: Vec<Value> = Vec::new();
    let mut reported: Vec<Value> = Vec::new();
    let mut requests: Vec<TickAudioRequest> = Vec::new();
    let mut wanted_music: Vec<u32> = Vec::new();
    for command in &commands {
        if command.tick >= ticks {
            reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{:#04x}", command.opcode),
                "name": command.name,
                "status": "outside the driven tick window"
            }));
            continue;
        }
        match command.opcode {
            0x75 => requests.push(TickAudioRequest {
                tick: command.tick,
                order: command.order,
                kind: AudioRequestKind::Se(AudioRequest::PlaySe(decode_play_se(command)?)),
            }),
            0x76 => {
                let (key, mask, fade) = decode_stop_se(command);
                requests.push(TickAudioRequest {
                    tick: command.tick,
                    order: command.order,
                    kind: AudioRequestKind::Se(AudioRequest::StopSe { key, mask, fade }),
                });
            }
            0x74 => {
                let alias = command.operands.first().copied().unwrap_or(0) as u32;
                let slot = command.argument & 0x1f;
                if slot == 9 {
                    let spec = BankSpec::Kind { kind: 5, alias };
                    match read_bank(source.as_ref(), spec) {
                        Ok(bytes) => {
                            let bank = SeBank::load(EVENT_SE_SLOT, spec.label(), bytes)?;
                            loads.push(json!({
                                "tick": command.tick,
                                "slot": EVENT_SE_SLOT,
                                "alias": alias,
                                "programs": bank.programs().len(),
                                "status": "loaded"
                            }));
                            banks.insert(bank);
                        }
                        Err(error) => loads.push(json!({
                            "tick": command.tick,
                            "slot": EVENT_SE_SLOT,
                            "alias": alias,
                            "status": format!("unresolved: {error}")
                        })),
                    }
                } else {
                    loads.push(json!({
                        "tick": command.tick,
                        "mode": slot,
                        "alias": alias,
                        "status": "page-voice base or battle load; carried, not modelled here"
                    }));
                }
            }
            0x70..=0x73 => {
                let request =
                    BgmRequest::decode(command.opcode, command.argument, &command.operands)
                        .ok_or_else(|| invalid("a BGM command's operands are too short"))?;
                if let BgmRequest::Set(info) = request
                    && info.music != 0
                    && !wanted_music.contains(&info.music)
                {
                    wanted_music.push(info.music);
                }
                requests.push(TickAudioRequest {
                    tick: command.tick,
                    order: command.order,
                    kind: AudioRequestKind::Bgm(request),
                });
            }
            other => reported.push(json!({
                "tick": command.tick,
                "opcode": format!("{other:#04x}"),
                "name": command.name,
                "status": "reported, not rendered",
                "note": "listener / field / stack SE is reported without playback"
            })),
        }
    }

    // --- or the frozen session stream, in its own published order ----------
    let mut voice_inputs: Vec<(u32, Vec<u8>)> = Vec::new();

    let mut voice_inputs_secondary: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut secondary_voice = match voice_source_2.as_deref() {
        Some(path) => Some(
            lycoris_session_assets::voice_source::SecondaryVoiceSource::open(path).map_err(
                |error| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("--voice-source-2 {}: {error}", path.display()),
                    )
                },
            )?,
        ),
        None => None,
    };
    let mut session_rows: Vec<Value> = Vec::new();
    if let Some(records) = &session_records {
        use lycoris_engine::world::audio::AudioRequestKind as EngineKind;

        let maps: Vec<u32> = document
            .get("session_events")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|event| event.get("kind").and_then(Value::as_str) == Some("map_load_requested"))
            .filter_map(|event| event.get("map").and_then(Value::as_u64))
            .filter_map(|map| u32::try_from(map).ok())
            .collect();
        if maps.len() > 1 {
            loads.push(json!({
                "slot": MAP_SE_SLOT,
                "maps_after_the_first": maps.get(1..).unwrap_or_default(),
                "status": "a later map change; this replay keeps the first map's bank resident"
            }));
        }
        for spec in std::iter::once(BankSpec::Keep).chain(maps.first().copied().map(BankSpec::Map))
        {
            match read_bank(source.as_ref(), spec) {
                Ok(bytes) => {
                    let bank = SeBank::load(spec.slot(), spec.label(), bytes)?;
                    loads.push(json!({
                        "slot": spec.slot(),
                        "spec": spec.label(),
                        "programs": bank.programs().len(),
                        "status": "resident before the stream"
                    }));
                    banks.insert(bank);
                }
                Err(error) => loads.push(json!({
                    "spec": spec.label(),
                    "status": format!("unresolved: {error}")
                })),
            }
        }
        for record in records {
            if record.tick >= ticks {
                continue;
            }
            match record.kind {
                EngineKind::LoadBank { alias, .. } => {
                    let spec = BankSpec::Kind { kind: 5, alias };
                    match read_bank(source.as_ref(), spec) {
                        Ok(bytes) => {
                            let bank = SeBank::load(EVENT_SE_SLOT, spec.label(), bytes)?;
                            loads.push(json!({
                                "tick": record.tick,
                                "slot": EVENT_SE_SLOT,
                                "alias": alias,
                                "programs": bank.programs().len(),
                                "status": "loaded"
                            }));
                            banks.insert(bank);
                        }
                        Err(error) => loads.push(json!({
                            "tick": record.tick, "slot": EVENT_SE_SLOT, "alias": alias,
                            "status": format!("unresolved: {error}")
                        })),
                    }
                }
                EngineKind::BgmSet { music, .. }
                    if music != 0 && !wanted_music.contains(&music) =>
                {
                    wanted_music.push(music);
                }
                EngineKind::Voice { alias, .. }
                    if !voice_inputs.iter().any(|(held, _)| *held == alias) =>
                {
                    let spec = BankSpec::Kind {
                        kind: lycoris_audio::voice_schedule::VOICE_KIND,
                        alias,
                    };
                    match read_bank(source.as_ref(), spec) {
                        Ok(bytes) => {
                            session_rows.push(json!({
                                "tick": record.tick, "alias": alias,
                                "bytes": bytes.len(), "status": "voice prepared"
                            }));
                            voice_inputs.push((alias, bytes));
                            if let Some(second) = secondary_voice.as_mut() {
                                match second.take_container(alias) {
                                    Ok(Some(bytes)) => {
                                        session_rows.push(json!({
                                            "tick": record.tick, "alias": alias,
                                            "bytes": bytes.len(),
                                            "status": "second-lane voice prepared"
                                        }));
                                        voice_inputs_secondary.push((alias, bytes));
                                    }
                                    Ok(None) => session_rows.push(json!({
                                        "tick": record.tick, "alias": alias,
                                        "status": "second-lane voice absent; lane 2 silent for                                                    this page"
                                    })),
                                    Err(error) => session_rows.push(json!({
                                        "tick": record.tick, "alias": alias,
                                        "status": format!("second-lane voice unresolved: {error}")
                                    })),
                                }
                            }
                        }
                        Err(error) => session_rows.push(json!({
                            "tick": record.tick, "alias": alias,
                            "status": format!("voice unresolved: {error}")
                        })),
                    }
                }
                _ => {}
            }
            // `playback_service::session_request` is the one mapping from an
            // engine record to a service request; the two residency records
            // change what a later request resolves to and are not themselves
            // scheduled, so they answer `None`.
            if let Some(kind) = lycoris_audio::playback_service::session_request(&record.kind) {
                requests.push(TickAudioRequest {
                    tick: record.tick,
                    order: record.order,
                    kind,
                });
            }
        }
        requests.sort_by_key(|entry| (entry.tick, entry.order));
    }

    // --- prepare the BGM inputs --------------------------------------------
    let configured_tables = match tables.as_slice() {
        [] => None,
        [pass1, idct, pass3] => Some([pass1.clone(), idct.clone(), pass3.clone()]),
        _ => return Err(invalid("BGM needs exactly three SAC table files").into()),
    };
    let mut resolved_tables = None;
    let mut music_rows: Vec<Value> = Vec::new();
    let mut prepared: Vec<(u32, PreparedSac)> = Vec::new();
    for music in &wanted_music {
        let Some(disk) = music_disk_index(*music) else {
            music_rows.push(json!({"music": music, "status": "outside InitMusicList's 134 rows"}));
            continue;
        };
        // SE/voice-only traces do not need a boot executable or SAC tables.
        if resolved_tables.is_none() {
            let resolved =
                lycoris_audio::sac_tables::resolve(configured_tables.as_ref(), Some(&game_path))?;
            for note in &resolved.notes {
                session_rows.push(json!({"status": note, "scope": "SAC table candidate"}));
            }
            resolved_tables = Some(resolved);
        }
        let resolved = resolved_tables
            .as_ref()
            .ok_or_else(|| invalid("SAC tables unavailable"))?;
        let index = DiskIndex(disk);
        let size = source.size(index)?;
        if size > 128 * 1024 * 1024 {
            return Err(invalid("a BGM stream exceeds the input budget").into());
        }
        let bytes = source.read_range(index, 0, size)?;
        let stream = EncodedStream::parse(&bytes)?;
        music_rows.push(json!({
            "music": music,
            "disk": disk,
            "bytes": size,
            "final_sequence": stream.final_sequence(),
            "loop_sequence": stream.loop_entry()?.map(|entry| entry.sequence),
            "tables": resolved.source.label(),
            "status": "prepared"
        }));
        prepared.push((
            *music,
            PreparedSac::new(Arc::from(bytes), Arc::clone(&resolved.tables))?,
        ));
    }
    source.validate_revision(&revision)?;

    // --- the request stream, in emission order -----------------------------
    let batch_for = |tick: u64, generation: u64| TickAudioRequests {
        tick,
        generation,
        sync_count: 1.0,
        pause: Default::default(),
        requests: requests
            .iter()
            .filter(|entry| entry.tick == tick)
            .cloned()
            .collect(),
        ..TickAudioRequests::empty(tick, generation)
    };
    let mut batches: Vec<TickAudioRequests> = Vec::new();
    if let (Some(at), Some(to)) = (seek_at, seek_to) {
        // The session runs to `at`, seeks to `to`, and goes on from there under
        // a new generation — the only thing that invalidates the work still
        // queued for the old one.
        for tick in 0..at {
            batches.push(batch_for(tick, 1));
        }
        for tick in to..ticks {
            batches.push(batch_for(tick, 2));
        }
    } else {
        for tick in 0..ticks {
            batches.push(batch_for(tick, 1));
        }
    }
    let emissions = batches.len();
    let gate = Arc::new(SeekGate::default());
    let stream = TraceRequestStream {
        batches,
        next: 0,
        started: None,
        released_generation: 1,
        gate: Arc::clone(&gate),
        free_running: wav.is_some(),
    };

    let config = ServiceConfig {
        block_frames: SERVICE_BLOCK_FRAMES,
        dual_voice_lane: voice_source_2.is_some(),
        ..ServiceConfig::default()
    };
    let dual_lane = secondary_voice.is_some();
    let assets = AudioAssets {
        bgm: prepared,
        voices: voice_inputs,
        voices_secondary: voice_inputs_secondary,
        banks,
    };
    let started = Instant::now();
    // The export and live branches both run the identical service and request
    // stream; only the consumer and release pacing differ.
    let (service, device, converter, device_rate, stats) = if let Some(path) = wav.as_ref() {
        let frames = emissions
            .checked_mul(SERVICE_BLOCK_FRAMES)
            .ok_or_else(|| invalid("WAV sample count overflow"))?;
        let output = OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut sink = ServiceWavSink::new(BufWriter::new(output), frames)?;
        if let Some(second) = wav_2.as_ref() {
            let output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(second)?;
            sink = sink.with_secondary(BufWriter::new(output), frames)?;
        }
        (
            AudioPlaybackService::start(config, assets, stream, sink)?,
            json!({"opened": false, "reason": "offline WAV export; no device"}),
            json!({"applied": false, "reason": "native 48 kHz timeline PCM"}),
            48_000,
            None,
        )
    } else {
        // --- the muted device ---------------------------------------------------
        let device_config = SessionConfig {
            timeline_rate: 48_000,
            requested_device_rate: rate,
            queue_frames: 8_192,
            block_frames: SERVICE_BLOCK_FRAMES,
            timestamp_capacity: SERVICE_TIMESTAMP_CAPACITY,
            // --rate names the rate the run is about; settling for another would
            // make the report describe something it did not measure.
            allow_rate_fallback: rate.is_none(),
            mute: true,
            volume: lycoris_audio::recovery::UNITY_VOLUME,
            device_name: None,
            policy: RecoveryPolicy::default(),
        };
        let session = match lycoris_audio::recovery::DeviceSession::open(device_config) {
            Ok(session) => session,
            Err(error) => {
                let value = json!({
                    "tool": "audio-service-run",
                    "requested_rate": rate,
                    "opened": false,
                    "refusal": error.to_string(),
                    "note": "the device refused this rate; nothing was rendered or played"
                });
                println!("audio-service-run refused by the device: {error}");
                write_report(&report, &value)?;
                return Ok(());
            }
        };
        let device = json!({
            "name": session.device_name().unwrap_or("unknown"),
            "requested_rate": rate,
            "sample_rate": session.device_rate(),
            "sample_format": session
                .sample_format()
                .map_or("unknown".to_owned(), |format| format!("{format:?}")),
            "channels": 2
        });
        let ratio = session.ratio();
        let converter = json!({
            "up": ratio.up(),
            "down": ratio.down(),
            "identity": session.converter().is_identity(),
            "taps_per_phase": lycoris_audio::resample::TAPS_PER_PHASE,
            "group_delay_timeline_frames": session.converter().group_delay_frames(),
            "state_bytes": session.converter().state_bytes()
        });
        let device_rate = session.device_rate();
        let stats = session.stats();

        (
            AudioPlaybackService::start(config, assets, stream, session)?,
            device,
            converter,
            device_rate,
            stats,
        )
    };

    // --- run ----------------------------------------------------------------
    let deadline = Duration::from_secs((emissions as u64 / 30).clamp(60, 3_600));
    let clock = service.clock();
    let mut seek_micros = None;
    loop {
        if started.elapsed() > deadline {
            let _ = service.stop();
            return Err(invalid("audio-service-run exceeded its time budget").into());
        }
        // The seek handshake: the stream asks, the service seeks, the stream
        // resumes under the new generation.
        let pending = gate.pending_generation.load(Ordering::Acquire);
        if pending != 0 && gate.done_generation.load(Ordering::Acquire) < pending {
            let target = gate.pending_tick.load(Ordering::Relaxed);
            let seeks_before = service.diagnostics().seeks;
            let at = Instant::now();
            service.seek(target, pending)?;
            while service.diagnostics().seeks == seeks_before {
                if at.elapsed() > Duration::from_secs(120) {
                    let _ = service.stop();
                    return Err(invalid("the audio seek did not complete").into());
                }
                thread::sleep(Duration::from_millis(1));
            }
            let waited = u64::try_from(at.elapsed().as_nanos()).unwrap_or(u64::MAX);
            seek_micros = Some(waited / 1_000);
            gate.waited_nanos.store(waited, Ordering::Release);
            gate.done_generation.store(pending, Ordering::Release);
            continue;
        }
        if matches!(
            service.state(),
            lycoris_audio::playback_service::ServiceState::Stopped
                | lycoris_audio::playback_service::ServiceState::Failed
        ) {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let final_reading = clock.reading();
    let run = service.join()?;
    let wall_micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let timestamps = stats
        .as_ref()
        .map(|stats| timestamp_report(&stats.timestamp_samples(), device_rate));

    let per_tick: Vec<Value> = run
        .ticks
        .iter()
        .map(|record| {
            json!({
                "tick": record.tick,
                "generation": record.generation,
                "start_sample": record.start_sample,
                "frames": record.frames,
                "silent_replay": record.silent_replay,
                "se_rms": record.se_rms,
                "voice_rms": record.voice_rms,
                "bgm_rms": record.bgm_rms,
                "mix_rms": record.mix_rms,
                "mix_peak": record.mix_peak,
                "clipped": record.clipped,
                "bgm_starved_frames": record.bgm_starved_frames,
                "clock": clock_json(&record.clock)
            })
        })
        .collect();
    let seeks: Vec<Value> = run
        .seeks
        .iter()
        .map(|record| {
            json!({
                "target_tick": record.target_tick,
                "from_checkpoint_tick": record.from_tick,
                "replayed_ticks": record.replayed_ticks,
                "replayed_requests": record.replayed_requests,
                "generation_before": record.generation_before,
                "generation_after": record.generation_after,
                "backwards": record.backwards,
                "gap_frames": record.gap_frames,
                "gap_milliseconds": record.gap_frames as f64 / 48.0,
                "reprime": sink_gap_json(&record.gap),
                "micros": record.micros,
                "note": "the gap is the span between what the outgoing device had played and \
                         where the new one was primed; it is reported, never filled with silence"
            })
        })
        .collect();
    let recoveries: Vec<Value> = run
        .recoveries
        .iter()
        .map(|record| {
            json!({
                "cause": record.cause,
                "skipped_ticks": record.skipped_ticks,
                "gap": sink_gap_json(&record.gap)
            })
        })
        .collect();
    let notes: Vec<Value> = run
        .notes
        .iter()
        .take(256)
        .map(|note| json!({"code": note.code, "detail": note.detail}))
        .collect();

    let wav_output = wav
        .as_ref()
        .map(|path| -> io::Result<Value> {
            Ok(json!({
                "path": path.display().to_string(),
                "sha256": wav_file_sha256(path)?,
                "sample_rate": 48_000,
                "channels": 2,
                "bits_per_sample": 16,
                "frames": run.queued_timeline_frames,
                "duration_seconds": run.queued_timeline_frames as f64 / 48_000.0,
                "listening_validation": "pending user listening; no physical A/V evidence",
            }))
        })
        .transpose()?;
    let wav_2_output = wav_2
        .as_ref()
        .map(|path| -> io::Result<Value> {
            Ok(json!({
                "path": path.display().to_string(),
                "sha256": wav_file_sha256(path)?,
                "sample_rate": 48_000,
                "channels": 2,
                "bits_per_sample": 16,
                "frames": run.queued_timeline_frames,
                "duration_seconds": run.queued_timeline_frames as f64 / 48_000.0,
                "lane": "second voice lane; BGM and SE are the same rendered blocks as lane 1",
                "listening_validation": "pending user listening; no physical A/V evidence",
            }))
        })
        .transpose()?;
    let value = json!({
        "tool": "audio-service-run",
        "voice_source_2": voice_source_2.as_ref().map(|path| path.display().to_string()),
        "dual_voice_lane": dual_lane,
        "wav_2": wav_2_output,
        "scope": if wav.is_some() {
            "Offline listening WAV from the shared audio playback service and recorded request stream. No device opened; file cursor and zero device counters are not device timing evidence."
        } else {
            "The audio playback service driven by a recorded request stream at the engine's own rate into a muted device. Nothing audible was played and no physical latency was measured."
        },
        "wav": wav_output,
        "build": format!("{:?}", identity.build),
        "source_revision": lycoris_validation::capture::provenance_sha256(&revision)?,
        "trace": trace.display().to_string(),
        "event": document.get("event").cloned().unwrap_or(Value::Null),
        "script": document.get("script").cloned().unwrap_or(Value::Null),
        "source_stream": if session_records.is_some() {
            "session-run report audio.requests (playback-session.md §14)"
        } else {
            "event-trace commands"
        },
        "session_stream": session_rows,
        "ticks": ticks,
        "emitted_runs": emissions,
        "seek_at": seek_at,
        "seek_to": seek_to,
        "muted": true,
        "mute_point": "after conversion, before the queue",
        "device": device,
        "converter": converter,
        "bounds": {
            "block_frames": run.block_frames,
            "lead_blocks": run.lead_blocks,
            "lead_timeline_frames": run.lead_blocks as u64 * run.block_frames as u64,
            "prime_blocks": run.prime_blocks,
            "prime_timeline_frames": run.prime_blocks as u64 * run.block_frames as u64,
            "note": "the service never renders more than lead_blocks beyond the sample the \
                     device has consumed, and starts the device only once prime_blocks are queued"
        },
        "requests": {
            "audio_commands": commands.len(),
            "scheduled": requests.len(),
            "bank_loads": loads,
            "music": music_rows,
            "reported_not_rendered": reported
        },
        "frames": {
            "queued_timeline_frames": run.queued_timeline_frames,
            "device_output_frames": run.totals.output_frames,
            "device_rendered_frames": run.totals.rendered_frames,
            "device_missing_frames": run.totals.missing_frames,
            "device_discarded_frames": run.totals.discarded_frames,
            "completion_silence_frames": run.totals.completion_silence_frames,
            "callbacks": run.totals.callbacks,
            "errors": run.totals.errors
        },
        "diagnostics": {
            "late_events": {
                "se": run.diagnostics.late_se,
                "bgm": run.diagnostics.late_bgm,
                "voice": run.diagnostics.late_voice
            },
            "starvation": {
                "bgm_frames": run.diagnostics.starvation_frames_bgm,
                "producer_stalls": run.diagnostics.producer_stalls
            },
            "device_underruns": {
                "frames": run.diagnostics.device_underrun_frames,
                "chunks": run.diagnostics.device_underrun_chunks
            },
            "gaps": {
                "device": run.diagnostics.device_gaps,
                "device_frames": run.diagnostics.device_gap_frames,
                "seeks": run.diagnostics.seeks,
                "seek_frames": run.diagnostics.seek_gap_frames
            },
            "blocks_rendered": run.diagnostics.blocks_rendered,
            "blocks_submitted": run.diagnostics.blocks_submitted,
            "blocks_replayed_silently": run.diagnostics.blocks_replayed_silently,
            "backpressure_retries": run.diagnostics.backpressure_retries,
            "stale_batches_refused": run.diagnostics.stale_batches_refused,
            "stale_requests_refused": run.diagnostics.stale_requests_refused,
            "seeks_refused": run.diagnostics.seeks_refused,
            "converter_clipped_samples": run.diagnostics.converter_clipped_samples,
            "mix_clipped_samples": run.diagnostics.mix_clipped_samples,
            "note": "late events, source starvation, device underruns and recovery/seek gaps \
                     are four separate counters and none is derived from another"
        },
        "generations": {
            "final": run.final_generation,
            "seek_handshake_micros": seek_micros
        },
        "seeks": seeks,
        "device_recoveries": recoveries,
        "clock": {
            "final": clock_json(&final_reading),
            "reported": clock_json(&run.final_clock),
            "measures": if wav.is_some() { "file cursor only; no playback clock" } else {
                "the timeline sample the device callback has taken, less the device's own predicted callback-to-playback delay"
            },
            "does_not_measure": "anything downstream of the WASAPI endpoint buffer: the link, \
                                 the sink's buffering, the DAC and the speaker.",
            "uncertainty": "plus or minus one modelled callback period plus one block, \
                        in timeline frames"
        },
        "timestamps": timestamps,
        "final_positions": {
            "tick": run.final_positions.tick,
            "sample": run.final_positions.sample,
            "bgm_music": run.final_positions.bgm_music,
            "bgm_sample": run.final_positions.bgm_sample,
            "bgm_gain": run.final_positions.bgm_gain,
            "bgm_register": run.final_positions.bgm_register,
            "se_sequences": run.final_positions.se_sequences,
            "voice_alias": run.final_positions.voice_alias
        },
        "checkpoint_ticks": run.checkpoint_ticks,
        "notes": notes,
        "wall_micros": wall_micros,
        "per_tick": per_tick
    });
    println!(
        "audio-service-run {} Hz: {} runs, {} blocks, {} timeline frames queued, {} device \
         frames rendered, {} missing, {} generations, {} seeks",
        device_rate,
        emissions,
        run.diagnostics.blocks_submitted,
        run.queued_timeline_frames,
        run.totals.rendered_frames,
        run.totals.missing_frames,
        run.final_generation,
        run.seeks.len()
    );
    write_report(&report, &value)?;
    if run.totals.errors != 0 {
        return Err(invalid("the muted device reported an error").into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/se_commands/tests.rs"]
mod tests;
