//! `lycoris_render::ambient`: the FSS opcode-4 record inside a real chain, the
//! world-clock band an explicit day frame selects, and the manager ambient the
//! two compose into.
use lycoris_render::{
    ambient::{self, AmbientSeed, AmbientSource, DayWriter, MapAmbient, RECORD_BYTES},
    map_scene::{self, DayBand, DaySchedule},
};
use std::io;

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
