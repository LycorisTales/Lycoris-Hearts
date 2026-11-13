//! Synthetic FAS/HFAS fixtures built in memory.
use lycoris_formats::fas::{Animation, ControllerClass, HFAS_VERSION, Keys, Limits, parse};
use std::{borrow::Cow, io};

/// Type ids chosen so each names exactly one controller class in the engine's
/// 337-entry table: see the table in the module documentation.
const VECTOR_HERMITE: i16 = 0;
const QUATERNION_LINEAR: i16 = 4;
const FLOAT_LINEAR: i16 = 10;
const LINK_SINGLE: i16 = 25;
const LOOK_AT: i16 = 27;
/// The morph triple, whose parameter kind 2 consumes a 16-byte target block.
const MORPH_HERMITE: i16 = 64;
/// Payload `+0x12`..`+0x20`, preserved verbatim by the reader.
const HEADER_UNKNOWN: [u8; 14] = [8, 7, 6, 5, 4, 3, 2, 1, 9, 10, 11, 12, 13, 14];

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

#[test]
fn owned_animation_preserves_all_fields_after_source_drop() -> io::Result<()> {
    let mut morph = ChannelSpec::new(MORPH_HERMITE, 1, {
        let mut bytes = vec![0xaa; 16];
        bytes.extend(floats(&[0.0, -0.0, 1.5, -2.0]));
        bytes
    });
    morph.parameter_kind = 2;
    morph.spare = 8;
    let mut named = ChannelSpec::new(LINK_SINGLE, 1, b"Name\0\0\0\0\0\0\0\0\0\0\0\0".to_vec());
    named.parameter_kind = 1;
    let mut look = ChannelSpec::new(LOOK_AT, 1, {
        let mut bytes = b"Target\0\0\0\0\0\0\0\0\0\0".to_vec();
        bytes.extend(3i32.to_le_bytes());
        bytes.extend((-4i32).to_le_bytes());
        bytes
    });
    look.parameter_kind = 1;
    let source = PackageSpec::new(vec![TrackSpec::new("owned", vec![morph, named, look])]).bytes();
    let independent_source = source.clone();
    let parsed = decode(&source)?;
    let Keys::Float(keys) = &parsed.tracks[0].channels[0].keys else {
        return Err(invalid("missing float keys"));
    };
    let numeric_allocation = keys.as_ptr();
    let owned = lycoris_formats::fas::OwnedAnimation::try_from_animation(parsed, 1 << 20)?
        .ok_or_else(|| invalid("small fixture exceeded owned budget"))?;
    drop(source);
    let animation = owned.animation();
    assert_eq!(animation, &decode(&independent_source)?);
    let Keys::Float(keys) = &animation.tracks[0].channels[0].keys else {
        return Err(invalid("owned float keys missing"));
    };
    assert_eq!(
        keys.as_ptr(),
        numeric_allocation,
        "numeric key storage moves without redecoding"
    );
    for track in &animation.tracks {
        assert!(matches!(track.name, Cow::Owned(_)));
        for channel in &track.channels {
            assert!(matches!(channel.parameter, Cow::Owned(_)));
            assert!(matches!(channel.spare, Cow::Owned(_)));
            assert!(matches!(channel.data, Cow::Owned(_)));
            match &channel.keys {
                Keys::Named(keys) => {
                    assert!(keys.iter().all(|key| matches!(key.name, Cow::Owned(_))))
                }
                Keys::LookAt(block) => assert!(matches!(block.name, Cow::Owned(_))),
                _ => {}
            }
        }
    }
    assert!(owned.retained_bytes() > source_bytes_in_owned(animation));
    assert!(owned.retained_bytes() <= 1 << 20);
    assert!(
        lycoris_formats::fas::OwnedAnimation::try_from_animation(
            decode(&independent_source)?,
            owned.retained_bytes() - 1,
        )?
        .is_none()
    );
    assert!(
        lycoris_formats::fas::OwnedAnimation::try_from_animation(decode(&independent_source)?, 0,)?
            .is_none()
    );
    assert_eq!(
        decode(&independent_source)?,
        *animation,
        "budget deferral leaves ordinary parse available"
    );
    Ok(())
}

fn source_bytes_in_owned(animation: &Animation<'_>) -> usize {
    animation
        .tracks
        .iter()
        .map(|track| {
            track.name.len()
                + track
                    .channels
                    .iter()
                    .map(|channel| {
                        channel.parameter.len() + channel.spare.len() + channel.data.len()
                    })
                    .sum::<usize>()
        })
        .sum()
}

#[derive(Clone)]
struct ChannelSpec {
    before: u8,
    after: u8,
    axis: u8,
    slot: u8,
    type_id: i16,
    key_count: i16,
    per_object_flag: u8,
    parameter_kind: u8,
    body: Vec<u8>,
    spare: usize,
}
impl ChannelSpec {
    fn new(type_id: i16, key_count: i16, body: Vec<u8>) -> Self {
        Self {
            before: 0,
            after: 0,
            axis: 0,
            slot: 0,
            type_id,
            key_count,
            per_object_flag: 0,
            parameter_kind: 0,
            body,
            spare: 0,
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x10];
        record[0] = self.before;
        record[1] = self.after;
        record[2] = self.axis;
        record[3] = self.slot;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(&self.key_count.to_le_bytes());
        record[0x0c] = self.per_object_flag;
        record[0x0d] = self.parameter_kind;
        record[0x0e..0x10].copy_from_slice(&0x4321u16.to_le_bytes());
        record.extend_from_slice(&self.body);
        record.resize(record.len() + self.spare, 0);
        let size = record.len() as u32;
        record[8..12].copy_from_slice(&size.to_le_bytes());
        record
    }
}

struct TrackSpec {
    name: &'static str,
    flags: u32,
    channels: Vec<ChannelSpec>,
    /// Written into the record instead of the real channel count when set.
    declared_channels: Option<i16>,
}
impl TrackSpec {
    fn new(name: &'static str, channels: Vec<ChannelSpec>) -> Self {
        Self {
            name,
            flags: 0,
            channels,
            declared_channels: None,
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x20];
        let name = self.name.as_bytes();
        record[..name.len()].copy_from_slice(name);
        record[0x10..0x14].copy_from_slice(&self.flags.to_le_bytes());
        let count = self.declared_channels.unwrap_or(self.channels.len() as i16);
        record[0x14..0x16].copy_from_slice(&count.to_le_bytes());
        record[0x16..0x18].copy_from_slice(&0x9a9bu16.to_le_bytes());
        record[0x18..0x1c].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        record[0x1c..0x20].copy_from_slice(&0x0bad_f00du32.to_le_bytes());
        for channel in &self.channels {
            record.extend_from_slice(&channel.bytes());
        }
        record
    }
}

struct PackageSpec {
    tracks: Vec<TrackSpec>,
    duration: f32,
    controller_count: u32,
    version: u32,
    flags: [u8; 2],
    /// Overrides the track-offset table; used for out-of-range offset fixtures.
    offsets: Option<Vec<u32>>,
    /// Overrides the declared track count without resizing the table.
    declared_tracks: Option<u32>,
}
impl PackageSpec {
    fn new(tracks: Vec<TrackSpec>) -> Self {
        Self {
            tracks,
            duration: 30.0,
            controller_count: 7,
            version: HFAS_VERSION,
            flags: [1, 2],
            offsets: None,
            declared_tracks: None,
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        for track in &self.tracks {
            offsets.push((16 + body.len()) as u32);
            body.extend_from_slice(&track.bytes());
        }
        let offsets = self.offsets.clone().unwrap_or(offsets);
        let mut header = vec![0u8; 0x20];
        let declared = self.declared_tracks.unwrap_or(offsets.len() as u32);
        header[0..4].copy_from_slice(&declared.to_le_bytes());
        header[4..8].copy_from_slice(&self.controller_count.to_le_bytes());
        header[8..12].copy_from_slice(&self.version.to_le_bytes());
        header[12..16].copy_from_slice(&self.duration.to_le_bytes());
        header[0x10] = self.flags[0];
        header[0x11] = self.flags[1];
        header[0x12..0x20].copy_from_slice(&HEADER_UNKNOWN);
        for offset in &offsets {
            header.extend_from_slice(&offset.to_le_bytes());
        }
        chain(&[(*b"FAS\0", body), (*b"HFAS", header)])
    }
}

fn chain(segments: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut previous = 0u32;
    for (index, (magic, payload)) in segments.iter().enumerate() {
        let length = (payload.len() + 16) as u32;
        let next = if index + 1 == segments.len() {
            0
        } else {
            length
        };
        out.extend_from_slice(magic);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&previous.to_le_bytes());
        out.extend_from_slice(&next.to_le_bytes());
        out.extend_from_slice(payload);
        previous = length;
    }
    out
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn decode(package: &[u8]) -> io::Result<Animation<'_>> {
    parse(package, 64, Limits::default())?.ok_or_else(|| invalid("package carries no HFAS"))
}

fn only_channel<'a>(
    animation: &'a Animation<'a>,
) -> io::Result<&'a lycoris_formats::fas::Channel<'a>> {
    animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))
}

#[test]
fn parameter_block_and_spare_block_bracket_the_key_window() -> io::Result<()> {
    // Fire Cell's morph shape: type 64, five keys, record size 112. Sixteen of
    // those bytes are the morph-target parameter the engine consumes before the
    // keys, not a leading spare key block.
    let mut morph = ChannelSpec::new(MORPH_HERMITE, 5, {
        let mut body = vec![0xaau8; 16];
        for time in [0.0f32, 14.0, 37.0, 47.0, 60.0] {
            body.extend_from_slice(&floats(&[time, 1.0, 0.0, 0.0]));
        }
        body
    });
    morph.parameter_kind = 2;
    let package = PackageSpec::new(vec![TrackSpec::new("morph", vec![morph])]).bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.size, 112);
    assert_eq!(channel.parameter.as_ref(), [0xaa; 16]);
    assert_eq!(channel.keys.times(), [0.0, 14.0, 37.0, 47.0, 60.0]);
    assert!(channel.spare.is_empty());

    // Map 740's street-lamp shape: an emit-rate float channel with no parameter
    // block and one spare key-sized block after the keys, which the engine never
    // reads. The keys are the leading window.
    let mut lamp = ChannelSpec::new(91, 5, {
        let mut body = Vec::new();
        for time in [0.0f32, 1.0, 75.0, 137.0, 151.0] {
            body.extend_from_slice(&floats(&[time, 2.0]));
        }
        body
    });
    lamp.spare = 8;
    let package = PackageSpec::new(vec![TrackSpec::new("EVA_Plight01", vec![lamp])]).bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::FloatLinear));
    assert_eq!(channel.size, 0x10 + 40 + 8);
    assert!(channel.parameter.is_empty());
    assert_eq!(channel.keys.times(), [0.0, 1.0, 75.0, 137.0, 151.0]);
    assert_eq!(channel.spare.len(), 8);

    // A slot byte of 0xF0..=0xF3 consumes a collision-object name instead.
    let mut collision = ChannelSpec::new(FLOAT_LINEAR, 1, {
        let mut body = b"Ground\0\0\0\0\0\0\0\0\0\0".to_vec();
        body.extend_from_slice(&floats(&[0.0, 1.0]));
        body
    });
    collision.slot = 0xf1;
    let package = PackageSpec::new(vec![TrackSpec::new("floor", vec![collision])]).bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(&channel.parameter[..6], b"Ground");
    assert_eq!(channel.keys.times(), [0.0]);
    Ok(())
}

#[test]
fn malformed_packages_fail_with_invalid_data_and_never_panic() -> io::Result<()> {
    let good = PackageSpec::new(vec![TrackSpec::new(
        "ok",
        vec![ChannelSpec::new(FLOAT_LINEAR, 2, floats(&[0., 1., 2., 3.]))],
    )])
    .bytes();
    assert!(decode(&good).is_ok());

    let is_invalid = |package: &[u8]| {
        matches!(
            parse(package, 64, Limits::default()),
            Err(ref e) if e.kind() == io::ErrorKind::InvalidData
        )
    };

    // Unsupported version.
    let mut spec = PackageSpec::new(vec![TrackSpec::new("v", vec![])]);
    spec.version = 8;
    assert!(is_invalid(&spec.bytes()));

    // Track table truncated: more tracks declared than the table holds.
    let mut spec = PackageSpec::new(vec![TrackSpec::new("t", vec![])]);
    spec.declared_tracks = Some(64);
    assert!(is_invalid(&spec.bytes()));

    // Track offset outside the package.
    let mut spec = PackageSpec::new(vec![TrackSpec::new("t", vec![])]);
    spec.offsets = Some(vec![0xffff_ff00]);
    assert!(is_invalid(&spec.bytes()));
    let mut spec = PackageSpec::new(vec![TrackSpec::new("t", vec![])]);
    spec.offsets = Some(vec![u32::MAX]);
    assert!(is_invalid(&spec.bytes()));

    // Key count larger than the record can hold at the class stride.
    let mut spec = PackageSpec::new(vec![TrackSpec::new(
        "stride",
        vec![ChannelSpec::new(FLOAT_LINEAR, 64, floats(&[0., 1.]))],
    )]);
    spec.duration = 1.0;
    assert!(is_invalid(&spec.bytes()));
    assert!(is_invalid(
        &PackageSpec::new(vec![TrackSpec::new(
            "stride",
            vec![ChannelSpec::new(
                VECTOR_HERMITE,
                i16::MAX,
                floats(&[0.; 12])
            )],
        )])
        .bytes()
    ));

    // A quaternion channel carrying a 16-byte key: the class fixes the stride,
    // so an undersized record is a rejection, not a re-inference.
    assert!(is_invalid(
        &PackageSpec::new(vec![TrackSpec::new(
            "q",
            vec![ChannelSpec::new(QUATERNION_LINEAR, 1, floats(&[0.; 4]))],
        )])
        .bytes()
    ));

    // A channel record smaller than its own header cannot advance the cursor.
    let mut zero = ChannelSpec::new(FLOAT_LINEAR, 1, floats(&[0., 1.]));
    zero.body.clear();
    let mut record = zero.bytes();
    record[8..12].copy_from_slice(&0u32.to_le_bytes());
    let mut track = TrackSpec::new("zero", vec![]);
    track.declared_channels = Some(1);
    let mut package = PackageSpec::new(vec![track]).bytes();
    let insert = 16 + 0x20;
    package.splice(insert..insert, record.iter().copied());
    assert!(parse(&package, 64, Limits::default()).is_err());

    // Declared channels the record does not carry.
    let mut track = TrackSpec::new("short", vec![]);
    track.declared_channels = Some(4);
    assert!(is_invalid(&PackageSpec::new(vec![track]).bytes()));

    // Budgets.
    let limits = Limits {
        tracks: 0,
        ..Limits::default()
    };
    assert!(
        matches!(parse(&good, 64, limits), Err(ref e) if e.kind() == io::ErrorKind::InvalidData)
    );
    let limits = Limits {
        channels: 0,
        ..Limits::default()
    };
    assert!(
        matches!(parse(&good, 64, limits), Err(ref e) if e.kind() == io::ErrorKind::InvalidData)
    );
    let limits = Limits {
        keys: 1,
        ..Limits::default()
    };
    assert!(
        matches!(parse(&good, 64, limits), Err(ref e) if e.kind() == io::ErrorKind::InvalidData)
    );

    // Every truncation of a valid package must fail cleanly rather than panic.
    for length in 0..good.len() {
        let _ = parse(&good[..length], 64, Limits::default());
    }
    // Every single-byte corruption of the header region must fail cleanly too.
    let header_start = good.len() - 0x24 - 16;
    for index in header_start..good.len() {
        let mut damaged = good.clone();
        damaged[index] ^= 0xff;
        let _ = parse(&damaged, 64, Limits::default());
    }
    Ok(())
}

/// CSafController::CreateControllers (USA 22AAF0): only an `HFAS` segment of
/// version 9 creates controllers; maps 78, 95, 334..338, 469..488, 681 and
/// 741 carry version 8 in slot 4.
#[test]
fn only_an_hfas_version_nine_creates_controllers() -> io::Result<()> {
    let current = PackageSpec::new(Vec::new()).bytes();
    assert!(lycoris_formats::fas::creates_controllers(&current, 64)?);
    let mut older = PackageSpec::new(Vec::new());
    older.version = 8;
    assert!(!lycoris_formats::fas::creates_controllers(
        &older.bytes(),
        64
    )?);
    let without = chain(&[(*b"FAS\0", vec![0; 16])]);
    assert!(!lycoris_formats::fas::creates_controllers(&without, 64)?);
    Ok(())
}
