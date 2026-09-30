//! SEQW container inspection and a corpus sweep over every bank a source holds.
//! Both read their source read-only; `seqw-inspect` never overwrites its output.
use lycoris_audio::adpcm::Span;
use lycoris_core::DiskIndex;
use lycoris_formats::{
    build,
    seqw::{
        self, Articulation, CommandKind, MapSlot, SOUND_KINDS, Sequencer, Seqw, SoundIndex, Track,
    },
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs::{Address, Vfs},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, Write},
    path::PathBuf,
    str::FromStr,
};

/// Bytes any single container may occupy.
const CONTAINER_LIMIT: u64 = 64 * 1024 * 1024;
/// Failures recorded in a corpus report before it stops listing them.
const MAX_REPORTED_FAILURES: usize = 200;
/// Distinct values kept for one unknown-field census before it is marked full.
const MAX_DISTINCT: usize = 64;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// A bounded distinct-value census. Counts everything, keeps at most
/// [`MAX_DISTINCT`] values, and says so when it stopped keeping them.
#[derive(Default)]
struct Census {
    seen: BTreeMap<i128, u64>,
    total: u64,
    overflowed: bool,
}

impl Census {
    fn add(&mut self, value: impl Into<i128>) {
        self.total += 1;
        let value = value.into();
        if let Some(count) = self.seen.get_mut(&value) {
            *count += 1;
        } else if self.seen.len() < MAX_DISTINCT {
            self.seen.insert(value, 1);
        } else {
            self.overflowed = true;
        }
    }
    fn merge(&mut self, other: &Census) {
        self.total += other.total;
        self.overflowed |= other.overflowed;
        for (value, count) in &other.seen {
            if let Some(existing) = self.seen.get_mut(value) {
                *existing += count;
            } else if self.seen.len() < MAX_DISTINCT {
                self.seen.insert(*value, *count);
            } else {
                self.overflowed = true;
            }
        }
    }
    fn to_json(&self) -> Value {
        let values: Vec<Value> = self
            .seen
            .iter()
            .map(|(value, count)| json!({"value": format!("{value:#x}"), "count": count}))
            .collect();
        json!({
            "samples": self.total,
            "distinct_kept": values.len(),
            "more_than_kept": self.overflowed,
            "values": values
        })
    }
}

/// Everything one sweep counts. Every field is additive so groups merge.
#[derive(Default)]
struct Stats {
    containers: usize,
    container_failures: usize,
    // container shape
    sections_cover_the_file: usize,
    sections_do_not_cover: usize,
    record_table_end_matches_adpcm_offset: usize,
    record_table_end_differs: usize,
    records_past_record_table_end: usize,
    declared_instruments: usize,
    walked_instruments: usize,
    walk_short_of_declaration: usize,
    header_wave_size_matches_wav: usize,
    header_wave_size_differs: usize,
    // instruments and zones
    zones: usize,
    zone_walk_failures: usize,
    instruments_without_a_zone: usize,
    zones_with_default_articulation: usize,
    zones_outside_their_record_body: usize,
    zone_sample_outside_the_area: usize,
    duplicate_programs: usize,
    single_zone_instruments: usize,
    zones_flagged_04: usize,
    flag_04_agrees_with_body_marker: usize,
    flag_04_disagrees_with_body_marker: usize,
    // sequences
    banks_indexed: usize,
    banks_linked: usize,
    bank_failures: usize,
    sequence_ids: usize,
    sequence_records: usize,
    sequence_record_failures: usize,
    tracks: usize,
    track_failures: usize,
    tracks_ended: usize,
    tracks_truncated: usize,
    commands: usize,
    gated_notes: usize,
    gate_zero_notes: usize,
    note_on: usize,
    note_off: usize,
    controls: usize,
    program_changes: usize,
    pitch_bends: usize,
    pitch_offsets: usize,
    channel_pressure: usize,
    aftertouch: usize,
    system: usize,
    sequencer_retime: usize,
    sequencer_humanise: usize,
    sequencer_loop_start: usize,
    sequencer_loop_end: usize,
    sequencer_counter: usize,
    sequencer_end: usize,
    adsr_controller_writes: usize,
    program_select_resets: usize,
    // ADPCM loop boundaries, at the instrument-body level
    bodies_scanned: usize,
    bodies_with_marker: usize,
    first_marker_differs_from_last: usize,
    repeat_end_without_marker: usize,
    marker_without_repeat_end: usize,
    // censuses
    header_unknown_10: Census,
    header_unknown_1c: Census,
    header_sequence_id: Census,
    wav_unknown_1c: Census,
    wav_entry_count_high: Census,
    zone_unknown_05: Census,
    zone_flags: Census,
    articulation_unknown_high: Census,
    articulation_pairs: Census,
    record_type: Census,
    record_priority: Census,
    record_tempo: Census,
    record_gate_mode: Census,
    record_track_count: Census,
}

impl Stats {
    fn merge(&mut self, other: &Stats) {
        macro_rules! sum {
            ($($field:ident),* $(,)?) => { $( self.$field += other.$field; )* };
        }
        sum!(
            containers,
            container_failures,
            sections_cover_the_file,
            sections_do_not_cover,
            record_table_end_matches_adpcm_offset,
            record_table_end_differs,
            records_past_record_table_end,
            declared_instruments,
            walked_instruments,
            walk_short_of_declaration,
            header_wave_size_matches_wav,
            header_wave_size_differs,
            zones,
            zone_walk_failures,
            instruments_without_a_zone,
            zones_with_default_articulation,
            zones_outside_their_record_body,
            zone_sample_outside_the_area,
            duplicate_programs,
            single_zone_instruments,
            zones_flagged_04,
            flag_04_agrees_with_body_marker,
            flag_04_disagrees_with_body_marker,
            banks_indexed,
            banks_linked,
            bank_failures,
            sequence_ids,
            sequence_records,
            sequence_record_failures,
            tracks,
            track_failures,
            tracks_ended,
            tracks_truncated,
            commands,
            gated_notes,
            gate_zero_notes,
            note_on,
            note_off,
            controls,
            program_changes,
            pitch_bends,
            pitch_offsets,
            channel_pressure,
            aftertouch,
            system,
            sequencer_retime,
            sequencer_humanise,
            sequencer_loop_start,
            sequencer_loop_end,
            sequencer_counter,
            sequencer_end,
            adsr_controller_writes,
            program_select_resets,
            bodies_scanned,
            bodies_with_marker,
            first_marker_differs_from_last,
            repeat_end_without_marker,
            marker_without_repeat_end,
        );
        macro_rules! census {
            ($($field:ident),* $(,)?) => { $( self.$field.merge(&other.$field); )* };
        }
        census!(
            header_unknown_10,
            header_unknown_1c,
            header_sequence_id,
            wav_unknown_1c,
            wav_entry_count_high,
            zone_unknown_05,
            zone_flags,
            articulation_unknown_high,
            articulation_pairs,
            record_type,
            record_priority,
            record_tempo,
            record_gate_mode,
            record_track_count,
        );
    }

    fn to_json(&self) -> Value {
        json!({
            "containers": self.containers,
            "container_failures": self.container_failures,
            "layout": {
                "sections_cover_the_file": self.sections_cover_the_file,
                "sections_do_not_cover": self.sections_do_not_cover,
                "record_table_end_matches_adpcm_offset":
                    self.record_table_end_matches_adpcm_offset,
                "record_table_end_differs": self.record_table_end_differs,
                "records_past_record_table_end": self.records_past_record_table_end,
                "header_wave_size_matches_wav": self.header_wave_size_matches_wav,
                "header_wave_size_differs": self.header_wave_size_differs
            },
            "instruments": {
                "declared": self.declared_instruments,
                "walked": self.walked_instruments,
                "walk_short_of_declaration": self.walk_short_of_declaration,
                "duplicate_programs": self.duplicate_programs,
                "zones": self.zones,
                "zone_walk_failures": self.zone_walk_failures,
                "instruments_without_a_zone": self.instruments_without_a_zone,
                "zones_with_default_articulation": self.zones_with_default_articulation,
                "zones_outside_their_record_body": self.zones_outside_their_record_body,
                "zone_sample_outside_the_area": self.zone_sample_outside_the_area,
                "single_zone_instruments": self.single_zone_instruments,
                "zones_with_flag_bit_2": self.zones_flagged_04,
                "flag_bit_2_agrees_with_a_body_marker": self.flag_04_agrees_with_body_marker,
                "flag_bit_2_disagrees_with_a_body_marker": self.flag_04_disagrees_with_body_marker
            },
            "sequences": {
                "banks_indexed": self.banks_indexed,
                "banks_linked": self.banks_linked,
                "bank_failures": self.bank_failures,
                "declared_ids": self.sequence_ids,
                "records": self.sequence_records,
                "record_failures": self.sequence_record_failures,
                "tracks": self.tracks,
                "track_failures": self.track_failures,
                "tracks_with_an_end_of_track": self.tracks_ended,
                "tracks_truncated": self.tracks_truncated,
                "commands": self.commands,
                "gated_notes": self.gated_notes,
                "gate_zero_notes": self.gate_zero_notes,
                "note_on": self.note_on,
                "note_off": self.note_off,
                "controls": self.controls,
                "program_changes": self.program_changes,
                "pitch_bends": self.pitch_bends,
                "pitch_offsets": self.pitch_offsets,
                "channel_pressure": self.channel_pressure,
                "aftertouch": self.aftertouch,
                "system": self.system,
                "sequencer": {
                    "retime": self.sequencer_retime,
                    "gate_humanise": self.sequencer_humanise,
                    "loop_start": self.sequencer_loop_start,
                    "loop_end": self.sequencer_loop_end,
                    "counter": self.sequencer_counter,
                    "end_of_track": self.sequencer_end
                },
                "adsr_controller_writes": self.adsr_controller_writes,
                "program_select_mask_resets": self.program_select_resets
            },
            "loop_boundaries": {
                "bodies_scanned": self.bodies_scanned,
                "bodies_with_a_marker": self.bodies_with_marker,
                "first_marker_differs_from_last": self.first_marker_differs_from_last,
                "repeat_end_without_marker": self.repeat_end_without_marker,
                "marker_without_repeat_end": self.marker_without_repeat_end
            },
            "unknown_fields": {
                "header_unknown_10": self.header_unknown_10.to_json(),
                "header_unknown_1c": self.header_unknown_1c.to_json(),
                "header_sequence_id": self.header_sequence_id.to_json(),
                "wav_unknown_1c": self.wav_unknown_1c.to_json(),
                "wav_entry_count_high": self.wav_entry_count_high.to_json(),
                "zone_unknown_05_07": self.zone_unknown_05.to_json(),
                "zone_flags": self.zone_flags.to_json(),
                "articulation_level_word_high": self.articulation_unknown_high.to_json(),
                "articulation_adsr_pairs": self.articulation_pairs.to_json(),
                "sequence_record_type": self.record_type.to_json(),
                "sequence_record_priority": self.record_priority.to_json(),
                "sequence_record_tempo": self.record_tempo.to_json(),
                "sequence_record_gate_mode": self.record_gate_mode.to_json(),
                "sequence_record_track_count": self.record_track_count.to_json()
            }
        })
    }
}

fn note_failure(failures: &mut Vec<Value>, context: &str, error: &io::Error) {
    if failures.len() < MAX_REPORTED_FAILURES {
        failures.push(json!({"context": context, "error": error.to_string()}));
    }
}

/// Walk one container completely and fold it into `stats`. A failure inside one
/// zone chain, sequence record or track is recorded and the sweep continues.
fn measure(stats: &mut Stats, failures: &mut Vec<Value>, context: &str, bank: &Seqw<'_>) {
    let header = bank.header();
    let wav = bank.wav();
    stats.header_unknown_10.add(header.unknown_10);
    stats.header_unknown_1c.add(header.unknown_1c);
    stats.header_sequence_id.add(header.sequence_id);
    stats.wav_unknown_1c.add(wav.unknown_1c);
    stats
        .wav_entry_count_high
        .add(u64::try_from(wav.entry_count_high()).unwrap_or_default());
    if bank.sections().covers(bank.data().len()) {
        stats.sections_cover_the_file += 1;
    } else {
        stats.sections_do_not_cover += 1;
    }
    if bank.record_table_end() == Some(bank.adpcm_offset()) {
        stats.record_table_end_matches_adpcm_offset += 1;
    } else {
        stats.record_table_end_differs += 1;
    }
    if header.wave_data_size == wav.data_size_2 {
        stats.header_wave_size_matches_wav += 1;
    } else {
        stats.header_wave_size_differs += 1;
    }
    stats.declared_instruments += bank.declared_instruments();
    stats.walked_instruments += bank.instruments().len();
    if bank.instruments().len() < bank.declared_instruments() {
        stats.walk_short_of_declaration += 1;
    }

    let table_end = bank.record_table_end();
    let mut programs: BTreeMap<u16, usize> = BTreeMap::new();
    for record in bank.instruments() {
        *programs.entry(record.program).or_default() += 1;
        if table_end
            .is_some_and(|end| record.record_offset.saturating_add(record.record_bytes) > end)
        {
            stats.records_past_record_table_end += 1;
        }
        // The loop-boundary census, on the same bodies the ADPCM sweep uses.
        let mut body_marker = None;
        if let Ok(body) = bank.body(record.index) {
            let span = Span::scan(body);
            if span.whole_blocks != 0 {
                stats.bodies_scanned += 1;
                body_marker = Some(span.first_loop_start.is_some());
                if span.first_loop_start.is_some() {
                    stats.bodies_with_marker += 1;
                    if span.first_loop_start != span.last_loop_start {
                        stats.first_marker_differs_from_last += 1;
                    }
                    if !span.end_repeats {
                        stats.marker_without_repeat_end += 1;
                    }
                } else if span.end_repeats {
                    stats.repeat_end_without_marker += 1;
                }
            }
        }
        match bank.zones(record.index) {
            Ok(zones) => {
                if zones.is_empty() {
                    stats.instruments_without_a_zone += 1;
                }
                // A one-zone instrument's zone addresses exactly the body the
                // loop scan above measured, so bit 2 can be tested against it.
                if let (1, Some(marker)) = (zones.len(), body_marker) {
                    stats.single_zone_instruments += 1;
                    let flagged = zones.iter().any(|zone| zone.flags & 0x04 != 0);
                    if flagged == marker {
                        stats.flag_04_agrees_with_body_marker += 1;
                    } else {
                        stats.flag_04_disagrees_with_body_marker += 1;
                    }
                }
                stats.zones += zones.len();
                for zone in &zones {
                    stats.zone_flags.add(zone.flags);
                    if zone.flags & 0x04 != 0 {
                        stats.zones_flagged_04 += 1;
                    }
                    stats.zone_unknown_05.add(i128::from(u32::from_le_bytes([
                        zone.unknown_05[0],
                        zone.unknown_05[1],
                        zone.unknown_05[2],
                        0,
                    ])));
                    let articulation = zone.articulation;
                    if articulation.offset.is_none() {
                        stats.zones_with_default_articulation += 1;
                    }
                    stats
                        .articulation_unknown_high
                        .add(articulation.unknown_level_high);
                    stats.articulation_pairs.add(
                        (i128::from(articulation.adsr1) << 16) | i128::from(articulation.adsr2),
                    );
                    match zone.sample_offset {
                        None => stats.zone_sample_outside_the_area += 1,
                        Some(offset) => {
                            let start = record.offset;
                            if offset < start || offset >= start.saturating_add(record.bytes) {
                                stats.zones_outside_their_record_body += 1;
                            }
                        }
                    }
                }
            }
            Err(error) => {
                stats.zone_walk_failures += 1;
                note_failure(
                    failures,
                    &format!("{context} instrument {}", record.index),
                    &error,
                );
            }
        }
    }
    stats.duplicate_programs += programs.values().filter(|count| **count > 1).count();

    let sequence_bank = match bank.sequence_bank() {
        Ok(value) => value,
        Err(error) => {
            stats.bank_failures += 1;
            note_failure(failures, &format!("{context} sequence bank"), &error);
            return;
        }
    };
    if sequence_bank.indexed {
        stats.banks_indexed += 1;
    } else {
        stats.banks_linked += 1;
    }
    stats.sequence_ids += sequence_bank.id_count;
    for id in 0..sequence_bank.id_count {
        let record = match bank.sequence_record(id) {
            Ok(record) => record,
            Err(error) => {
                stats.sequence_record_failures += 1;
                note_failure(failures, &format!("{context} sequence {id}"), &error);
                continue;
            }
        };
        stats.sequence_records += 1;
        stats.record_type.add(record.field_06);
        stats.record_priority.add(record.field_08);
        stats.record_tempo.add(record.tempo);
        stats.record_gate_mode.add(record.gate_mode);
        stats.record_track_count.add(record.track_count);
        for index in 0..record.track_offsets.len() {
            match bank.track(&record, index) {
                Ok(track) => fold_track(stats, &track),
                Err(error) => {
                    stats.track_failures += 1;
                    note_failure(
                        failures,
                        &format!("{context} sequence {id} track {index}"),
                        &error,
                    );
                }
            }
        }
    }
}

fn fold_track(stats: &mut Stats, track: &Track) {
    stats.tracks += 1;
    if track.ended {
        stats.tracks_ended += 1;
    }
    if track.truncated {
        stats.tracks_truncated += 1;
    }
    stats.commands += track.commands.len();
    for command in &track.commands {
        match command.kind {
            CommandKind::GatedNote { gate, .. } => {
                stats.gated_notes += 1;
                if gate == 0 {
                    stats.gate_zero_notes += 1;
                }
            }
            CommandKind::NoteOn { .. } => stats.note_on += 1,
            CommandKind::NoteOff { .. } => stats.note_off += 1,
            CommandKind::Aftertouch { .. } => stats.aftertouch += 1,
            CommandKind::Control {
                controller,
                sequencer,
                ..
            } => {
                stats.controls += 1;
                if (0x18..=0x1f).contains(&controller) {
                    stats.adsr_controller_writes += 1;
                }
                match sequencer {
                    Some(Sequencer::Retime) => stats.sequencer_retime += 1,
                    Some(Sequencer::GateHumanise) => stats.sequencer_humanise += 1,
                    Some(Sequencer::LoopStart) => stats.sequencer_loop_start += 1,
                    Some(Sequencer::LoopEnd) => stats.sequencer_loop_end += 1,
                    Some(Sequencer::Counter) => stats.sequencer_counter += 1,
                    Some(Sequencer::EndOfTrack) => stats.sequencer_end += 1,
                    None => {}
                }
            }
            CommandKind::ProgramChange { .. } => {
                stats.program_changes += 1;
                stats.program_select_resets += 1;
            }
            CommandKind::ChannelPressure { .. } => stats.channel_pressure += 1,
            CommandKind::PitchBend { .. } => stats.pitch_bends += 1,
            CommandKind::PitchOffset { .. } => stats.pitch_offsets += 1,
            CommandKind::System { .. } => stats.system += 1,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn articulation_json(articulation: &Articulation) -> Value {
    json!({
        "offset": articulation.offset,
        "module_default": articulation.offset.is_none(),
        "adsr1": articulation.adsr1,
        "adsr2": articulation.adsr2,
        "level_word": articulation.level_word,
        "level": articulation.level,
        "pan": articulation.pan,
        "unknown_level_high": articulation.unknown_level_high,
        "portamento_time": articulation.portamento_time,
        "level_modulation_link": articulation.level_modulation_link,
        "pan_modulation_link": articulation.pan_modulation_link,
        "adsr": articulation.adsr
    })
}

/// Read one SEQW through a read-only VFS address and write its full model as
/// JSON. Refuses to overwrite an existing output.
pub fn inspect(game_path: PathBuf, path: String, output: PathBuf) -> io::Result<()> {
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = Address::from_str(&path)?;
    let bytes = Vfs::new(source.as_ref(), CONTAINER_LIMIT as usize).read(&address)?;
    source.validate_revision(&revision)?;
    let bank = Seqw::parse(&bytes)?;

    let mut instruments = Vec::new();
    for record in bank.instruments() {
        let zones = bank.zones(record.index);
        let zone_json = match &zones {
            Ok(zones) => zones
                .iter()
                .map(|zone| {
                    json!({
                        "index": zone.index,
                        "offset": zone.offset,
                        "next_link": zone.next_link,
                        "articulation_link": zone.articulation_link,
                        "flags": zone.flags,
                        "alternate": zone.alternate(),
                        "zone_portamento": zone.zone_portamento(),
                        "velocity_curve": zone.velocity_curve(),
                        "unknown_05_07": hex(&zone.unknown_05),
                        "note_low": zone.note_low,
                        "note_high": zone.note_high,
                        "velocity_low": zone.velocity_low,
                        "velocity_high": zone.velocity_high,
                        "volume_left": zone.volume_left,
                        "volume_right": zone.volume_right,
                        "coarse": zone.coarse,
                        "fine": zone.fine,
                        "sample": zone.sample,
                        "sample_offset": zone.sample_offset,
                        "articulation": articulation_json(&zone.articulation)
                    })
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        instruments.push(json!({
            "index": record.index,
            "record_offset": record.record_offset,
            "record_bytes": record.record_bytes,
            "program": record.program,
            "adpcm_relative": record.adpcm_relative,
            "adpcm_offset": record.offset,
            "adpcm_bytes": record.bytes,
            "record_hex": bank
                .bytes(record.record_offset, record.record_bytes)
                .map(hex)
                .unwrap_or_default(),
            "zone_error": zones.as_ref().err().map(ToString::to_string),
            "zones": zone_json
        }));
    }

    let sequence_bank = bank.sequence_bank();
    let mut sequences = Vec::new();
    if let Ok(sequence_bank) = &sequence_bank {
        for id in 0..sequence_bank.id_count {
            match bank.sequence_record(id) {
                Ok(record) => {
                    let tracks: Vec<Value> = (0..record.track_offsets.len())
                        .map(|index| match bank.track(&record, index) {
                            Ok(track) => json!({
                                "index": track.index,
                                "offset": track.offset,
                                "decoded_end": track.decoded_end,
                                "span_end": track.span_end,
                                "ended": track.ended,
                                "truncated": track.truncated,
                                "raw_hex": bank
                                    .bytes(track.offset, track.span_end.saturating_sub(track.offset))
                                    .map(hex)
                                    .unwrap_or_default(),
                                "commands": track.commands.iter().map(|command| json!({
                                    "offset": command.offset,
                                    "size": command.size,
                                    "status": command.status,
                                    "delay": command.delay,
                                    "kind": command.kind,
                                    "raw_hex": bank
                                        .bytes(command.offset, command.size)
                                        .map(hex)
                                        .unwrap_or_default()
                                })).collect::<Vec<_>>()
                            }),
                            Err(error) => json!({"index": index, "error": error.to_string()}),
                        })
                        .collect();
                    sequences.push(json!({
                        "id": record.id,
                        "offset": record.offset,
                        "size": record.size,
                        "field_04": record.field_04,
                        "field_06": record.field_06,
                        "field_08": record.field_08,
                        "track_count": record.track_count,
                        "tempo": record.tempo,
                        "gate_mode": record.gate_mode,
                        "gate_is_delta": record.gate_is_delta(),
                        "track_offsets": record.track_offsets,
                        "end": record.end,
                        "tracks": tracks
                    }));
                }
                Err(error) => sequences.push(json!({"id": id, "error": error.to_string()})),
            }
        }
    }

    let sections = bank.sections();
    let document = json!({
        "tool": "lycoris seqw-inspect",
        "format": "SEQW",
        "source": game_path,
        "path": path,
        "file_size": bytes.len(),
        "header": bank.header(),
        "wav": {
            "offset": bank.wav().offset,
            "block_size": bank.wav().block_size,
            "header_size": bank.wav().header_size,
            "record_table_size": bank.wav().record_table_size,
            "data_size_1": bank.wav().data_size_1,
            "data_size_2": bank.wav().data_size_2,
            "entry_counts": bank.wav().entry_counts,
            "entry_count_low": bank.wav().entry_count_low(),
            "entry_count_high": bank.wav().entry_count_high(),
            "unknown_1c": bank.wav().unknown_1c,
            "adpcm_offset": bank.adpcm_offset(),
            "record_table_end": bank.record_table_end()
        },
        "sections": sections,
        "sections_cover_the_file": sections.covers(bytes.len()),
        "sequence_bank": sequence_bank.as_ref().ok(),
        "sequence_bank_error": sequence_bank.as_ref().err().map(ToString::to_string),
        "sequences": sequences,
        "instruments": instruments
    });

    // Never overwrite: this invocation must create its own output.
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)?;
    let text = serde_json::to_string_pretty(&document).map_err(io::Error::other)?;
    let result = writer
        .write_all(text.as_bytes())
        .and_then(|()| writer.flush());
    drop(writer);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&output);
        return Err(error);
    }
    println!(
        "{}",
        json!({
            "output": output,
            "file_size": bytes.len(),
            "instruments": bank.instruments().len(),
            "sequence_ids": sequence_bank.as_ref().ok().map(|bank| bank.id_count)
        })
    );
    Ok(())
}

pub fn corpus_check(
    game_path: PathBuf,
    report: Option<PathBuf>,
    skip_maps: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = build::identify(source.as_ref())?;
    let mut failures: Vec<Value> = Vec::new();
    let mut groups: Vec<Value> = Vec::new();
    let mut totals = Stats::default();

    fn record(
        name: &str,
        disk: Option<u32>,
        stats: &Stats,
        totals: &mut Stats,
        groups: &mut Vec<Value>,
    ) {
        totals.merge(stats);
        let mut value = stats.to_json();
        if let Some(object) = value.as_object_mut() {
            object.insert("group".into(), Value::String(name.to_owned()));
            object.insert("disk".into(), disk.map_or(Value::Null, Value::from));
        }
        groups.push(value);
    }

    fn walk(stats: &mut Stats, failures: &mut Vec<Value>, context: &str, bytes: &[u8]) {
        stats.containers += 1;
        match Seqw::parse(bytes) {
            Ok(bank) => measure(stats, failures, context, &bank),
            Err(error) => {
                stats.container_failures += 1;
                note_failure(failures, context, &error);
            }
        }
    }

    {
        let mut stats = Stats::default();
        let disk = DiskIndex(seqw::KEEP_SE_DISK);
        let size = source.size(disk)?;
        let data = source.read_range(disk, 0, size)?;
        walk(&mut stats, &mut failures, "keep-se bank", &data);
        record(
            "keep_se_bank",
            Some(seqw::KEEP_SE_DISK),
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
            let alias = table.alias(slot).unwrap_or_default();
            let context = format!("kind {} slot {slot} alias {alias}", kind.kind);
            let container = (|| -> io::Result<Option<Vec<u8>>> {
                let Some(range) = table.span(slot, disk_bytes)? else {
                    return Ok(None);
                };
                let length = range.end - range.start;
                if length == 0 {
                    return Ok(None);
                }
                if length > CONTAINER_LIMIT {
                    return Err(invalid("sound entry exceeds byte budget"));
                }
                Ok(Some(source.read_range(
                    table.disk(),
                    range.start,
                    length,
                )?))
            })();
            match container {
                Ok(Some(bytes)) => walk(&mut stats, &mut failures, &context, &bytes),
                Ok(None) => continue,
                Err(error) => {
                    stats.containers += 1;
                    stats.container_failures += 1;
                    note_failure(&mut failures, &context, &error);
                }
            }
            if slot % 500 == 0 {
                eprintln!("kind {} slot {slot}/{}", kind.kind, table.len());
            }
        }
        record(
            &format!("kind_{}_{}", kind.kind, kind.name),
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
        for map in 0..seqw::MAP_ID_LIMIT {
            if map % 200 == 0 {
                eprintln!("map {map}/{}", seqw::MAP_ID_LIMIT);
            }
            match seqw::map_bank(source.as_ref(), map, CONTAINER_LIMIT as usize) {
                Ok(MapSlot::Bank(bytes)) => {
                    maps_with_bank += 1;
                    walk(&mut stats, &mut failures, &format!("map {map}"), &bytes);
                }
                Ok(MapSlot::Absent) => continue,
                Ok(MapSlot::NotABank) => slots_not_a_bank += 1,
                Err(error) => {
                    stats.containers += 1;
                    stats.container_failures += 1;
                    note_failure(&mut failures, &format!("map {map} seqw slot"), &error);
                }
            }
        }
        let mut value = stats.to_json();
        totals.merge(&stats);
        if let Some(object) = value.as_object_mut() {
            object.insert("group".into(), "map_se_banks".into());
            object.insert("disk".into(), Value::Null);
            object.insert("maps_with_a_bank".into(), Value::from(maps_with_bank));
            object.insert(
                "map_slots_that_are_not_a_bank".into(),
                Value::from(slots_not_a_bank),
            );
        }
        groups.push(value);
    }

    source.validate_revision(&revision)?;
    let document = json!({
        "tool": "lycoris seqw-corpus-check",
        "source": game_path,
        "build": identity,
        "maps_scanned": !skip_maps,
        "reader": {
            "sequence_bank_offset": seqw::SEQUENCE_BANK_OFFSET,
            "instrument_table_offset": seqw::INSTRUMENT_TABLE_OFFSET,
            "zone_bytes": seqw::ZONE_BYTES,
            "default_articulation": [
                seqw::DEFAULT_ARTICULATION.0,
                seqw::DEFAULT_ARTICULATION.1,
                seqw::DEFAULT_ARTICULATION.2
            ]
        },
        "groups": groups,
        "totals": totals.to_json(),
        "failures": failures,
        "failures_truncated": totals.container_failures
            + totals.zone_walk_failures
            + totals.sequence_record_failures
            + totals.track_failures
            + totals.bank_failures
            > MAX_REPORTED_FAILURES
    });
    let text = serde_json::to_string_pretty(&document)?;
    if let Some(path) = report {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, text.as_bytes())?;
        println!("{}", json!({"report": path, "totals": totals.to_json()}));
    } else {
        println!("{text}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/seqw_commands/tests.rs"]
mod tests;
