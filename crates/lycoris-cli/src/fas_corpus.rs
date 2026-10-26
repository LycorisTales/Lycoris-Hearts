//! Corpus scan: decode every FAS/HFAS animation package reachable on a source.
//!
//! Walks the entity datacenter (every region, every entry, every internal Kods
//! slot) and every map archive slot, decompressing SLZ/SLE blocks on the way,
//! and decodes any chain that carries an `HFAS` segment. Aggregates are reported
//! per controller class; decode failures are reported with their address and the
//! offset of the header segment, never swallowed.
use lycoris_assets::animation::{PoseKind, pose_kind};
use lycoris_formats::{
    chain,
    datacenter::{self, DataCenter},
    fas::{self, Animation, ControllerClass, Limits},
    kods::Kods,
    slz,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{collections::BTreeMap, error::Error, path::Path};

/// Chain and Kods traversal budgets. A package that needs more than this is a
/// finding, not something to widen the budget for.
const SEGMENT_LIMIT: usize = 4096;
const DECODE_LIMIT: usize = 64 * 1024 * 1024;
const SLZ_BLOCK_LIMIT: usize = 1024;
const CONTAINER_DEPTH: usize = 3;
/// Failure rows kept verbatim in the report; the total count is always exact.
const FAILURE_ROWS: usize = 400;

#[derive(Default)]
struct ResidualId {
    channels: usize,
    by_class: BTreeMap<char, usize>,
    by_selector: BTreeMap<u8, usize>,
    by_origin: BTreeMap<&'static str, usize>,
    examples: Vec<serde_json::Value>,
}

#[derive(Default)]
struct Report {
    packages: usize,
    packages_by_origin: BTreeMap<&'static str, usize>,
    /// SLZ/SLE members whose stream outruns their buffer: decoded from bytes
    /// the console never loaded (`slz::stream_runs_past`), so not checked.
    streams_past_buffer: usize,
    tracks: usize,
    script_only_tracks: usize,
    channels: usize,
    control_points: usize,
    channels_by_class: BTreeMap<char, usize>,
    control_points_by_class: BTreeMap<char, usize>,
    channels_without_class: usize,
    unknown_class_ids: BTreeMap<i16, usize>,
    no_controller_channels: usize,
    undecoded_channels: usize,
    parameter_kinds: BTreeMap<u8, usize>,
    channels_with_parameter_block: usize,
    per_object_flagged_channels: usize,
    out_of_range_before: BTreeMap<u8, usize>,
    out_of_range_after: BTreeMap<u8, usize>,
    negative_or_zero_key_counts: usize,
    spare_channels: usize,
    spare_bytes: u64,
    max_spare_bytes: usize,
    /// Spare-byte counts per channel; 16 is the bucket for "16 or more", which
    /// is what a genuine unread key-sized block would land in.
    spare_histogram: BTreeMap<usize, usize>,
    records_not_multiple_of_16: usize,
    unsupported_versions: usize,
    versions: BTreeMap<u32, usize>,
    packages_with_keys_past_duration: usize,
    failure_count: usize,
    failures: Vec<serde_json::Value>,
    residual_by_id: BTreeMap<i16, ResidualId>,
}

impl Report {
    fn fail(&mut self, origin: &'static str, address: &str, at: Option<usize>, error: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures.push(serde_json::json!({
                "origin": origin,
                "address": address,
                "segment_offset": at,
                "error": error,
            }));
        }
    }

    fn absorb(&mut self, origin: &'static str, address: &str, animation: &Animation<'_>) {
        self.packages += 1;
        *self.packages_by_origin.entry(origin).or_insert(0) += 1;
        *self.versions.entry(animation.version).or_insert(0) += 1;
        if animation.last_key_frame() > animation.duration {
            self.packages_with_keys_past_duration += 1;
        }
        for (track_index, track) in animation.tracks.iter().enumerate() {
            self.tracks += 1;
            if track.script_only() {
                self.script_only_tracks += 1;
            }
            for (channel_index, channel) in track.channels.iter().enumerate() {
                if matches!(pose_kind(channel), PoseKind::Scalar | PoseKind::Raw) {
                    let row = self.residual_by_id.entry(channel.type_id).or_default();
                    row.channels += 1;
                    let class = channel
                        .class
                        .map_or('?', |value| char::from(value.letter()));
                    *row.by_class.entry(class).or_insert(0) += 1;
                    *row.by_selector.entry(channel.slot).or_insert(0) += 1;
                    *row.by_origin.entry(origin).or_insert(0) += 1;
                    if row.examples.len() < 4 {
                        row.examples.push(serde_json::json!({
                            "origin": origin, "address": address, "track": track_index,
                            "track_name": String::from_utf8_lossy(track.name_bytes()),
                            "script_only": track.script_only(), "channel": channel_index,
                            "class": class, "axis": channel.axis, "selector": channel.slot,
                        }));
                    }
                }
                self.channels += 1;
                let points = channel.keys.len();
                self.control_points += points;
                match channel.class {
                    Some(class) => {
                        let letter = char::from(class.letter());
                        *self.channels_by_class.entry(letter).or_insert(0) += 1;
                        *self.control_points_by_class.entry(letter).or_insert(0) += points;
                        if class == ControllerClass::NoController {
                            self.no_controller_channels += 1;
                        }
                    }
                    None => {
                        self.channels_without_class += 1;
                        *self.unknown_class_ids.entry(channel.type_id).or_insert(0) += 1;
                    }
                }
                if matches!(channel.keys, fas::Keys::Undecoded) {
                    self.undecoded_channels += 1;
                }
                if channel.key_count <= 0 {
                    self.negative_or_zero_key_counts += 1;
                }
                *self
                    .parameter_kinds
                    .entry(channel.parameter_kind)
                    .or_insert(0) += 1;
                if !channel.parameter.is_empty() {
                    self.channels_with_parameter_block += 1;
                }
                if channel.per_object_flag != 0 {
                    self.per_object_flagged_channels += 1;
                }
                *self
                    .out_of_range_before
                    .entry(channel.out_of_range_before().nibble())
                    .or_insert(0) += 1;
                *self
                    .out_of_range_after
                    .entry(channel.out_of_range_after().nibble())
                    .or_insert(0) += 1;
                *self
                    .spare_histogram
                    .entry(channel.spare.len().min(16))
                    .or_insert(0) += 1;
                if !channel.size.is_multiple_of(16) {
                    self.records_not_multiple_of_16 += 1;
                }
                if !channel.spare.is_empty() {
                    self.spare_channels += 1;
                    self.spare_bytes += channel.spare.len() as u64;
                    self.max_spare_bytes = self.max_spare_bytes.max(channel.spare.len());
                }
            }
        }
    }

    fn json(&self, build: &serde_json::Value) -> serde_json::Value {
        let map = |counts: &BTreeMap<char, usize>| {
            counts
                .iter()
                .map(|(class, count)| (class.to_string(), *count))
                .collect::<BTreeMap<_, _>>()
        };
        let numeric = |counts: &BTreeMap<u8, usize>| {
            counts
                .iter()
                .map(|(key, count)| (key.to_string(), *count))
                .collect::<BTreeMap<_, _>>()
        };
        serde_json::json!({
            "build": build,
            "evidence_class": "fas_package_structure_validation",
            "layout_profile": "debug create controllers and per-class AttachControlPoints; key window is the leading window, spare blocks are engine-unread",
            "packages": self.packages,
            "packages_by_origin": self.packages_by_origin,
            "streams_past_buffer": self.streams_past_buffer,
            "tracks": self.tracks,
            "script_only_tracks": self.script_only_tracks,
            "channels": self.channels,
            "control_points": self.control_points,
            "channels_by_controller_class": map(&self.channels_by_class),
            "control_points_by_controller_class": map(&self.control_points_by_class),
            "channels_without_controller_class": self.channels_without_class,
            "unknown_class_ids": self.unknown_class_ids.iter()
                .map(|(id, count)| (id.to_string(), *count)).collect::<BTreeMap<_, _>>(),
            "no_controller_channels": self.no_controller_channels,
            "undecoded_channels": self.undecoded_channels,
            "parameter_kinds": numeric(&self.parameter_kinds),
            "channels_with_parameter_block": self.channels_with_parameter_block,
            "per_object_flagged_channels": self.per_object_flagged_channels,
            "out_of_range_before": numeric(&self.out_of_range_before),
            "out_of_range_after": numeric(&self.out_of_range_after),
            "negative_or_zero_key_counts": self.negative_or_zero_key_counts,
            "spare_block_channels": self.spare_channels,
            "spare_block_bytes": self.spare_bytes,
            "largest_spare_block": self.max_spare_bytes,
            "spare_bytes_histogram": self.spare_histogram.iter()
                .map(|(bytes, count)| (bytes.to_string(), *count)).collect::<BTreeMap<_, _>>(),
            "channel_records_not_multiple_of_16": self.records_not_multiple_of_16,
            "unsupported_header_versions": self.unsupported_versions,
            "hfas_versions": self.versions.iter()
                .map(|(v, count)| (v.to_string(), *count)).collect::<BTreeMap<_, _>>(),
            "packages_with_keys_past_duration": self.packages_with_keys_past_duration,
            "failures": self.failure_count,
            "failure_rows_listed": self.failures.len(),
            "failure_detail": self.failures,
            "residual_by_id": self.residual_by_id.iter().map(|(id, row)| (
                id.to_string(), serde_json::json!({
                    "channels": row.channels,
                    "by_class": row.by_class.iter().map(|(class, count)| (class.to_string(), count))
                        .collect::<BTreeMap<_, _>>(),
                    "by_selector": row.by_selector.iter().map(|(selector, count)| (selector.to_string(), count))
                        .collect::<BTreeMap<_, _>>(),
                    "by_origin": row.by_origin,
                    "examples": row.examples,
                })
            )).collect::<BTreeMap<_, _>>(),
            "renderer_verified": false,
            "sampler_verified": false,
        })
    }
}

fn is_package_magic(data: &[u8]) -> bool {
    matches!(data.get(..4), Some(b"FAS\0") | Some(b"HFAS"))
}

/// One container level: a Kods table, an SLZ/SLE chain, or a package chain.
fn scan(report: &mut Report, origin: &'static str, address: &str, data: &[u8], depth: usize) {
    if depth >= CONTAINER_DEPTH || data.len() < 4 {
        return;
    }
    if data.get(..4) == Some(b"Kods") {
        let Ok(table) = Kods::parse(data, 0) else {
            return;
        };
        for slot in 0..table.count {
            let Ok(Some(start)) = table.internal_address(slot) else {
                continue;
            };
            let Some(tail) = data.get(start..) else {
                continue;
            };
            scan(
                report,
                origin,
                &format!("{address}/{slot}"),
                tail,
                depth + 1,
            );
        }
        return;
    }
    if matches!(data.get(..3), Some(b"SLZ") | Some(b"SLE")) {
        if slz::stream_runs_past(data, SLZ_BLOCK_LIMIT) {
            report.streams_past_buffer += 1;
            return;
        }
        match slz::decode_chain(data, DECODE_LIMIT, SLZ_BLOCK_LIMIT) {
            Ok(blocks) => {
                for (index, block) in blocks.iter().enumerate() {
                    scan(
                        report,
                        origin,
                        &format!("{address}~{index}"),
                        block,
                        depth + 1,
                    );
                }
            }
            Err(error) => {
                // Only a compressed slot that decompresses is a package
                // candidate; a failure here is a compression finding, and the
                // FAS scan records it rather than reporting a smaller corpus.
                report.fail(origin, address, None, error.to_string());
            }
        }
        return;
    }
    match chain::segments(data, SEGMENT_LIMIT) {
        Ok(segments) => {
            let Some(header) = fas::find_header(&segments) else {
                return;
            };
            match fas::parse_with_header(data, header, Limits::default()) {
                Ok(animation) => report.absorb(origin, address, &animation),
                Err(error) => {
                    let message = error.to_string();
                    if message.starts_with("unsupported HFAS version") {
                        report.unsupported_versions += 1;
                    }
                    report.fail(origin, address, Some(header.offset), message);
                }
            }
        }
        Err(error) if is_package_magic(data) => {
            report.fail(origin, address, None, error.to_string())
        }
        Err(_) => {}
    }
}

pub fn run(game_path: &Path) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut report = Report::default();
    let mut entries = 0usize;
    let mut maps = 0usize;

    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) => size,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), None, e.to_string());
                continue;
            }
        };
        if size == 0 {
            continue;
        }
        // A source or datacenter failure is a finding for this entity, not a
        // reason to abandon the corpus and report a smaller one.
        let regions = match center.regions(entity, size) {
            Ok(regions) => regions,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), None, e.to_string());
                continue;
            }
        };
        for region in regions {
            for entry in region.entries.iter().filter(|e| e.bytes != 0) {
                let address = format!("{}#{}.{}", location.disk.0, region.kind, entry.slot);
                if entry.bytes > DEFAULT_READ_LIMIT {
                    report.fail(
                        "entity",
                        &address,
                        None,
                        "datacenter entry exceeds the read budget".into(),
                    );
                    continue;
                }
                let data = match source.read_range(location.disk, entry.offset, entry.bytes) {
                    Ok(data) => data,
                    Err(e) => {
                        report.fail("entity", &address, None, e.to_string());
                        continue;
                    }
                };
                scan(&mut report, "entity", &address, &data, 0);
                entries += 1;
                if entries.is_multiple_of(500) {
                    eprintln!(
                        "Scanned {entries} datacenter entries, {} animations; Ctrl+C cancels",
                        report.packages
                    );
                }
            }
        }
    }

    for map in 0..1000u32 {
        let file = match datacenter::map_file(source.as_ref(), map) {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(e) => {
                report.fail("map", &map.to_string(), None, e.to_string());
                continue;
            }
        };
        if file.bytes == 0 || file.bytes > DEFAULT_READ_LIMIT {
            continue;
        }
        let address = file.disk.0.to_string();
        let data = match source.read_range(file.disk, 0, file.bytes) {
            Ok(data) => data,
            Err(e) => {
                report.fail("map", &address, None, e.to_string());
                continue;
            }
        };
        scan(&mut report, "map", &address, &data, 0);
        maps += 1;
        if maps.is_multiple_of(200) {
            eprintln!(
                "Scanned {maps} map archives, {} animations; Ctrl+C cancels",
                report.packages
            );
        }
    }

    source.validate_revision(&revision)?;
    println!("{}", report.json(&serde_json::to_value(&build)?));
    if report.failure_count != 0 {
        return Err("FAS corpus contains decode failures; see the JSON report".into());
    }
    Ok(())
}
