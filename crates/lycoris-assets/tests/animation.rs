use lycoris_assets::animation::{
    Refusal, Sample, SampleError, Scratch, rotation_blend, sample_channel, try_sample_channel,
};
use lycoris_formats::fas::{Animation, HFAS_VERSION, Limits, OwnedAnimation, parse};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

fn sample_bits(value: Result<Sample<'_>, SampleError>) -> Result<(u8, Vec<u32>), SampleError> {
    Ok(match value? {
        Sample::Scalar(value) => (0, vec![value.to_bits()]),
        Sample::Vector(value) => (1, value.map(f32::to_bits).to_vec()),
        Sample::Quaternion(value) => (2, value.map(f32::to_bits).to_vec()),
        Sample::Name(name) => (3, name.iter().copied().map(u32::from).collect()),
        Sample::LookAt(block) => (
            4,
            block
                .name
                .iter()
                .copied()
                .map(u32::from)
                .chain(block.values.map(|value| value as u32))
                .collect(),
        ),
    })
}

fn compare_owned_samples(source: Vec<u8>) -> io::Result<()> {
    use lycoris_assets::complement::{ComplementPoint, sample_channel_complement};
    let reference_bytes = source.clone();
    let owned = OwnedAnimation::try_from_animation(decode(&source)?, 64 * 1024 * 1024)?
        .ok_or_else(|| invalid("sample fixture exceeded owned allowance"))?;
    drop(source);
    let point = ComplementPoint {
        position: [1.0, -2.0, -0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
    let mut retained_scratch = Scratch::new();
    retained_scratch.prepare(owned.animation())?;
    for frame in [
        -40.0,
        -10.7,
        -10.0,
        -f32::EPSILON,
        -0.0,
        0.0,
        f32::EPSILON,
        1.0,
        5.0,
        10.0,
        30.0,
        60.0,
        f32::INFINITY,
        f32::NAN,
    ] {
        // Reference intentionally repeats the original parse-and-sample path.
        let fresh = decode(&reference_bytes)?;
        let mut fresh_scratch = Scratch::new();
        fresh_scratch.prepare(&fresh)?;
        assert_eq!(owned.animation().tracks.len(), fresh.tracks.len());
        for (warm_track, cold_track) in owned.animation().tracks.iter().zip(&fresh.tracks) {
            assert_eq!(warm_track.name_bytes(), cold_track.name_bytes());
            assert_eq!(warm_track.channels.len(), cold_track.channels.len());
            for (warm, cold) in warm_track.channels.iter().zip(&cold_track.channels) {
                assert_eq!(
                    sample_bits(try_sample_channel(warm, frame, &mut retained_scratch)),
                    sample_bits(try_sample_channel(cold, frame, &mut fresh_scratch)),
                    "ordinary type {} at {frame:?}",
                    warm.type_id,
                );
                for blend in [0.0, 10.0, 10.7] {
                    assert_eq!(
                        sample_bits(sample_channel_complement(
                            warm,
                            frame,
                            blend,
                            &point,
                            &mut retained_scratch
                        )),
                        sample_bits(sample_channel_complement(
                            cold,
                            frame,
                            blend,
                            &point,
                            &mut fresh_scratch
                        )),
                        "complement type {} at {frame:?}, blend {blend}",
                        warm.type_id,
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn owned_animation_matches_fresh_sample_and_complement_bits() -> io::Result<()> {
    compare_owned_samples(float_linear(5, 2))?;
    compare_owned_samples(float_hermite(6, 1))?;
    let mut compressed = Vec::new();
    let mut low = Vec::new();
    for (components, frame) in [([0i16, 0, 0], 0i16), ([16384, -16384, 0], 10)] {
        for value in components.into_iter().chain([frame]) {
            compressed.extend(value.to_le_bytes());
        }
        for value in components
            .map(|value| i32::from(value) * 256)
            .into_iter()
            .chain([i32::from(frame)])
        {
            low.extend(&value.to_le_bytes()[..3]);
        }
    }
    let mut look = b"target\0\0\0\0\0\0\0\0\0\0".to_vec();
    look.extend(3i32.to_le_bytes());
    look.extend((-4i32).to_le_bytes());
    let mut named = floats(&[0.0]);
    named.extend(b"first\0\0\0\0\0\0\0\0\0\0\0");
    named.extend(floats(&[10.0]));
    named.extend(b"second\0\0\0\0\0\0\0\0\0\0");
    let mut quaternions = Vec::new();
    let mut squad = Vec::new();
    for (time, q) in [
        (0.0, [-0.0, 0.0, 0.0, 1.0]),
        (10.0, [0.0, 0.0, 0.707_106_77, 0.707_106_77]),
    ] {
        let mut key = floats(&[time, 0.0, 0.0, -0.0]);
        key.extend(floats(&q));
        quaternions.extend(&key);
        key.extend(floats(&[0.0, 0.0, 0.0, 1.0]));
        squad.extend(key);
    }
    compare_owned_samples(package(
        30.0,
        &[TrackSpec::new(
            "mixed",
            vec![
                ChannelSpec::new(COMP_ROT, 2, compressed).modes(5, 2),
                ChannelSpec::new(LOW_COMP_ROT, 2, low).modes(6, 3),
                ChannelSpec::new(LOOK_AT, 2, look).names(),
                ChannelSpec::new(LINK_LIST, 2, named).names(),
                ChannelSpec::new(
                    VECTOR_LINEAR_POSITION,
                    2,
                    floats(&[
                        -0.0,
                        f32::INFINITY,
                        f32::from_bits(0x7fc0_1234),
                        0.0,
                        1.0,
                        2.0,
                        3.0,
                        10.0,
                    ]),
                )
                .modes(5, 2),
                ChannelSpec::new(QUATERNION_LINEAR, 2, quaternions.clone()).modes(1, 5),
                ChannelSpec::new(QUATERNION_HERMITE, 2, quaternions).modes(6, 2),
                ChannelSpec::new(SQUAD, 2, squad).modes(6, 6),
                ChannelSpec::new(337, 1, vec![0xde, 0xad, 0xbe, 0xef]),
            ],
        )],
    ))
}

// Type ids chosen so each names exactly one controller class in the engine's
// 337-entry table: 1 vector linear / position, 3 quaternion hermite /
// rotation, 4 quaternion linear / rotation, 6 squad / rotation, 10 float
// linear / per-axis position, 11 float hermite / per-axis position, 26 link,
// 27 look-at, 309 comp-rot, 336 low-comp-rot.
const VECTOR_LINEAR_POSITION: i16 = 1;
const QUATERNION_HERMITE: i16 = 3;
const QUATERNION_LINEAR: i16 = 4;
const SQUAD: i16 = 6;
const FLOAT_LINEAR_AXIS: i16 = 10;
const FLOAT_HERMITE_AXIS: i16 = 11;

const LINK_LIST: i16 = 26;
const LOOK_AT: i16 = 27;
const COMP_ROT: i16 = 309;
const LOW_COMP_ROT: i16 = 336;

struct ChannelSpec {
    before: u8,
    after: u8,
    axis: u8,
    type_id: i16,
    key_count: i16,
    parameter_kind: u8,
    body: Vec<u8>,
}
impl ChannelSpec {
    fn new(type_id: i16, key_count: i16, body: Vec<u8>) -> Self {
        Self {
            before: 1,
            after: 1,
            axis: 0,
            type_id,
            key_count,
            parameter_kind: 0,
            body,
        }
    }
    fn modes(mut self, before: u8, after: u8) -> Self {
        self.before = before;
        self.after = after;
        self
    }
    fn names(mut self) -> Self {
        self.parameter_kind = 1;
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x10];
        record[0] = self.before;
        record[1] = self.after;
        record[2] = self.axis;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(&self.key_count.to_le_bytes());
        record[0x0d] = self.parameter_kind;
        record.extend_from_slice(&self.body);
        while !record.len().is_multiple_of(16) {
            record.push(0);
        }
        let size = record.len() as u32;
        record[8..12].copy_from_slice(&size.to_le_bytes());
        record
    }
}

struct TrackSpec {
    name: &'static str,
    flags: u32,
    channels: Vec<ChannelSpec>,
}
impl TrackSpec {
    fn new(name: &'static str, channels: Vec<ChannelSpec>) -> Self {
        Self {
            name,
            flags: 0,
            channels,
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x20];
        let name = self.name.as_bytes();
        record[..name.len()].copy_from_slice(name);
        record[0x10..0x14].copy_from_slice(&self.flags.to_le_bytes());
        record[0x14..0x16].copy_from_slice(&(self.channels.len() as i16).to_le_bytes());
        for channel in &self.channels {
            record.extend_from_slice(&channel.bytes());
        }
        record
    }
}

fn package(duration: f32, tracks: &[TrackSpec]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    for track in tracks {
        offsets.push((16 + body.len()) as u32);
        body.extend_from_slice(&track.bytes());
    }
    let mut header = vec![0u8; 0x20];
    header[0..4].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
    header[8..12].copy_from_slice(&HFAS_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&duration.to_le_bytes());
    for offset in &offsets {
        header.extend_from_slice(&offset.to_le_bytes());
    }
    let mut out = Vec::new();
    let mut previous = 0u32;
    for (index, (magic, payload)) in [(*b"FAS\0", body), (*b"HFAS", header)].iter().enumerate() {
        let length = (payload.len() + 16) as u32;
        let next = if index == 1 { 0 } else { length };
        out.extend_from_slice(magic);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&previous.to_le_bytes());
        out.extend_from_slice(&next.to_le_bytes());
        out.extend_from_slice(payload);
        previous = length;
    }
    out
}

fn decode(bytes: &[u8]) -> io::Result<Animation<'_>> {
    parse(bytes, 64, Limits::default())?.ok_or_else(|| invalid("package carries no HFAS"))
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn only_scalar(bytes: &[u8], frame: f32) -> io::Result<f32> {
    let animation = decode(bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    match sample_channel(channel, frame, &mut Scratch::new())? {
        Sample::Scalar(value) => Ok(value),
        other => Err(invalid(&format!("expected a scalar, got {other:?}"))),
    }
}

fn only_quaternion(bytes: &[u8], frame: f32) -> io::Result<[f32; 4]> {
    let animation = decode(bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    match sample_channel(channel, frame, &mut Scratch::new())? {
        Sample::Quaternion(value) => Ok(value),
        other => Err(invalid(&format!("expected a quaternion, got {other:?}"))),
    }
}

fn close(got: f32, want: f32, tolerance: f32, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: got {got}, want {want}"
    );
}

/// `f` channel with two keys `(0, 0)` and `(10, 20)`; time first, value second.
fn float_linear(before: u8, after: u8) -> Vec<u8> {
    package(
        30.0,
        &[TrackSpec::new(
            "ramp",
            vec![
                ChannelSpec::new(FLOAT_LINEAR_AXIS, 2, floats(&[0.0, 0.0, 10.0, 20.0]))
                    .modes(before, after),
            ],
        )],
    )
}

/// `f` channel with three keys `(0, 0)`, `(5, 10)`, `(10, 20)`.
fn float_linear_three(before: u8, after: u8) -> Vec<u8> {
    package(
        30.0,
        &[TrackSpec::new(
            "ramp3",
            vec![
                ChannelSpec::new(
                    FLOAT_LINEAR_AXIS,
                    3,
                    floats(&[0.0, 0.0, 5.0, 10.0, 10.0, 20.0]),
                )
                .modes(before, after),
            ],
        )],
    )
}

/// `F` channel: time, value, tangent-in, tangent-out per 16-byte key.
fn float_hermite(before: u8, after: u8) -> Vec<u8> {
    package(
        30.0,
        &[TrackSpec::new(
            "ease",
            vec![
                ChannelSpec::new(
                    FLOAT_HERMITE_AXIS,
                    2,
                    floats(&[0.0, 0.0, 0.0, 4.0, 10.0, 20.0, -4.0, 0.0]),
                )
                .modes(before, after),
            ],
        )],
    )
}

#[test]
fn wrap_nibbles_follow_getvalue_at_keys_midpoints_and_boundaries() -> io::Result<()> {
    // Repeat (nibble 1): the frame is normalised by whole key spans and used.
    let repeat = float_linear(1, 1);
    close(only_scalar(&repeat, 0.0)?, 0.0, 0.0, "repeat at key 0");
    close(only_scalar(&repeat, 5.0)?, 10.0, 0.0, "repeat mid-segment");

    close(
        only_scalar(&repeat, 10.0)?,
        0.0,
        0.0,
        "repeat wraps at the last key",
    );
    close(
        only_scalar(&repeat, 9.0)?,
        18.0,
        1e-5,
        "repeat just before the end",
    );
    // 12 -> cycle 1, remainder 2 -> 4.  -2 -> cycle -1, remainder 8 -> 16.
    close(only_scalar(&repeat, 12.0)?, 4.0, 0.0, "repeat past the end");
    close(
        only_scalar(&repeat, -2.0)?,
        16.0,
        0.0,
        "repeat before the start",
    );

    for nibble in [7u8, 9, 15] {
        let other = float_linear(nibble, nibble);
        close(
            only_scalar(&other, 12.0)?,
            4.0,
            0.0,
            "high nibble repeats like 1",
        );
    }

    // Clamp (nibble 0): the boundary key, chosen on the cycle sign.
    let clamp = float_linear(0, 0);
    close(only_scalar(&clamp, 12.0)?, 20.0, 0.0, "clamp after");
    close(only_scalar(&clamp, -2.0)?, 0.0, 0.0, "clamp before");
    close(only_scalar(&clamp, 7.5)?, 15.0, 0.0, "clamp in range");
    // Under a clamp the last key IS reachable, because the cycle count is
    // positive and the boundary key is returned before any wrap is applied.
    close(
        only_scalar(&clamp, 10.0)?,
        20.0,
        0.0,
        "clamp at the last key",
    );

    // Ping-pong (nibble 3): odd cycles reflect.  12 -> remainder 2 -> 8 -> 16.
    let pingpong = float_linear(3, 3);
    close(only_scalar(&pingpong, 12.0)?, 16.0, 0.0, "ping-pong after");
    close(only_scalar(&pingpong, -2.0)?, 4.0, 0.0, "ping-pong before");
    // An even cycle is a plain wrap: 22 -> cycle 2, remainder 2 -> 4.
    close(
        only_scalar(&pingpong, 22.0)?,
        4.0,
        0.0,
        "ping-pong even cycle",
    );

    // Extend (nibble 4): the region is pinned and the RAW frame is evaluated,
    // so the boundary segment is extrapolated: 12 -> 24, -2 -> -4.
    let extend = float_linear(4, 4);
    close(only_scalar(&extend, 12.0)?, 24.0, 0.0, "extend after");
    close(only_scalar(&extend, -2.0)?, -4.0, 0.0, "extend before");

    // Offset (nibble 5): the wrapped value plus cycles * (last - first).
    let offset = float_linear(5, 5);
    close(only_scalar(&offset, 12.0)?, 24.0, 0.0, "offset after");
    close(only_scalar(&offset, -2.0)?, -4.0, 0.0, "offset before");
    // 32 -> cycle 3, remainder 2 -> 4 + 3 * 20 = 64.
    close(only_scalar(&offset, 32.0)?, 64.0, 0.0, "offset three spans");

    // Cycle (nibble 2): on the terminal segment the far endpoint keeps its time
    // but takes key 0's value, so 7 reads 10 + 0.4 * (0 - 10) = 6.
    let cycle = float_linear_three(2, 2);
    close(
        only_scalar(&cycle, 7.0)?,
        6.0,
        0.0,
        "cycle terminal segment",
    );
    // A non-terminal segment is untouched: 2.5 -> 5.
    close(only_scalar(&cycle, 2.5)?, 5.0, 0.0, "cycle first segment");
    Ok(())
}

#[test]
fn float_hermite_matches_the_engine_basis_and_its_tangent_extrapolation() -> io::Result<()> {
    let hermite = float_hermite(0, 0);
    close(only_scalar(&hermite, 0.0)?, 0.0, 0.0, "hermite at key 0");
    close(only_scalar(&hermite, 10.0)?, 20.0, 0.0, "hermite at key 1");
    // s = 0.5: h00 .5, h01 .5, h10 .125, h11 -.125 with m0 = 4, m1 = -4
    // -> 0.5*20 + 0.125*4 - 0.125*(-4) = 11.
    close(only_scalar(&hermite, 5.0)?, 11.0, 1e-6, "hermite midpoint");

    // Nibble 4 on a Hermite class is not a segment extension but a straight
    // line along the boundary tangent divided by the boundary segment length.
    let extend = float_hermite(4, 4);
    // after: 20 + (-4) * (12 - 10) / 10 = 19.2
    close(
        only_scalar(&extend, 12.0)?,
        19.2,
        1e-5,
        "hermite extend after",
    );
    // before: 0 + 4 * (-5 - 0) / 10 = -2
    close(
        only_scalar(&extend, -5.0)?,
        -2.0,
        1e-6,
        "hermite extend before",
    );
    Ok(())
}

#[test]
fn quaternion_hermite_eases_the_slerp_parameter_not_the_components() -> io::Result<()> {
    // Zero eases reduce the parameter to smoothstep, which at s = 0.5 is 0.5.
    close(rotation_blend(0.5, 0.0, 0.0), 0.5, 1e-6, "smoothstep");
    // h10(0.5) = 0.125 and h11(0.5) = -0.125.
    close(rotation_blend(0.5, 1.0, 0.0), 0.625, 1e-6, "ease out only");
    close(rotation_blend(0.5, 0.0, 1.0), 0.375, 1e-6, "ease in only");
    close(
        rotation_blend(0.0, 3.0, 5.0),
        0.0,
        1e-6,
        "parameter at key a",
    );
    close(
        rotation_blend(1.0, 3.0, 5.0),
        1.0,
        1e-6,
        "parameter at key b",
    );

    // A `Q` key is time, ease-in, ease-out, unread word, then the quad.
    let mut body = Vec::new();
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 1.0]));
    body.extend_from_slice(&floats(&[10.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.707_106_77, 0.707_106_77]));
    let hermite = package(
        30.0,
        &[TrackSpec::new(
            "turn",
            vec![ChannelSpec::new(QUATERNION_HERMITE, 2, body.clone())],
        )],
    );
    let midpoint = only_quaternion(&hermite, 5.0)?;
    // Both eases are zero, so the parameter is smoothstep(0.5) = 0.5 and the
    // result is the 45-degree rotation halfway to 90 degrees.
    close(midpoint[2], 0.382_683_43, 1e-5, "quaternion hermite z");
    close(midpoint[3], 0.923_879_5, 1e-5, "quaternion hermite w");

    // The same keys under the linear class use the raw ratio, so a frame where
    // smoothstep and the ratio differ gives a different rotation.
    let linear = package(
        30.0,
        &[TrackSpec::new(
            "turn",
            vec![ChannelSpec::new(QUATERNION_LINEAR, 2, body)],
        )],
    );
    let quarter_hermite = only_quaternion(&hermite, 2.5)?;
    let quarter_linear = only_quaternion(&linear, 2.5)?;
    assert!(
        (quarter_hermite[2] - quarter_linear[2]).abs() > 1e-3,
        "smoothstep must differ from the linear ratio at s = 0.25"
    );
    // smoothstep(0.25) = 0.15625 of 90 degrees = 7.03125 degrees.
    let angle = quarter_hermite[2].atan2(quarter_hermite[3]).to_degrees();
    close(angle, 7.031_25, 1e-3, "quaternion hermite eased angle");
    Ok(())
}

/// Nibble 5 on a `Q` channel (linear and Hermite quaternion controllers): the
/// delta `last * first^-1` is squared once per cycle, and the in-span value is
/// multiplied by the result and normalised.
#[test]
fn quaternion_offset_squares_the_delta_once_per_cycle() -> io::Result<()> {
    let mut body = floats(&[0.0, 0.0, 0.0, 0.0]);
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 1.0]));
    body.extend_from_slice(&floats(&[10.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.707_106_77, 0.707_106_77]));
    let hermite = package(
        30.0,
        &[TrackSpec::new(
            "turn",
            vec![ChannelSpec::new(QUATERNION_HERMITE, 2, body).modes(5, 5)],
        )],
    );
    // One cycle on: the 90-degree delta squared is a half turn about z, so
    // (0, 0, z, w) * (0, 0, 1, 0) = (0, 0, w, -z).
    let inside = only_quaternion(&hermite, 2.0)?;
    let after = only_quaternion(&hermite, 12.0)?;
    close(after[0], 0.0, 1e-6, "offset x");
    close(after[1], 0.0, 1e-6, "offset y");
    close(after[2], inside[3], 1e-5, "offset z");
    close(after[3], -inside[2], 1e-5, "offset w");

    // A full turn (last = -first), as map 987's gears: the delta is the
    // identity, so every cycle repeats the span at unit length.
    let mut body = floats(&[0.0, 0.0, 0.0, 0.0]);
    body.extend_from_slice(&floats(&[0.0, -0.0, 0.0, 1.0]));
    body.extend_from_slice(&floats(&[60.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, -0.707_106_77, 0.0, 0.707_106_77]));
    body.extend_from_slice(&floats(&[120.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, -0.0, 0.0, -1.0]));
    let linear = package(
        30.0,
        &[TrackSpec::new(
            "gear",
            vec![ChannelSpec::new(QUATERNION_LINEAR, 3, body).modes(5, 5)],
        )],
    );
    let inside = only_quaternion(&linear, 30.0)?;
    for frame in [150.0, 30.0 + 120.0 * 500.0, 30.0 - 120.0 * 7.0] {
        let looped = only_quaternion(&linear, frame)?;
        for lane in 0..4 {
            close(looped[lane], inside[lane], 1e-5, "full-turn offset");
        }
    }
    Ok(())
}

#[test]
fn compressed_rotations_dequantise_with_the_engine_scales() -> io::Result<()> {
    // `C`: three int16 components and an int16 frame at +0x06.
    let comp = |x: i16, y: i16, z: i16, t: i16| {
        let mut out = Vec::new();
        for value in [x, y, z, t] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    };
    let mut body = comp(16_384, 0, 0, 0);
    body.extend_from_slice(&comp(16_384, 0, 0, 10));
    let package_bytes = package(
        30.0,
        &[TrackSpec::new(
            "comp",
            vec![ChannelSpec::new(COMP_ROT, 2, body)],
        )],
    );
    // 16384 * 2^-15 = 0.5, w = sqrt(1 - 0.25).
    let at_key = only_quaternion(&package_bytes, 0.0)?;
    close(at_key[0], 0.5, 1e-6, "comp rot x");
    close(at_key[3], 0.866_025_4, 1e-6, "comp rot w");
    // Two identical keys slerp to themselves anywhere in the segment.
    let mid = only_quaternion(&package_bytes, 5.0)?;
    close(mid[0], 0.5, 1e-5, "comp rot mid x");

    // `c`: four little-endian signed 24-bit fields, scale one ulp above 2^-23.
    let low = |x: i32, y: i32, z: i32, t: i32| {
        let mut out = Vec::new();
        for value in [x, y, z, t] {
            out.extend_from_slice(&value.to_le_bytes()[..3]);
        }
        out
    };
    let mut body = low(4_194_304, 0, 0, 0);
    body.extend_from_slice(&low(4_194_304, 0, 0, 10));
    let package_bytes = package(
        30.0,
        &[TrackSpec::new(
            "lowcomp",
            vec![ChannelSpec::new(LOW_COMP_ROT, 2, body)],
        )],
    );
    // 2^22 * 2^-23 = 0.5 to within the one-ulp scale difference.
    let at_key = only_quaternion(&package_bytes, 0.0)?;
    close(at_key[0], 0.5, 1e-6, "low comp rot x");
    close(at_key[3], 0.866_025_4, 1e-6, "low comp rot w");
    // A negative 24-bit component sign-extends.
    let mut body = low(-4_194_304, 0, 0, 0);
    body.extend_from_slice(&low(-4_194_304, 0, 0, 10));
    let package_bytes = package(
        30.0,
        &[TrackSpec::new(
            "lowcomp",
            vec![ChannelSpec::new(LOW_COMP_ROT, 2, body)],
        )],
    );
    close(
        only_quaternion(&package_bytes, 0.0)?[0],
        -0.5,
        1e-6,
        "low comp rot negative x",
    );
    Ok(())
}

#[test]
fn unreproduced_engine_behaviour_is_refused_with_a_named_reason() -> io::Result<()> {
    let mut scratch = Scratch::new();
    // Nibble 6 substitutes the controller's runtime complement point for key 0.
    let complement = float_linear(6, 1);
    let animation = decode(&complement)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    assert_eq!(
        try_sample_channel(channel, -1.0, &mut scratch),
        Err(SampleError::Refused(Refusal::ComplementPoint))
    );
    // In range it is an ordinary channel.
    close(
        only_scalar(&complement, 5.0)?,
        10.0,
        0.0,
        "nibble 6 in range",
    );
    assert!(
        Refusal::ComplementPoint
            .message()
            .contains("complement point")
    );

    // A channel the reader left undecoded has no numeric value.
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "none",
            vec![ChannelSpec::new(84, 2, vec![0u8; 32])],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    assert_eq!(
        try_sample_channel(channel, 0.0, &mut scratch),
        Err(SampleError::Refused(Refusal::NonNumeric))
    );
    Ok(())
}

#[test]
fn compact_rotation_blends_round_each_vector_operation() {
    let decode = |components| {
        lycoris_formats::fas::CompRotKey {
            components,
            time: 0,
        }
        .quaternion()
    };
    let a = decode([-2000, 333, 32655]);
    let b = decode([-2001, 332, 32653]);
    assert_eq!(a[3].to_bits(), 0x3d62736c);
    assert_eq!(
        lycoris_assets::animation::fast_slerp(a, b, 0.6).map(f32::to_bits),
        [0xbd7a1337, 0x3c263335, 0x3f7f1b9d, 0x3d650f40]
    );
}
