//! PS2 ADPCM export and corpus inspection over the shared `lycoris-audio`
//! decoder. Both commands read their source read-only and never overwrite an
//! output file.
use lycoris_audio::{
    adpcm::{self, BLOCK_BYTES, BLOCK_SAMPLES, Mode, Span, Stream},
    bank::{self, Bank, SOUND_KINDS, SoundIndex},
};
use lycoris_core::DiskIndex;
use lycoris_formats::{
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs::{Address, Vfs},
};
use std::{
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    str::FromStr,
};

/// Bytes any single container or body may occupy.
const BODY_LIMIT: u64 = 64 * 1024 * 1024;
/// Failures recorded in a corpus report before it stops listing them.
const MAX_REPORTED_FAILURES: usize = 200;

/// How an out-of-range block header is treated, on the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum HeaderPolicy {
    /// Refuse a reserved shift or an undefined filter.
    Strict,
    /// Decode a reserved shift as shift 9, an undefined filter as zero
    /// coefficients: the documented SPU behaviour.
    Hardware,
    /// Zero the residual for a reserved shift: the legacy tool's behaviour.
    Legacy,
}

impl From<HeaderPolicy> for Mode {
    fn from(policy: HeaderPolicy) -> Self {
        match policy {
            HeaderPolicy::Strict => Mode::Strict,
            HeaderPolicy::Hardware => Mode::Hardware,
            HeaderPolicy::Legacy => Mode::LegacyReference,
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Mono 16-bit RIFF header for a known sample count.
fn wav_header(bytes: u32, rate: u32) -> io::Result<[u8; 44]> {
    let size = bytes
        .checked_add(36)
        .ok_or_else(|| io::Error::other("ADPCM output exceeds RIFF size limit"))?;
    let block_align = 2u16;
    let byte_rate = rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| invalid("sample rate overflows the RIFF byte rate"))?;
    let mut header = [0; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&size.to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&1u16.to_le_bytes());
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&bytes.to_le_bytes());
    Ok(header)
}

fn bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("ADPCM input exceeds allocation limit"));
    }
    Ok(bytes)
}

/// Resolve `--input` as a VFS address when `--game-path` is given, otherwise as
/// a filesystem path. The source is opened read-only either way.
fn resolve_input(input: &str, game_path: Option<&Path>) -> io::Result<Vec<u8>> {
    let Some(game_path) = game_path else {
        return bounded_file(Path::new(input), BODY_LIMIT);
    };
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = Address::from_str(input)?;
    let bytes = Vfs::new(source.as_ref(), BODY_LIMIT as usize).read(&address)?;
    source.validate_revision(&revision)?;
    Ok(bytes)
}

/// Decode one raw ADPCM body, or one sample of a SEQW container, to a new WAV.
pub fn decode(
    input: String,
    output: PathBuf,
    rate: u32,
    policy: HeaderPolicy,
    game_path: Option<PathBuf>,
    sample: usize,
    stored_tail: bool,
) -> io::Result<()> {
    if !(1000..=192_000).contains(&rate) {
        return Err(invalid("sample rate must be 1000..192000 Hz"));
    }
    let bytes = resolve_input(&input, game_path.as_deref())?;
    // A SEQW container is unpacked to the requested body; anything else is
    // taken as a raw block chain, which is what `seqw decode --extract-dir`
    // and the corpus check both hand out.
    let (body, container) = if bytes.starts_with(b"SEQW") {
        let parsed = Bank::parse(&bytes)?;
        let body = parsed.body(sample)?.to_vec();
        (body, Some(parsed.samples().len()))
    } else {
        if sample != 0 {
            return Err(invalid("--sample only applies to a SEQW container"));
        }
        (bytes, None)
    };
    let span = Span::scan(&body);
    let decoded_blocks = if stored_tail {
        span.whole_blocks
    } else {
        span.audible_blocks
    };
    let decoded_bytes = decoded_blocks * BLOCK_BYTES;
    let chain = body
        .get(..decoded_bytes)
        .ok_or_else(|| invalid("ADPCM span outside the body"))?;
    let mut samples = vec![0i16; adpcm::sample_capacity(decoded_bytes)];
    let mut stream = Stream::new(chain, policy.into())?;
    let written = stream.decode_into(&mut samples, decoded_blocks)?;
    samples.truncate(written);

    let data_bytes = u32::try_from(written * 2)
        .map_err(|_| io::Error::other("ADPCM output exceeds RIFF size limit"))?;
    // Never overwrite: this invocation must create its own output.
    let mut writer = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)?,
    );
    let result = (|| -> io::Result<()> {
        writer.write_all(&wav_header(data_bytes, rate)?)?;
        let mut encoded = vec![0u8; written * 2];
        for (sample, target) in samples.iter().zip(encoded.as_chunks_mut::<2>().0) {
            target.copy_from_slice(&sample.to_le_bytes());
        }
        writer.write_all(&encoded)?;
        writer.flush()
    })();
    drop(writer);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&output);
        return Err(error);
    }
    let saturated = samples
        .iter()
        .filter(|value| **value == i16::MAX || **value == i16::MIN)
        .count();
    println!(
        "{}",
        serde_json::json!({
            "input": input,
            "output": output,
            "sample_rate": rate,
            "channels": 1,
            "header_policy": format!("{policy:?}").to_lowercase(),
            "container_samples": container,
            "sample_index": sample,
            "stored_blocks": span.whole_blocks,
            "trailing_bytes": span.trailing_bytes,
            "audible_blocks": span.audible_blocks,
            "stored_tail_blocks": span.stored_tail_blocks,
            "decoded_blocks": decoded_blocks,
            "decoded_samples": written,
            "seconds": written as f64 / f64::from(rate),
            "end_block": span.end_block,
            "end_repeats": span.end_repeats,
            "first_loop_start_block": span.first_loop_start,
            "last_loop_start_block": span.last_loop_start,
            "loop_start_blocks": span.loop_start_count,
            "saturated_samples": saturated
        })
    );
    Ok(())
}

/// Aggregate flag and decode statistics for one group of bodies.
#[derive(Default)]
struct Stats {
    containers: usize,
    container_failures: usize,
    bodies: usize,
    empty_bodies: usize,
    truncated_bodies: usize,
    stored_blocks: usize,
    audible_blocks: usize,
    stored_tail_blocks: usize,
    audible_samples: usize,
    ended: usize,
    unterminated: usize,
    repeating: usize,
    one_shot: usize,
    with_loop_start: usize,
    loop_start_markers: usize,
    first_differs_from_last: usize,
    repeat_without_marker: usize,
    marker_without_repeat: usize,
    tail_markers: usize,
    reserved_shift_blocks: usize,
    undefined_filter_blocks: usize,
    undefined_flag_blocks: usize,
    saturated_samples: usize,
    saturated_bodies: usize,
    decode_failures: usize,
}

impl Stats {
    fn merge(&mut self, other: &Stats) {
        self.containers += other.containers;
        self.container_failures += other.container_failures;
        self.bodies += other.bodies;
        self.empty_bodies += other.empty_bodies;
        self.truncated_bodies += other.truncated_bodies;
        self.stored_blocks += other.stored_blocks;
        self.audible_blocks += other.audible_blocks;
        self.stored_tail_blocks += other.stored_tail_blocks;
        self.audible_samples += other.audible_samples;
        self.ended += other.ended;
        self.unterminated += other.unterminated;
        self.repeating += other.repeating;
        self.one_shot += other.one_shot;
        self.with_loop_start += other.with_loop_start;
        self.loop_start_markers += other.loop_start_markers;
        self.first_differs_from_last += other.first_differs_from_last;
        self.repeat_without_marker += other.repeat_without_marker;
        self.marker_without_repeat += other.marker_without_repeat;
        self.tail_markers += other.tail_markers;
        self.reserved_shift_blocks += other.reserved_shift_blocks;
        self.undefined_filter_blocks += other.undefined_filter_blocks;
        self.undefined_flag_blocks += other.undefined_flag_blocks;
        self.saturated_samples += other.saturated_samples;
        self.saturated_bodies += other.saturated_bodies;
        self.decode_failures += other.decode_failures;
    }
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "containers": self.containers,
            "container_failures": self.container_failures,
            "bodies": self.bodies,
            "empty_bodies": self.empty_bodies,
            "truncated_bodies": self.truncated_bodies,
            "stored_blocks": self.stored_blocks,
            "audible_blocks": self.audible_blocks,
            "stored_tail_blocks": self.stored_tail_blocks,
            "audible_samples": self.audible_samples,
            "bodies_with_end_block": self.ended,
            "bodies_without_end_block": self.unterminated,
            "repeating_ends": self.repeating,
            "one_shot_ends": self.one_shot,
            "bodies_with_loop_start": self.with_loop_start,
            "loop_start_markers": self.loop_start_markers,
            "first_loop_start_differs_from_last": self.first_differs_from_last,
            "repeat_end_without_marker": self.repeat_without_marker,
            "marker_without_repeat_end": self.marker_without_repeat,
            "markers_in_stored_tail": self.tail_markers,
            "reserved_shift_blocks": self.reserved_shift_blocks,
            "undefined_filter_blocks": self.undefined_filter_blocks,
            "undefined_flag_blocks": self.undefined_flag_blocks,
            "saturated_samples": self.saturated_samples,
            "saturated_bodies": self.saturated_bodies,
            "decode_failures": self.decode_failures
        })
    }
}

/// One body: header geometry from the scan, then a strict decode of the
/// audible span. A strict failure is recorded with its context and retried
/// permissively so one bad body cannot end the sweep.
fn measure(
    stats: &mut Stats,
    failures: &mut Vec<serde_json::Value>,
    context: &str,
    body: &[u8],
    buffer: &mut Vec<i16>,
) {
    stats.bodies += 1;
    let span = Span::scan(body);
    if span.whole_blocks == 0 {
        stats.empty_bodies += 1;
        return;
    }
    if span.trailing_bytes != 0 {
        stats.truncated_bodies += 1;
    }
    stats.stored_blocks += span.whole_blocks;
    stats.audible_blocks += span.audible_blocks;
    stats.stored_tail_blocks += span.stored_tail_blocks;
    stats.audible_samples += span.audible_samples();
    stats.reserved_shift_blocks += span.reserved_shift_blocks;
    stats.undefined_filter_blocks += span.undefined_filter_blocks;
    stats.undefined_flag_blocks += span.undefined_flag_blocks;
    stats.tail_markers += span.tail_loop_start_count;
    stats.loop_start_markers += span.loop_start_count;
    if span.end_block.is_some() {
        stats.ended += 1;
        if span.end_repeats {
            stats.repeating += 1;
        } else {
            stats.one_shot += 1;
        }
    } else {
        stats.unterminated += 1;
    }
    if span.first_loop_start.is_some() {
        stats.with_loop_start += 1;
        if span.first_loop_start != span.last_loop_start {
            stats.first_differs_from_last += 1;
        }
        if !span.end_repeats {
            stats.marker_without_repeat += 1;
        }
    } else if span.end_repeats {
        stats.repeat_without_marker += 1;
    }

    let Some(chain) = body.get(..span.audible_bytes()) else {
        stats.decode_failures += 1;
        if failures.len() < MAX_REPORTED_FAILURES {
            failures.push(serde_json::json!({
                "context": context, "error": "audible span outside the body"
            }));
        }
        return;
    };
    if buffer.len() < span.audible_samples() {
        buffer.resize(span.audible_samples(), 0);
    }
    let decode = |mode: Mode, buffer: &mut Vec<i16>| -> io::Result<usize> {
        let mut stream = Stream::new(chain, mode)?;
        stream.decode_into(buffer, span.audible_blocks)
    };
    let written = match decode(Mode::Strict, buffer) {
        Ok(written) => written,
        Err(error) => {
            stats.decode_failures += 1;
            if failures.len() < MAX_REPORTED_FAILURES {
                failures.push(serde_json::json!({
                    "context": context,
                    "error": error.to_string(),
                    "stored_blocks": span.whole_blocks,
                    "audible_blocks": span.audible_blocks,
                    "reserved_shift_blocks": span.reserved_shift_blocks,
                    "undefined_filter_blocks": span.undefined_filter_blocks
                }));
            }
            match decode(Mode::Hardware, buffer) {
                Ok(written) => written,
                Err(_) => return,
            }
        }
    };
    let saturated = buffer[..written]
        .iter()
        .filter(|value| **value == i16::MAX || **value == i16::MIN)
        .count();
    stats.saturated_samples += saturated;
    if saturated != 0 {
        stats.saturated_bodies += 1;
    }
}

use lycoris_formats::seqw::{MapSlot, map_bank};

pub fn corpus_check(
    game_path: PathBuf,
    report: Option<PathBuf>,
    skip_maps: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;
    let mut failures: Vec<serde_json::Value> = Vec::new();
    let mut buffer: Vec<i16> = Vec::new();
    let mut groups: Vec<serde_json::Value> = Vec::new();
    let mut totals = Stats::default();

    fn record(
        name: String,
        disk: Option<u32>,
        stats: &Stats,
        totals: &mut Stats,
        groups: &mut Vec<serde_json::Value>,
    ) {
        totals.merge(stats);
        let mut value = stats.to_json();
        if let Some(object) = value.as_object_mut() {
            object.insert("group".into(), serde_json::Value::String(name));
            object.insert(
                "disk".into(),
                disk.map_or(serde_json::Value::Null, serde_json::Value::from),
            );
        }
        groups.push(value);
    }

    // The resident bank first: it is one file and it validates the walk.
    {
        let mut stats = Stats::default();
        let disk = DiskIndex(bank::KEEP_SE_DISK);
        let size = source.size(disk)?;
        let data = source.read_range(disk, 0, size)?;
        stats.containers += 1;
        match Bank::parse(&data) {
            Ok(parsed) => {
                for (index, body) in parsed.playable_bodies() {
                    measure(
                        &mut stats,
                        &mut failures,
                        &format!("keep-se disk {} sample {index}", bank::KEEP_SE_DISK),
                        body,
                        &mut buffer,
                    );
                }
            }
            Err(error) => {
                stats.container_failures += 1;
                failures.push(serde_json::json!({
                    "context": format!("keep-se disk {}", bank::KEEP_SE_DISK),
                    "error": error.to_string()
                }));
            }
        }
        record(
            "keep_se_bank".into(),
            Some(bank::KEEP_SE_DISK),
            &stats,
            &mut totals,
            &mut groups,
        );
    }

    let index = SoundIndex::load(source.as_ref(), 8 * 1024 * 1024)?;
    for kind in &SOUND_KINDS {
        let mut stats = Stats::default();
        let table = index.table(kind)?;
        let disk_bytes = source.size(table.disk())?;
        for slot in 0..table.len() {
            stats.containers += 1;
            let context = || -> String {
                let alias = table.alias(slot).unwrap_or_default();
                format!("kind {} slot {slot} alias {alias}", kind.kind)
            };
            let container = (|| -> io::Result<Option<Vec<u8>>> {
                let Some(range) = table.span(slot, disk_bytes)? else {
                    return Ok(None);
                };
                let length = range.end - range.start;
                if length == 0 {
                    return Ok(None);
                }
                if length > BODY_LIMIT {
                    return Err(invalid("sound entry exceeds byte budget"));
                }
                Ok(Some(source.read_range(
                    table.disk(),
                    range.start,
                    length,
                )?))
            })();
            let bytes = match container {
                Ok(Some(bytes)) => bytes,
                Ok(None) => continue,
                Err(error) => {
                    stats.container_failures += 1;
                    if failures.len() < MAX_REPORTED_FAILURES {
                        failures.push(serde_json::json!({
                            "context": context(), "error": error.to_string()
                        }));
                    }
                    continue;
                }
            };
            match Bank::parse(&bytes) {
                Ok(parsed) => {
                    for (sample, body) in parsed.playable_bodies() {
                        measure(
                            &mut stats,
                            &mut failures,
                            &format!("{} sample {sample}", context()),
                            body,
                            &mut buffer,
                        );
                    }
                }
                Err(error) => {
                    stats.container_failures += 1;
                    if failures.len() < MAX_REPORTED_FAILURES {
                        failures.push(serde_json::json!({
                            "context": context(), "error": error.to_string()
                        }));
                    }
                }
            }
            if slot % 200 == 0 {
                eprintln!("kind {} slot {slot}/{}", kind.kind, table.len());
            }
        }
        record(
            format!("kind_{}_{}", kind.kind, kind.name),
            Some(kind.disk),
            &stats,
            &mut totals,
            &mut groups,
        );
    }

    if !skip_maps {
        let mut stats = Stats::default();
        let mut maps_with_bank = 0usize;
        let mut slots_not_a_bank = 0usize;
        for map in 0..bank::MAP_ID_LIMIT {
            if map % 100 == 0 {
                eprintln!("map {map}/{}", bank::MAP_ID_LIMIT);
            }
            let bytes = match map_bank(source.as_ref(), map, BODY_LIMIT as usize) {
                Ok(MapSlot::Bank(bytes)) => bytes,
                Ok(MapSlot::Absent) => continue,
                Ok(MapSlot::NotABank) => {
                    slots_not_a_bank += 1;
                    continue;
                }
                Err(error) => {
                    stats.container_failures += 1;
                    if failures.len() < MAX_REPORTED_FAILURES {
                        failures.push(serde_json::json!({
                            "context": format!("map {map} seqw slot"),
                            "error": error.to_string()
                        }));
                    }
                    continue;
                }
            };
            stats.containers += 1;
            maps_with_bank += 1;
            match Bank::parse(&bytes) {
                Ok(parsed) => {
                    for (sample, body) in parsed.playable_bodies() {
                        measure(
                            &mut stats,
                            &mut failures,
                            &format!("map {map} sample {sample}"),
                            body,
                            &mut buffer,
                        );
                    }
                }
                Err(error) => {
                    stats.container_failures += 1;
                    if failures.len() < MAX_REPORTED_FAILURES {
                        failures.push(serde_json::json!({
                            "context": format!("map {map} seqw"),
                            "error": error.to_string()
                        }));
                    }
                }
            }
        }
        let mut value = stats.to_json();
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "maps_with_a_bank".into(),
                serde_json::Value::from(maps_with_bank),
            );
            object.insert(
                "map_slots_that_are_not_a_bank".into(),
                serde_json::Value::from(slots_not_a_bank),
            );
        }
        totals.merge(&stats);
        if let Some(object) = value.as_object_mut() {
            object.insert("group".into(), "map_se_banks".into());
            object.insert("disk".into(), serde_json::Value::Null);
        }
        groups.push(value);
    }

    source.validate_revision(&revision)?;
    let truncated = failures.len() >= MAX_REPORTED_FAILURES;
    let document = serde_json::json!({
        "tool": "lycoris adpcm-corpus-check",
        "source": game_path,
        "build": identity,
        "maps_scanned": !skip_maps,
        "decoder": {
            "primary_policy": "strict",
            "fallback_policy": "hardware",
            "block_bytes": BLOCK_BYTES,
            "block_samples": BLOCK_SAMPLES
        },
        "groups": groups,
        "totals": totals.to_json(),
        "failures": failures,
        "failures_truncated": truncated
    });
    let text = serde_json::to_string_pretty(&document)?;
    if let Some(path) = report {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, text.as_bytes())?;
        println!(
            "{}",
            serde_json::json!({"report": path, "totals": totals.to_json()})
        );
    } else {
        println!("{text}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/adpcm_commands/tests.rs"]
mod tests;
