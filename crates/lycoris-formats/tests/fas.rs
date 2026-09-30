//! Synthetic FAS/HFAS fixtures built in memory.
use lycoris_formats::fas::{
    Animation, ControllerClass, HFAS_VERSION, Keys, Limits, OutOfRange, parse, parse_with_header,
};
use std::{borrow::Cow, io};

/// Type ids chosen so each names exactly one controller class in the engine's
/// 337-entry table: see the table in the module documentation.
const VECTOR_LINEAR: i16 = 1;
const VECTOR_HERMITE: i16 = 0;
const QUATERNION_LINEAR: i16 = 4;
const QUATERNION_HERMITE: i16 = 3;
const SQUAD: i16 = 6;
const FLOAT_LINEAR: i16 = 10;
const FLOAT_HERMITE: i16 = 11;
const LINK_SINGLE: i16 = 25;
const LINK_LIST: i16 = 26;
const LOOK_AT: i16 = 27;
const COMP_ROT: i16 = 309;
const LOW_COMP_ROT: i16 = 336;
const NO_CONTROLLER: i16 = 84;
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
fn header_track_table_and_record_fields_are_preserved() -> io::Result<()> {
    let mut track = TrackSpec::new(
        "Bip01",
        vec![ChannelSpec::new(
            FLOAT_LINEAR,
            2,
            floats(&[0.0, 1.0, 30.0, 4.0]),
        )],
    );
    track.flags = 0x11;
    let mut spec = PackageSpec::new(vec![
        track,
        TrackSpec::new("MoveBox", vec![ChannelSpec::new(NO_CONTROLLER, 3, vec![])]),
    ]);
    spec.duration = 112.5;
    spec.controller_count = 42;
    let package = spec.bytes();
    let animation = decode(&package)?;
    assert_eq!(animation.version, HFAS_VERSION);
    assert_eq!(animation.track_count, 2);
    assert_eq!(animation.controller_count, 42);
    assert_eq!(animation.duration, 112.5);
    assert_eq!(animation.flags, [1, 2]);
    assert_eq!(animation.header_unknown, HEADER_UNKNOWN);
    assert_eq!(animation.track_offsets.first().copied(), Some(16));
    assert_eq!(animation.header_offset, package.len() - 0x28);
    let first = animation
        .tracks
        .first()
        .ok_or_else(|| invalid("missing track"))?;
    assert_eq!(first.name_bytes(), b"Bip01");
    assert_eq!(first.name.len(), 0x10);
    assert_eq!(first.name_hash, 0xdead_beef);
    assert_eq!(first.unknown_16, 0x9a9b);
    assert_eq!(first.unknown_1c, 0x0bad_f00d);
    assert!(first.script_only());
    assert_eq!(animation.channel_count(), 2);
    assert_eq!(animation.last_key_frame(), 30.0);
    // Type id 84 has no controller at all; the channel is kept, not dropped.
    let second = animation
        .tracks
        .get(1)
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("missing second channel"))?;
    assert_eq!(second.class, Some(ControllerClass::NoController));
    assert_eq!(second.keys, Keys::Undecoded);
    assert!(
        !animation
            .tracks
            .get(1)
            .ok_or_else(|| invalid("missing track"))?
            .script_only()
    );
    Ok(())
}

#[test]
fn vector_classes_read_time_from_the_fourth_lane() -> io::Result<()> {
    let linear = floats(&[1.0, 2.0, 3.0, 10.0, 4.0, 5.0, 6.0, 20.0]);
    let package = PackageSpec::new(vec![TrackSpec::new(
        "v",
        vec![ChannelSpec::new(VECTOR_LINEAR, 2, linear)],
    )])
    .bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::VectorLinear));
    let Keys::Vector(keys) = &channel.keys else {
        return Err(invalid("expected vector keys"));
    };
    assert_eq!(keys[0].value, [1.0, 2.0, 3.0]);
    assert_eq!(keys[0].time, 10.0);
    assert_eq!(keys[1].time, 20.0);
    assert!(keys[0].tangent_in.is_none() && keys[0].tangent_out.is_none());
    assert!(channel.spare.is_empty());

    let mut hermite = floats(&[7.0, 8.0, 9.0, 40.0]);
    hermite.extend_from_slice(&floats(&[0.1, 0.2, 0.3, 0.4]));
    hermite.extend_from_slice(&floats(&[0.5, 0.6, 0.7, 0.8]));
    let package = PackageSpec::new(vec![TrackSpec::new(
        "V",
        vec![ChannelSpec::new(VECTOR_HERMITE, 1, hermite)],
    )])
    .bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::VectorHermite));
    let Keys::Vector(keys) = &channel.keys else {
        return Err(invalid("expected vector keys"));
    };
    assert_eq!(keys[0].value, [7.0, 8.0, 9.0]);
    assert_eq!(keys[0].time, 40.0);
    assert_eq!(keys[0].tangent_in, Some([0.1, 0.2, 0.3, 0.4]));
    assert_eq!(keys[0].tangent_out, Some([0.5, 0.6, 0.7, 0.8]));
    Ok(())
}

#[test]
fn float_classes_read_time_first() -> io::Result<()> {
    let package = PackageSpec::new(vec![TrackSpec::new(
        "f",
        vec![
            ChannelSpec::new(
                FLOAT_LINEAR,
                4,
                floats(&[0., 0., 12., 1., 79., 1., 99., 0.]),
            ),
            ChannelSpec::new(FLOAT_HERMITE, 1, floats(&[5.0, 6.0, -1.0, 2.0])),
        ],
    )])
    .bytes();
    let animation = decode(&package)?;
    let track = animation
        .tracks
        .first()
        .ok_or_else(|| invalid("missing track"))?;
    let Keys::Float(linear) = &track.channels[0].keys else {
        return Err(invalid("expected float keys"));
    };
    assert_eq!(
        linear.iter().map(|k| (k.time, k.value)).collect::<Vec<_>>(),
        [(0., 0.), (12., 1.), (79., 1.), (99., 0.)]
    );
    assert!(linear[0].tangent_in.is_none());
    let Keys::Float(hermite) = &track.channels[1].keys else {
        return Err(invalid("expected float keys"));
    };
    assert_eq!(hermite[0].time, 5.0);
    assert_eq!(hermite[0].value, 6.0);
    assert_eq!(hermite[0].tangent_in, Some(-1.0));
    assert_eq!(hermite[0].tangent_out, Some(2.0));
    Ok(())
}

#[test]
fn quaternion_and_squad_layouts_differ_in_stride() -> io::Result<()> {
    let mut key = floats(&[3.0, 0.25, 0.75]);
    key.extend_from_slice(&0xfeed_face_u32.to_le_bytes());
    key.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 1.0]));
    let package = PackageSpec::new(vec![TrackSpec::new(
        "q",
        vec![
            ChannelSpec::new(QUATERNION_LINEAR, 1, key.clone()),
            ChannelSpec::new(QUATERNION_HERMITE, 1, key.clone()),
        ],
    )])
    .bytes();
    let animation = decode(&package)?;
    let track = animation
        .tracks
        .first()
        .ok_or_else(|| invalid("missing track"))?;
    for channel in &track.channels {
        assert_eq!(channel.size, 0x10 + 32);
        let Keys::Quaternion(keys) = &channel.keys else {
            return Err(invalid("expected quaternion keys"));
        };
        assert_eq!(keys[0].time, 3.0);
        assert_eq!(keys[0].tangent_in, 0.25);
        assert_eq!(keys[0].tangent_out, 0.75);
        assert_eq!(keys[0].unknown_0c, 0xfeed_face);
        assert_eq!(keys[0].value, [0.0, 0.0, 0.0, 1.0]);
    }
    // The squad control point is 48 bytes: the same 32 plus a second quad.
    let mut squad = key.clone();
    squad.extend_from_slice(&floats(&[1.0, 2.0, 3.0, 4.0]));
    let package = PackageSpec::new(vec![TrackSpec::new(
        "S",
        vec![ChannelSpec::new(SQUAD, 1, squad)],
    )])
    .bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::Squad));
    assert_eq!(ControllerClass::Squad.key_stride(), Some(48));
    let Keys::Squad(keys) = &channel.keys else {
        return Err(invalid("expected squad keys"));
    };
    assert_eq!(keys[0].value, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(keys[0].auxiliary, [1.0, 2.0, 3.0, 4.0]);
    assert!(channel.spare.is_empty());
    Ok(())
}

#[test]
fn compressed_rotation_classes_recover_w_from_unit_length() -> io::Result<()> {
    let mut body = Vec::new();
    for value in [16384i16, 0, 0, 7] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    let package = PackageSpec::new(vec![TrackSpec::new(
        "C",
        vec![ChannelSpec::new(COMP_ROT, 1, body)],
    )])
    .bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::CompRot));
    let Keys::CompRot(keys) = &channel.keys else {
        return Err(invalid("expected compressed rotation keys"));
    };
    assert_eq!(keys[0].components, [16384, 0, 0]);
    assert_eq!(keys[0].time, 7);
    let quaternion = keys[0].quaternion();
    assert_eq!(quaternion[0], 0.5);
    assert!((quaternion[3] - 0.75f32.sqrt()).abs() < 1e-6);

    // Twelve bytes: four little-endian signed 24-bit fields, frame last.
    let body = [
        0x00, 0x00, 0x40, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x00,
    ];
    let package = PackageSpec::new(vec![TrackSpec::new(
        "c",
        vec![ChannelSpec::new(LOW_COMP_ROT, 1, body.to_vec())],
    )])
    .bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.class, Some(ControllerClass::LowCompRot));
    assert_eq!(ControllerClass::LowCompRot.key_stride(), Some(12));
    let Keys::LowCompRot(keys) = &channel.keys else {
        return Err(invalid("expected low compressed rotation keys"));
    };
    assert_eq!(keys[0].components, [0x0040_0000, -1, 0]);
    assert_eq!(keys[0].time, 13);
    assert_eq!(keys[0].time_frames(), 13.0);
    assert!((keys[0].quaternion()[0] - 0.5).abs() < 1e-6);
    Ok(())
}

#[test]
fn name_control_points_follow_the_parameter_kind_one_paths() -> io::Result<()> {
    let mut single = ChannelSpec::new(LINK_SINGLE, 1, b"Bip01 Head\0\0\0\0\0\0".to_vec());
    single.parameter_kind = 1;
    let mut list = ChannelSpec::new(LINK_LIST, 2, {
        let mut body = floats(&[4.0]);
        body.extend_from_slice(b"Alpha\0\0\0\0\0\0\0\0\0\0\0");
        body.extend_from_slice(&floats(&[9.0]));
        body.extend_from_slice(b"Beta\0\0\0\0\0\0\0\0\0\0\0\0");
        body
    });
    list.parameter_kind = 1;
    let mut look = ChannelSpec::new(LOOK_AT, 1, {
        let mut body = b"Target\0\0\0\0\0\0\0\0\0\0".to_vec();
        body.extend_from_slice(&3i32.to_le_bytes());
        body.extend_from_slice(&(-4i32).to_le_bytes());
        body
    });
    look.parameter_kind = 1;
    let package = PackageSpec::new(vec![TrackSpec::new("links", vec![single, list, look])]).bytes();
    let animation = decode(&package)?;
    let track = animation
        .tracks
        .first()
        .ok_or_else(|| invalid("missing track"))?;
    let Keys::Named(single) = &track.channels[0].keys else {
        return Err(invalid("expected named keys"));
    };
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].time, 0.0);
    assert_eq!(&single[0].name[..10], b"Bip01 Head");
    let Keys::Named(list) = &track.channels[1].keys else {
        return Err(invalid("expected named keys"));
    };
    assert_eq!(list.iter().map(|k| k.time).collect::<Vec<_>>(), [4.0, 9.0]);
    assert_eq!(&list[1].name[..4], b"Beta");
    let Keys::LookAt(look) = &track.channels[2].keys else {
        return Err(invalid("expected look-at block"));
    };
    assert_eq!(&look.name[..6], b"Target");
    assert_eq!(look.values, [3, -4]);
    Ok(())
}

#[test]
fn out_of_range_modes_use_the_low_nibble_of_each_byte() -> io::Result<()> {
    let mut channel = ChannelSpec::new(FLOAT_LINEAR, 1, floats(&[0.0, 1.0]));
    channel.before = 0x50;
    channel.after = 0x35;
    channel.axis = 2;
    channel.slot = 10;
    channel.per_object_flag = 1;
    let package = PackageSpec::new(vec![TrackSpec::new("modes", vec![channel])]).bytes();
    let animation = decode(&package)?;
    let channel = only_channel(&animation)?;
    assert_eq!(channel.raw_out_of_range, [0x50, 0x35]);
    assert_eq!(channel.out_of_range_before(), OutOfRange::Clamp);
    assert_eq!(channel.out_of_range_after(), OutOfRange::Wrap(5));
    assert_eq!(channel.per_object_flag, 1);
    assert_eq!(channel.unknown_0e, [0x21, 0x43]);
    assert_eq!(channel.axis, 2);
    // The section-marker lookup matches slot 10 with a zero axis nibble.
    assert!(!channel.is_section_marker());

    let mut ping = ChannelSpec::new(FLOAT_LINEAR, 1, floats(&[0.0, 1.0]));
    ping.after = 3;
    ping.slot = 10;
    let mut hold = ChannelSpec::new(FLOAT_LINEAR, 1, floats(&[0.0, 1.0]));
    hold.after = 4;
    let package = PackageSpec::new(vec![TrackSpec::new("modes", vec![ping, hold])]).bytes();
    let animation = decode(&package)?;
    let track = animation
        .tracks
        .first()
        .ok_or_else(|| invalid("missing track"))?;
    assert_eq!(track.channels[0].out_of_range_after(), OutOfRange::PingPong);
    assert!(track.channels[0].is_section_marker());
    assert!(!track.channels[1].is_section_marker());
    assert_eq!(
        track.channels[1].out_of_range_after(),
        OutOfRange::HoldLastSegment
    );
    Ok(())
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

#[test]
fn a_chain_without_an_animation_header_is_not_an_error() -> io::Result<()> {
    let package = chain(&[(*b"FPS\0", vec![0u8; 32])]);
    assert!(parse(&package, 64, Limits::default())?.is_none());
    let segments = lycoris_formats::chain::segments(&package, 64)?;
    let header = segments.first().ok_or_else(|| invalid("missing segment"))?;
    assert!(parse_with_header(&package, header, Limits::default()).is_err());
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when `LYCORIS_GAME_PATH` is
/// unset or the named source is absent; game bytes are never copied into the
/// repository, and there is no built-in default source.
#[test]
fn shipped_animation_packages_decode_when_game_data_is_present() -> io::Result<()> {
    use lycoris_formats::{
        chain::segments,
        datacenter::{DataCenter, entity_ids, entity_lookup},
        fas::find_header,
        kods::Kods,
        source::{DEFAULT_READ_LIMIT, open_source},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut decoded = 0usize;
    let mut channels = 0usize;
    'entities: for entity in entity_ids() {
        let Some(location) = entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) if size != 0 => size,
            _ => continue,
        };
        for region in center.regions(entity, size)?.iter().filter(|r| r.kind != 0) {
            for entry in region.entries.iter().filter(|e| e.bytes != 0) {
                if entry.bytes > DEFAULT_READ_LIMIT {
                    continue;
                }
                let data = source.read_range(location.disk, entry.offset, entry.bytes)?;
                let Ok(table) = Kods::parse(&data, 0) else {
                    continue;
                };
                for slot in 0..table.count {
                    let Ok(Some(start)) = table.internal_address(slot) else {
                        continue;
                    };
                    let Some(tail) = data.get(start..) else {
                        continue;
                    };
                    let Ok(chain) = segments(tail, 64) else {
                        continue;
                    };
                    let Some(header) = find_header(&chain) else {
                        continue;
                    };
                    let animation = parse_with_header(tail, header, Limits::default())?;
                    assert!(!animation.tracks.is_empty());
                    for track in &animation.tracks {
                        for channel in &track.channels {
                            // Every shipped type id must name a controller class.
                            assert!(
                                channel.class.is_some(),
                                "type id {} outside the controller table",
                                channel.type_id
                            );
                            // Records are 16-byte aligned; the leftover after the
                            // keys is padding, never an unread control point.
                            assert!(channel.spare.len() < 16);
                            channels += 1;
                        }
                    }
                    decoded += 1;
                    if decoded == 24 {
                        break 'entities;
                    }
                }
            }
        }
    }
    source.validate_revision(&revision)?;
    assert!(
        decoded > 0,
        "no animation package was reachable on the source"
    );
    println!("decoded {decoded} shipped animation packages, {channels} channels");
    Ok(())
}
