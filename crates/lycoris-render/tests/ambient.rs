//! `lycoris_render::ambient`: the FSS opcode-4 record inside a real chain, the
//! world-clock band an explicit day frame selects, and the manager ambient the
//! two compose into.
use lycoris_render::{
    ambient::{
        self, AmbientRecord, AmbientSeed, AmbientSource, DayWriter, MapAmbient, NODE_KIND,
        RECORD_BYTES,
    },
    lighting,
    map_scene::{self, DayBand, DaySchedule},
};
use std::io;

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_754_direct_ambient_frame_preserves_signed_offset_controller_clamp() -> io::Result<()>
{
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"960/4~0".parse().map_err(io::Error::other)?)?;
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(&bytes);
    assert_eq!(
        hash.finish_hex(),
        "b1f3b2fdc551af1abacacb46b6b566f7d98a31b11067f52cc2d60f99d897f7eb"
    );
    let direct = ambient::sample_channels_at_frame(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        -85.0,
    )?
    .unwrap();
    assert_eq!(direct.frame.to_bits(), (-85.0f32).to_bits());
    assert!(direct.refusals.is_empty());
    let expected = [0.705_322_56f32, 0.654_342_23, 0.532_773_55];
    let colour = direct.colour.unwrap();
    for lane in 0..3 {
        assert!((colour[lane] - expected[lane]).abs() < 0.000_001);
    }
    // Labeled operand perturbation: signed-1 means -120, raw day35 -> -85.
    // The viewer's old clock wrapper intentionally maps that input back to35.
    let clock = ambient::sample_day_channels(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        -85.0,
    )?
    .unwrap();
    assert_ne!(clock.colour, direct.colour);
    assert!(clock.frame >= 0.0);
    Ok(())
}

fn record_bytes(colour: [f32; 3], kind_word: u32) -> Vec<u8> {
    let mut payload = vec![0u8; RECORD_BYTES];
    for (lane, value) in colour.iter().enumerate() {
        payload[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    payload[0x1c..0x20].copy_from_slice(&kind_word.to_le_bytes());
    payload
}

/// A minimal `FSS\0` chain segment whose command stream is opcode 2 (header),
/// then every supplied opcode-4 record, then opcode 1 (end).
fn fss_package(records: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&2u32.to_le_bytes()); // tree header
    body.extend_from_slice(&0u32.to_le_bytes()); // flags: no names
    body.extend_from_slice(&0u32.to_le_bytes()); // node count
    for record in records {
        body.extend_from_slice(&ambient::OPCODE.to_le_bytes());
        body.extend_from_slice(record);
    }
    body.extend_from_slice(&1u32.to_le_bytes()); // end of stream
    // Chain header: magic, size, previous size, next delta.
    let mut package = Vec::new();
    package.extend_from_slice(b"FSS\0");
    package.extend_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&body);
    package
}

fn schedule(script: usize, seconds: &[u32]) -> DaySchedule {
    DaySchedule {
        script,
        marker_type: 1,
        advance_if_lower: false,
        bands: seconds
            .iter()
            .map(|second| DayBand {
                second: *second,
                marker_offset: 0,
                plays: Vec::new(),
                other_opcodes: Default::default(),
            })
            .collect(),
        selected_band: None,
    }
}

/// The record decodes out of a real chain, in stream order, and the clamp at
/// zero is the handler's own `c.lt.s` / `mov.s f0` pair.
#[test]
fn the_opcode_four_record_decodes_out_of_a_chain() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.345, -0.5, 0.706], 0x0000_010b)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;
    assert_eq!(seed.records.len(), 1);
    let record = seed
        .effective()
        .ok_or_else(|| io::Error::other("no effective ambient record"))?;
    assert_eq!(record.segment_index, 0);
    assert_eq!(record.colour()?, [0.345, 0.0, 0.706]);
    assert!(seed.authored_scale_flags);
    assert_eq!(seed.manager_310()?, [0.345, 0.0, 0.706, 1.0]);
    Ok(())
}

#[test]
fn the_last_record_wins_and_the_scale_flag_byte_never_clears() -> io::Result<()> {
    let package = fss_package(&[
        record_bytes([1.0, 1.0, 1.0], 0x0000_010b),
        record_bytes([0.25, 0.5, 0.75], 0x0000_000b),
    ]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;
    assert_eq!(seed.records.len(), 2);
    assert_eq!(seed.manager_310()?, [0.25, 0.5, 0.75, 1.0]);
    assert!(seed.authored_scale_flags);
    assert!(matches!(
        seed.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::Authored
    ));
    Ok(())
}

#[test]
fn a_stale_revision_byte_is_decoded_and_reported() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.325, 0.404, 0.725], 0x0000_010a)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;
    assert_eq!(seed.manager_310()?, [0.325, 0.404, 0.725, 1.0]);
    let refused = seed.refused_by_create_tree();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused.first().map(|record| record.node_kind()), Some(0x0a));
    let map = MapAmbient::resolve(seed, DayWriter::NoSlot, &[], 0.0)?;
    assert!(map.summary().contains("WARNING"));
    // A record shorter than the handler's own 0x20 bytes is a decode error.
    assert!(AmbientRecord::decode(&record_bytes([1.0; 3], 0x0000_010b)[..8], 0, 16).is_err());
    Ok(())
}

/// The band edges, through the same `round(frame * 43563)` recovery
/// `DaySchedule::band_at_day_frame` owns: an exact edge selects its own band,
/// a frame below it the previous one, and the frame wraps past a whole day.
#[test]
fn band_selection_holds_at_every_edge() -> io::Result<()> {
    let seconds = [0u32, 23_040, 66_240];
    let schedules = [schedule(3, &seconds)];
    let resolve = |frame: f64| -> io::Result<Option<u32>> {
        Ok(
            MapAmbient::resolve(AmbientSeed::default(), DayWriter::NoSlot, &schedules, frame)?
                .band
                .map(|band| band.second),
        )
    };
    for second in seconds {
        let frame = f64::from(second) * 60.0 / map_scene::DAY_FRAME_TICKS;
        assert_eq!(resolve(frame)?, Some(second), "band edge {second}");
    }
    // One whole tick below 18:24 is still the 06:24 band.
    let dusk = 66_240.0f64 * 60.0 / map_scene::DAY_FRAME_TICKS;
    assert_eq!(
        resolve(dusk - 1.0 / map_scene::DAY_FRAME_TICKS)?,
        Some(23_040)
    );
    assert_eq!(resolve(dusk + map_scene::DAY_FRAMES)?, Some(66_240));
    assert_eq!(resolve(119.999)?, Some(66_240));

    let late = [schedule(3, &[23_040])];
    assert!(
        MapAmbient::resolve(AmbientSeed::default(), DayWriter::NoSlot, &late, 0.0)?
            .band
            .is_none()
    );
    // No schedule at all is not the same as no band, and neither invents one.
    let none = MapAmbient::resolve(AmbientSeed::default(), DayWriter::NoSlot, &[], 0.0)?;
    assert_eq!((none.schedules, none.bands), (0, 0));
    assert!(none.band.is_none());
    Ok(())
}

/// The whole assembly: which source the value claims, whether it counts as
/// engine state, and the quadword `lighting::assemble` then multiplies.
#[test]
fn the_manager_ambient_states_where_it_came_from() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.345, 0.557, 0.706], 0x0000_010b)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;

    // No slot 4: the seed is what the console holds at every hour.
    let held = MapAmbient::resolve(seed.clone(), DayWriter::NoSlot, &[], 0.0)?;
    assert_eq!(held.source, AmbientSource::AuthoredSeed);
    assert!(held.engine_derived());
    assert_eq!(held.manager_310, [0.345, 0.557, 0.706, 1.0]);

    // An animation the engine itself refuses leaves the seed standing.
    let refused = MapAmbient::resolve(
        seed.clone(),
        DayWriter::Refused {
            reason: "unsupported HFAS version 8".to_owned(),
        },
        &[],
        0.0,
    )?;
    assert_eq!(refused.source, AmbientSource::AuthoredSeed);
    assert!(refused.engine_derived());

    // A live ambient channel rewrites `+0x310` every tick and this workspace
    // has no sampler, so the seed is reported and is not claimed as state.
    let driven = MapAmbient::resolve(
        seed,
        DayWriter::Present {
            channels: vec![ambient::AmbientChannel {
                track: "AmbientColor".to_owned(),
                type_id: 0x4f,
                slot: 0xe0,
                axis: 0,
                keys: 12,
                script_only: true,
            }],
        },
        &[],
        0.0,
    )?;
    assert_eq!(driven.source, AmbientSource::DayClockUndecoded);
    assert!(!driven.engine_derived());
    assert!(driven.summary().contains("AmbientColor"));

    let bare = MapAmbient::resolve(AmbientSeed::default(), DayWriter::NoSlot, &[], 0.0)?;
    assert_eq!(bare.source, AmbientSource::Constructed);
    assert!(bare.engine_derived());
    assert_eq!(bare.manager_310, ambient::CONSTRUCTED);

    assert_eq!(held.selected(None), [0.345, 0.557, 0.706, 1.0]);
    assert_eq!(
        held.selected(Some([1.0, 0.0, 0.0, 1.0])),
        [1.0, 0.0, 0.0, 1.0]
    );
    Ok(())
}

#[test]
fn the_ambient_reaches_the_lightstate_through_the_base_colour() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.5, 0.25, 0.125], 0x0000_010b)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let map = MapAmbient::resolve(
        ambient::seed_from_package(&segments, 64, 64)?,
        DayWriter::NoSlot,
        &[],
        ambient::DEFAULT_DAY_FRAME,
    )?;
    let base_colour = lighting::base_colour([1.0; 4], [1.0; 4])?;
    let state = lighting::assemble(&lighting::ObjectShading {
        lights: &[],
        rows: &[],
        manager: lighting::ManagerShading {
            ambient: map.selected(None),
            hemisphere: None,
        },
        position: [0.0; 3],
        base_colour,
        limit_alpha: false,
    })?;
    assert_eq!(state.ambient, [0.5, 0.25, 0.125, 1.0]);
    // No rows: the lit colour is the ambient alone, and the stored byte 128
    // (GS 1.0) comes back as `trunc(128 * ambient)`.
    assert_eq!(
        state.shade_vertex([0.0, 1.0, 0.0], [128, 128, 128, 128])?,
        [64, 32, 16, 128]
    );
    Ok(())
}

/// `day_writer` classifies without sampling, and a buffer that is not a chain
/// is reported as a refusal rather than treated as an absent animation.
#[test]
fn the_slot_four_writer_is_classified_without_sampling() -> io::Result<()> {
    assert_eq!(
        ambient::day_writer(None, 16, lycoris_formats::fas::Limits::default())?,
        DayWriter::NoSlot
    );

    let package = fss_package(&[]);
    assert_eq!(
        ambient::day_writer(Some(&package), 16, lycoris_formats::fas::Limits::default())?,
        DayWriter::NotAnAnimation
    );
    let broken = ambient::day_writer(Some(&[0u8; 3]), 16, lycoris_formats::fas::Limits::default())?;
    assert!(matches!(broken, DayWriter::Refused { .. }));
    assert!(broken.seed_holds());
    assert!(!DayWriter::Present { channels: vec![] }.seed_holds());
    // Every ambient controller-table entry is named, none invented.
    assert_eq!(ambient::AMBIENT_CHANNEL_TYPES, [0x4f, 0x50, 0x51]);
    assert_eq!(NODE_KIND, 0x0b);
    Ok(())
}

// ---------------------------------------------------------------------------
// The slot-4 ambient channel: which clock, and what it does to the seed
// ---------------------------------------------------------------------------

/// Synthetic slot-4 channel. Axis selects the colour lane and modes supplies both out-of-range
/// nibbles.
struct Channel {
    type_id: i16,
    axis: u8,
    before: u8,
    after: u8,
    keys: i16,
    body: Vec<u8>,
}

impl Channel {
    fn new(type_id: i16, keys: i16, body: Vec<u8>) -> Self {
        Self {
            type_id,
            axis: 0,
            before: 0,
            after: 0,
            keys,
            body,
        }
    }
    fn axis(mut self, axis: u8) -> Self {
        self.axis = axis;
        self
    }
    fn modes(mut self, before: u8, after: u8) -> Self {
        self.before = before;
        self.after = after;
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x10];
        record[0] = self.before;
        record[1] = self.after;
        record[2] = self.axis;

        record[3] = 0xe0;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(&self.keys.to_le_bytes());
        record.extend_from_slice(&self.body);
        while !record.len().is_multiple_of(16) {
            record.push(0);
        }
        let size = u32::try_from(record.len()).unwrap_or(0);
        record[8..12].copy_from_slice(&size.to_le_bytes());
        record
    }
}

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// One track named `AmbientColor` holding the given channels, in the two-segment
/// `FAS\0`/`HFAS` chain `lycoris_formats::fas::parse` accepts.
fn slot4(duration: f32, channels: &[Channel]) -> Vec<u8> {
    let name = b"AmbientColor";
    let mut track = vec![0u8; 0x20];
    track[..name.len()].copy_from_slice(name);
    track[0x14..0x16].copy_from_slice(&i16::try_from(channels.len()).unwrap_or(0).to_le_bytes());
    for channel in channels {
        track.extend_from_slice(&channel.bytes());
    }
    let mut header = vec![0u8; 0x20];
    header[0..4].copy_from_slice(&1u32.to_le_bytes());
    header[4..8].copy_from_slice(&1u32.to_le_bytes());
    header[8..12].copy_from_slice(&lycoris_formats::fas::HFAS_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&duration.to_le_bytes());
    header.extend_from_slice(&16u32.to_le_bytes());
    let mut out = Vec::new();
    let mut previous = 0u32;
    for (index, (magic, payload)) in [(*b"FAS\0", track), (*b"HFAS", header)].iter().enumerate() {
        let length = u32::try_from(payload.len() + 16).unwrap_or(0);
        out.extend_from_slice(magic);
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&previous.to_le_bytes());
        out.extend_from_slice(&(if index == 1 { 0 } else { length }).to_le_bytes());
        out.extend_from_slice(payload);
        previous = length;
    }
    out
}

/// A type-0x4F `V` channel: per 48-byte key the value quad with the time in its
/// `w` lane, then two tangent quads. Keys at frames 0 and 60.
fn ambient_colour_channel(first: [f32; 3], second: [f32; 3]) -> Channel {
    let mut body = floats(&[first[0], first[1], first[2], 0.0]);
    body.extend_from_slice(&floats(&[0.0; 8]));
    body.extend_from_slice(&floats(&[second[0], second[1], second[2], 60.0]));
    body.extend_from_slice(&floats(&[0.0; 8]));
    Channel::new(0x4f, 2, body)
}

#[test]
fn the_ambient_channel_frame_is_the_day_clock_quotient() -> io::Result<()> {
    assert_eq!(u64::from(ambient::DAY_CLOCK_MODULUS), 86_400 * 60);
    assert_eq!(
        f64::from(f32::from_bits(ambient::DAY_FRAME_TICKS_BITS)),
        map_scene::DAY_FRAME_TICKS
    );
    // The reachable domain is `0..119.0001`, not `0..120`: `5,184,000 / 43,563`
    // is a shade over 119, which is why map 6's `AmbientColor` channel keys to
    // exactly 119 and no further. `DAY_FRAMES` is the wrap this workspace
    // applies to an explicit `--day-frame`, so frames in `(119.0001, 120)` are
    // accepted and named but are not values the engine's clock can produce.
    let top = f64::from(ambient::DAY_CLOCK_MODULUS) / map_scene::DAY_FRAME_TICKS;
    assert!(
        (119.0..119.001).contains(&top),
        "day-frame domain top {top}"
    );
    assert!(top < map_scene::DAY_FRAMES);
    // Every capture frame comes back exactly, which is what recovering the
    // tick buys: an exact key frame must not land one ulp below itself.
    for frame in [0.0f64, 35.0, 85.0, 119.0] {
        assert_eq!(ambient::ambient_channel_frame(frame)?, frame as f32);
    }
    // One whole tick below key 35 is below it, not equal to it.
    let below = 35.0 - 1.0 / map_scene::DAY_FRAME_TICKS;
    assert!(ambient::ambient_channel_frame(below)? < 35.0);
    // The engine's own value is a modulus, so a frame outside the day wraps.
    assert_eq!(ambient::ambient_channel_frame(map_scene::DAY_FRAMES)?, 0.0);
    assert_eq!(
        ambient::ambient_channel_frame(map_scene::DAY_FRAMES + 35.0)?,
        35.0
    );
    assert_eq!(ambient::ambient_channel_frame(-1.0)?, 119.0);
    assert!(ambient::ambient_channel_frame(f64::NAN).is_err());
    Ok(())
}

#[test]
fn the_channel_overwrites_the_seed_at_the_requested_frame() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.25, 0.5, 0.75], 0x0000_010b)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;
    let limits = lycoris_formats::fas::Limits::default();
    let resolve = |frame: f64, bytes: &[u8]| -> io::Result<MapAmbient> {
        let sample = ambient::sample_day_channels(Some(bytes), 16, limits, frame)?;
        MapAmbient::resolve_with_channel(
            seed.clone(),
            ambient::day_writer(Some(bytes), 16, limits)?,
            &[],
            frame,
            sample,
        )
    };

    let vector = slot4(
        120.0,
        &[ambient_colour_channel([0.1, 0.2, -0.5], [0.8, 0.9, 1.0])],
    );
    assert!(matches!(
        ambient::day_writer(Some(&vector), 16, limits)?,
        DayWriter::Present { .. }
    ));
    let at_zero = resolve(0.0, &vector)?;
    assert_eq!(at_zero.source, AmbientSource::DayChannel);
    assert!(at_zero.engine_derived());
    assert_eq!(at_zero.manager_310, [0.1, 0.2, 0.0, 1.0]);
    assert_eq!(at_zero.seed_310, [0.25, 0.5, 0.75, 1.0]);
    let at_sixty = resolve(60.0, &vector)?;
    assert_eq!(at_sixty.manager_310, [0.8, 0.9, 1.0, 1.0]);
    assert_eq!(
        at_sixty.channel.as_ref().map(|sample| sample.frame),
        Some(60.0)
    );
    // The same package at a different frame is a different manager state, and
    // the seed underneath it never moves.
    assert_ne!(at_zero.manager_310, at_sixty.manager_310);
    assert_eq!(at_zero.seed_310, at_sixty.seed_310);

    // Type 0x50 on lane 1: one lane patched over the seed, the rest standing.
    let lane = slot4(
        120.0,
        &[Channel::new(0x50, 2, floats(&[0.0, 0.125, 60.0, 0.375])).axis(1)],
    );
    let patched = resolve(0.0, &lane)?;
    assert_eq!(patched.source, AmbientSource::DayChannel);
    assert_eq!(patched.manager_310, [0.25, 0.125, 0.75, 1.0]);
    assert_eq!(
        patched.channel.map(|sample| sample.lanes),
        Some([None, Some(0.125), None])
    );
    Ok(())
}

/// A channel the sampler refuses keeps the seed and keeps the report row: the
/// value is not engine state, and the refusal names why. Wrap nibble 6 needs
/// the controller's runtime complement point, which no file carries.
#[test]
fn a_refused_channel_keeps_the_seed_and_stays_undecoded() -> io::Result<()> {
    let package = fss_package(&[record_bytes([0.25, 0.5, 0.75], 0x0000_010b)]);
    let segments = lycoris_formats::chain::segments(&package, 16)?;
    let seed = ambient::seed_from_package(&segments, 64, 64)?;
    let limits = lycoris_formats::fas::Limits::default();

    let mut body = floats(&[0.1, 0.2, 0.3, 10.0]);
    body.extend_from_slice(&floats(&[0.0; 8]));
    body.extend_from_slice(&floats(&[0.8, 0.9, 1.0, 60.0]));
    body.extend_from_slice(&floats(&[0.0; 8]));
    let refused = slot4(120.0, &[Channel::new(0x4f, 2, body).modes(6, 6)]);
    let sample = ambient::sample_day_channels(Some(&refused), 16, limits, 0.0)?
        .ok_or_else(|| io::Error::other("the refused package carries no ambient channel"))?;
    assert_eq!(sample.refusals.len(), 1);
    assert_eq!(sample.refusals.first().map(|row| row.type_id), Some(0x4f));
    assert!(!sample.accepted());
    let map = MapAmbient::resolve_with_channel(
        seed,
        ambient::day_writer(Some(&refused), 16, limits)?,
        &[],
        0.0,
        Some(sample),
    )?;
    assert_eq!(map.source, AmbientSource::DayClockUndecoded);
    assert!(!map.engine_derived());
    assert_eq!(map.manager_310, [0.25, 0.5, 0.75, 1.0]);
    assert!(map.summary().contains("REFUSED"));

    // Nothing to sample is not a refusal. No slot 4, and a slot 4 with no
    // ambient channel, both return `None` and leave `day_writer` to speak.
    assert_eq!(ambient::sample_day_channels(None, 16, limits, 0.0)?, None);
    let plain = slot4(
        120.0,
        &[Channel::new(10, 2, floats(&[0.0, 0.0, 60.0, 1.0]))],
    );
    assert_eq!(
        ambient::sample_day_channels(Some(&plain), 16, limits, 0.0)?,
        None
    );
    let held = MapAmbient::resolve_with_channel(
        AmbientSeed::default(),
        ambient::day_writer(Some(&plain), 16, limits)?,
        &[],
        0.0,
        None,
    )?;
    assert_eq!(held.source, AmbientSource::Constructed);
    assert!(held.engine_derived());
    Ok(())
}

/// Map 6 has keys at 0, 30, 35, 85, 92 and 119. Frame zero must exactly reproduce the archive's
/// opcode-4 seed; frames 35 and 85 sample the peak keys. Requires LYCORIS_GAME_PATH.
#[test]
fn map_six_resolves_its_ambient_from_the_channel_at_each_day_frame() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let Some(file) = map_file(source.as_ref(), 6)? else {
        println!("skipped: map 6 is absent from this source");
        return Ok(());
    };
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut vfs = Vfs::new(source.as_ref(), limit);
    let scene: Address = format!("{}/3~0", file.disk.0).parse()?;
    let slot_four: Address = format!("{}/4~0", file.disk.0).parse()?;
    let scene_bytes = vfs.read(&scene)?;
    let animation_bytes = vfs.read(&slot_four)?;
    let segments = lycoris_formats::chain::segments(&scene_bytes, 65536)?;
    let seed = ambient::seed_from_package(&segments, 65536, 65536)?;
    let limits = lycoris_formats::fas::Limits::default();
    assert!(matches!(
        ambient::day_writer(Some(&animation_bytes), 65536, limits)?,
        DayWriter::Present { .. }
    ));

    let seed_310 = seed.manager_310()?;
    let mut resolved = Vec::new();
    for frame in [0.0f64, 35.0, 85.0] {
        let sample = ambient::sample_day_channels(Some(&animation_bytes), 65536, limits, frame)?;
        let map = MapAmbient::resolve_with_channel(
            seed.clone(),
            ambient::day_writer(Some(&animation_bytes), 65536, limits)?,
            &[],
            frame,
            sample,
        )?;
        println!("map 6 day frame {frame}: {}", map.summary());
        assert_eq!(map.source, AmbientSource::DayChannel);
        assert!(map.engine_derived(), "day frame {frame} is engine state");
        assert_eq!(map.manager_310[3], 1.0, "the handlers write three floats");
        resolved.push(map.manager_310);
    }
    assert_eq!(
        resolved.first().copied(),
        Some(seed_310),
        "frame 0 must reproduce the opcode-4 seed exactly"
    );
    // 35 and 85 are the channel's peak keys and are brighter on every lane.
    for peak in resolved.iter().skip(1) {
        for lane in 0..3 {
            assert!(
                peak[lane] > seed_310[lane],
                "peak lane {lane} {} is not above the seed {}",
                peak[lane],
                seed_310[lane]
            );
        }
    }
    assert_eq!(resolved.get(1), resolved.get(2), "both peak keys agree");
    Ok(())
}
