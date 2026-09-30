use lycoris_assets::animation::Pose;
use lycoris_assets::animation::{
    AmbientSample, PoseKind, Refusal, Sample, SampleError, Scratch, WrapMode, fast_slerp,
    has_ambient_channel, play_length, pose_kind, rotation_blend, sample_ambient, sample_channel,
    sample_into, squad_slerp, try_sample_channel,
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

#[test]
fn owned_retail_clip_matches_fresh_sampling_after_source_drop() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    // Documented shipped motion and map ambient, both read as data only.
    for address in ["1207#1.1/6", "212/4~0"] {
        compare_owned_samples(vfs.read(&address.parse()?)?)?;
    }
    source.validate_revision(&revision)
}

// Type ids chosen so each names exactly one controller class in the engine's
// 337-entry table, and so the pose-kind handler evidence is exercised:
// 0 vector hermite / position, 1 vector linear / position, 3 quaternion hermite
// / rotation, 4 quaternion linear / rotation, 6 squad / rotation, 7 vector
// hermite / scale, 10 float linear / per-axis position, 11 float hermite /
// per-axis position, 79 vector hermite / ambient colour, 80 float linear /
// ambient lane, 26 link, 27 look-at, 309 comp-rot, 336 low-comp-rot.
const VECTOR_HERMITE_POSITION: i16 = 0;
const VECTOR_LINEAR_POSITION: i16 = 1;
const QUATERNION_HERMITE: i16 = 3;
const QUATERNION_LINEAR: i16 = 4;
const SQUAD: i16 = 6;
const VECTOR_HERMITE_SCALE: i16 = 7;
const FLOAT_LINEAR_AXIS: i16 = 10;
const FLOAT_HERMITE_AXIS: i16 = 11;

const EMIT_RATE_LINEAR: i16 = 91;
const EMIT_RATE_HERMITE: i16 = 92;
const EMIT_RANDOM_LINEAR: i16 = 93;
const AMBIENT_COLOUR: i16 = 0x4f;
const AMBIENT_LANE: i16 = 0x50;
const LINK_LIST: i16 = 26;
const LOOK_AT: i16 = 27;
const COMP_ROT: i16 = 309;
const LOW_COMP_ROT: i16 = 336;
/// A float-linear id with no transcribed handler, so it lands in the pose's
/// scalar store with its type id rather than a claimed destination.
const UNMAPPED_FLOAT: i16 = 28;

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
    fn axis(mut self, axis: u8) -> Self {
        self.axis = axis;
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

fn only_vector(bytes: &[u8], frame: f32) -> io::Result<[f32; 3]> {
    let animation = decode(bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    match sample_channel(channel, frame, &mut Scratch::new())? {
        Sample::Vector(value) => Ok(value),
        other => Err(invalid(&format!("expected a vector, got {other:?}"))),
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
fn wrap_mode_nibbles_round_trip_and_name_the_engine_constants() {
    for nibble in 0u8..16 {
        let mode = WrapMode::from_nibble(nibble);
        assert_eq!(mode.nibble(), nibble, "nibble {nibble}");
    }
    assert_eq!(WrapMode::from_nibble(0), WrapMode::Clamp);
    assert_eq!(WrapMode::from_nibble(1), WrapMode::Repeat(1));
    assert_eq!(WrapMode::from_nibble(2), WrapMode::Cycle);
    assert_eq!(WrapMode::from_nibble(3), WrapMode::PingPong);
    assert_eq!(WrapMode::from_nibble(4), WrapMode::ExtendSegment);
    assert_eq!(WrapMode::from_nibble(5), WrapMode::Offset);
    assert_eq!(WrapMode::from_nibble(6), WrapMode::Complement);
    assert_eq!(WrapMode::from_nibble(15), WrapMode::Repeat(15));
    // Only the low nibble reaches the controller.
    assert_eq!(WrapMode::from_nibble(0xf3), WrapMode::PingPong);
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
fn vector_classes_evaluate_per_lane_and_carry_the_tangent_quads() -> io::Result<()> {
    // `v`: value xyz then time in the fourth lane.
    let linear = package(
        30.0,
        &[TrackSpec::new(
            "move",
            vec![ChannelSpec::new(
                VECTOR_LINEAR_POSITION,
                2,
                floats(&[0.0, 1.0, 2.0, 0.0, 10.0, 3.0, -2.0, 4.0]),
            )],
        )],
    );
    let mid = only_vector(&linear, 2.0)?;
    close(mid[0], 5.0, 1e-6, "linear x");
    close(mid[1], 2.0, 1e-6, "linear y");
    close(mid[2], 0.0, 1e-6, "linear z");

    // `V`: value quad (time in w), tangent-in quad, tangent-out quad.
    let mut body = Vec::new();
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 0.0])); // key 0 value, t = 0
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 0.0])); // key 0 tangent in
    body.extend_from_slice(&floats(&[4.0, 0.0, 0.0, 0.0])); // key 0 tangent out
    body.extend_from_slice(&floats(&[20.0, 0.0, 0.0, 10.0])); // key 1 value, t = 10
    body.extend_from_slice(&floats(&[-4.0, 0.0, 0.0, 0.0])); // key 1 tangent in
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 0.0])); // key 1 tangent out
    let hermite = package(
        30.0,
        &[TrackSpec::new(
            "swing",
            vec![ChannelSpec::new(VECTOR_HERMITE_POSITION, 2, body)],
        )],
    );
    // Same basis as the scalar case, lane by lane.
    let mid = only_vector(&hermite, 5.0)?;
    close(mid[0], 11.0, 1e-6, "vector hermite x");
    close(mid[1], 0.0, 1e-6, "vector hermite y");
    Ok(())
}

#[test]
fn fast_slerp_flips_only_the_first_quaternion_and_squad_slerp_flips_neither() {
    let a = [0.0f32, 0.0, 0.0, 1.0];
    // 150 degrees away with a negative w, so the dot is negative.
    let b = [0.0f32, 0.0, 0.5, -0.866_025_4];
    let engine = fast_slerp(a, b, 0.5);
    // Hand-computed: theta = acos(0.8660254) = pi/6, halfway gives
    // (0, 0, sin 15deg, -cos 15deg) -- the NEGATIVE of the conventional
    // shortest-arc result, because only the `a` term is negated.
    close(engine[2], 0.258_819_04, 1e-5, "fast slerp z");
    close(engine[3], -0.965_925_8, 1e-5, "fast slerp w");
    // The conventional convention would give +0.9659; assert the sign is real.
    assert!(engine[3] < 0.0, "the engine's stored sign is negative");

    let squad = squad_slerp(a, b, 0.5);
    close(squad[2], 0.965_925_8, 1e-5, "squad slerp z");
    close(squad[3], 0.258_819_04, 1e-5, "squad slerp w");

    let near = [0.0f32, 0.0, 0.1, 0.994_987_4];
    let lerped = squad_slerp(a, near, 0.5);
    let expect = {
        let raw = [0.0f32, 0.0, 0.05, (1.0 + 0.994_987_4) * 0.5];
        let norm = (raw[2] * raw[2] + raw[3] * raw[3]).sqrt();
        [raw[2] / norm, raw[3] / norm]
    };
    close(lerped[2], expect[0], 1e-6, "squad slerp lerp branch z");
    close(lerped[3], expect[1], 1e-6, "squad slerp lerp branch w");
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

#[test]
fn squad_uses_the_key_auxiliary_quad_as_its_inner_control_quaternion() -> io::Result<()> {
    // 48-byte key: time, ease pair, unread word, quad at +0x10, aux at +0x20.
    let key = |time: f32, q: [f32; 4], aux: [f32; 4]| {
        let mut out = floats(&[time, 0.0, 0.0, 0.0]);
        out.extend_from_slice(&floats(&q));
        out.extend_from_slice(&floats(&aux));
        out
    };
    let identity = [0.0f32, 0.0, 0.0, 1.0];
    let tilted = [0.0f32, 0.0, 0.707_106_77, 0.707_106_77];
    let mut plain = key(0.0, identity, identity);
    plain.extend_from_slice(&key(10.0, identity, identity));
    let mut steered = key(0.0, identity, tilted);
    steered.extend_from_slice(&key(10.0, identity, tilted));

    let flat = package(
        30.0,
        &[TrackSpec::new(
            "squad",
            vec![ChannelSpec::new(SQUAD, 2, plain)],
        )],
    );
    let bent = package(
        30.0,
        &[TrackSpec::new(
            "squad",
            vec![ChannelSpec::new(SQUAD, 2, steered)],
        )],
    );

    let plain_mid = only_quaternion(&flat, 5.0)?;
    close(plain_mid[3], 1.0, 1e-5, "squad with matching auxiliary");
    let bent_mid = only_quaternion(&bent, 5.0)?;
    // k = 2 * 0.5 * 0.5 = 0.5, so the result is squad_slerp(identity, tilted, .5)
    let expected = squad_slerp(identity, tilted, 0.5);
    close(bent_mid[2], expected[2], 1e-5, "squad auxiliary z");
    close(bent_mid[3], expected[3], 1e-5, "squad auxiliary w");
    assert!(
        bent_mid[2].abs() > 1e-3,
        "the auxiliary quad must change the result"
    );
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
fn name_and_collision_channels_pass_through_by_step_lookup() -> io::Result<()> {
    let mut body = Vec::new();
    for (time, name) in [
        (0.0f32, b"first\0\0\0\0\0\0\0\0\0\0\0"),
        (8.0f32, b"second\0\0\0\0\0\0\0\0\0\0"),
    ] {
        body.extend_from_slice(&time.to_le_bytes());
        body.extend_from_slice(name);
    }
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "link",
            vec![ChannelSpec::new(LINK_LIST, 2, body).names().modes(0, 0)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    let mut scratch = Scratch::new();
    let name = |frame: f32, scratch: &mut Scratch| match sample_channel(channel, frame, scratch) {
        Ok(Sample::Name(name)) => Ok(name.to_vec()),
        other => Err(invalid(&format!("expected a name, got {other:?}"))),
    };
    assert_eq!(&name(0.0, &mut scratch)?[..5], b"first");
    assert_eq!(&name(4.0, &mut scratch)?[..5], b"first");
    assert_eq!(&name(9.0, &mut scratch)?[..6], b"second");

    // Type 27: the 24-byte look-at block is carried through unevaluated.
    let mut body = b"target\0\0\0\0\0\0\0\0\0\0".to_vec();
    body.extend_from_slice(&7i32.to_le_bytes());
    body.extend_from_slice(&9i32.to_le_bytes());
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "lookat",
            vec![ChannelSpec::new(LOOK_AT, 2, body).names()],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    match sample_channel(channel, 3.0, &mut scratch)? {
        Sample::LookAt(block) => {
            assert_eq!(&block.name[..6], b"target");
            assert_eq!(block.values, [7, 9]);
        }
        other => return Err(invalid(&format!("expected a look-at, got {other:?}"))),
    }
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

    // Nibble 5 on a `Q` channel: the delta-quaternion power is not transcribed.
    let mut body = floats(&[0.0, 0.0, 0.0, 0.0]);
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 1.0]));
    body.extend_from_slice(&floats(&[10.0, 0.0, 0.0, 0.0]));
    body.extend_from_slice(&floats(&[0.0, 0.0, 0.707_106_77, 0.707_106_77]));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "turn",
            vec![ChannelSpec::new(QUATERNION_HERMITE, 2, body).modes(5, 5)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))?;
    assert_eq!(
        try_sample_channel(channel, 12.0, &mut scratch),
        Err(SampleError::Refused(Refusal::QuaternionOffset))
    );
    // Inside the key span there is no cycle, so nothing is refused.
    assert!(try_sample_channel(channel, 5.0, &mut scratch).is_ok());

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
fn pose_kinds_follow_the_handler_table_and_keep_per_axis_positions_apart() -> io::Result<()> {
    let bytes = package(
        60.0,
        &[
            TrackSpec::new(
                "Bip01",
                vec![
                    ChannelSpec::new(
                        VECTOR_LINEAR_POSITION,
                        2,
                        floats(&[0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 10.0]),
                    ),
                    ChannelSpec::new(VECTOR_HERMITE_SCALE, 1, {
                        let mut body = floats(&[2.0, 2.0, 2.0, 0.0]);
                        body.extend_from_slice(&floats(&[0.0; 8]));
                        body
                    }),
                    // A per-axis position channel: types 10/11 patch ONE lane of
                    // the node's current position and leave the rest authored.
                    ChannelSpec::new(FLOAT_LINEAR_AXIS, 2, floats(&[0.0, 5.0, 10.0, 25.0])).axis(1),
                    ChannelSpec::new(UNMAPPED_FLOAT, 2, floats(&[0.0, 0.25, 10.0, 0.75])),
                ],
            ),
            TrackSpec::new(
                "Head",
                vec![{
                    let mut body = floats(&[0.0, 0.0, 0.0, 0.0]);
                    body.extend_from_slice(&floats(&[0.0, 0.0, 0.0, 1.0]));
                    body.extend_from_slice(&floats(&[10.0, 0.0, 0.0, 0.0]));
                    body.extend_from_slice(&floats(&[0.0, 0.0, 0.707_106_77, 0.707_106_77]));
                    ChannelSpec::new(QUATERNION_LINEAR, 2, body)
                }],
            ),
        ],
    );
    let animation = decode(&bytes)?;
    let channels: Vec<_> = animation.tracks[0].channels.iter().map(pose_kind).collect();
    assert_eq!(
        channels,
        vec![
            PoseKind::Position,
            PoseKind::Scale,
            PoseKind::PositionAxis(1),
            PoseKind::Scalar,
        ]
    );
    assert_eq!(
        pose_kind(&animation.tracks[1].channels[0]),
        PoseKind::Rotation
    );

    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    sample_into(&animation, 5.0, false, &mut pose, &mut scratch)?;
    assert_eq!(pose.tracks(), 2);
    let position = pose.position(0).ok_or_else(|| invalid("no position"))?;
    close(position[0], 5.0, 1e-6, "position x");
    let scale = pose.scale(0).ok_or_else(|| invalid("no scale"))?;
    close(scale[1], 2.0, 1e-6, "scale y");
    // The per-axis override is NOT folded into `position`: it is exactly the
    // partial write that must survive the head-look update.
    assert_eq!(pose.position_axis(0), [None, Some(15.0), None]);
    close(
        position[1],
        0.0,
        1e-6,
        "position y is untouched by the axis channel",
    );
    assert_eq!(pose.scalars().len(), 1);
    assert_eq!(pose.scalars()[0].type_id, UNMAPPED_FLOAT);
    close(pose.scalars()[0].value, 0.5, 1e-6, "unmapped float value");
    let rotation = pose.rotation(1).ok_or_else(|| invalid("no rotation"))?;
    close(rotation[2], 0.382_683_43, 1e-5, "rotation z");
    assert!(pose.refusals().is_empty());

    // Reused storage: a second frame must not reallocate and must not leak the
    // first frame's values.
    let capacities = (pose.scalars().len(), pose.refusals().len());
    sample_into(&animation, 0.0, false, &mut pose, &mut scratch)?;
    close(
        pose.position(0).ok_or_else(|| invalid("no position"))?[0],
        0.0,
        1e-6,
        "second frame position",
    );
    assert_eq!(pose.position_axis(0), [None, Some(5.0), None]);
    assert_eq!((pose.scalars().len(), pose.refusals().len()), capacities);

    // A pose prepared for a different package is rejected rather than misfilled.
    let other_bytes = float_linear(1, 1);
    let other = decode(&other_bytes)?;
    assert!(sample_into(&other, 0.0, false, &mut pose, &mut scratch).is_err());
    Ok(())
}

#[test]
fn ambient_channels_report_the_lanes_the_lighting_stage_can_apply() -> io::Result<()> {
    // Type 0x4F is a `V` channel writing all three lanes of +0x310, clamped at
    // zero; types 0x50/0x51 patch one lane named by the channel's +0x02 nibble.
    let mut colour = floats(&[0.25, 0.5, -1.0, 0.0]);
    colour.extend_from_slice(&floats(&[0.0; 8]));
    colour.extend_from_slice(&floats(&[0.75, 0.5, 0.25, 10.0]));
    colour.extend_from_slice(&floats(&[0.0; 8]));
    let bytes = package(
        120.0,
        &[
            TrackSpec::new(
                "AmbientColor",
                vec![ChannelSpec::new(AMBIENT_COLOUR, 2, colour).modes(0, 0)],
            ),
            TrackSpec::new(
                "AmbientLane",
                vec![
                    ChannelSpec::new(AMBIENT_LANE, 2, floats(&[0.0, -0.5, 10.0, 0.5]))
                        .axis(2)
                        .modes(0, 0),
                ],
            ),
        ],
    );
    let animation = decode(&bytes)?;
    assert!(has_ambient_channel(&animation));
    let mut scratch = Scratch::new();
    let at_zero = sample_ambient(&animation, 0.0, &mut scratch)?;
    let colour = at_zero.colour.ok_or_else(|| invalid("no ambient colour"))?;
    close(colour[0], 0.25, 1e-6, "ambient r");
    close(colour[1], 0.5, 1e-6, "ambient g");
    // The handler clamps each lane at zero before storing.
    close(colour[2], 0.0, 1e-6, "ambient b clamped");
    assert_eq!(at_zero.colour_track, Some(0));
    assert_eq!(at_zero.lanes[0], None);
    assert_eq!(at_zero.lanes[2], Some(0.0), "lane clamped at zero");

    let at_end = sample_ambient(&animation, 10.0, &mut scratch)?;
    let colour = at_end.colour.ok_or_else(|| invalid("no ambient colour"))?;
    close(colour[2], 0.25, 1e-6, "ambient b at the last key");
    close(
        at_end.lanes[2].ok_or_else(|| invalid("no lane"))?,
        0.5,
        1e-6,
        "ambient lane at the last key",
    );

    // A package with no ambient channel says so rather than inventing a colour.
    let plain_bytes = float_linear(1, 1);
    let plain = decode(&plain_bytes)?;
    assert!(!has_ambient_channel(&plain));
    assert_eq!(
        sample_ambient(&plain, 0.0, &mut scratch)?,
        AmbientSample::default()
    );
    Ok(())
}

#[test]
fn play_length_reports_the_header_duration_and_the_key_extent_separately() -> io::Result<()> {
    // Keys run to 10 while the header says 6: the engine stores both and the
    // Motion Checker reads the header value as the denominator.
    let bytes = package(
        6.0,
        &[TrackSpec::new(
            "ramp",
            vec![ChannelSpec::new(
                FLOAT_LINEAR_AXIS,
                2,
                floats(&[0.0, 0.0, 10.0, 20.0]),
            )],
        )],
    );
    let animation = decode(&bytes)?;
    let length = play_length(&animation);
    close(length.duration, 6.0, 0.0, "duration");
    close(length.last_key_frame, 10.0, 0.0, "last key frame");
    assert_eq!((length.tracks, length.channels), (1, 1));
    assert!(length.last_key_frame > length.duration);
    Ok(())
}

// ---------------------------------------------------------------------------
// Real assets
// ---------------------------------------------------------------------------

fn game_path() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
    if path.exists() {
        Some(path)
    } else {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        None
    }
}

/// Map 6's slot-4 ambient at frame 0 and at its last key, plus the frame-4135
/// engine-evidence values the legacy notes recorded from
/// `map_6_adele_residence.p2s`.
#[test]
fn map_six_ambient_samples_at_frame_zero_and_at_its_last_key() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let Some(file) = map_file(source.as_ref(), 6)? else {
        println!("skipped: map 6 is absent from this source");
        return Ok(());
    };
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let address: Address = format!("{}/4~0", file.disk.0).parse()?;
    let bytes = vfs.read(&address)?;
    let animation = decode(&bytes)?;
    let length = play_length(&animation);
    println!(
        "map 6 slot 4: duration {}, last key {}, {} tracks, {} channels",
        length.duration, length.last_key_frame, length.tracks, length.channels
    );
    assert!(
        has_ambient_channel(&animation),
        "map 6 carries AmbientColor"
    );

    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    let at_zero = sample_ambient(&animation, 0.0, &mut scratch)?;
    let start = at_zero.colour.ok_or_else(|| invalid("no ambient colour"))?;
    println!("map 6 ambient at frame 0: {start:?}");
    // The authored ambient channel starts at these RGB values.
    close(start[0], 0.705_322_56, 5e-4, "map 6 ambient r at frame 0");
    close(start[1], 0.654_342_23, 5e-4, "map 6 ambient g at frame 0");
    close(start[2], 0.532_773_55, 5e-4, "map 6 ambient b at frame 0");

    // The channel's own key frames and out-of-range nibbles, then a sample at
    // each of them. Sampling exactly at the last key under a wrapping nibble
    // returns key 0, because the quotient there is exactly one whole cycle --
    // the engine's own behaviour, reported rather than papered over.
    let track = at_zero
        .colour_track
        .ok_or_else(|| invalid("no ambient track"))?;
    let channel = animation.tracks[track]
        .channels
        .iter()
        .find(|channel| matches!(pose_kind(channel), PoseKind::AmbientColour))
        .ok_or_else(|| invalid("no ambient channel"))?;
    let times = channel.keys.times();
    println!(
        "map 6 AmbientColor: track {:?}, {} keys at {times:?}, nibbles before {} after {}",
        String::from_utf8_lossy(animation.tracks[track].name_bytes()),
        times.len(),
        channel.out_of_range_before().nibble(),
        channel.out_of_range_after().nibble(),
    );
    let mut peak = [0.0f32; 3];
    for &time in &times {
        let at = sample_ambient(&animation, time, &mut scratch)?;
        let value = at.colour.ok_or_else(|| invalid("no ambient colour"))?;
        println!("    frame {time}: {value:?}");
        for lane in 0..3 {
            peak[lane] = peak[lane].max(value[lane]);
            assert!(
                (0.0..=8.0).contains(&value[lane]),
                "ambient lane {} out of range at frame {time}",
                value[lane]
            );
        }
    }
    let last = animation.last_key_frame();
    let at_last = sample_ambient(&animation, last, &mut scratch)?;
    println!(
        "map 6 ambient at the package's last key frame {last}: {:?}",
        at_last.colour
    );
    // The ambient channel brightens in step with the fire animation.
    println!("map 6 AmbientColor peak over its own keys: {peak:?}");
    close(peak[0], 0.823, 5e-3, "map 6 ambient peak r");
    close(peak[1], 0.815, 5e-3, "map 6 ambient peak g");
    close(peak[2], 0.744, 5e-3, "map 6 ambient peak b");

    let mut pose = Pose::prepare(&animation)?;
    sample_into(&animation, 4135.0, true, &mut pose, &mut scratch)?;
    let mut omni = None;
    let mut stove = None;
    for value in pose.scalars() {
        let name = animation.tracks[value.track].name_bytes();
        if name == b"Omni_c01" && (0x30..=0x32).contains(&value.type_id) {
            omni = Some(value.value);
        }
        if name == b"spot_stove01" && (0x30..=0x32).contains(&value.type_id) {
            stove = Some(value.value);
        }
    }
    match (omni, stove) {
        (Some(omni), Some(stove)) => {
            println!("map 6 at frame 4135: Omni_c01 {omni}, spot_stove01 {stove}");
            close(omni, 0.136_493_5, 1e-5, "Omni_c01 multiplier at 4135");
            close(stove, 0.013_114, 1e-4, "spot_stove01 multiplier at 4135");
        }
        _ => println!(
            "note: map 6 slot 4 carries no light-multiplier channel for Omni_c01/spot_stove01 \
             on this source; the recorded values were not compared"
        ),
    }
    source.validate_revision(&revision)?;
    Ok(())
}

/// One of the eight animated title cards the render baseline cannot build:
/// every node is hidden at spawn and the legacy sampled an animation that
/// raises it. `render_baseline.py` pairs 2279 with `2279#5.1/2` at frame 45.0
/// and the other seven with their `#5.1/2` at frame 50.0.
#[test]
fn title_card_animation_samples_at_the_render_baseline_frame() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut sampled = 0usize;
    for (entity, frame) in [
        (2279u32, 45.0f32),
        (2282, 50.0),
        (2283, 50.0),
        (2284, 50.0),
        (2286, 50.0),
        (2287, 50.0),
        (2292, 50.0),
        (2293, 50.0),
    ] {
        let address: Address = format!("{entity}#5.1/2").parse()?;
        let Ok(bytes) = vfs.read(&address) else {
            println!("note: {entity}#5.1/2 is absent from this source");
            continue;
        };
        let animation = decode(&bytes)?;
        let length = play_length(&animation);
        let mut pose = Pose::prepare(&animation)?;
        let mut scratch = Scratch::new();
        scratch.prepare(&animation)?;
        sample_into(&animation, frame, true, &mut pose, &mut scratch)?;
        // Visibility and colour reach the pose as scalars: the handler table's
        // rows for those type ids are not transcribed, so the sampler reports
        // the value with its type id rather than claiming a destination.
        let mut rows: Vec<(String, i16, f32)> = pose
            .scalars()
            .iter()
            .map(|value| {
                (
                    String::from_utf8_lossy(animation.tracks[value.track].name_bytes())
                        .into_owned(),
                    value.type_id,
                    value.value,
                )
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        println!(
            "{entity}#5.1/2 at baseline frame {frame}: duration {}, last key {}, {} tracks, \
             {} channels, {} scalar rows, {} refusals",
            length.duration,
            length.last_key_frame,
            length.tracks,
            length.channels,
            rows.len(),
            pose.refusals().len()
        );
        for (name, type_id, value) in rows.iter().take(6) {
            println!("    {name} type {type_id} = {value}");
        }
        for refused in pose.refusals().iter().take(3) {
            println!(
                "    refused: track {} type {} — {}",
                String::from_utf8_lossy(animation.tracks[refused.track].name_bytes()),
                refused.type_id,
                refused.reason
            );
        }
        assert!(
            length.last_key_frame >= 0.0,
            "{entity} reported a negative key extent"
        );
        sampled += 1;
    }
    assert!(sampled > 0, "no title-card animation was reachable");
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn the_emitter_rate_handlers_are_named_and_the_value_still_reaches_the_scalar_row() -> io::Result<()>
{
    assert_eq!(
        lycoris_formats::fas::ControllerClass::for_type(EMIT_RATE_LINEAR),
        Some(lycoris_formats::fas::ControllerClass::FloatLinear)
    );
    assert_eq!(
        lycoris_formats::fas::ControllerClass::for_type(EMIT_RATE_HERMITE),
        Some(lycoris_formats::fas::ControllerClass::FloatHermite)
    );

    let bytes = package(
        60.0,
        &[TrackSpec::new(
            "P_fire01",
            vec![
                ChannelSpec::new(EMIT_RATE_LINEAR, 2, floats(&[0.0, 0.0, 30.0, 45.0])),
                ChannelSpec::new(EMIT_RANDOM_LINEAR, 2, floats(&[0.0, 100.0, 30.0, 50.0])),
            ],
        )],
    );
    let animation = decode(&bytes)?;
    let kinds: Vec<_> = animation.tracks[0].channels.iter().map(pose_kind).collect();
    assert_eq!(kinds, vec![PoseKind::EmitRate, PoseKind::EmitRandom]);

    // Naming the destination changes no storage: the value is still a scalar
    // row carrying its own type id, which is what the engine's copy routes.
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    // Halfway along the one segment: the linear interpolator's own
    // `v_a + s * (v_b - v_a)`. Frame 30 would wrap to key 0 under nibble 1 —
    // the loop endpoint is exclusive.
    sample_into(&animation, 15.0, false, &mut pose, &mut scratch)?;
    let rows: Vec<(i16, f32)> = pose
        .scalars()
        .iter()
        .map(|scalar| (scalar.type_id, scalar.value))
        .collect();
    assert_eq!(
        rows,
        vec![(EMIT_RATE_LINEAR, 22.5), (EMIT_RANDOM_LINEAR, 75.0)]
    );
    assert!(pose.refusals().is_empty());

    // A wide class carrying one of these ids is **not** that handler — the arm
    // is reached through a float controller — so it keeps the unmapped wide
    // row rather than a destination it has not been shown to have.
    let bytes = package(
        60.0,
        &[TrackSpec::new(
            "P_fire01",
            vec![ChannelSpec::new(
                VECTOR_LINEAR_POSITION,
                2,
                floats(&[0.0, 0.0, 0.0, 0.0, 10.0, 1.0, 2.0, 3.0]),
            )],
        )],
    );
    let mut animation = decode(&bytes)?;
    animation.tracks[0].channels[0].type_id = EMIT_RATE_LINEAR;
    assert_eq!(pose_kind(&animation.tracks[0].channels[0]), PoseKind::Raw);
    Ok(())
}

#[test]
fn the_compressed_rotation_ids_route_to_the_rotation_store() -> io::Result<()> {
    let comp = |x: i16, y: i16, z: i16, t: i16| {
        let mut out = Vec::new();
        for value in [x, y, z, t] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    };
    let mut body = comp(16_384, 0, 0, 0);
    body.extend_from_slice(&comp(16_384, 0, 0, 10));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01 Spine",
            vec![ChannelSpec::new(COMP_ROT, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("no channel"))?;
    assert_eq!(pose_kind(channel), PoseKind::Rotation);

    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::default();
    scratch.prepare(&animation)?;
    sample_into(&animation, 0.0, false, &mut pose, &mut scratch)?;
    let rotation = pose.rotation(0).ok_or_else(|| invalid("no rotation"))?;
    close(
        rotation[0],
        0.5,
        1e-6,
        "comp rot reaches the rotation store",
    );
    assert!(
        pose.raw_values().is_empty(),
        "a routed handler leaves no unmapped wide row behind"
    );
    Ok(())
}

#[test]
fn max_euler_builds_negated_axes_in_the_transcribed_order() -> io::Result<()> {
    use lycoris_assets::animation::{max_euler_quaternion, rotation_axis_quaternion};

    let angle = 1.0_f32;
    let half = (angle * 0.5).sin();
    let cosine = (angle * 0.5).cos();
    for axis in 0..3 {
        let mut euler = [0.0_f32; 3];
        if let Some(slot) = euler.get_mut(axis) {
            *slot = angle;
        }
        let q = max_euler_quaternion(euler)?;
        for lane in 0..3 {
            let want = if lane == axis { -half } else { 0.0 };
            close(
                q.get(lane).copied().unwrap_or_default(),
                want,
                2e-6,
                "single-axis MaxEuler lane",
            );
        }
        close(q[3], cosine, 2e-6, "single-axis MaxEuler w");
    }
    // The order is (qY * qZ) * qX and not any of its permutations: with three
    // distinct angles the product differs from (qX * qY) * qZ.
    let mixed = max_euler_quaternion([0.3, 0.7, 1.1])?;
    let hamilton = |a: [f32; 4], b: [f32; 4]| {
        [
            (a[1] * b[2] + (a[3] * b[0] + b[3] * a[0])) - a[2] * b[1],
            (a[2] * b[0] + (a[3] * b[1] + b[3] * a[1])) - a[0] * b[2],
            (a[0] * b[1] + (a[3] * b[2] + b[3] * a[2])) - a[1] * b[0],
            ((a[3] * b[3] - a[0] * b[0]) - a[1] * b[1]) - a[2] * b[2],
        ]
    };
    let unit = |axis: usize, theta: f32| {
        let mut q = [0.0_f32, 0.0, 0.0, (theta * 0.5).cos()];
        if let Some(slot) = q.get_mut(axis) {
            *slot = -(theta * 0.5).sin();
        }
        q
    };
    let expected = hamilton(hamilton(unit(1, 0.7), unit(2, 1.1)), unit(0, 0.3));
    for lane in 0..4 {
        close(
            mixed.get(lane).copied().unwrap_or_default(),
            expected.get(lane).copied().unwrap_or_default(),
            2e-6,
            "MaxEuler product order",
        );
    }
    let other_order = hamilton(hamilton(unit(0, 0.3), unit(1, 0.7)), unit(2, 1.1));
    assert!(
        mixed
            .iter()
            .zip(other_order.iter())
            .any(|(a, b)| (a - b).abs() > 1e-3),
        "the order is not (qX * qY) * qZ, which is euler's slot order"
    );

    assert_eq!(
        rotation_axis_quaternion([Some(0.5), Some(0.25), None])?,
        None
    );

    assert_eq!(
        rotation_axis_quaternion([None, None, Some(1.0)])?,
        Some(max_euler_quaternion([0.0, 0.0, 1.0])?)
    );
    Ok(())
}

#[test]
fn the_rgba_modifier_ids_route_by_controller_width_and_sample_the_wing_keys() -> io::Result<()> {
    const RGBA_COLOUR_HERMITE: i16 = 70;

    const RGBA_LANE_LINEAR: i16 = 71;

    const RGBA_ALPHA_HERMITE: i16 = 75;

    const UV_SHIFT_HERMITE: i16 = 251;

    // One 48-byte vector-hermite key: value xyz, time, in xyzw, out xyzw.
    let vector_key = |value: [f32; 3], time: f32, tangent: [f32; 4]| {
        let mut body = floats(&[value[0], value[1], value[2], time]);
        body.extend_from_slice(&floats(&tangent));
        body.extend_from_slice(&floats(&tangent));
        body
    };
    let mut colour = vector_key([0.112_24, 0.471_88, 1.606_36], 0.0, [0.0, 0.0, 0.0, 1.0]);
    colour.extend_from_slice(&vector_key(
        [0.215_97, 1.473_3, 0.326_14],
        47.0,
        [0.0, 0.0, 0.0, 1.0],
    ));
    let bytes = package(
        99.0,
        &[TrackSpec::new(
            "lelf02_body",
            vec![
                ChannelSpec::new(RGBA_COLOUR_HERMITE, 2, colour).modes(0, 0),
                // 16-byte float-hermite keys: time, value, in, out.
                ChannelSpec::new(
                    RGBA_ALPHA_HERMITE,
                    2,
                    floats(&[0.0, 1.5, 0.0, 0.0, 90.0, 0.7, -0.0, 0.0]),
                )
                .modes(0, 0),
                ChannelSpec::new(
                    UV_SHIFT_HERMITE,
                    2,
                    floats(&[0.0, 0.0, 0.0, 1.0, 49.0, 1.0, 1.0, -1.0]),
                )
                .modes(0, 0),
                // 8-byte float-linear keys: time, value.
                ChannelSpec::new(RGBA_LANE_LINEAR, 2, floats(&[0.0, 0.25, 99.0, 0.75]))
                    .modes(0, 0)
                    .axis(2),
            ],
        )],
    );
    let animation = decode(&bytes)?;
    let kinds: Vec<_> = animation.tracks[0].channels.iter().map(pose_kind).collect();
    assert_eq!(
        kinds,
        vec![
            PoseKind::RgbaColour,
            PoseKind::RgbaAlpha,
            PoseKind::UvShift(0),
            PoseKind::RgbaLane(2),
        ]
    );

    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    sample_into(&animation, 0.0, false, &mut pose, &mut scratch)?;
    let raw = pose.raw_values();
    assert_eq!(raw.len(), 1);
    assert_eq!(raw[0].type_id, RGBA_COLOUR_HERMITE);
    // The console's own frame-0 quad: blue-dominant.
    match raw[0].value {
        lycoris_assets::animation::RawSample::Vector(value) => {
            close(value[0], 0.112_24, 1e-6, "wing tint r at frame 0");
            close(value[1], 0.471_88, 1e-6, "wing tint g at frame 0");
            close(value[2], 1.606_36, 1e-6, "wing tint b at frame 0");
        }
        other => return Err(invalid(&format!("wing tint is not a vector: {other:?}"))),
    }
    let scalar = |pose: &Pose, type_id: i16| -> io::Result<f32> {
        pose.scalars()
            .iter()
            .find(|value| value.type_id == type_id)
            .map(|value| value.value)
            .ok_or_else(|| invalid("channel did not reach the scalar store"))
    };
    close(scalar(&pose, RGBA_ALPHA_HERMITE)?, 1.5, 1e-6, "wing alpha");
    close(scalar(&pose, UV_SHIFT_HERMITE)?, 0.0, 1e-6, "wing U shift");

    // Frame 47 is the green peak the savestate's retained GIF traffic sits on:
    // its emitted wing vertices read `(32, 220, 49)`, whose `b/g` is 0.223 and
    // whose `r/g` is 0.145 — the same ratios this quad has.
    sample_into(&animation, 47.0, false, &mut pose, &mut scratch)?;
    match pose.raw_values()[0].value {
        lycoris_assets::animation::RawSample::Vector(value) => {
            close(value[1], 1.473_3, 1e-6, "wing tint g at frame 47");
            close(value[2] / value[1], 0.221_38, 1e-4, "wing tint b over g");
            close(value[0] / value[1], 0.146_59, 1e-4, "wing tint r over g");
        }
        other => return Err(invalid(&format!("wing tint is not a vector: {other:?}"))),
    }

    for frame in [0.0_f32, 11.0, 24.5, 49.0] {
        sample_into(&animation, frame, false, &mut pose, &mut scratch)?;
        close(
            scalar(&pose, UV_SHIFT_HERMITE)?,
            frame / 49.0,
            1e-6,
            "wing U shift ramp",
        );
    }

    sample_into(&animation, 11.0, false, &mut pose, &mut scratch)?;
    close(
        scalar(&pose, UV_SHIFT_HERMITE)?,
        0.224_489_81,
        1e-7,
        "the savestate's own 11/49",
    );
    Ok(())
}
