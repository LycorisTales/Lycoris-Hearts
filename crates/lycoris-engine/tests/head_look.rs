#![allow(clippy::neg_cmp_op_on_partial_ord)]
use lycoris_engine::head_look::{
    CaptureResolution, ChainJoint, EASE_FRAMES, HeadLook, HeadLookCommand, HeadLookDiagnostic,
    HeadLookOutput, HeadLookRequest, LookAttributes, LookLimits, LookTarget, MAX_JOINTS,
    NodeOverrides, PositionAxis, RETARGET_EPSILON, StepInput, YAW_ACCEPT, flags, look_at,
};
use std::io;
use std::path::PathBuf;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn close(actual: f32, expected: f32, tolerance: f32, what: &str) -> io::Result<()> {
    let difference = (actual - expected).abs();
    if !(difference <= tolerance) {
        return Err(invalid(&format!(
            "{what}: {actual:?} is not within {tolerance:?} of {expected:?}"
        )));
    }
    Ok(())
}

fn close4(actual: [f32; 4], expected: [f32; 4], tolerance: f32, what: &str) -> io::Result<()> {
    for (lane, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        close(*a, *e, tolerance, &format!("{what} lane {lane}"))?;
    }
    Ok(())
}

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];
const ROOT_TWO_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// A `CharaAttrData` whose only meaningful fields are the four the head-look
/// reads: `+0x0A`, the weights at `+0x64` and the clamps at `+0x80`.
fn rcad(joints: u8, axis_z: bool, weights: &[f32], limits: LookLimits) -> Vec<u8> {
    let mut buffer = vec![0u8; 0x8c];
    buffer[..4].copy_from_slice(b"RCAD");
    buffer[0x0a] = ((joints & 7) << 1) | if axis_z { 0x10 } else { 0 };
    for (index, weight) in weights.iter().enumerate() {
        buffer[0x64 + 4 * index..0x68 + 4 * index].copy_from_slice(&weight.to_le_bytes());
    }
    buffer[0x80..0x84].copy_from_slice(&limits.pitch_min.to_le_bytes());
    buffer[0x84..0x88].copy_from_slice(&limits.pitch_max.to_le_bytes());
    buffer[0x88..0x8c].copy_from_slice(&limits.yaw.to_le_bytes());
    buffer
}

fn wide_limits() -> LookLimits {
    LookLimits {
        pitch_min: -3.,
        pitch_max: 3.,
        yaw: 3.,
    }
}

#[test]
fn look_at_measures_from_the_target_to_the_look_node() -> io::Result<()> {
    let (pitch, yaw) = look_at([0., 0., 0.], [0., 10., 0.]);
    close(pitch, -std::f32::consts::FRAC_PI_2, 0., "column above")?;
    close(yaw, 0., 0., "column above yaw")?;
    let (pitch, yaw) = look_at([0., 0., 0.], [0., -10., 0.]);
    close(pitch, std::f32::consts::FRAC_PI_2, 0., "column below")?;
    close(yaw, 0., 0., "column below yaw")?;

    // 3-4-5: dx = 3, dy = 4, dz = 0. horizontal = 3, pitch = atan2(-4, 3).
    let (pitch, yaw) = look_at([1., 2., 3.], [4., 6., 3.]);
    close(pitch, -0.927_295_2, 1e-6, "3-4-5 pitch")?;
    close(yaw, std::f32::consts::FRAC_PI_2, 1e-6, "3-4-5 yaw")?;

    // yaw is atan2(dx, dz), measured from +Z toward +X.
    let (_, yaw) = look_at([0., 0., 0.], [-30., 0., -40.]);
    close(yaw, -2.498_091_5, 1e-6, "third-quadrant yaw")?;
    Ok(())
}

#[test]
fn calc_look_direction_adds_pi_subtracts_the_root_yaw_and_wraps() -> io::Result<()> {
    let mut state = HeadLook::init_param();

    assert!(
        !state.calc_look_direction([0., 0., 40.], [0., 0., 0.], 0., &wide_limits()),
        "pi is outside the +/-160 degree window"
    );
    assert_eq!(state.raw, [0., 0.], "a rejected target writes nothing");
    assert_eq!(state.target, [0., 0.]);

    // Half a radian of root yaw brings it inside.
    assert!(state.calc_look_direction([0., 0., 40.], [0., 0., 0.], 0.5, &wide_limits()));
    close(
        state.raw[1],
        std::f32::consts::PI - 0.5,
        1e-6,
        "pi - root yaw",
    )?;
    close(state.target[1], std::f32::consts::PI - 0.5, 1e-6, "clamped")?;

    assert!(state.calc_look_direction([0., 0., 40.], [0., 0., 0.], 5.0, &wide_limits()));
    close(
        state.raw[1],
        std::f32::consts::PI - 5.0,
        1e-6,
        "no wrap needed",
    )?;
    assert!(
        !state.calc_look_direction([0., 0., 40.], [0., 0., 0.], 6.2, &wide_limits()),
        "the wrap lands beyond +160 degrees"
    );
    Ok(())
}

#[test]
fn the_capture_offsets_land_in_raw_and_the_clamps_only_in_target() -> io::Result<()> {
    let mut state = HeadLook::init_param();

    state.offsets = [0.25, -0.10];
    let limits = LookLimits {
        pitch_min: -0.05,
        pitch_max: 0.10,
        yaw: 0.20,
    };
    // 3-4-5 geometry along +Z: LookAt gives pitch -0.9272952 and yaw 0, and a
    // root yaw of pi cancels the pi the adjustment adds.
    assert!(state.calc_look_direction([0., 4., 3.], [0., 0., 0.], std::f32::consts::PI, &limits));
    close(
        state.raw[0],
        -0.927_295_2 + 0.25,
        1e-6,
        "raw carries the offset",
    )?;
    close(state.target[0], -0.05, 0., "the pitch lower clamp")?;
    assert!(
        state.raw[0] != state.target[0],
        "raw is unclamped; target is clamped"
    );

    let inverted = LookLimits {
        pitch_min: 0.5,
        pitch_max: 0.1,
        yaw: 3.,
    };
    let mut other = HeadLook::init_param();
    assert!(other.calc_look_direction([0., 4., 3.], [0., 0., 0.], std::f32::consts::PI, &inverted));
    close(other.target[0], 0.5, 0., "min applied after max")?;
    Ok(())
}

#[test]
fn the_yaw_clamp_is_symmetric_on_the_magnitude() -> io::Result<()> {
    let limits = LookLimits {
        pitch_min: -3.,
        pitch_max: 3.,
        yaw: 0.25,
    };
    let mut state = HeadLook::init_param();
    // Adjusted yaw = pi + atan2(dx, dz) - root_yaw. dx = 40, dz = 0 gives
    // pi/2; root yaw pi puts it at -pi/2, magnitude above 0.25.
    assert!(state.calc_look_direction([0., 0., 0.], [40., 0., 0.], std::f32::consts::PI, &limits));
    close(state.target[1], -0.25, 0., "negative yaw clamps to -limit")?;
    assert!(state.calc_look_direction([0., 0., 0.], [-40., 0., 0.], std::f32::consts::PI, &limits));
    close(state.target[1], 0.25, 0., "positive yaw clamps to +limit")?;

    Ok(())
}

fn idle_input<'a>(attributes: &'a LookAttributes, chain: &'a [ChainJoint]) -> StepInput<'a> {
    StepInput {
        sync: 1.0,
        attached_clone: false,
        attributes,
        capture: CaptureResolution::NoCapture,
        chain,
    }
}

#[test]
fn the_ease_runs_fifteen_frames_and_stops_one_step_short() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.target = [1., 0.];
    let mut output = HeadLookOutput::new();

    for tick in 0..15 {
        state.step(&idle_input(&attributes, &chain), &mut output)?;
        let expected = (tick as f32) / EASE_FRAMES;
        close(state.current[0], expected, 0., &format!("tick {tick}"))?;
        close(state.counters[0], tick as f32 + 1., 0., "counter")?;
    }
    // The counter is now exactly 15.0, `count < 15.0` is false, and the ease
    // is frozen at 14/15 of the way. It never reaches the target.
    state.step(&idle_input(&attributes, &chain), &mut output)?;
    close(state.current[0], 14. / EASE_FRAMES, 0., "stopped short")?;
    close(state.counters[0], EASE_FRAMES, 0., "counter parked")?;
    assert!(
        state.current[0] != state.target[0],
        "the ease never arrives"
    );
    Ok(())
}

#[test]
fn a_move_of_exactly_the_epsilon_does_not_restart_the_ease() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.target = [1., 0.];
    for _ in 0..4 {
        state.step(&idle_input(&attributes, &chain), &mut output)?;
    }
    close(state.counters[0], 4., 0., "four ticks in")?;

    state.target[0] = 1. + RETARGET_EPSILON;
    state.step(&idle_input(&attributes, &chain), &mut output)?;
    close(state.counters[0], 5., 0., "no restart at the epsilon")?;
    close(state.previous[0], 1., 0., "previous is untouched")?;

    // Past it, the ease restarts from wherever `current` happens to be.
    let resumed = state.current[0];
    state.target[0] = 1.2;
    state.step(&idle_input(&attributes, &chain), &mut output)?;
    close(state.counters[0], 1., 0., "the counter restarted")?;
    close(state.origin[0], resumed, 0., "origin is the live current")?;
    close(state.previous[0], 1.2, 0., "previous is the new target")?;
    Ok(())
}

#[test]
fn a_clear_ease_flag_snaps_once_and_then_arms_itself() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED;
    state.target = [0.3, -0.4];
    state.step(&idle_input(&attributes, &chain), &mut output)?;

    assert_eq!(state.current, [0.3, -0.4], "the snap copies the target");
    assert_eq!(state.flags & flags::EASE, flags::EASE, "bit 1 is set");
    assert_eq!(state.previous, [0., 0.], "the snap leaves previous stale");
    // Next tick the stale `previous` triggers a retarget from the snapped
    // value, so the ease starts where the snap left it.
    state.step(&idle_input(&attributes, &chain), &mut output)?;
    close(state.origin[0], 0.3, 0., "origin is the snapped current")?;
    close(state.counters[0], 1., 0., "the ease is running")?;
    Ok(())
}

#[test]
fn a_clear_ik_bit_zeroes_current_and_previous_but_not_the_counters() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::EASE;
    state.current = [0.5, 0.5];
    state.previous = [0.5, 0.5];
    state.counters = [3., 4.];
    state.target = [0.5, 0.5];
    state.step(&idle_input(&attributes, &chain), &mut output)?;

    assert_eq!(state.current, [0., 0.]);
    assert_eq!(state.previous, [0., 0.]);
    assert_eq!(state.counters, [4., 5.], "the counters still advanced");
    assert!(output.joints().is_empty());
    Ok(())
}

#[test]
fn an_attached_clone_returns_before_anything_runs() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED;
    state.target = [0.3, 0.4];
    let mut input = idle_input(&attributes, &chain);
    input.attached_clone = true;

    state.step(&input, &mut output)?;
    assert_eq!(state.current, [0., 0.], "no snap ran");
    assert_eq!(state.flags & flags::EASE, 0, "bit 1 was not set");
    assert_eq!(output.gaze, [0., 0.]);
    Ok(())
}

#[test]
fn the_gaze_pair_is_raw_minus_target() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.raw = [0.9, -0.4];
    state.target = [0.25, -0.1];
    state.step(&idle_input(&attributes, &chain), &mut output)?;

    close(output.gaze[0], 0.65, 1e-7, "gaze pitch")?;
    close(output.gaze[1], -0.3, 1e-7, "gaze yaw")?;
    Ok(())
}

fn chain_of(count: usize) -> Vec<ChainJoint> {
    (0..count)
        .map(|index| ChainJoint {
            node: 100 + index as u32,
            rotation: IDENTITY,
        })
        .collect()
}

fn solve(
    state: &mut HeadLook,
    attributes: &LookAttributes,
    chain: &[ChainJoint],
    output: &mut HeadLookOutput,
) -> io::Result<()> {
    let input = StepInput {
        sync: 1.0,
        attached_clone: false,
        attributes,
        capture: CaptureResolution::NoCapture,
        chain,
    };
    state.step(&input, output)
}

#[test]
fn a_zero_angle_leaves_every_chain_rotation_alone() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 3,
        weights: [1., 1., 1., 0., 0., 0., 0.],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = chain_of(3);
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    // The smallest current the solve still runs on: both counters are already
    // at `EASE_FRAMES`, so `ease_axis` leaves this pair alone. Exactly
    // `(0, 0)` is `solve_chain`'s own skip and is pinned by
    // `a_zero_current_turns_no_joint_and_the_dropped_turn_is_tiny`.
    state.current = [f32::MIN_POSITIVE, 0.];
    solve(&mut state, &attributes, &chain, &mut output)?;
    assert_eq!(output.joints().len(), 3);
    for joint in output.joints() {
        close4(joint.rotation, IDENTITY, 1e-6, "identity in, identity out")?;
    }
    Ok(())
}

#[test]
fn only_the_first_joint_takes_the_pitch() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 2,
        weights: [1., 1., 0., 0., 0., 0., 0.],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = chain_of(2);
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.target = [std::f32::consts::FRAC_PI_2, 0.];
    state.current = [std::f32::consts::FRAC_PI_2, 0.];
    state.previous = [std::f32::consts::FRAC_PI_2, 0.];
    solve(&mut state, &attributes, &chain, &mut output)?;
    let joints = output.joints();
    assert_eq!(joints.len(), 2);
    close4(
        joints[0].rotation,
        [0., ROOT_TWO_HALF, 0., ROOT_TWO_HALF],
        1e-5,
        "joint 0 turns about +Y by the pitch",
    )?;
    close4(joints[1].rotation, IDENTITY, 1e-6, "joint 1 gets no pitch")?;
    Ok(())
}

#[test]
fn the_yaw_turns_about_local_x_or_local_z() -> io::Result<()> {
    let chain = chain_of(1);
    for (axis_z, expected) in [
        (false, [ROOT_TWO_HALF, 0., 0., ROOT_TWO_HALF]),
        (true, [0., 0., -ROOT_TWO_HALF, ROOT_TWO_HALF]),
    ] {
        let attributes = LookAttributes {
            joints: 1,
            weights: [1., 0., 0., 0., 0., 0., 0.],
            axis_z,
            limits: wide_limits(),
        };
        let mut output = HeadLookOutput::new();
        let mut state = HeadLook::init_param();
        state.flags = flags::IK_ENABLED | flags::EASE;
        state.current = [0., std::f32::consts::FRAC_PI_2];
        state.target = state.current;
        state.previous = state.current;
        solve(&mut state, &attributes, &chain, &mut output)?;
        close4(
            output.joints()[0].rotation,
            expected,
            1e-5,
            if axis_z { "axis Z" } else { "axis X" },
        )?;
    }
    Ok(())
}

#[test]
fn a_zero_weight_skips_the_joint_but_keeps_walking_the_chain() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 3,
        weights: [0., 1., 0., 0., 0., 0., 0.],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = chain_of(3);
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.current = [std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2];
    state.target = state.current;
    state.previous = state.current;
    solve(&mut state, &attributes, &chain, &mut output)?;
    let joints = output.joints();
    assert_eq!(joints.len(), 1, "only the weighted joint is written");
    assert_eq!(joints[0].node, 101, "the second chain node, not the first");
    // Joint index 1 never takes the pitch, so this is the yaw alone.
    close4(
        joints[0].rotation,
        [ROOT_TWO_HALF, 0., 0., ROOT_TWO_HALF],
        1e-5,
        "the skipped joint did not absorb the pitch",
    )?;
    Ok(())
}

#[test]
fn a_short_chain_reports_the_achieved_joint_count() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 4,
        weights: [1., 1., 1., 1., 0., 0., 0.],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = chain_of(2);
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.current = [f32::MIN_POSITIVE, 0.];
    solve(&mut state, &attributes, &chain, &mut output)?;
    assert_eq!(output.joints().len(), 2);
    let reported: Vec<_> = output.diagnostics().collect();
    assert_eq!(
        reported,
        vec![HeadLookDiagnostic::ChainShorterThanJointCount {
            available: 2,
            requested: 4
        }]
    );
    Ok(())
}

#[test]
fn set_head_angle_bypasses_the_clamps_and_clears_the_capture() -> io::Result<()> {
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::CAPTURE | flags::EASE;
    state.apply(&HeadLookCommand {
        pitch_offset: Some(0.5),
        yaw_offset: None,
        request: HeadLookRequest::HeadAngle {
            pitch: 9.,
            yaw: -9.,
            flags: 0,
        },
    });

    assert_eq!(state.raw, [9., -9.]);
    assert_eq!(state.target, [9., -9.]);
    assert_eq!(state.flags & flags::CAPTURE, 0, "0x002B450C clears bit 2");
    assert_eq!(state.flags & flags::EASE, 0, "flags & 1 was clear");
    assert_eq!(state.flags & flags::IK_ENABLED, flags::IK_ENABLED);
    close(
        state.offsets[0],
        0.5,
        0.,
        "0x002F06E8 still wrote the offset",
    )?;

    state.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: None,
        request: HeadLookRequest::HeadAngle {
            pitch: 0.,
            yaw: 0.,
            flags: 1,
        },
    });
    assert_eq!(state.flags & flags::EASE, flags::EASE);
    Ok(())
}

#[test]
fn a_negative_duration_is_stored_as_one_and_the_capture_bit_is_set() -> io::Result<()> {
    let mut state = HeadLook::init_param();
    state.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: Some(-0.25),
        request: HeadLookRequest::Capture {
            target: LookTarget::Vector([1., 2., 3.]),
            postprocess: 1,
            duration: -1.,
        },
    });

    close(state.duration, 1.0, 0., "continuous stores 1.0")?;
    assert_eq!(state.flags & flags::CAPTURE, flags::CAPTURE);
    assert_eq!(state.flags & flags::EASE, flags::EASE, "postprocess bit 0");
    assert_eq!(state.flags & flags::IK_ENABLED, flags::IK_ENABLED);
    close(state.offsets[1], -0.25, 0., "0x002F0700")?;
    assert_eq!(
        state.target_selection,
        Some(LookTarget::Vector([1., 2., 3.]))
    );
    // A finite duration is stored verbatim.
    state.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: None,
        request: HeadLookRequest::Capture {
            target: LookTarget::MapObject {
                offset: Default::default(),
            },
            postprocess: 0,
            duration: 90.,
        },
    });
    close(state.duration, 90., 0., "finite duration")?;
    assert_eq!(state.flags & flags::EASE, 0, "postprocess bit 0 clear");
    Ok(())
}

#[test]
fn a_negative_look_duration_is_the_only_continuous_capture() -> io::Result<()> {
    let arm = |target: LookTarget, duration: f32| {
        let mut state = HeadLook::init_param();
        state.apply(&HeadLookCommand {
            pitch_offset: None,
            yaw_offset: None,
            request: HeadLookRequest::Capture {
                target,
                postprocess: 0,
                duration,
            },
        });
        state
    };
    let targets = [
        LookTarget::Character {
            character: 280,
            variant: 0,
            offset: Default::default(),
        },
        LookTarget::Vector([1., 2., 3.]),
        LookTarget::MapObject {
            offset: Default::default(),
        },
    ];
    for target in targets {
        let state = arm(target.clone(), -1.0);
        close(state.duration, 1.0, 0., "continuous stores 1.0")?;
        assert!(state.continuous, "[option+0x55] bit 7 is set");
        assert_eq!(state.flags & flags::CAPTURE, flags::CAPTURE);
        // Any other negative takes the same branch — the magnitude is dropped.
        let state = arm(target.clone(), -90.0);
        close(state.duration, 1.0, 0., "the magnitude is not stored")?;
        assert!(state.continuous);
        // Non-negative: `swc1 f20` stores it verbatim, bit 7 cleared.
        for frames in [1.0f32, 15.0, 32768.0, 65534.0, 0.0, -0.0] {
            let state = arm(target.clone(), frames);
            close(state.duration, frames, 0., "verbatim")?;
            assert!(
                !state.continuous,
                "the bit-7 clear at 0x002B47C8 is unconditional ({frames:?})"
            );
        }
    }

    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = arm(
        LookTarget::Character {
            character: 280,
            variant: 0,
            offset: Default::default(),
        },
        -1.0,
    );
    let input = StepInput {
        sync: 1.0,
        attached_clone: false,
        attributes: &attributes,
        capture: CaptureResolution::Failed,
        chain: &chain,
    };
    for _ in 0..600 {
        state.raw = [0.5, 0.5];
        state.target = [0.5, 0.5];
        state.step(&input, &mut output)?;

        assert_eq!(state.raw, [0., 0.], "the gate stayed open");
    }
    close(state.duration, 1.0, 0., "continuous never spends")?;

    let mut state = arm(LookTarget::Vector([0., 0., 1.]), 3.0);
    for tick in 0..3 {
        state.raw = [0.5, 0.5];
        state.target = [0.5, 0.5];
        state.step(&input, &mut output)?;
        assert_eq!(state.raw, [0., 0.], "tick {tick} was still armed");
    }
    close(state.duration, 0.0, 0., "three ticks of 1.0 spend 3.0")?;
    state.raw = [0.5, 0.5];
    state.target = [0.5, 0.5];
    state.step(&input, &mut output)?;
    assert_eq!(
        state.raw,
        [0.5, 0.5],
        "an expired capture never reaches Capture_sub (0x002A8A94)"
    );
    close(state.duration, 0.0, 0., "and nothing further is spent")?;

    assert_eq!(state.flags & flags::CAPTURE, flags::CAPTURE);
    Ok(())
}

#[test]
fn clearing_a_capture_drops_the_duration_and_the_continuous_bit() -> io::Result<()> {
    for request in [
        HeadLookRequest::ClearCapture,
        HeadLookRequest::HeadAngle {
            pitch: 0.,
            yaw: 0.,
            flags: 1,
        },
    ] {
        let mut state = HeadLook::init_param();
        state.apply(&HeadLookCommand {
            pitch_offset: None,
            yaw_offset: None,
            request: HeadLookRequest::Capture {
                target: LookTarget::Character {
                    character: 280,
                    variant: 0,
                    offset: Default::default(),
                },
                postprocess: 1,
                duration: -1.0,
            },
        });
        assert!(state.continuous);
        let clearing = matches!(request, HeadLookRequest::ClearCapture);
        state.apply(&HeadLookCommand {
            pitch_offset: None,
            yaw_offset: None,
            request,
        });
        close(state.duration, 0., 0., "0x002A8BF0 zeroes [+0x0C]")?;
        assert!(!state.continuous, "0x002A8BEC zeroes [+0x05]");
        assert_eq!(state.target_selection, None);
        assert_eq!(
            state.flags & flags::CAPTURE,
            if clearing { flags::CAPTURE } else { 0 },
            "mode 15 initialises the capture object, not [option+0x04]"
        );
    }
    Ok(())
}

#[test]
fn mode_fifteen_zeroes_raw_and_target_only() -> io::Result<()> {
    let mut state = HeadLook::init_param();
    state.raw = [0.2, 0.3];
    state.target = [0.2, 0.3];
    state.current = [0.1, 0.15];
    state.origin = [0.05, 0.05];
    state.previous = [0.2, 0.3];
    state.counters = [7., 8.];
    state.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: None,
        request: HeadLookRequest::ClearCapture,
    });

    assert_eq!(state.raw, [0., 0.]);
    assert_eq!(state.target, [0., 0.]);
    assert_eq!(state.current, [0.1, 0.15], "current survives");
    assert_eq!(state.counters, [7., 8.], "the counters survive");
    assert_eq!(state.target_selection, None);
    Ok(())
}

#[test]
fn a_failed_capture_zeroes_only_while_duration_remains() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE | flags::CAPTURE;
    state.raw = [0.2, 0.3];
    state.target = [0.2, 0.3];
    state.duration = 0.;
    let mut input = idle_input(&attributes, &chain);
    input.capture = CaptureResolution::Failed;

    state.step(&input, &mut output)?;
    assert_eq!(state.target, [0.2, 0.3], "an expired capture holds");
    state.duration = 1.0;
    state.step(&input, &mut output)?;
    assert_eq!(state.target, [0., 0.], "0x002B3E88-0x002B3E94");
    assert_eq!(state.raw, [0., 0.]);
    Ok(())
}

#[test]
fn missing_look_matrices_are_reported_once_and_the_pair_is_held() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain: [ChainJoint; 0] = [];
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE | flags::CAPTURE;
    state.raw = [0.2, 0.3];
    state.target = [0.2, 0.3];
    state.duration = 1.0;
    let mut input = idle_input(&attributes, &chain);
    input.capture = CaptureResolution::MatricesUnavailable;
    state.step(&input, &mut output)?;
    assert_eq!(
        output.diagnostics().collect::<Vec<_>>(),
        vec![HeadLookDiagnostic::AwaitingLookMatrices]
    );
    assert_eq!(state.target, [0.2, 0.3], "the last pair is held");
    state.step(&input, &mut output)?;
    assert_eq!(
        output.diagnostics().count(),
        0,
        "reported once, not every tick"
    );
    Ok(())
}

#[test]
fn an_rcad_buffer_decodes_the_four_head_look_fields() -> io::Result<()> {
    let limits = LookLimits {
        pitch_min: f32::from_bits(0xbf06_0a92),
        pitch_max: f32::from_bits(0x3e86_0a92),
        yaw: f32::from_bits(0x3f86_0a92),
    };
    let buffer = rcad(3, true, &[0.6, 0.1, 0.3], limits);
    let attributes = LookAttributes::from_chara_attr(&buffer)?;
    assert_eq!(attributes.joints, 3);
    assert!(attributes.axis_z);
    close(attributes.weights[0], 0.6, 0., "weight 0")?;
    close(attributes.weights[2], 0.3, 0., "weight 2")?;
    close(attributes.weights[3], 0., 0., "unread weights stay zero")?;
    assert_eq!(attributes.limits, limits);
    // The three-bit field saturates at 7 and a non-RCAD buffer is refused.
    let wide = rcad(7, false, &[1.; 7], limits);
    assert_eq!(LookAttributes::from_chara_attr(&wide)?.joints, 7);
    assert!(LookAttributes::from_chara_attr(&[0u8; 0x8c]).is_err());
    assert!(LookAttributes::from_chara_attr(b"RCAD").is_err());
    Ok(())
}

// ---------------------------------------------------------------------------
// D007
// ---------------------------------------------------------------------------

#[test]
fn a_head_look_tick_preserves_every_per_axis_position_lane() -> io::Result<()> {
    let lanes = [
        PositionAxis {
            node: 100,
            axis: 1,
            value: 41.,
        },
        PositionAxis {
            node: 101,
            axis: 0,
            value: -3.5,
        },
        PositionAxis {
            node: 250,
            axis: 2,
            value: 0.125,
        },
    ];
    let mut overrides = NodeOverrides::with_capacity(MAX_JOINTS, lanes.len());
    for lane in lanes {
        overrides.set_position_axis(lane);
    }
    let capacity = overrides.position_axis.capacity();

    let attributes = LookAttributes {
        joints: 3,
        weights: [0.6, 0.1, 0.3, 0., 0., 0., 0.],
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = chain_of(3);
    let mut output = HeadLookOutput::new();
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE;
    state.current = [0.4, -0.3];
    state.target = state.current;
    state.previous = state.current;
    solve(&mut state, &attributes, &chain, &mut output)?;
    overrides.apply_head_look(&output);

    // Every lane is still there, bit for bit, in its original order.
    assert_eq!(
        overrides.position_axis.len(),
        lanes.len(),
        "no lane was dropped"
    );
    for (kept, original) in overrides.position_axis.iter().zip(lanes.iter()) {
        assert_eq!(kept.node, original.node);
        assert_eq!(kept.axis, original.axis);
        assert_eq!(
            kept.value.to_bits(),
            original.value.to_bits(),
            "lane value changed"
        );
    }
    // Nodes 100 and 101 carry both a solved rotation and a position lane;
    // the two lists are independent.
    assert_eq!(overrides.rotation.len(), 3, "three joints were solved");
    assert_eq!(overrides.rotation[0].0, 100);
    assert!(
        overrides.rotation[0].1 != IDENTITY,
        "the chain really did turn"
    );
    assert_eq!(
        overrides.position_axis.capacity(),
        capacity,
        "the lane buffer was neither reallocated nor rebuilt"
    );

    // A second tick reuses the same buffers: reset keeps capacity.
    overrides.reset();
    assert!(overrides.position_axis.is_empty());
    assert_eq!(overrides.position_axis.capacity(), capacity);
    Ok(())
}

// ---------------------------------------------------------------------------
// Captured animation state
// ---------------------------------------------------------------------------

fn extracted_savestate() -> io::Result<PathBuf> {
    crate::common::references::path("scene-animation/eeMemory.bin")
}

fn word(memory: &[u8], address: usize) -> io::Result<u32> {
    memory
        .get(address..address + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}

fn live(memory: &[u8], address: usize) -> io::Result<f32> {
    Ok(f32::from_bits(word(memory, address)?))
}

fn vector(memory: &[u8], address: usize) -> io::Result<[f32; 3]> {
    Ok([
        live(memory, address)?,
        live(memory, address + 4)?,
        live(memory, address + 8)?,
    ])
}

const OPTION_A: usize = 0x0085_2D80;
const OPTION_B: usize = 0x0090_DA30;

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_savestate_options_hold_the_field_layout_init_param_writes() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;

    assert_eq!(memory.get(OPTION_A + 4).copied(), Some(0x07));
    assert_eq!(word(&memory, OPTION_A + 0x58)?, word(&memory, OPTION_B)?);
    close(live(&memory, OPTION_A + 0x5C)?, 1.0, 0., "continuous")?;

    assert_eq!(memory.get(OPTION_B + 4).copied(), Some(0x03));
    for offset in [0x10, 0x14, 0x18, 0x1C] {
        assert_eq!(word(&memory, OPTION_B + offset)?, 0, "B +{offset:#x}");
    }
    assert_eq!(word(&memory, OPTION_B + 0x58)?, 0);

    // Both: the counters are parked at `EASE_FRAMES` and no capture-angle
    // offset is in play, so `raw` is the plain LookAt pair plus nothing.
    for option in [OPTION_A, OPTION_B] {
        close(live(&memory, option + 0x38)?, EASE_FRAMES, 0., "counter 0")?;
        close(live(&memory, option + 0x44)?, EASE_FRAMES, 0., "counter 1")?;
        assert_eq!(word(&memory, option + 0x28)?, 0, "pitch offset");
        assert_eq!(word(&memory, option + 0x2C)?, 0, "yaw offset");
    }
    // A's target is inside its own clamps and raw was never clamped.
    assert_eq!(
        word(&memory, OPTION_A + 0x10)?,
        word(&memory, OPTION_A + 0x18)?
    );
    assert_eq!(
        word(&memory, OPTION_A + 0x14)?,
        word(&memory, OPTION_A + 0x1C)?
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_live_rcad_tables_carry_three_joints_and_the_clamps() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;
    for (option, expected) in [
        (
            OPTION_A,
            LookLimits {
                pitch_min: f32::from_bits(0xbf06_0a92),
                pitch_max: f32::from_bits(0x3e86_0a92),
                yaw: f32::from_bits(0x3f86_0a92),
            },
        ),
        (
            OPTION_B,
            LookLimits {
                pitch_min: f32::from_bits(0xbf06_0a92),
                pitch_max: f32::from_bits(0x3e32_b8c2),
                yaw: f32::from_bits(0x3f32_b8c2),
            },
        ),
    ] {
        let character = word(&memory, option)? as usize;
        let attributes = word(&memory, character + 0x70)? as usize;
        let table = memory
            .get(attributes..attributes + 0x8c)
            .ok_or_else(|| invalid("CharaAttrData outside EE RAM"))?;
        let decoded = LookAttributes::from_chara_attr(table)?;
        assert_eq!(decoded.joints, 3, "(+0x0A >> 1) & 7");
        assert!(!decoded.axis_z, "+0x0A bit 4 is clear on these rigs");
        close(decoded.weights[0], 0.6, 1e-6, "weight 0")?;
        close(decoded.weights[1], 0.1, 1e-6, "weight 1")?;
        close(decoded.weights[2], 0.3, 1e-6, "weight 2")?;
        close(decoded.limits.pitch_min, expected.pitch_min, 1e-6, "min")?;
        close(decoded.limits.pitch_max, expected.pitch_max, 1e-6, "max")?;
        close(decoded.limits.yaw, expected.yaw, 1e-6, "yaw")?;
        // The stored target obeys the table it was clamped against.
        let pitch = live(&memory, option + 0x18)?;
        let yaw = live(&memory, option + 0x1C)?;
        assert!(pitch >= decoded.limits.pitch_min && pitch <= decoded.limits.pitch_max);
        assert!(yaw.abs() <= decoded.limits.yaw);
        assert!(yaw.abs() <= YAW_ACCEPT, "and inside the acceptance window");
    }
    Ok(())
}

/// The decisive check on the ease. `count < EASE_FRAMES` is strict, the
/// counter advances *after* the write, and both counters are parked at 15.0:
/// so `current` is frozen exactly fourteen fifteenths of the way from `origin`
/// to `previous` and never arrives. All four axes in this savestate agree, and
/// two of them ran to a `previous` of exactly zero, which makes the ratio
/// independent of any scale.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_savestate_eases_are_frozen_at_fourteen_fifteenths() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;
    for option in [OPTION_A, OPTION_B] {
        for (origin, previous, current, label) in
            [(0x30, 0x34, 0x20, "pitch"), (0x3C, 0x40, 0x24, "yaw")]
        {
            let origin = live(&memory, option + origin)?;
            let previous = live(&memory, option + previous)?;
            let current = live(&memory, option + current)?;
            assert!(
                (previous - origin).abs() > 1e-4,
                "{label}: this axis really eased"
            );
            close(
                (current - origin) / (previous - origin),
                14. / EASE_FRAMES,
                1e-5,
                &format!("{option:#x} {label} stopped short"),
            )?;
            // The same statement as the module writes it, at count 14. The
            // residual is the accumulated gfSyncCount drift over the run.
            let predicted = origin + 14.0 * (previous - origin) / EASE_FRAMES;
            close(current, predicted, 1e-7, &format!("{option:#x} {label}"))?;
            assert!(
                current != previous,
                "{label}: the ease never reaches its target"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_savestate_capture_reproduces_calc_look_directions_pitch() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;
    let look_node = word(&memory, OPTION_A + 8)? as usize;
    let look_origin = [
        live(&memory, look_node + 0x9C)?,
        live(&memory, look_node + 0xAC)?,
        live(&memory, look_node + 0xBC)?,
    ];
    let captured = vector(&memory, OPTION_A + 0x60)?;

    let other_node = word(&memory, OPTION_B + 8)? as usize;
    let other_origin = [
        live(&memory, other_node + 0x9C)?,
        live(&memory, other_node + 0xAC)?,
        live(&memory, other_node + 0xBC)?,
    ];
    for lane in 0..3 {
        close(
            captured[lane],
            other_origin[lane],
            1.0,
            "the capture sits on the target's LOOK node",
        )?;
    }

    let (pitch, _) = look_at(captured, look_origin);
    close(
        pitch,
        live(&memory, OPTION_A + 0x10)?,
        5e-4,
        "stored raw pitch",
    )?;
    // The reversed convention is what would be wrong, and it is far away.
    let (reversed, _) = look_at(look_origin, captured);
    assert!(
        (reversed - live(&memory, OPTION_A + 0x10)?).abs() > 0.1,
        "target-first is not interchangeable with origin-first"
    );

    // Feeding the same live geometry through the module, with the root yaw the
    // stored pair implies, lands on the stored raw pair.
    let (_, raw_yaw) = look_at(captured, look_origin);
    let root_yaw = std::f32::consts::PI + raw_yaw - live(&memory, OPTION_A + 0x14)?;
    let character = word(&memory, OPTION_A)? as usize;
    let attributes = word(&memory, character + 0x70)? as usize;
    let table = memory
        .get(attributes..attributes + 0x8c)
        .ok_or_else(|| invalid("CharaAttrData outside EE RAM"))?;
    let decoded = LookAttributes::from_chara_attr(table)?;
    let mut state = HeadLook::init_param();
    assert!(
        state.calc_look_direction(look_origin, captured, root_yaw, &decoded.limits),
        "the live target is inside the +/-160 degree window"
    );
    close(
        state.raw[0],
        live(&memory, OPTION_A + 0x10)?,
        5e-4,
        "raw pitch",
    )?;
    close(
        state.raw[1],
        live(&memory, OPTION_A + 0x14)?,
        1e-6,
        "raw yaw",
    )?;
    // Neither clamp bit: the live pair is inside the RCAD window.
    close(state.target[0], state.raw[0], 0., "pitch unclamped")?;
    close(state.target[1], state.raw[1], 0., "yaw unclamped")?;
    Ok(())
}

#[test]
fn the_free_chain_solve_is_the_same_body_the_step_runs() -> io::Result<()> {
    let mut weights = [0.; MAX_JOINTS];
    weights[0] = 0.6;
    weights[1] = 0.1;
    weights[2] = 0.3;
    let attributes = LookAttributes {
        joints: 3,
        weights,
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = [
        ChainJoint {
            node: 11,
            rotation: [0., 0., 0., 1.],
        },
        ChainJoint {
            node: 7,
            rotation: [0., 0.1, 0., 0.994_987_4],
        },
        ChainJoint {
            node: 3,
            rotation: [0.05, 0., 0., 0.998_749_3],
        },
    ];

    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED;
    state.target = [-0.022246, -0.012589];
    let mut stepped = HeadLookOutput::new();
    state.step(&idle_input(&attributes, &chain), &mut stepped)?;
    assert_eq!(stepped.joints().len(), 3);

    // Through the free function, from the pair the step settled on.
    let mut solved = HeadLookOutput::new();
    lycoris_engine::head_look::solve_chain(state.current, &attributes, &chain, &mut solved)?;
    assert_eq!(solved.joints().len(), stepped.joints().len());
    for (a, b) in solved.joints().iter().zip(stepped.joints()) {
        assert_eq!(a.node, b.node);
        assert_eq!(
            a.rotation, b.rotation,
            "the two entry points agree bit for bit"
        );
    }
    // Every joint really moved: an identity answer would prove nothing.
    for (joint, source) in solved.joints().iter().zip(&chain) {
        assert!(
            joint.rotation != source.rotation,
            "node {} turned",
            joint.node
        );
    }
    Ok(())
}

/// The master writes its solved local quaternions into corresponding clone
/// parents, including parents the IK solve skipped for zero weight.
#[test]
fn a_clone_copies_the_master_chain_by_parent_ordinal() -> io::Result<()> {
    let mut weights = [0.0; MAX_JOINTS];
    weights[0] = 0.6;
    weights[2] = 0.3;
    let attributes = LookAttributes {
        joints: 3,
        weights,
        axis_z: false,
        limits: wide_limits(),
    };
    let master = [
        ChainJoint {
            node: 11,
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        ChainJoint {
            node: 7,
            rotation: [0.0, 0.1, 0.0, 0.994_987_4],
        },
        ChainJoint {
            node: 3,
            rotation: [0.05, 0.0, 0.0, 0.998_749_3],
        },
    ];
    let clone = [
        ChainJoint {
            node: 24,
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        ChainJoint {
            node: 20,
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        ChainJoint {
            node: 16,
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED;
    state.target = [-0.02, 0.05];
    let mut solved = HeadLookOutput::new();
    state.step(&idle_input(&attributes, &master), &mut solved)?;
    assert_eq!(solved.joints().len(), 2);
    let mut copied = HeadLookOutput::new();
    copied.copy_master_chain(&master, &solved, &clone)?;
    assert_eq!(copied.joints().len(), 3);
    assert_eq!(copied.joints()[0].node, 24);
    assert_eq!(copied.joints()[0].rotation, solved.joints()[0].rotation);
    assert_eq!(copied.joints()[1].node, 20);
    assert_eq!(copied.joints()[1].rotation, master[1].rotation);
    assert_eq!(copied.joints()[2].node, 16);
    assert_eq!(copied.joints()[2].rotation, solved.joints()[1].rotation);
    let first = copied.joints()[0].rotation;
    // A new master command retargets its ease; each following Run overwrites
    // the clone from that Run's master answer, with no clone solve or clock.
    state.target = [0.15, -0.12];
    for _ in 0..3 {
        state.step(&idle_input(&attributes, &master), &mut solved)?;
        copied.copy_master_chain(&master, &solved, &clone)?;
        assert_eq!(copied.joints()[0].rotation, solved.joints()[0].rotation);
        assert_eq!(copied.joints()[1].rotation, master[1].rotation);
    }
    assert_ne!(copied.joints()[0].rotation, first);
    Ok(())
}

#[test]
fn a_short_chain_is_reported_rather_than_padded() -> io::Result<()> {
    let mut weights = [0.; MAX_JOINTS];
    weights[0] = 1.0;
    weights[1] = 1.0;
    weights[2] = 1.0;
    let attributes = LookAttributes {
        joints: 3,
        weights,
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = [ChainJoint {
        node: 4,
        rotation: [0., 0., 0., 1.],
    }];
    let mut output = HeadLookOutput::new();
    lycoris_engine::head_look::solve_chain([0.1, 0.2], &attributes, &chain, &mut output)?;
    assert_eq!(output.joints().len(), 1);
    assert!(output.diagnostics().any(|diagnostic| matches!(
        diagnostic,
        HeadLookDiagnostic::ChainShorterThanJointCount {
            available: 1,
            requested: 3
        }
    )));
    Ok(())
}

fn matrix_with_translation(translation: [f32; 3]) -> [[f32; 4]; 4] {
    let mut matrix = [[0.0f32; 4]; 4];
    for (row, lane) in matrix.iter_mut().enumerate().take(3) {
        lane[row] = 1.0;
    }
    matrix[3][3] = 1.0;
    for (row, value) in translation.iter().enumerate() {
        matrix[row][3] = *value;
    }
    matrix
}

#[test]
fn a_capture_without_an_offset_is_the_nodes_own_translation() -> io::Result<()> {
    use lycoris_engine::head_look::capture::calculate_position;
    let matrix = matrix_with_translation([11., -22., 33.]);
    let point = calculate_position(&matrix, [0.; 4], false, [true, true, true]);
    assert_eq!(point, [11., -22., 33.]);

    let point = calculate_position(&matrix, [1., 2., 3., 0.], false, [true, true, true]);
    assert_eq!(point, [12., -20., 36.]);
    Ok(())
}

#[test]
fn a_disabled_capture_lane_is_written_zero() -> io::Result<()> {
    use lycoris_engine::head_look::capture::calculate_position;
    let matrix = matrix_with_translation([11., -22., 33.]);
    assert_eq!(
        calculate_position(&matrix, [0.; 4], false, [true, false, true]),
        [11., 0., 33.]
    );
    assert_eq!(
        calculate_position(&matrix, [0.; 4], false, [false, false, false]),
        [0., 0., 0.]
    );
    Ok(())
}

#[test]
fn a_local_frame_capture_offset_turns_with_the_target() -> io::Result<()> {
    use lycoris_engine::head_look::capture::calculate_position;
    // A quarter turn about +Y in this row-major layout.
    let matrix = [
        [0., 0., 1., 100.],
        [0., 1., 0., 200.],
        [-1., 0., 0., 300.],
        [0., 0., 0., 1.],
    ];
    let offset = [10., 0., 0., 0.];
    assert_eq!(
        calculate_position(&matrix, offset, false, [true, true, true]),
        [110., 200., 300.]
    );
    assert_eq!(
        calculate_position(&matrix, offset, true, [true, true, true]),
        [100., 200., 290.]
    );
    Ok(())
}

#[allow(clippy::excessive_precision, clippy::approx_constant)]
#[test]
fn the_console_char_savestate_is_what_this_arithmetic_produces() -> io::Result<()> {
    let jack = [-364.0f32, 5.0067901611328125e-05, 306.99993896484375];
    let adele = [
        32.09269332885742f32,
        5.0067901611328125e-05,
        623.2006225585938,
    ];

    let root_yaw = 0.7883378863334656f32.atan2(0.6152424812316895);
    let mut state = HeadLook::init_param();
    let limits = LookLimits {
        pitch_min: -0.5235988,
        pitch_max: 0.2617994,
        yaw: 1.0471976,
    };
    assert!(state.calc_look_direction(jack, adele, root_yaw, &limits));
    close(state.raw[1], -0.011546, 6e-4, "console raw yaw")?;
    // Both roots are on the same floor, so this arithmetic gives exactly zero
    // pitch and the console's -0.019630 is the two head heights.
    close(
        state.raw[0],
        0.0,
        1e-6,
        "console raw pitch from the two roots",
    )?;
    // Nothing clipped on the console, and nothing clips here either.
    assert_eq!(state.raw, state.target);
    Ok(())
}

#[test]
fn a_capture_without_a_look_node_still_applies_the_offsets_and_the_clamps() -> io::Result<()> {
    let attributes = LookAttributes {
        joints: 0,
        weights: [0.; MAX_JOINTS],
        axis_z: false,
        limits: LookLimits {
            pitch_min: -0.2,
            pitch_max: 0.1,
            yaw: 1.0,
        },
    };
    let mut state = HeadLook::init_param();
    state.apply(&HeadLookCommand {
        pitch_offset: Some(0.5),
        yaw_offset: Some(-0.25),
        request: HeadLookRequest::Capture {
            target: LookTarget::Character {
                character: 280,
                variant: 0,
                offset: Default::default(),
            },
            postprocess: 1,
            duration: -1.0,
        },
    });
    let mut output = HeadLookOutput::new();
    let input = StepInput {
        sync: 1.0,
        attached_clone: false,
        attributes: &attributes,
        capture: CaptureResolution::ResolvedWithoutLookNode,
        chain: &[],
    };
    state.step(&input, &mut output)?;
    close(state.raw[0], 0.5, 0., "raw pitch is the offset")?;
    close(state.raw[1], -0.25, 0., "raw yaw is the offset")?;
    close(state.target[0], 0.1, 0., "pitch clamps to +0x84")?;
    close(state.target[1], -0.25, 0., "yaw is inside +0x88")?;
    // The resolution is not AwaitingLookMatrices: the capture did resolve.
    assert!(
        !output
            .diagnostics()
            .any(|entry| matches!(entry, HeadLookDiagnostic::AwaitingLookMatrices))
    );
    Ok(())
}

#[test]
fn a_zero_current_turns_no_joint_and_the_dropped_turn_is_tiny() -> io::Result<()> {
    let mut weights = [0.; MAX_JOINTS];
    weights[0] = 0.6;
    weights[1] = 0.1;
    weights[2] = 0.3;
    let attributes = LookAttributes {
        joints: 3,
        weights,
        axis_z: false,
        limits: wide_limits(),
    };
    let chain = [
        ChainJoint {
            node: 7,
            rotation: [0.1, 0.2, 0.3, 0.9273618],
        },
        ChainJoint {
            node: 8,
            rotation: [0., ROOT_TWO_HALF, 0., ROOT_TWO_HALF],
        },
        ChainJoint {
            node: 9,
            rotation: IDENTITY,
        },
    ];
    let mut output = HeadLookOutput::new();
    lycoris_engine::head_look::solve_chain([0., 0.], &attributes, &chain, &mut output)?;
    assert_eq!(output.joints().len(), 0, "a zero current turns no joint");

    // The smallest current that still runs the body: every joint comes back
    // within one part in a million of the rotation it went in with.
    let mut output = HeadLookOutput::new();
    lycoris_engine::head_look::solve_chain(
        [f32::MIN_POSITIVE, 0.],
        &attributes,
        &chain,
        &mut output,
    )?;
    assert_eq!(output.joints().len(), 3);
    for joint in output.joints() {
        let source = chain
            .iter()
            .find(|entry| entry.node == joint.node)
            .ok_or_else(|| invalid("solve produced a node the chain does not carry"))?;
        close4(joint.rotation, source.rotation, 1e-6, "zero-turn joint")?;
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_savestate_root_yaw_is_the_characters_own_object_matrix_yaw() -> io::Result<()> {
    let path = extracted_savestate()?;

    let memory = std::fs::read(&path)?;

    let look_node = word(&memory, OPTION_A + 8)? as usize;
    let look_origin = [
        live(&memory, look_node + 0x9C)?,
        live(&memory, look_node + 0xAC)?,
        live(&memory, look_node + 0xBC)?,
    ];

    let captured = vector(&memory, OPTION_A + 0x60)?;

    // The looking character's own root object, `[chara+0x5C]`, and its matrix.
    let character = word(&memory, OPTION_A)? as usize;
    let root_object = word(&memory, character + 0x5C)? as usize;
    let matrix_yaw = live(&memory, root_object + 0x98)?.atan2(live(&memory, root_object + 0x90)?);

    // The root yaw the stored pair implies: raw.yaw = pi + LookAt.y - root_yaw.
    let (_, raw_yaw) = look_at(captured, look_origin);
    let implied = std::f32::consts::PI + raw_yaw - live(&memory, OPTION_A + 0x14)?;
    close(
        implied,
        matrix_yaw,
        5e-4,
        "root yaw is the root object's own",
    )?;

    // And the whole resolved capture reproduces the stored pair.
    let attributes = word(&memory, character + 0x70)? as usize;
    let table = memory
        .get(attributes..attributes + 0x8c)
        .ok_or_else(|| invalid("CharaAttrData outside EE RAM"))?;
    let decoded = LookAttributes::from_chara_attr(table)?;
    let mut state = HeadLook::init_param();
    assert!(state.calc_look_direction(look_origin, captured, matrix_yaw, &decoded.limits));
    close(
        state.raw[0],
        live(&memory, OPTION_A + 0x10)?,
        5e-4,
        "raw pitch",
    )?;
    close(
        state.raw[1],
        live(&memory, OPTION_A + 0x14)?,
        5e-4,
        "raw yaw",
    )?;
    close(
        state.target[0],
        live(&memory, OPTION_A + 0x18)?,
        5e-4,
        "target pitch",
    )?;
    close(
        state.target[1],
        live(&memory, OPTION_A + 0x1C)?,
        5e-4,
        "target yaw",
    )?;
    Ok(())
}
