use lycoris_assets::animation::{Pose, Refusal, Sample, Scratch, sample_into, try_sample_channel};
use lycoris_assets::complement::{
    Binding, ComplementPoint, ComplementReport, Snapshot, UnknownPolicy, comp_rot_complement_time,
    comp_rot_dequantise, comp_rot_quantise, complement_parameter, complement_position,
    complement_rotation, complement_scalar, in_complement_region, sample_channel_complement,
    sample_complement_into, stamps_complement,
};
use lycoris_formats::fas::{Animation, ControllerClass, HFAS_VERSION, Limits, parse};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

const VECTOR_HERMITE_POSITION: i16 = 0;
const VECTOR_LINEAR_POSITION: i16 = 1;
const QUATERNION_HERMITE: i16 = 3;
const QUATERNION_LINEAR: i16 = 4;
const SQUAD: i16 = 6;
const VECTOR_HERMITE_SCALE: i16 = 7;
const FLOAT_LINEAR_AXIS: i16 = 10;
const COMP_ROT: i16 = 309;
const LOW_COMP_ROT: i16 = 336;
const ROTATION_AXIS: i16 = 12;

// ---------------------------------------------------------------------------
// Fixture builders
// ---------------------------------------------------------------------------

struct ChannelSpec {
    axis: u8,
    type_id: i16,
    key_count: i16,
    body: Vec<u8>,
}
impl ChannelSpec {
    fn new(type_id: i16, key_count: i16, body: Vec<u8>) -> Self {
        Self {
            axis: 0,
            type_id,
            key_count,
            body,
        }
    }
    fn axis(mut self, axis: u8) -> Self {
        self.axis = axis;
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x10];
        record[0] = 1;
        record[1] = 1;
        record[2] = self.axis;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(&self.key_count.to_le_bytes());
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
    channels: Vec<ChannelSpec>,
}
impl TrackSpec {
    fn new(name: &'static str, channels: Vec<ChannelSpec>) -> Self {
        Self { name, channels }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x20];
        let name = self.name.as_bytes();
        record[..name.len()].copy_from_slice(name);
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

fn vector_hermite_key(value: [f32; 3], time: f32, tin: [f32; 3], tout: [f32; 3]) -> Vec<u8> {
    floats(&[
        value[0], value[1], value[2], time, tin[0], tin[1], tin[2], 0.0, tout[0], tout[1], tout[2],
        0.0,
    ])
}

fn vector_linear_key(value: [f32; 3], time: f32) -> Vec<u8> {
    floats(&[value[0], value[1], value[2], time])
}
/// One 32-byte quaternion key: time, ease-in, ease-out, spare, quad at `+0x10`.
fn quaternion_key(time: f32, ease_in: f32, ease_out: f32, value: [f32; 4]) -> Vec<u8> {
    floats(&[
        time, ease_in, ease_out, 0.0, value[0], value[1], value[2], value[3],
    ])
}
/// One 48-byte squad key: the quaternion key plus the control quad at `+0x20`.
fn squad_key(time: f32, value: [f32; 4], auxiliary: [f32; 4]) -> Vec<u8> {
    let mut out = quaternion_key(time, 0.0, 0.0, value);
    out.extend_from_slice(&floats(&auxiliary));
    out
}
fn comp_rot_key(components: [i16; 3], time: i16) -> Vec<u8> {
    let mut out = Vec::new();
    for value in components {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&time.to_le_bytes());
    out
}

fn close(got: f32, want: f32, tolerance: f32, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: got {got}, want {want}"
    );
}
fn close3(got: [f32; 3], want: [f32; 3], tolerance: f32, what: &str) {
    for lane in 0..3 {
        close(
            got[lane],
            want[lane],
            tolerance,
            &format!("{what} lane {lane}"),
        );
    }
}
fn close4(got: [f32; 4], want: [f32; 4], tolerance: f32, what: &str) {
    for lane in 0..4 {
        close(
            got[lane],
            want[lane],
            tolerance,
            &format!("{what} lane {lane}"),
        );
    }
}

fn first_channel<'a>(
    animation: &'a Animation<'a>,
) -> io::Result<&'a lycoris_formats::fas::Channel<'a>> {
    animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("fixture has no channel"))
}

/// A textbook slerp, written independently of the module under test, so a
/// compressed-rotation blend is checked against maths rather than against
/// itself. Only valid for a non-negative dot, which every fixture here has.
fn textbook_slerp(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    let dot = (((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])) + (a[3] * b[3]);
    let theta = dot.clamp(-1.0, 1.0).acos();
    if theta.abs() < 1e-6 {
        return b;
    }
    let sine = theta.sin();
    let wa = ((1.0 - s) * theta).sin() / sine;
    let wb = (s * theta).sin() / sine;
    std::array::from_fn(|lane| a[lane] * wa + b[lane] * wb)
}

// ---------------------------------------------------------------------------
// Which type ids are stamped at all
// ---------------------------------------------------------------------------

#[test]
fn the_jump_table_says_which_ids_get_a_complement_point() {
    for skipped in [
        25, 26, 27, 28, 29, 36, 48, 61, 73, 75, 79, 80, 81, 188, 324, 335,
    ] {
        assert!(
            !stamps_complement(skipped),
            "type {skipped} jumps to 0x0023E748 and stamps nothing"
        );
    }
    // The pose classes all stamp.
    for stamped in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 309, 336] {
        assert!(stamps_complement(stamped), "type {stamped} is stamped");
    }

    assert!(stamps_complement(62), "type 62 reaches 0x0023E530");
    assert!(stamps_complement(249), "type 249 reaches 0x0023E688");
    assert!(stamps_complement(252), "type 252 reaches 0x0023E688");
    assert!(!stamps_complement(80), "type 80 really is skipped");
    // The ambient ids are all skipped, so a map's ambient keeps its ordinary
    // sampled value through a character's blend.
    for ambient in [79, 80, 81] {
        assert!(!stamps_complement(ambient));
    }
}

// ---------------------------------------------------------------------------
// Per-class hand values
// ---------------------------------------------------------------------------

/// `V` position: key 0 at frame 0 with value (10,20,30) and in-tangent
/// (4,8,12); a second key so the channel is a segment, not a single point.
fn vector_hermite_package() -> Vec<u8> {
    let mut body = vector_hermite_key([10.0, 20.0, 30.0], 0.0, [4.0, 8.0, 12.0], [0.0; 3]);
    body.extend_from_slice(&vector_hermite_key([0.0; 3], 10.0, [0.0; 3], [0.0; 3]));
    package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(VECTOR_HERMITE_POSITION, 2, body)],
        )],
    )
}

#[test]
fn vector_hermite_blends_from_the_snapshot_with_a_zero_out_tangent() -> io::Result<()> {
    let bytes = vector_hermite_package();
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let snapshot = [2.0f32, 4.0, 6.0];

    close(
        complement_parameter(ControllerClass::VectorHermite, -10.0, 10.0, 0.0),
        0.0,
        0.0,
        "s at the switch tick",
    );
    close(
        complement_parameter(ControllerClass::VectorHermite, -5.0, 10.0, 0.0),
        0.5,
        0.0,
        "s mid-blend",
    );
    // At s = 0 the basis is h00 = 1: the pose is the snapshot, to the bit.
    assert_eq!(
        complement_position(channel, -10.0, 10.0, snapshot),
        Ok(snapshot)
    );
    // s = 0.5: h00 = 0.5, h01 = 0.5, h11 = -0.125.
    //   x = 0.5*2 + 0.5*10 - 0.125*4  =  5.5
    //   y = 0.5*4 + 0.5*20 - 0.125*8  = 11.0
    //   z = 0.5*6 + 0.5*30 - 0.125*12 = 16.5
    let mid = complement_position(channel, -5.0, 10.0, snapshot).map_err(io::Error::from)?;
    close3(mid, [5.5, 11.0, 16.5], 1e-6, "V mid-blend");
    // s -> 1 is key 0.
    let end = complement_position(channel, -1e-4, 10.0, snapshot).map_err(io::Error::from)?;
    close3(end, [10.0, 20.0, 30.0], 1e-3, "V at the zero crossing");
    // A scale channel is the same class and the same curve.
    let scale_bytes = {
        let mut body = vector_hermite_key([10.0, 20.0, 30.0], 0.0, [4.0, 8.0, 12.0], [0.0; 3]);
        body.extend_from_slice(&vector_hermite_key([0.0; 3], 10.0, [0.0; 3], [0.0; 3]));
        package(
            30.0,
            &[TrackSpec::new(
                "Bip01",
                vec![ChannelSpec::new(VECTOR_HERMITE_SCALE, 2, body)],
            )],
        )
    };
    let scale_animation = decode(&scale_bytes)?;
    let scale_channel = first_channel(&scale_animation)?;
    let scale_mid =
        complement_position(scale_channel, -5.0, 10.0, snapshot).map_err(io::Error::from)?;
    close3(scale_mid, [5.5, 11.0, 16.5], 1e-6, "scale mid-blend");
    Ok(())
}

#[test]
fn vector_linear_blends_linearly_and_extrapolates_below_minus_t() -> io::Result<()> {
    let mut body = vector_linear_key([10.0, 20.0, 30.0], 0.0);
    body.extend_from_slice(&vector_linear_key([0.0; 3], 10.0));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(VECTOR_LINEAR_POSITION, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let snapshot = [0.0f32; 3];
    // s = 0.75 at t = -2.5 with T = 10.
    let mid = complement_position(channel, -2.5, 10.0, snapshot).map_err(io::Error::from)?;
    close3(mid, [7.5, 15.0, 22.5], 1e-6, "v mid-blend");
    // No clamp on s: the engine has none, so a counter below -T extrapolates.
    let below = complement_position(channel, -20.0, 10.0, snapshot).map_err(io::Error::from)?;
    close3(below, [-10.0, -20.0, -30.0], 1e-5, "v below -T");
    Ok(())
}

#[test]
fn quaternion_hermite_eases_the_slerp_parameter_with_key_zeros_in_ease() -> io::Result<()> {
    // key 0 is a 90-degree rotation about x, so a slerp parameter reads back
    // directly as an angle.
    let ninety = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let identity = [0.0, 0.0, 0.0, 1.0];
    for (ease_in, want_degrees) in [(0.0f32, 45.0f32), (1.0, 33.75)] {
        let mut body = quaternion_key(0.0, ease_in, 0.0, ninety);
        body.extend_from_slice(&quaternion_key(10.0, 0.0, 0.0, identity));
        let bytes = package(
            30.0,
            &[TrackSpec::new(
                "Bip01",
                vec![ChannelSpec::new(QUATERNION_HERMITE, 2, body)],
            )],
        );
        let animation = decode(&bytes)?;
        let channel = first_channel(&animation)?;
        // s = 0.5: u = s^2(3-2s) + (s-1)s^2 * key0.in = 0.5 - 0.125*in.
        let mid = complement_rotation(channel, -5.0, 10.0, identity).map_err(io::Error::from)?;
        let half = (want_degrees.to_radians() * 0.5).sin();
        let cos_half = (want_degrees.to_radians() * 0.5).cos();
        close4(mid, [half, 0.0, 0.0, cos_half], 1e-6, "Q mid-blend");
        // The switch tick is the snapshot; the zero crossing is key 0.
        let start = complement_rotation(channel, -10.0, 10.0, identity).map_err(io::Error::from)?;
        close4(start, identity, 1e-6, "Q at the switch tick");
        let end = complement_rotation(channel, -1e-4, 10.0, identity).map_err(io::Error::from)?;
        close4(end, ninety, 1e-4, "Q at the zero crossing");
    }
    Ok(())
}

#[test]
fn quaternion_linear_blends_on_the_plain_parameter() -> io::Result<()> {
    let ninety = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let identity = [0.0, 0.0, 0.0, 1.0];
    // A non-zero ease on key 0 must NOT reach a `q` channel: the linear
    // controller has no cubic basis at all.
    let mut body = quaternion_key(0.0, 1.0, 0.0, ninety);
    body.extend_from_slice(&quaternion_key(10.0, 0.0, 0.0, identity));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(QUATERNION_LINEAR, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let mid = complement_rotation(channel, -5.0, 10.0, identity).map_err(io::Error::from)?;
    let half = 45.0f32.to_radians() * 0.5;
    close4(
        mid,
        [half.sin(), 0.0, 0.0, half.cos()],
        1e-6,
        "q mid-blend is a plain 45 degrees",
    );
    Ok(())
}

#[test]
fn comp_rot_quantises_the_snapshot_and_truncates_its_time() -> io::Result<()> {
    assert_eq!(comp_rot_quantise([0.1, 0.2, 0.3, 0.9]), [3276, 6553, 9830]);
    assert_eq!(
        comp_rot_quantise([0.1, 0.2, 0.3, -0.9]),
        [-3276, -6553, -9830],
        "w < 0 negates the integers, so the stored key has w >= 0"
    );
    assert_eq!(
        comp_rot_quantise([-0.1, 0.0, 0.0, 0.9]),
        [-3276, 0, 0],
        "truncation is toward zero, not floor"
    );
    assert_eq!(
        comp_rot_quantise([2.0, -2.0, 0.5, 0.9]),
        [32767, -32768, 16384],
        "the clamp is the engine's two endpoints"
    );
    // The time is `int16(trunc(-T))`: a T of 10.7 blends a compressed channel
    // over [-10, key0.time] while the float-time classes use -10.7.
    close(comp_rot_complement_time(10.0), -10.0, 0.0, "comp rot t0");
    close(
        comp_rot_complement_time(10.7),
        -10.0,
        0.0,
        "comp rot t0 trunc",
    );
    close(
        complement_parameter(ControllerClass::CompRot, -5.0, 10.7, 0.0),
        0.5,
        0.0,
        "compressed s uses the truncated t0",
    );
    close(
        complement_parameter(ControllerClass::QuaternionHermite, -5.0, 10.7, 0.0),
        5.7 / 10.7,
        1e-6,
        "float-time classes use the exact -T",
    );
    // Dequantise is the parser's own spelling, so the snapshot and the keys it
    // blends toward come back on the same scale.
    close4(
        comp_rot_dequantise([16384, 0, 0]),
        [0.5, 0.0, 0.0, 0.75f32.sqrt()],
        1e-6,
        "dequantise",
    );
    Ok(())
}

#[test]
fn comp_rot_blends_from_the_requantised_snapshot() -> io::Result<()> {
    // key 0 is the identity, so the blend is a plain slerp from the snapshot.
    let mut body = comp_rot_key([0, 0, 0], 0);
    body.extend_from_slice(&comp_rot_key([0, 0, 0], 10));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(COMP_ROT, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    // 0.5 * 32768 is exactly 16384, so the snapshot survives quantisation and
    // the blend is a 60-degree rotation about x slerped to the identity.
    let snapshot = [0.5f32, 0.0, 0.0, 0.75f32.sqrt()];
    let start = complement_rotation(channel, -10.0, 10.0, snapshot).map_err(io::Error::from)?;
    close4(start, snapshot, 1e-6, "C at the switch tick");
    let mid = complement_rotation(channel, -5.0, 10.0, snapshot).map_err(io::Error::from)?;
    // Half of 60 degrees is 30.
    let half = 30.0f32.to_radians() * 0.5;
    close4(
        mid,
        [half.sin(), 0.0, 0.0, half.cos()],
        1e-6,
        "C mid-blend is 30 degrees",
    );
    // And against a textbook slerp written independently of the module.
    close4(
        mid,
        textbook_slerp(snapshot, [0.0, 0.0, 0.0, 1.0], 0.5),
        1e-6,
        "C against a textbook slerp",
    );
    Ok(())
}

#[test]
fn squad_blends_through_squadslerp_and_refuses_the_zero_length_tangent() -> io::Result<()> {
    let ninety = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let identity = [0.0, 0.0, 0.0, 1.0];
    let mut body = squad_key(0.0, ninety, ninety);
    body.extend_from_slice(&squad_key(10.0, identity, identity));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(SQUAD, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;

    assert_eq!(
        complement_rotation(channel, -10.0, 10.0, identity),
        Err(Refusal::ComplementSquadZeroTangent)
    );
    // At s = 0.5 the inner slerp is 45 degrees, the tangent slerp normalises
    // back to key 0's control quad (90 degrees), and the outer factor is
    // 2(1-s)s = 0.5: halfway between 45 and 90 is 67.5.
    let mid = complement_rotation(channel, -5.0, 10.0, identity).map_err(io::Error::from)?;
    let half = 67.5f32.to_radians() * 0.5;
    close4(
        mid,
        [half.sin(), 0.0, 0.0, half.cos()],
        1e-6,
        "S mid-blend is 67.5 degrees",
    );
    Ok(())
}

#[test]
fn low_comp_rot_and_euler_axis_blend_from_stamped_pose() -> io::Result<()> {
    let low = |x: i32, y: i32, z: i32, t: i32| {
        let mut out = Vec::new();
        for value in [x, y, z, t] {
            out.extend_from_slice(&value.to_le_bytes()[..3]);
        }
        out
    };
    let quarter = (std::f32::consts::FRAC_1_SQRT_2 * 8_388_607.0) as i32;
    let mut body = low(quarter, 0, 0, 0);
    body.extend_from_slice(&low(0, 0, 0, 10));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(LOW_COMP_ROT, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let snap = [0.0, 0.0, 0.0, -1.0];
    let value = complement_rotation(channel, -5.0, 10.0, snap).map_err(io::Error::from)?;

    let expected = [
        std::f32::consts::FRAC_PI_8.sin(),
        0.0,
        0.0,
        std::f32::consts::FRAC_PI_8.cos(),
    ];
    close4(value, expected, 2e-5, "low-compressed midpoint");
    let start = complement_rotation(channel, -10.0, 10.0, snap).map_err(io::Error::from)?;
    close4(start, [0.0, 0.0, 0.0, 1.0], 1e-6, "low-compressed start");
    close(
        lycoris_assets::complement::low_comp_rot_complement_time(10.7),
        -10.0,
        0.0,
        "low-compressed signed-24 time",
    );
    assert_eq!(
        lycoris_assets::complement::low_comp_rot_quantise([-0.25, 0.25, 2.0, -1.0]),
        [2_097_151, -2_097_151, -8_388_608],
        "native integer sign flip precedes signed-24 clamp"
    );
    close(
        lycoris_assets::complement::low_comp_rot_complement_time(40_000.7),
        -40_000.0,
        0.0,
        "low-compressed time retains the range beyond signed-16",
    );

    let x60 = [
        -(std::f32::consts::FRAC_PI_6).sin(),
        0.0,
        0.0,
        (std::f32::consts::FRAC_PI_6).cos(),
    ];
    let axes = lycoris_assets::complement::to_max_euler(x60).map_err(io::Error::from)?;
    close(axes[0], std::f32::consts::FRAC_PI_3, 1e-5, "ToMaxEuler X");
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(ROTATION_AXIS, 2, floats(&[0.0, 10.0, 10.0, 1.0])).axis(0)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let point = ComplementPoint {
        rotation: x60,
        ..ComplementPoint::default()
    };
    let sample = sample_channel_complement(channel, -5.0, 10.0, &point, &mut Scratch::new())
        .map_err(io::Error::from)?;
    match sample {
        Sample::Scalar(value) => close(
            value,
            (std::f32::consts::FRAC_PI_3 + 10.0) * 0.5,
            1e-5,
            "rotation-axis midpoint from ToMaxEuler stamp",
        ),
        other => return Err(invalid(&format!("expected scalar, got {other:?}"))),
    }
    Ok(())
}

#[test]
fn stamped_rotation_classes_reach_pose_sampler_without_cuts() -> io::Result<()> {
    let mut low = Vec::new();
    for value in [5_932_164i32, 0, 0, 0, 0, 0, 0, 10] {
        low.extend_from_slice(&value.to_le_bytes()[..3]);
    }
    let euler = floats(&[0.0, 10.0, 10.0, 1.0]);
    let bytes = package(
        30.0,
        &[
            TrackSpec::new("Low", vec![ChannelSpec::new(LOW_COMP_ROT, 2, low)]),
            TrackSpec::new(
                "Axis",
                vec![ChannelSpec::new(ROTATION_AXIS, 2, euler).axis(0)],
            ),
        ],
    );
    let animation = decode(&bytes)?;
    let mut snapshot = Snapshot::prepare(2)?;
    snapshot.stamp(
        0,
        ComplementPoint {
            rotation: [0.0, 0.0, 0.0, -1.0],
            ..ComplementPoint::default()
        },
    );
    let x60 = [
        -std::f32::consts::FRAC_PI_6.sin(),
        0.0,
        0.0,
        std::f32::consts::FRAC_PI_6.cos(),
    ];
    snapshot.stamp(
        1,
        ComplementPoint {
            rotation: x60,
            ..ComplementPoint::default()
        },
    );
    let binding = Binding::identity(2)?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 2);
    assert!(report.cuts().is_empty());
    let rotation = pose.rotation(0).ok_or_else(|| invalid("no low rotation"))?;
    close(
        rotation[0],
        std::f32::consts::FRAC_PI_8.sin(),
        1e-4,
        "pose sampler low-compressed rotation",
    );
    close(
        pose.rotation_axis(1)[0].ok_or_else(|| invalid("no Euler axis"))?,
        (std::f32::consts::FRAC_PI_3 + 10.0) * 0.5,
        1e-5,
        "pose sampler Euler axis",
    );
    sample_complement_into(
        &animation,
        0.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 0, "key zero uses its ordinary value");

    let unbound = Binding::by_name(&animation, &[b"Low"])?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &unbound,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.unbound(), 1, "absent node skips its stamp");
    assert_eq!(report.blended(), 1);
    Ok(())
}

#[test]
fn complement_skips_once_stores_without_discarding_other_channel_motion() -> io::Result<()> {
    let bytes = package(
        30.0,
        &[
            TrackSpec::new(
                "Once",
                vec![ChannelSpec::new(ROTATION_AXIS, 2, floats(&[0.0, 10.0, 10.0, 1.0])).axis(0)],
            ),
            TrackSpec::new(
                "Live",
                vec![ChannelSpec::new(ROTATION_AXIS, 2, floats(&[0.0, 10.0, 10.0, 1.0])).axis(0)],
            ),
        ],
    );
    let mut animation = decode(&bytes)?;
    animation.tracks[0].channels[0].per_object_flag = 1;
    animation.tracks[1].channels[0].per_object_flag = 0;
    let mut snapshot = Snapshot::prepare(2)?;
    for index in 0..2 {
        snapshot.stamp(
            index,
            ComplementPoint {
                rotation: [0.0, 0.0, 0.0, -1.0],
                ..ComplementPoint::default()
            },
        );
    }
    let binding = Binding::identity(2)?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    // Before the first nonnegative apply, both channels interpolate. Later
    // negative calls also retain the once store; they do not reset +6A.
    for (frame, applied, expected_blends) in [
        (-5.0, false, 2),
        (0.0, false, 0),
        (2.0, true, 0),
        (-2.0, true, 1),
        (-5.0, false, 2),
    ] {
        lycoris_assets::complement::sample_complement_into_with_controller_state(
            &animation,
            frame,
            10.0,
            &snapshot,
            &binding,
            UnknownPolicy::Refuse,
            false,
            &mut pose,
            &mut scratch,
            &mut report,
            None,
            applied,
        )?;
        assert_eq!(pose.rotation_axis(0)[0].is_none(), applied);
        assert!(pose.rotation_axis(1)[0].is_some());
        assert_eq!(report.blended(), expected_blends);
        assert!(report.cuts().is_empty());
    }
    // An explicit no-store parent-link decision remains a no-store even when
    // the controller's once latch would otherwise admit the channel.
    let frames = vec![vec![Some(-5.0)], vec![None]];
    lycoris_assets::complement::sample_complement_into_with_controller_state(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
        Some(&frames),
        true,
    )?;
    assert_eq!(pose.rotation_axis(0)[0], None);
    assert_eq!(pose.rotation_axis(1)[0], None);
    assert_eq!(report.blended(), 0);
    Ok(())
}

#[test]
fn special_float_and_vector_arms_stamp_their_own_first_key() -> io::Result<()> {
    let mut vector_keys = vector_linear_key([2.0, 4.0, 6.0], 0.0);
    vector_keys.extend_from_slice(&vector_linear_key([8.0, 10.0, 12.0], 10.0));
    let bytes = package(
        30.0,
        &[
            TrackSpec::new(
                "Uv",
                vec![ChannelSpec::new(249, 2, floats(&[0.0, 10.0, 10.0, 20.0]))],
            ),
            TrackSpec::new("Wave", vec![ChannelSpec::new(205, 2, vector_keys)]),
        ],
    );
    let animation = decode(&bytes)?;
    let binding = Binding::identity(2)?;
    let mut snapshot = Snapshot::prepare(2)?;
    for node in 0..2 {
        snapshot.seed(
            node,
            ComplementPoint {
                position: [100.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [100.0; 3],
            },
        );
    }
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 2);
    assert!(report.cuts().is_empty());
    assert_eq!(pose.scalars().len(), 1);
    close(pose.scalars()[0].value, 10.0, 0.0, "first-key UV shift");
    let lycoris_assets::animation::RawSample::Vector(value) = pose.raw_values()[0].value else {
        return Err(invalid("expected special vector"));
    };
    close3(value, [2.0, 4.0, 6.0], 0.0, "first-key vector");
    Ok(())
}

#[test]
fn modifier_float_uses_exact_entry_stamp_and_refuses_missing_capture() -> io::Result<()> {
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "RgbaNode",
            vec![ChannelSpec::new(71, 2, floats(&[0.0, 10.0, 10.0, 20.0])).axis(1)],
        )],
    );
    let animation = decode(&bytes)?;
    let binding = Binding::identity(1)?;
    let mut snapshot = Snapshot::prepare(1)?;
    snapshot.seed(0, ComplementPoint::default());
    snapshot.prepare_channel_stamps(&animation)?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Cut,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(
        report.cuts().len(),
        1,
        "missing modifier capture is explicit"
    );
    assert_eq!(report.cuts()[0].reason, Refusal::ComplementFloatStamp);
    snapshot.set_channel_stamp(0, 0, lycoris_assets::complement::EntryStamp::Scalar(4.0))?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 1);
    assert!(report.cuts().is_empty());
    assert_eq!(
        pose.scalars().len(),
        1,
        "complement replaces the native entry in place"
    );
    let scalar = pose
        .scalars()
        .iter()
        .find(|row| row.type_id == 71)
        .ok_or_else(|| invalid("no sampled modifier lane"))?;
    close(scalar.value, 7.0, 1e-5, "modifier entry's stamped scalar");
    snapshot.clear_channel_stamps();
    assert_eq!(snapshot.channel_stamp(0, 0), None);
    assert!(
        sample_complement_into(
            &animation,
            -5.0,
            10.0,
            &snapshot,
            &binding,
            UnknownPolicy::Refuse,
            false,
            &mut pose,
            &mut scratch,
            &mut report,
        )
        .is_err(),
        "strict scalar capture refuses missing owner"
    );
    Ok(())
}

#[test]
fn modifier_rgb_vector_replaces_the_normal_sample_in_entry_order() -> io::Result<()> {
    let mut keys = vector_linear_key([10.0, 20.0, 30.0], 0.0);
    keys.extend_from_slice(&vector_linear_key([20.0, 30.0, 40.0], 10.0));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "RgbaNode",
            vec![ChannelSpec::new(68, 2, keys)],
        )],
    );
    let animation = decode(&bytes)?;
    let binding = Binding::identity(1)?;
    let mut snapshot = Snapshot::prepare(1)?;
    snapshot.prepare_channel_stamps(&animation)?;
    snapshot.set_channel_stamp(
        0,
        0,
        lycoris_assets::complement::EntryStamp::Vector([2.0, 4.0, 6.0]),
    )?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 1);
    assert_eq!(pose.raw_values().len(), 1, "no duplicate vector entry");
    let lycoris_assets::animation::RawSample::Vector(value) = pose.raw_values()[0].value else {
        return Err(invalid("expected a vector RGB sample"));
    };
    close3(value, [6.0, 12.0, 18.0], 1e-5, "modifier RGB complement");
    Ok(())
}

#[test]
fn scale_axis_stamp_reads_the_node_scale_lane() -> io::Result<()> {
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "ScaleNode",
            vec![ChannelSpec::new(14, 2, floats(&[0.0, 10.0, 10.0, 20.0])).axis(2)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let point = ComplementPoint {
        scale: [2.0, 3.0, 4.0],
        ..ComplementPoint::default()
    };
    let sample = sample_channel_complement(channel, -5.0, 10.0, &point, &mut Scratch::new())
        .map_err(io::Error::from)?;
    match sample {
        Sample::Scalar(value) => close(value, 7.0, 1e-5, "node scale Z stamp"),
        other => return Err(invalid(&format!("expected scalar, got {other:?}"))),
    }
    Ok(())
}

#[test]
fn per_axis_position_blends_from_the_snapshots_own_lane() -> io::Result<()> {
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(FLOAT_LINEAR_AXIS, 2, floats(&[0.0, 100.0, 10.0, 0.0])).axis(1)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    let value = complement_scalar(channel, -5.0, 10.0, 4.0).map_err(io::Error::from)?;
    close(value, 52.0, 1e-6, "per-axis position mid-blend");
    let point = ComplementPoint {
        position: [2.0, 4.0, 6.0],
        ..ComplementPoint::default()
    };
    let sample = sample_channel_complement(channel, -5.0, 10.0, &point, &mut Scratch::new())
        .map_err(io::Error::from)?;
    match sample {
        Sample::Scalar(value) => close(value, 52.0, 1e-6, "lane 1 of the snapshot"),
        other => return Err(invalid(&format!("expected a scalar, got {other:?}"))),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The region rule
// ---------------------------------------------------------------------------

#[test]
fn the_region_test_is_the_first_key_time_not_zero() -> io::Result<()> {
    // key 0 at frame 5: the channel keeps blending past the zero crossing,
    // which is what 1,665 channels of the character corpus do.
    let mut body = vector_linear_key([10.0, 0.0, 0.0], 5.0);
    body.extend_from_slice(&vector_linear_key([0.0; 3], 15.0));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(VECTOR_LINEAR_POSITION, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let channel = first_channel(&animation)?;
    assert!(in_complement_region(channel, -10.0));
    assert!(in_complement_region(channel, 3.0), "3 < key0.time == 5");
    assert!(!in_complement_region(channel, 5.0));
    // s = (3 + 10)/(5 + 10) = 13/15.
    let value = complement_position(channel, 3.0, 10.0, [0.0; 3]).map_err(io::Error::from)?;
    close(value[0], 10.0 * 13.0 / 15.0, 1e-5, "blend past zero");
    // At or above the first key the complement point is never consulted again.
    let sampled = sample_channel_complement(
        channel,
        7.0,
        10.0,
        &ComplementPoint::default(),
        &mut Scratch::new(),
    )
    .map_err(io::Error::from)?;
    let plain = try_sample_channel(channel, 7.0, &mut Scratch::new()).map_err(io::Error::from)?;
    assert_eq!(sampled, plain, "past key 0 the sampler answers unchanged");
    Ok(())
}

// ---------------------------------------------------------------------------
// The pose-level entry
// ---------------------------------------------------------------------------

fn two_track_package() -> Vec<u8> {
    let mut position = vector_hermite_key([10.0, 20.0, 30.0], 0.0, [4.0, 8.0, 12.0], [0.0; 3]);
    position.extend_from_slice(&vector_hermite_key([0.0; 3], 10.0, [0.0; 3], [0.0; 3]));
    let ninety = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let mut rotation = quaternion_key(0.0, 0.0, 0.0, ninety);
    rotation.extend_from_slice(&quaternion_key(10.0, 0.0, 0.0, [0.0, 0.0, 0.0, 1.0]));
    package(
        30.0,
        &[
            TrackSpec::new(
                "MoveBox",
                vec![ChannelSpec::new(VECTOR_HERMITE_POSITION, 2, position)],
            ),
            TrackSpec::new(
                "Bip01",
                vec![ChannelSpec::new(QUATERNION_HERMITE, 2, rotation)],
            ),
        ],
    )
}

#[test]
fn the_pose_entry_blends_bound_tracks_and_leaves_unbound_ones_alone() -> io::Result<()> {
    let bytes = two_track_package();
    let animation = decode(&bytes)?;
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;

    let binding = Binding::by_name(&animation, &[b"MoveBox"])?;
    let mut snapshot = Snapshot::prepare(1)?;
    snapshot.stamp(
        0,
        ComplementPoint {
            position: [2.0, 4.0, 6.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        },
    );
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Cut,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 1);
    assert_eq!(report.unbound(), 1, "Bip01 binds to no node");
    assert!(report.cuts().is_empty());
    let position = pose
        .position(0)
        .ok_or_else(|| invalid("no root position"))?;
    close3(position, [5.5, 11.0, 16.5], 1e-6, "blended root position");
    // The unbound track keeps exactly what the ordinary sampler wrote.
    let mut plain = Pose::prepare(&animation)?;
    sample_into(&animation, -5.0, false, &mut plain, &mut scratch)?;
    assert_eq!(pose.rotation(1), plain.rotation(1));

    // A zero blend is refused: the hard cut is `sample_into` at the block's
    // start frame, not a complement segment of length zero.
    assert!(
        sample_complement_into(
            &animation,
            -5.0,
            0.0,
            &snapshot,
            &binding,
            UnknownPolicy::Cut,
            false,
            &mut pose,
            &mut scratch,
            &mut report,
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn at_and_above_the_first_key_the_pose_is_the_ordinary_sample() -> io::Result<()> {
    let bytes = two_track_package();
    let animation = decode(&bytes)?;
    let binding = Binding::by_name(&animation, &[b"MoveBox", b"Bip01"])?;
    let mut snapshot = Snapshot::prepare(2)?;
    for node in 0..2 {
        snapshot.stamp(
            node,
            ComplementPoint {
                position: [99.0, 99.0, 99.0],
                rotation: [1.0, 0.0, 0.0, 0.0],
                scale: [9.0; 3],
            },
        );
    }
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    for frame in [0.0f32, 2.5, 7.0] {
        let mut blended = Pose::prepare(&animation)?;
        let mut plain = Pose::prepare(&animation)?;
        sample_complement_into(
            &animation,
            frame,
            10.0,
            &snapshot,
            &binding,
            UnknownPolicy::Refuse,
            false,
            &mut blended,
            &mut scratch,
            &mut report,
        )?;
        sample_into(&animation, frame, false, &mut plain, &mut scratch)?;
        assert_eq!(report.blended(), 0, "nothing blends at frame {frame}");
        for track in 0..animation.tracks.len() {
            assert_eq!(blended.position(track), plain.position(track));
            assert_eq!(blended.rotation(track), plain.rotation(track));
            assert_eq!(blended.scale(track), plain.scale(track));
        }
    }
    Ok(())
}

#[test]
fn an_unsettled_class_is_cut_per_channel_and_reported() -> io::Result<()> {
    let identity = [0.0, 0.0, 0.0, 1.0];
    let mut body = squad_key(0.0, identity, identity);
    body.extend_from_slice(&squad_key(10.0, identity, identity));
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Bip01",
            vec![ChannelSpec::new(SQUAD, 2, body)],
        )],
    );
    let animation = decode(&bytes)?;
    let binding = Binding::identity(animation.tracks.len())?;
    let mut snapshot = Snapshot::prepare(1)?;
    snapshot.stamp(0, ComplementPoint::default());
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    // At exactly -T the squad tangent is zero-length; the Cut policy keeps the
    // ordinary sampled value and records why, and nothing is invented.
    sample_complement_into(
        &animation,
        -10.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Cut,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.blended(), 0);
    assert_eq!(report.cuts().len(), 1);
    let cut = report
        .cuts()
        .first()
        .ok_or_else(|| invalid("expected one cut"))?;
    assert_eq!(cut.reason, Refusal::ComplementSquadZeroTangent);
    assert_eq!(cut.type_id, SQUAD);
    // The Refuse policy fails the whole pose instead.
    assert!(
        sample_complement_into(
            &animation,
            -10.0,
            10.0,
            &snapshot,
            &binding,
            UnknownPolicy::Refuse,
            false,
            &mut pose,
            &mut scratch,
            &mut report,
        )
        .is_err()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The recipe of animation-blending.md section 5, frame by frame
// ---------------------------------------------------------------------------

#[test]
fn the_frame_by_frame_recipe_runs_minus_ten_to_zero() -> io::Result<()> {
    // Section 5, step 3: with T = 10 and a counter stepping by one clip frame a
    // tick, `s = (counter + T)/(key0.time + T)` runs 0, 0.1, ... 1.0, the pose
    // is the snapshot at the switch tick and key 0 at the crossing, and every
    // channel moves monotonically between them.
    let bytes = two_track_package();
    let animation = decode(&bytes)?;
    let binding = Binding::by_name(&animation, &[b"MoveBox", b"Bip01"])?;
    let snapshot_position = [2.0f32, 4.0, 6.0];
    let snapshot_rotation = [0.0f32, 0.0, 0.0, 1.0];
    let mut snapshot = Snapshot::prepare(2)?;
    for node in 0..2 {
        snapshot.stamp(
            node,
            ComplementPoint {
                position: snapshot_position,
                rotation: snapshot_rotation,
                scale: [1.0; 3],
            },
        );
    }
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    let position_channel = animation
        .tracks
        .first()
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("no position channel"))?;
    let rotation_channel = animation
        .tracks
        .get(1)
        .and_then(|track| track.channels.first())
        .ok_or_else(|| invalid("no rotation channel"))?;

    let mut counter = -10.0f32;
    let mut previous_x = f32::NEG_INFINITY;
    let mut frames = Vec::new();
    for step in 0..=10 {
        frames.push(counter);
        if counter < 0.0 {
            sample_complement_into(
                &animation,
                counter,
                10.0,
                &snapshot,
                &binding,
                UnknownPolicy::Refuse,
                false,
                &mut pose,
                &mut scratch,
                &mut report,
            )?;
            assert_eq!(report.blended(), 2, "both channels blend at {counter}");
            // The batched entry equals the per-channel reference, exactly.
            let reference = complement_position(position_channel, counter, 10.0, snapshot_position)
                .map_err(io::Error::from)?;
            assert_eq!(pose.position(0), Some(reference));
            let reference = complement_rotation(rotation_channel, counter, 10.0, snapshot_rotation)
                .map_err(io::Error::from)?;
            assert_eq!(pose.rotation(1), Some(reference));
        } else {
            sample_into(&animation, counter, false, &mut pose, &mut scratch)?;
        }
        let position = pose.position(0).ok_or_else(|| invalid("no position"))?;
        if step == 0 {
            close3(
                position,
                snapshot_position,
                0.0,
                "the switch tick is the snapshot, to the bit",
            );
        }
        assert!(
            position[0] >= previous_x,
            "step {step}: the blend moves monotonically ({} then {})",
            previous_x,
            position[0]
        );
        previous_x = position[0];
        counter += 1.0;
    }
    assert_eq!(
        frames,
        vec![
            -10.0, -9.0, -8.0, -7.0, -6.0, -5.0, -4.0, -3.0, -2.0, -1.0, 0.0
        ],
        "the counter sequence the recipe names"
    );
    // At the crossing the pose is key 0, which is what `sample_into` gives.
    let position = pose.position(0).ok_or_else(|| invalid("no position"))?;
    close3(position, [10.0, 20.0, 30.0], 1e-6, "key 0 at the crossing");
    Ok(())
}

#[test]
fn native_channel_targets_blend_distinct_nodes_without_name_rebinding() -> io::Result<()> {
    let bytes = package(
        30.0,
        &[TrackSpec::new(
            "Same",
            vec![
                ChannelSpec::new(FLOAT_LINEAR_AXIS, 2, floats(&[0.0, 100.0, 10.0, 0.0])).axis(0),
                ChannelSpec::new(FLOAT_LINEAR_AXIS, 2, floats(&[0.0, 100.0, 10.0, 0.0])).axis(1),
            ],
        )],
    );
    let animation = decode(&bytes)?;
    let mut binding = Binding::identity(1)?;
    binding.rebind_channels(&[vec![Some(1), Some(0)]])?;
    let mut snapshot = Snapshot::prepare(2)?;
    snapshot.stamp(
        0,
        ComplementPoint {
            position: [2.0, 4.0, 6.0],
            ..ComplementPoint::default()
        },
    );
    snapshot.stamp(
        1,
        ComplementPoint {
            position: [20.0, 40.0, 60.0],
            ..ComplementPoint::default()
        },
    );
    let mut pose = Pose::prepare(&animation)?;
    let mut scratch = Scratch::new();
    let mut report = ComplementReport::prepare(&animation)?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    close(
        pose.position_axis(0)[0].ok_or_else(|| invalid("missing channel0 position"))?,
        60.0,
        1e-6,
        "channel0 uses node1",
    );
    close(
        pose.position_axis(0)[1].ok_or_else(|| invalid("missing channel1 position"))?,
        52.0,
        1e-6,
        "channel1 uses node0",
    );
    assert_eq!(report.blended(), 2);
    binding.rebind_channels(&[vec![None, Some(0)]])?;
    sample_complement_into(
        &animation,
        -5.0,
        10.0,
        &snapshot,
        &binding,
        UnknownPolicy::Refuse,
        false,
        &mut pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(report.unbound(), 1);
    assert_eq!(report.blended(), 1);
    binding.rebind_identity(1)?;
    assert_eq!(
        binding.channel_node(0, 0),
        Some(0),
        "ordinary rebind clears per-channel targets"
    );
    Ok(())
}
