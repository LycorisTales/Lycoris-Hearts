use lycoris_assets::animation::{Pose, Refusal, Scratch, sample_into};
use lycoris_assets::complement::{
    Binding, ComplementPoint, ComplementReport, Snapshot, UnknownPolicy, complement_parameter,
    complement_position, complement_rotation, sample_complement_into,
};
use lycoris_formats::fas::{Animation, ControllerClass, HFAS_VERSION, Limits, parse};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

const VECTOR_HERMITE_POSITION: i16 = 0;
const QUATERNION_HERMITE: i16 = 3;
const SQUAD: i16 = 6;
const VECTOR_HERMITE_SCALE: i16 = 7;
const FLOAT_LINEAR_AXIS: i16 = 10;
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
    // negative calls also keep the once store; they do not reset the applied flag.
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
// The blending recipe, frame by frame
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
fn per_channel_targets_blend_distinct_nodes_without_name_rebinding() -> io::Result<()> {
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

#[test]
fn low_rotation_truncates_the_scaled_component_before_applying_the_sign() {
    use lycoris_assets::complement::low_comp_rot_quantise;
    let x = f32::from_bits(0x3f00_0001);
    assert_eq!(low_comp_rot_quantise([x, 0., 0., 0.8660254])[0], 0x3f_ffff);
    assert_eq!(
        low_comp_rot_quantise([x, 0., 0., -0.8660254])[0],
        -0x3f_ffff
    );
}
