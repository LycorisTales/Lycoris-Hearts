#![allow(clippy::neg_cmp_op_on_partial_ord)]
use lycoris_engine::head_look::{
    CaptureResolution, ChainJoint, EASE_FRAMES, HeadLook, HeadLookCommand, HeadLookOutput,
    HeadLookRequest, LookAttributes, LookLimits, LookTarget, MAX_JOINTS, NodeOverrides,
    PositionAxis, StepInput, flags,
};
use std::io;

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

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];

fn wide_limits() -> LookLimits {
    LookLimits {
        pitch_min: -3.,
        pitch_max: 3.,
        yaw: 3.,
    }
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
            name: None,
            offset: Default::default(),
        },
        LookTarget::Vector([1., 2., 3.]),
        LookTarget::MapObject {
            name: Some(*b"OBJ\0\0\0\0\0\0\0\0\0\0\0\0\0"),
            offset: Default::default(),
        },
    ];
    for target in targets {
        let state = arm(target.clone(), -1.0);
        close(state.duration, 1.0, 0., "continuous stores 1.0")?;
        assert!(state.continuous, "the continuous option bit is set");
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
                "the continuous bit is always cleared ({frames:?})"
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
            name: None,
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
        "an expired capture never reaches the capture step"
    );
    close(state.duration, 0.0, 0., "and nothing further is spent")?;

    assert_eq!(state.flags & flags::CAPTURE, flags::CAPTURE);
    Ok(())
}

// ---------------------------------------------------------------------------
// Per-axis position lanes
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

#[allow(clippy::excessive_precision, clippy::approx_constant)]
#[test]
fn the_captured_char_savestate_is_what_this_arithmetic_produces() -> io::Result<()> {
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
    close(state.raw[1], -0.011546, 6e-4, "reference raw yaw")?;
    // Both roots are on the same floor, so this arithmetic gives exactly zero
    // pitch and the reference -0.019630 is the two head heights.
    close(
        state.raw[0],
        0.0,
        1e-6,
        "reference raw pitch from the two roots",
    )?;
    // Nothing clipped in the reference, and nothing clips here either.
    assert_eq!(state.raw, state.target);
    Ok(())
}
