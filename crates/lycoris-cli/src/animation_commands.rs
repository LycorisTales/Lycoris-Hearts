use lycoris_assets::animation::{
    Pose, PoseKind, Sample, SampleError, Scratch, has_ambient_channel, play_length, pose_kind,
    sample_ambient, try_sample_channel,
};
use lycoris_formats::{
    chain,
    datacenter::{self, DataCenter},
    fas::{self, Animation, Limits},
    kods::Kods,
    slz,
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs::{Address, Vfs},
};
use std::{collections::BTreeMap, error::Error, path::Path};

const SEGMENT_LIMIT: usize = 4096;
const DECODE_LIMIT: usize = 64 * 1024 * 1024;
const SLZ_BLOCK_LIMIT: usize = 1024;
const CONTAINER_DEPTH: usize = 3;
/// Length rows kept verbatim in the report; the aggregates are always exact.
const LENGTH_ROWS: usize = 512;

fn name_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn sample_json(sample: Sample<'_>) -> serde_json::Value {
    match sample {
        Sample::Scalar(value) => serde_json::json!({"kind": "scalar", "value": value}),
        Sample::Vector(value) => serde_json::json!({"kind": "vector", "value": value}),
        Sample::Quaternion(value) => serde_json::json!({"kind": "quaternion", "value": value}),
        Sample::Name(name) => serde_json::json!({"kind": "name", "value": name_of(name)}),
        Sample::LookAt(block) => serde_json::json!({
            "kind": "look_at",
            "name": name_of(&block.name),
            "values": block.values,
        }),
    }
}

fn pose_kind_name(kind: PoseKind) -> serde_json::Value {
    match kind {
        PoseKind::Position => serde_json::json!("position"),
        PoseKind::Rotation => serde_json::json!("rotation"),
        PoseKind::Scale => serde_json::json!("scale"),
        PoseKind::PositionAxis(lane) => serde_json::json!({"position_axis": lane}),
        PoseKind::RotationAxis(lane) => serde_json::json!({"rotation_axis": lane}),
        PoseKind::AmbientColour => serde_json::json!("ambient_colour"),
        PoseKind::AmbientLane(lane) => serde_json::json!({"ambient_lane": lane}),

        PoseKind::EmitRate => serde_json::json!("emit_rate"),
        PoseKind::EmitRandom => serde_json::json!("emit_random"),

        PoseKind::UvShift(lane) => serde_json::json!({ "uv_shift": lane }),

        PoseKind::RgbaColour => serde_json::json!("rgba_modifier_colour"),
        PoseKind::RgbaLane(lane) => serde_json::json!({ "rgba_modifier_lane": lane }),
        PoseKind::RgbaAlpha => serde_json::json!("rgba_modifier_alpha"),
        PoseKind::Scalar => serde_json::json!("scalar_unmapped_handler"),
        PoseKind::Raw => serde_json::json!("raw_unmapped_handler"),
    }
}

pub struct SampleArgs<'a> {
    pub game_path: &'a Path,
    pub address: &'a str,
    pub track: Option<&'a str>,
    pub frame: f32,
    pub report: Option<&'a Path>,
}

/// Sample one package at one frame and report every channel it reaches.
pub fn sample(args: SampleArgs<'_>) -> Result<(), Box<dyn Error>> {
    let source = open_source(args.game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let address: Address = args.address.parse()?;
    let bytes = vfs.read(&address)?;
    let animation = fas::parse(&bytes, SEGMENT_LIMIT, Limits::default())?
        .ok_or("address carries no HFAS animation header")?;

    // A track selector is a name or an index; an index that is also a valid
    // name is resolved as a name first, because names are what the file stores.
    let selected: Option<usize> = match args.track {
        None => None,
        Some(text) => {
            let by_name = animation
                .tracks
                .iter()
                .position(|track| track.name_bytes() == text.as_bytes());
            match by_name.or_else(|| text.parse::<usize>().ok()) {
                Some(index) if index < animation.tracks.len() => Some(index),
                _ => return Err(format!("no track named or indexed {text}").into()),
            }
        }
    };

    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    let mut rows = Vec::new();
    let mut refusals = 0usize;
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if selected.is_some_and(|want| want != track_index) {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            let mut row = serde_json::json!({
                "track": track_index,
                "name": name_of(track.name_bytes()),
                "script_only": track.script_only(),
                "channel": channel_index,
                "type_id": channel.type_id,
                "class": channel.class.map(|class| char::from(class.letter()).to_string()),
                "keys": channel.keys.len(),
                "out_of_range_before": channel.out_of_range_before().nibble(),
                "out_of_range_after": channel.out_of_range_after().nibble(),
                "pose_kind": pose_kind_name(pose_kind(channel)),
            });
            match try_sample_channel(channel, args.frame, &mut scratch) {
                Ok(sample) => row["sample"] = sample_json(sample),
                Err(SampleError::Refused(reason)) => {
                    refusals += 1;
                    row["refused"] = serde_json::json!(reason.message());
                }
                Err(SampleError::Storage) => {
                    return Err("sampler scratch could not be grown".into());
                }
            }
            rows.push(row);
        }
    }

    let mut pose = Pose::prepare(&animation)?;
    lycoris_assets::animation::sample_into(&animation, args.frame, true, &mut pose, &mut scratch)?;
    let length = play_length(&animation);
    let ambient = sample_ambient(&animation, args.frame, &mut scratch)?;
    let report = serde_json::json!({
        "build": build,
        "evidence_class": "fas_channel_sampling",
        "sampler_profile": "debug get value / NormalizeFrameNumber / AdjustNowRegion per class; fast slerp sign rule; host acos/sin stand in for the VU0 fast_acosf and fast_sin3fslerp",
        "address": args.address,
        "frame": args.frame,
        "track_selector": args.track,
        "duration": length.duration,
        "last_key_frame": length.last_key_frame,
        "tracks": length.tracks,
        "channels": length.channels,
        "refused_channels": refusals,
        "has_ambient_channel": has_ambient_channel(&animation),
        "ambient": {
            "colour": ambient.colour,
            "lanes": ambient.lanes,
            "colour_track": ambient.colour_track,
        },
        "pose": {
            "positions": pose_map(animation.tracks.len(), |i| pose.position(i)),
            "rotations": pose_map(animation.tracks.len(), |i| pose.rotation(i)),
            "scales": pose_map(animation.tracks.len(), |i| pose.scale(i)),
            "position_axis": axis_map(animation.tracks.len(), |i| pose.position_axis(i)),
            "rotation_axis": axis_map(animation.tracks.len(), |i| pose.rotation_axis(i)),
            "scalar_rows": pose.scalars().len(),
            "refusals": pose.refusals().len(),
        },
        "rows": rows,
    });
    source.validate_revision(&revision)?;
    let text = serde_json::to_string_pretty(&report)?;
    match args.report {
        Some(path) => {
            std::fs::write(path, text)?;
            eprintln!("wrote {}", path.display());
        }
        None => println!("{text}"),
    }
    Ok(())
}

fn pose_map<const N: usize>(
    tracks: usize,
    get: impl Fn(usize) -> Option<[f32; N]>,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for index in 0..tracks {
        if let Some(value) = get(index) {
            map.insert(index.to_string(), serde_json::json!(value.as_slice()));
        }
    }
    serde_json::Value::Object(map)
}

fn axis_map(tracks: usize, get: impl Fn(usize) -> [Option<f32>; 3]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for index in 0..tracks {
        let lanes = get(index);
        if lanes.iter().any(Option::is_some) {
            map.insert(index.to_string(), serde_json::json!(lanes.as_slice()));
        }
    }
    serde_json::Value::Object(map)
}

// ---------------------------------------------------------------------------
// Length check
// ---------------------------------------------------------------------------

const EVIDENCED_LENGTHS: &[(&str, f32, f32)] = &[
    ("1207#1.1/6", 30.0, 43.0),
    ("1209#1.1/2", 112.0, 165.0),
    ("1209#3.1/52", 94.0, 94.0),
];

#[derive(Default)]
struct Lengths {
    packages: usize,
    by_origin: BTreeMap<&'static str, usize>,
    keys_past_duration: usize,
    zero_duration: usize,
    negative_duration: usize,
    non_finite_duration: usize,
    max_duration: f32,
    max_last_key: f32,
    /// Rounded play lengths, so the shape of the distribution is reportable
    /// without 32,000 rows.
    duration_histogram: BTreeMap<i64, usize>,
    rows: Vec<serde_json::Value>,
    failures: Vec<serde_json::Value>,
    failure_count: usize,
}

impl Lengths {
    fn absorb(&mut self, origin: &'static str, address: &str, animation: &Animation<'_>) {
        let length = play_length(animation);
        self.packages += 1;
        *self.by_origin.entry(origin).or_insert(0) += 1;
        if length.last_key_frame > length.duration {
            self.keys_past_duration += 1;
        }
        if !length.duration.is_finite() {
            self.non_finite_duration += 1;
        } else {
            if length.duration == 0.0 {
                self.zero_duration += 1;
            }
            if length.duration < 0.0 {
                self.negative_duration += 1;
            }
            self.max_duration = self.max_duration.max(length.duration);
            *self
                .duration_histogram
                .entry(length.duration.round() as i64)
                .or_insert(0) += 1;
        }
        self.max_last_key = self.max_last_key.max(length.last_key_frame);
        if self.rows.len() < LENGTH_ROWS {
            self.rows.push(serde_json::json!({
                "origin": origin,
                "address": address,
                "duration": length.duration,
                "duration_bits": format!("{:08x}", length.duration.to_bits()),
                "last_key_frame": length.last_key_frame,
                "tracks": length.tracks,
                "channels": length.channels,
            }));
        }
    }
    fn fail(&mut self, origin: &'static str, address: &str, error: String) {
        self.failure_count += 1;
        if self.failures.len() < 64 {
            self.failures.push(serde_json::json!({
                "origin": origin,
                "address": address,
                "error": error,
            }));
        }
    }
}

fn scan(report: &mut Lengths, origin: &'static str, address: &str, data: &[u8], depth: usize) {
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
            Err(error) => report.fail(origin, address, error.to_string()),
        }
        return;
    }
    let Ok(segments) = chain::segments(data, SEGMENT_LIMIT) else {
        return;
    };
    let Some(header) = fas::find_header(&segments) else {
        return;
    };
    match fas::parse_with_header(data, header, Limits::default()) {
        Ok(animation) => report.absorb(origin, address, &animation),
        Err(error) => {
            let message = error.to_string();
            // The 29 version-8 map ambients are a recorded finding, not a
            // length failure: the engine refuses them too, so they have no
            // play length to report.
            if !message.starts_with("unsupported HFAS version") {
                report.fail(origin, address, message);
            }
        }
    }
}

/// Report the play length of every FAS/HFAS package on a source.
pub fn length_check(game_path: &Path, output: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut report = Lengths::default();
    let mut entries = 0usize;

    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) if size != 0 => size,
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), e.to_string());
                continue;
            }
        };
        let regions = match center.regions(entity, size) {
            Ok(regions) => regions,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), e.to_string());
                continue;
            }
        };
        for region in regions {
            for entry in region.entries.iter().filter(|e| e.bytes != 0) {
                let address = format!("{}#{}.{}", location.disk.0, region.kind, entry.slot);
                if entry.bytes > DEFAULT_READ_LIMIT {
                    continue;
                }
                let data = match source.read_range(location.disk, entry.offset, entry.bytes) {
                    Ok(data) => data,
                    Err(e) => {
                        report.fail("entity", &address, e.to_string());
                        continue;
                    }
                };
                scan(&mut report, "entity", &address, &data, 0);
                entries += 1;
                if entries.is_multiple_of(500) {
                    eprintln!(
                        "Scanned {entries} datacenter entries, {} packages; Ctrl+C cancels",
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
                report.fail("map", &map.to_string(), e.to_string());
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
                report.fail("map", &address, e.to_string());
                continue;
            }
        };
        scan(&mut report, "map", &address, &data, 0);
    }

    // The three packages the legacy notes name with a duration and a key
    // extent, re-read here through the VFS so the pair is checked against the
    // shipped bytes rather than against another parser.
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut evidenced = Vec::new();
    for &(path, duration, last_key) in EVIDENCED_LENGTHS {
        let row = match path
            .parse::<Address>()
            .and_then(|address| vfs.read(&address))
        {
            Ok(bytes) => match fas::parse(&bytes, SEGMENT_LIMIT, Limits::default()) {
                Ok(Some(animation)) => {
                    let length = play_length(&animation);
                    serde_json::json!({
                        "address": path,
                        "expected_duration": duration,
                        "expected_last_key_frame": last_key,
                        "duration": length.duration,
                        "last_key_frame": length.last_key_frame,
                        "duration_matches": length.duration == duration,
                        "last_key_matches": length.last_key_frame == last_key,
                    })
                }
                Ok(None) => serde_json::json!({"address": path, "error": "no HFAS header"}),
                Err(error) => {
                    serde_json::json!({"address": path, "error": error.to_string()})
                }
            },
            Err(error) => serde_json::json!({"address": path, "error": error.to_string()}),
        };
        evidenced.push(row);
    }

    source.validate_revision(&revision)?;
    let json = serde_json::json!({
        "build": build,
        "evidence_class": "fas_play_length_survey",
        "length_profile": "HFAS payload +0x0C is the play length (animation controller+0x64); last_key_frame is the largest key time in the package and is not the play length",
        "packages": report.packages,
        "packages_by_origin": report.by_origin,
        "packages_with_keys_past_duration": report.keys_past_duration,
        "zero_duration_packages": report.zero_duration,
        "negative_duration_packages": report.negative_duration,
        "non_finite_duration_packages": report.non_finite_duration,
        "longest_duration": report.max_duration,
        "longest_last_key_frame": report.max_last_key,
        "duration_histogram_rounded": report.duration_histogram.iter()
            .map(|(frames, count)| (frames.to_string(), *count)).collect::<BTreeMap<_, _>>(),
        "restated_expectations": {
            "note": "test_animation_lengths.py built every expectation from its own retained \
    Python parser, which is agreement between two Python paths (model-animation-formats-audit.md \
    finding 20). Restated here are only the claims with engine or note evidence: the header word is \
    the play length, the keys may run past it, and the three named packages' duration/last-key pairs \
    from the legacy notes' own table.",
            "packages": evidenced,
        },
        "length_rows_listed": report.rows.len(),
        "length_rows": report.rows,
        "failures": report.failure_count,
        "failure_detail": report.failures,
        "sampler_verified": false,
        "renderer_verified": false,
    });
    let text = serde_json::to_string_pretty(&json)?;
    match output {
        Some(path) => {
            std::fs::write(path, text)?;
            eprintln!("wrote {}", path.display());
        }
        None => println!("{text}"),
    }
    if report.failure_count != 0 {
        return Err("FAS length survey contains failures; see the JSON report".into());
    }
    Ok(())
}
