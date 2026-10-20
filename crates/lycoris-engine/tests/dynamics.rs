#![allow(clippy::approx_constant)]
use lycoris_engine::dynamics::{
    self, Diagnostic, NodeChannels, Rig, Skeleton, Tick,
    tables::{
        ColliderKind, ColliderSpec, JointSpec, LinkSpec, ManagerSpec, joint_flags, link_flags,
    },
};
use std::io;
use std::path::PathBuf;

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

fn close(got: f32, want: f32, tolerance: f32, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: got {got}, want {want}"
    );
}

fn close3(got: [f32; 3], want: [f32; 3], tolerance: f32, what: &str) {
    for (lane, (got, want)) in got.into_iter().zip(want).enumerate() {
        close(got, want, tolerance, &format!("{what} lane {lane}"));
    }
}

fn node_at(position: [f32; 3]) -> NodeChannels {
    NodeChannels {
        position,
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: dynamics::IDENTITY,
        runtime_root: false,
    }
}

/// The legacy `tree_fixture`: a root at the origin and one child ten units out.
fn two_bone_skeleton() -> io::Result<Skeleton> {
    let nodes = [node_at([0., 0., 0.]), node_at([10., 0., 0.])];
    Skeleton::new(&nodes, &[None, Some(0)], dynamics::IDENTITY)
}

#[test]
fn live_parent_changes_invalidate_descendants_and_refuse_bad_graphs_atomically() -> io::Result<()> {
    let nodes = [
        node_at([10., 0., 0.]),
        node_at([3., 0., 0.]),
        node_at([2., 0., 0.]),
    ];
    let mut skeleton = Skeleton::new(&nodes, &[None, Some(0), Some(1)], dynamics::IDENTITY)?;
    assert_eq!(skeleton.render_world(2)[0][3], 15.);
    skeleton.set_parents(&[None, None, Some(1)])?;
    assert_eq!(skeleton.render_world(2)[0][3], 5.);
    skeleton.set_position(1, [7., 0., 0.]);
    assert_eq!(
        skeleton.render_world(2)[0][3],
        9.,
        "new child adjacency must invalidate descendants"
    );
    for parents in [
        vec![None],
        vec![None, Some(99), Some(1)],
        vec![None, Some(2), Some(1)],
        vec![None, Some(1), Some(1)],
    ] {
        assert!(skeleton.set_parents(&parents).is_err());
        assert_eq!(skeleton.parent(1), None);
        assert_eq!(skeleton.parent(2), Some(1));
        assert_eq!(skeleton.render_world(2)[0][3], 9.);
    }
    Ok(())
}

fn joint(node: u32, fixed: bool, link_count: u32) -> JointSpec {
    JointSpec {
        node,
        constraint: None,
        mass: 1.0,
        radius: 2.0,
        motion_rate: 60.0,
        drag: 0.0,
        rest_rate: 0.0,
        fixed,
        flags: 0,
        link_count,
    }
}

fn string_link(source: u32, target: u32) -> LinkSpec {
    LinkSpec {
        source,
        target,
        stiffness: 1.0,
        radius: 2.0,
        trim_start: 0.0,
        trim_end: 0.0,
        kind: 0,
        flags: 0,
        offset: [0.; 3],
        scale: [0.; 3],
    }
}

/// The legacy `spec_fixture`: one string link between a fixed root and a free
/// tip, no colliders and no constraints.
fn two_bone_manager(fixed: [bool; 2]) -> ManagerSpec {
    ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.; 3],
        joints: vec![joint(0, fixed[0], 1), joint(1, fixed[1], 0)],
        links: vec![string_link(0, 1)],
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    }
}

fn two_bone_rig() -> io::Result<Rig> {
    Rig::new(
        vec![two_bone_manager([true, false])],
        two_bone_skeleton()?,
        Some(0),
    )
}

fn joint_position(rig: &Rig, manager: usize, joint: usize) -> io::Result<[f32; 3]> {
    rig.joint_position(manager, joint)
        .ok_or_else(|| invalid("joint outside the rig"))
}

fn joint_velocity(rig: &Rig, manager: usize, joint: usize) -> io::Result<[f32; 3]> {
    rig.joint_velocity(manager, joint)
        .ok_or_else(|| invalid("joint outside the rig"))
}

// ===========================================================================
// Engine-derived arithmetic
// ===========================================================================

mod engine_derived {
    use super::*;

    #[test]
    fn gravity_is_the_y_lane_only_and_carries_no_half() -> io::Result<()> {
        let dt = 1.0f32 / 60.0;
        let moved = dynamics::external_force(
            [1., 2., 3.],
            [0.; 3],
            [7., 7., 7.],
            0.5,
            dt,
            joint_flags::GRAVITY,
        );
        assert_eq!(moved[0], 1.0, "no X lane");
        assert_eq!(moved[2], 3.0, "no Z lane");
        assert_eq!(moved[1], 2.0 + dynamics::GRAVITY * (dt * dt));
        assert_ne!(
            moved[1],
            2.0 + 0.5 * dynamics::GRAVITY * (dt * dt),
            "there is no half"
        );
        // The force lane is gated by its own flag, so it did not run.
        assert_eq!(dynamics::GRAVITY, 980.0);
        Ok(())
    }

    /// The whole chain in order. Restates the legacy
    /// `test_external_force_is_y_gravity_and_drag_then_velocity`: drag 0.5,
    /// velocity `(6, 0, 0)`, one 60 Hz tick, gravity and drag flags only.
    #[test]
    fn external_force_is_gravity_then_force_then_drag_then_velocity() -> io::Result<()> {
        let dt = 1.0f32 / 60.0;
        let flags = joint_flags::GRAVITY | joint_flags::DRAG;
        let moved = dynamics::external_force([0.; 3], [6., 0., 0.], [0.; 3], 0.5, dt, flags);
        close3(moved, [0.05, 980.0 / 3600.0, 0.0], 1e-6, "external force");

        let expected_x = (0.0f32 - 6.0 * (0.5 * dt)) + 6.0 * dt;
        assert_eq!(moved[0], expected_x);
        Ok(())
    }

    #[test]
    fn a_rig_at_rest_does_not_move() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        for tick in 0..10u64 {
            rig.advance(Tick {
                tick,
                ..Tick::default()
            });
            assert_eq!(joint_position(&rig, 0, 0)?, [0., 0., 0.]);
            assert_eq!(joint_position(&rig, 0, 1)?, [10., 0., 0.]);
            assert_eq!(joint_velocity(&rig, 0, 1)?, [0., 0., 0.]);
            assert_eq!(rig.skeleton().node_rotation(0), [0., 0., 0., 1.]);
        }
        Ok(())
    }

    #[test]
    fn gravity_only_falls_and_the_string_holds_its_rest_length() -> io::Result<()> {
        let mut skeleton = two_bone_skeleton()?;
        skeleton.begin_input(dynamics::IDENTITY);
        skeleton.commit_input();
        let mut spec = two_bone_manager([true, false]);
        spec.joints[1].flags = joint_flags::GRAVITY;
        let mut rig = Rig::new(vec![spec], skeleton, Some(0))?;
        let dt = 1.0f32 / 60.0;
        let fall = dynamics::GRAVITY * (dt * dt);

        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        // One free integration step drops the tip by 980*dt*dt, the string
        // pulls it back to length ten, and the IK turns the root to face it.
        let position = joint_position(&rig, 0, 1)?;
        let length = (position[0] * position[0] + position[1] * position[1]).sqrt();
        close(length, 10.0, 1e-3, "the string keeps its rest length");
        // `gvDt.y` is +980, so the engine's gravity pulls towards +Y; the live
        // hair tips of `500_13_jackanimation` likewise sit at greater Y than
        // their roots.
        assert!(position[1] > 0.0, "the tip fell: {position:?}");
        assert!(
            position[1] < fall,
            "the string shortened the drop: {position:?} against {fall}"
        );
        // The velocity is the frame difference, so it points the same way.
        let velocity = joint_velocity(&rig, 0, 1)?;
        assert!(velocity[1] > 0.0, "gravity-ward velocity: {velocity:?}");
        Ok(())
    }

    /// Damping: with the drag flag the previous tick's velocity is subtracted
    /// scaled by `drag*dt` before it is integrated, so a drag of exactly
    /// `1/dt` cancels the carried velocity entirely.
    #[test]
    fn damping_subtracts_the_carried_velocity_before_integrating_it() -> io::Result<()> {
        let dt = 1.0f32 / 60.0;
        let undamped =
            dynamics::external_force([0.; 3], [6., 0., 0.], [0.; 3], 0.0, dt, joint_flags::DRAG);
        close3(
            undamped,
            [6.0 * dt, 0., 0.],
            0.0,
            "zero drag changes nothing",
        );
        // The subtracted term is `velocity * (drag*dt)` and the added one is
        // `velocity * dt`, so a drag of exactly 1 cancels the step; a drag of
        // `1/dt` removes the whole carried velocity instead.
        let cancelled =
            dynamics::external_force([0.; 3], [6., 0., 0.], [0.; 3], 1.0, dt, joint_flags::DRAG);
        close3(cancelled, [0.; 3], 1e-7, "drag of 1 cancels the step");
        let stripped = dynamics::external_force(
            [0.; 3],
            [6., 0., 0.],
            [0.; 3],
            1.0 / dt,
            dt,
            joint_flags::DRAG,
        );
        close3(
            stripped,
            [(0.0f32 - 6.0 * ((1.0 / dt) * dt)) + 6.0 * dt, 0., 0.],
            0.0,
            "drag of 1/dt removes the velocity",
        );
        // Without the flag the drag argument is ignored outright.
        let ungated = dynamics::external_force([0.; 3], [6., 0., 0.], [0.; 3], 1.0 / dt, dt, 0);
        close3(ungated, [6.0 * dt, 0., 0.], 0.0, "drag is flag gated");
        Ok(())
    }

    #[test]
    fn string_mass_weighting_and_the_spring_dt_scale() -> io::Result<()> {
        let moved = dynamics::internal_force(
            ([0., 0., 0.], [20., 0., 0.]),
            (false, false),
            (1.0, 1.0),
            10.0,
            None,
        )
        .ok_or_else(|| invalid("the string produced no correction"))?;
        assert_eq!(moved.0, [5., 0., 0.]);
        assert_eq!(moved.1, [15., 0., 0.]);

        let spring = dynamics::internal_force(
            ([0., 0., 0.], [20., 0., 0.]),
            (false, false),
            (1.0, 1.0),
            10.0,
            Some(3.0 * 0.1),
        )
        .ok_or_else(|| invalid("the spring produced no correction"))?;
        close3(spring.0, [1.5, 0., 0.], 1e-6, "spring source");
        close3(spring.1, [18.5, 0., 0.], 1e-6, "spring target");
        Ok(())
    }

    #[test]
    fn a_fixed_endpoint_takes_the_whole_string_correction() -> io::Result<()> {
        let moved = dynamics::internal_force(
            ([0., 0., 0.], [20., 0., 0.]),
            (true, false),
            (1.0, 1.0),
            10.0,
            None,
        )
        .ok_or_else(|| invalid("no correction"))?;
        assert_eq!(moved.0, [0., 0., 0.], "the fixed source did not move");
        assert_eq!(moved.1, [10., 0., 0.]);
        assert!(
            dynamics::internal_force(
                ([0.; 3], [20., 0., 0.]),
                (true, true),
                (1.0, 1.0),
                10.0,
                None
            )
            .is_none(),
            "two fixed endpoints return before any work"
        );
        Ok(())
    }

    #[test]
    fn the_fixed_endpoint_constraint_branch_divides_by_t() -> io::Result<()> {
        let (source, target) =
            dynamics::constraint_force(([0.; 3], [0.; 3]), (false, true), [1., 0., 0.], 0.25, 4.0);
        assert_eq!(source, [8., 0., 0.], "force*0.5*depth then /t, not /(1-t)");
        assert_eq!(target, [0.; 3]);
        assert_ne!(source[0], 4.0 * 0.5 / (1.0 - 0.25), "not the textbook form");

        let (source, target) =
            dynamics::constraint_force(([0.; 3], [0.; 3]), (true, false), [1., 0., 0.], 0.25, 4.0);
        assert_eq!(source, [0.; 3]);
        assert_eq!(target, [8., 0., 0.]);

        // The two cut-offs are opposite ends of `t` and both use gvDt.z.
        let (_, target) =
            dynamics::constraint_force(([0.; 3], [0.; 3]), (true, false), [1., 0., 0.], 0.005, 4.0);
        assert_eq!(target, [200., 0., 0.], "t < 0.01 substitutes 100.0");
        let (source, _) =
            dynamics::constraint_force(([0.; 3], [0.; 3]), (false, true), [1., 0., 0.], 0.995, 4.0);
        assert_eq!(source, [200., 0., 0.], "t > 0.99 substitutes 100.0");

        // Two free endpoints share it as `1-t` and `t`.
        let (source, target) =
            dynamics::constraint_force(([0.; 3], [0.; 3]), (false, false), [1., 0., 0.], 0.25, 4.0);
        assert_eq!(source, [1.5, 0., 0.]);
        assert_eq!(target, [0.5, 0., 0.]);
        // Two fixed endpoints return untouched.
        let both = dynamics::constraint_force(
            ([1., 2., 3.], [4., 5., 6.]),
            (true, true),
            [1., 0., 0.],
            0.5,
            4.0,
        );
        assert_eq!(both, ([1., 2., 3.], [4., 5., 6.]));
        Ok(())
    }

    #[test]
    fn the_parallel_segment_branch_keeps_the_engine_endpoint_choice() -> io::Result<()> {
        let d = [10., 0., 0.];
        assert_eq!(
            dynamics::segment_parameters([0., 0., 0.], d, [4., 1., 0.], d),
            (0.4, 0.0)
        );
        assert_eq!(
            dynamics::segment_parameters([0., 0., 0.], d, [4., 1., 0.], [-10., 0., 0.]),
            (0.4, 0.0)
        );
        // A degenerate first segment reduces to the point-to-segment clamp,
        // which is what a sphere collider always takes.
        assert_eq!(
            dynamics::segment_parameters([5., 1., 0.], [0.; 3], [0., 0., 0.], d),
            (0.0, 0.5)
        );
        Ok(())
    }

    #[test]
    fn the_box_point_constraint_contains_rather_than_repels() -> io::Result<()> {
        let extents = [4.0, 10.0, 4.0];
        assert_eq!(dynamics::box_constraint([0., 0., 0.], 2.0, extents), None);
        assert_eq!(
            dynamics::box_constraint([5., 0., 0.], 2.0, extents),
            Some([2., 0., 0.]),
            "clamped inward to extent - radius"
        );
        assert_eq!(
            dynamics::box_constraint([-5., 0., 0.], 2.0, extents),
            Some([-2., 0., 0.])
        );
        assert_eq!(
            dynamics::box_constraint([0., 0., 0.], 8.0, [1., 1., 1.]),
            Some([7., 7., 7.]),
            "lower first: a point wider than the box takes the lower face"
        );
        Ok(())
    }

    #[test]
    fn standard_ik_uses_the_transposed_quaternion_convention() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        assert!(rig.set_joint_position(0, 1, [0., 10., 0.]));
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        let rotation = rig.skeleton().node_rotation(0);
        let root = 2.0f32.powf(-0.5);
        close(rotation[0], 0.0, 1e-7, "turn x");
        close(rotation[1], 0.0, 1e-7, "turn y");
        close(rotation[2], -root, 1e-7, "turn z");
        close(rotation[3], root, 1e-7, "turn w");
        close3(joint_position(&rig, 0, 1)?, [0., 10., 0.], 1e-5, "tip");
        Ok(())
    }

    #[test]
    fn the_ik_dot_limit_is_the_raw_word() -> io::Result<()> {
        assert_eq!(dynamics::IK_DOT_LIMIT.to_bits(), 0x3F7F_FFFE);
        assert_eq!(dynamics::SNAP_BLEND.to_bits(), 0x3F7F_F972);
        assert_eq!(dynamics::STRONG_BLEND.to_bits(), 0x3F73_3333);
        assert_eq!(dynamics::RATE_EPSILON.to_bits(), 0x3586_37BD);
        assert_eq!(dynamics::FIXED_SOURCE_LIMIT.to_bits(), 0x3C23_D70A);
        assert_eq!(dynamics::FIXED_TARGET_LIMIT.to_bits(), 0x3F7D_70A4);
        // gvDt, one quad: (980, 980, 100, 0.5).
        assert_eq!(dynamics::GRAVITY.to_bits(), 0x4475_0000);
        assert_eq!(dynamics::FIXED_END_LIMIT.to_bits(), 0x42C8_0000);
        assert_eq!(dynamics::CONSTRAINT_HALF.to_bits(), 0x3F00_0000);
        // cpcV1 = (0, -1, 0, 1).
        assert_eq!(dynamics::CAPSULE_AXIS, [0., -1., 0.]);
        Ok(())
    }

    /// Legacy `test_lock_root_keeps_translation_but_allows_authored_rotation`,
    /// plus the per-axis half that finding 1 of the audit says is untested:
    /// `Pose::position_axis` is applied lane by lane and the locked root
    /// refuses it too.
    #[test]
    fn the_locked_root_refuses_translation_including_one_lane() -> io::Result<()> {
        let mut skeleton = two_bone_skeleton()?;
        let locked = Some(0);
        skeleton.begin_input(dynamics::IDENTITY);
        skeleton.input_position(0, [1., 1., 1.], locked);
        skeleton.input_position_axis(0, 1, 5.0, locked);
        let turn = [0., 0., 0.5, 3.0f32.sqrt() / 2.0];
        skeleton.input_rotation(0, turn);
        skeleton.input_position_axis(1, 1, 5.0, locked);
        skeleton.commit_input();
        assert_eq!(
            skeleton.node_position(0),
            [0., 0., 0.],
            "translation refused"
        );
        assert_eq!(skeleton.node_rotation(0), turn, "rotation accepted");
        assert_eq!(
            skeleton.node_position(1),
            [10., 5., 0.],
            "one lane replaced, the rest authored"
        );
        Ok(())
    }

    #[test]
    fn a_blend_at_the_snap_threshold_only_snaps() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        rig.set_manager_blend(0, 1.0);
        assert!(rig.set_joint_position(0, 1, [0., 10., 0.]));
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        assert_eq!(
            joint_position(&rig, 0, 1)?,
            [10., 0., 0.],
            "snapped back to the bone"
        );
        assert_eq!(
            rig.skeleton().node_rotation(0),
            [0., 0., 0., 1.],
            "no turn was applied"
        );
        // Just below the threshold the solver runs and the turn is applied.
        let mut rig = two_bone_rig()?;
        rig.set_manager_blend(0, f32::from_bits(dynamics::SNAP_BLEND.to_bits() - 1));
        assert!(rig.set_joint_position(0, 1, [0., 10., 0.]));
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        assert_ne!(rig.skeleton().node_rotation(0), [0., 0., 0., 1.]);
        Ok(())
    }

    /// `Run`'s halt path (`+0x6C & 0x59`): snap, refresh `last`, and leave the
    /// velocity alone. The strong-blend snap does update the velocity, which
    /// is what separates the two branches.
    #[test]
    fn a_halted_manager_snaps_and_keeps_its_velocity() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        assert!(rig.set_joint_velocity(0, 1, [1., 2., 3.]));
        assert!(rig.set_joint_position(0, 1, [0., 10., 0.]));
        rig.advance(Tick {
            tick: 1,
            halted: true,
            ..Tick::default()
        });
        assert_eq!(joint_position(&rig, 0, 1)?, [10., 0., 0.]);
        assert_eq!(joint_velocity(&rig, 0, 1)?, [1., 2., 3.]);
        assert_eq!(dynamics::HALT_MASK, 0x59);
        Ok(())
    }

    #[test]
    fn the_strong_blend_timer_is_a_frame_count() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        assert_eq!(rig.manager_timer(0), Some(0.0));
        rig.advance(Tick {
            tick: 1,
            command_serial: 4,
            strong_frames: 3.0,
            ..Tick::default()
        });
        assert_eq!(rig.manager_timer(0), Some(2.0));
        rig.advance(Tick {
            tick: 2,
            command_serial: 4,
            strong_frames: 3.0,
            sync: 2.0,
            ..Tick::default()
        });
        assert_eq!(rig.manager_timer(0), Some(0.0));
        // The authored blend is untouched by the timer.
        assert_eq!(rig.manager_blend(0), Some(0.0));
        Ok(())
    }

    #[test]
    fn check_group_link_numbers_one_group_per_strand() -> io::Result<()> {
        // Four two-bone strands, the shape the live Jack manager has: roots
        // are nodes 1..4 and tips nodes 5..8, and the table pairs root joint 1
        // with tip joint 6 and root joint 2 with tip joint 5, so the group
        // numbers are not simply the joint order.
        let mut channels = vec![node_at([0.; 3])];
        let mut parents: Vec<Option<u32>> = vec![None];
        for _ in 0..4u32 {
            channels.push(node_at([1., 0., 0.]));
            parents.push(Some(0));
        }
        for root in [1u32, 3, 2, 4] {
            channels.push(node_at([0., 10., 0.]));
            parents.push(Some(root));
        }
        let skeleton = Skeleton::new(&channels, &parents, dynamics::IDENTITY)?;
        let mut joints = Vec::new();
        let mut links = Vec::new();
        for root in 1..5u32 {
            joints.push(joint(root, true, 1));
        }
        for tip in 5..9u32 {
            joints.push(joint(tip, false, 0));
        }
        for (source, target) in [(0u32, 4u32), (1, 6), (2, 5), (3, 7)] {
            links.push(string_link(source, target));
        }
        let spec = ManagerSpec {
            node: 0,
            blend: 0.,
            force: [0.; 3],
            joints,
            links,
            collisions: Vec::new(),
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        };
        let rig = Rig::new(vec![spec], skeleton, None)?;
        let groups: Vec<u8> = (0..8)
            .filter_map(|joint| rig.joint_group(0, joint))
            .collect();
        assert_eq!(groups, vec![0, 1, 2, 3, 0, 2, 1, 3]);
        assert_eq!(rig.manager_groups(0), Some(4));
        Ok(())
    }

    /// Legacy `test_repeated_picture_cannot_advance_simulation_or_mutate_lease_pose`:
    /// presenting the same tick returns the same overrides and never steps.
    #[test]
    fn presenting_the_same_tick_never_advances_the_solver() -> io::Result<()> {
        let mut skeleton = two_bone_skeleton()?;
        skeleton.begin_input(dynamics::IDENTITY);
        skeleton.commit_input();
        let mut spec = two_bone_manager([true, false]);
        spec.joints[1].flags = joint_flags::GRAVITY;
        let mut rig = Rig::new(vec![spec], skeleton, Some(0))?;

        let first = rig.advance(Tick {
            tick: 7,
            ..Tick::default()
        });
        let saved: Vec<_> = first.to_vec();
        let position = joint_position(&rig, 0, 1)?;
        let again = rig.advance(Tick {
            tick: 7,
            ..Tick::default()
        });
        assert_eq!(again, saved.as_slice());
        assert_eq!(joint_position(&rig, 0, 1)?, position);
        rig.advance(Tick {
            tick: 8,
            ..Tick::default()
        });
        assert_ne!(joint_position(&rig, 0, 1)?, position, "a new tick steps");
        Ok(())
    }

    /// The overrides name both joint nodes, in manager joint order, and carry
    /// the local channels the hierarchy will compose next.
    #[test]
    fn the_output_names_every_joint_node_in_order() -> io::Result<()> {
        let mut rig = two_bone_rig()?;
        let outputs = rig.advance(Tick::default()).to_vec();
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].node, 0);
        assert_eq!(outputs[1].node, 1);
        assert_eq!(outputs[1].position, [10., 0., 0.]);
        assert_eq!(rig.outputs(), outputs.as_slice());
        Ok(())
    }

    #[test]
    fn a_sphere_contact_moves_the_link_and_its_friction_reaches_the_velocity() -> io::Result<()> {
        let channels = [
            node_at([0., 0., 0.]),
            node_at([10., 0., 0.]),
            node_at([5., 1., 0.]),
        ];
        let skeleton = Skeleton::new(&channels, &[None, Some(0), Some(0)], dynamics::IDENTITY)?;
        let mut link = string_link(0, 1);
        link.radius = 0.0;
        link.flags = link_flags::COLLISION;
        let spec = ManagerSpec {
            node: 0,
            blend: 0.,
            force: [0.; 3],
            joints: vec![joint(0, true, 1), joint(1, false, 0)],
            links: vec![link],
            collisions: vec![ColliderSpec {
                node: 2,
                kind: ColliderKind::Sphere { radius: 2.0 },
                friction: 0.5,
            }],
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        };
        let mut rig = Rig::new(vec![spec], skeleton, None)?;
        assert_eq!(rig.active_managers(), 1, "a sphere collider is supported");
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        // Half the collider's friction on each endpoint, and nothing has
        // reset it since the contact.
        close(
            rig.joint_friction(0, 0)
                .ok_or_else(|| invalid("no joint"))?,
            0.25,
            0.0,
            "source friction",
        );
        close(
            rig.joint_friction(0, 1)
                .ok_or_else(|| invalid("no joint"))?,
            0.25,
            0.0,
            "target friction",
        );
        // The contact pushed the tip away from the sphere centre, downward.
        let position = joint_position(&rig, 0, 1)?;
        assert!(position[1] < 0.0, "pushed off the sphere: {position:?}");
        // And the velocity carries the friction scale exactly.
        let dt = 1.0f32 / 60.0;
        let inverse = 1.0f32 / dt;
        let scale = 1.0f32 - 0.25f32.min(dynamics::FRICTION_LIMIT);
        let previous = [10.0f32, 0., 0.];
        let mut want = [0.0f32; 3];
        for lane in 0..3 {
            want[lane] = (position[lane] * inverse - previous[lane] * inverse) * scale;
        }
        assert_eq!(joint_velocity(&rig, 0, 1)?, want);
        Ok(())
    }

    /// USA 1BC5BC..1BC5EC: a trimmed link's contact parameter is mapped back
    /// onto the whole link, so a hit at the trimmed start of a fixed-root link
    /// shares the push as `1 / trim_start`, not the 100x end clamp.
    #[test]
    fn a_trimmed_link_contact_shares_its_push_over_the_whole_link() -> io::Result<()> {
        let channels = [
            node_at([0., 0., 0.]),
            node_at([10., 0., 0.]),
            node_at([4., 1., 0.]),
        ];
        let skeleton = Skeleton::new(&channels, &[None, Some(0), Some(0)], dynamics::IDENTITY)?;
        let mut link = string_link(0, 1);
        link.radius = 0.0;
        link.trim_start = 0.4;
        link.flags = link_flags::COLLISION | link_flags::TRIMMED;
        let spec = ManagerSpec {
            node: 0,
            blend: 0.,
            force: [0.; 3],
            joints: vec![joint(0, true, 1), joint(1, false, 0)],
            links: vec![link],
            collisions: vec![ColliderSpec {
                node: 2,
                kind: ColliderKind::Sphere { radius: 2.0 },
                friction: 0.0,
            }],
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        };
        let mut rig = Rig::new(vec![spec], skeleton, None)?;
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        // Depth 1 at t = 0 of the trimmed segment, along = 0.4 on the link:
        // the free tip takes 0.5 * 1 / 0.4 = 1.25 away from the sphere, and
        // the IK pass keeps it on the 10-unit link in that direction.
        let length = (10.0f32 * 10.0 + 1.25 * 1.25).sqrt();
        close3(
            joint_position(&rig, 0, 1)?,
            [100. / length, -12.5 / length, 0.],
            1e-4,
            "trimmed contact push",
        );
        Ok(())
    }

    #[test]
    fn unported_behaviour_is_diagnosed_without_stopping_its_manager() -> io::Result<()> {
        type Case = (ManagerSpec, fn(&Diagnostic) -> bool);
        let cases: [Case; 4] = [
            (
                {
                    let mut spec = two_bone_manager([true, false]);
                    spec.joints[1].flags = joint_flags::LANDSCAPE;
                    spec
                },
                |d| matches!(d, Diagnostic::LandscapeConstraint { .. }),
            ),
            (
                {
                    let mut spec = two_bone_manager([true, false]);
                    spec.links[0].flags = link_flags::LOCAL_SPACE;
                    spec
                },
                |d| matches!(d, Diagnostic::UnportedLinkCollision { .. }),
            ),
            (
                {
                    let mut spec = two_bone_manager([true, false]);
                    spec.collisions.push(ColliderSpec {
                        node: 1,
                        kind: ColliderKind::Unsupported { node_type: 0x1F },
                        friction: 0.,
                    });
                    spec
                },
                |d| matches!(d, Diagnostic::UnsupportedCollider { .. }),
            ),
            (
                {
                    let mut spec = two_bone_manager([true, false]);
                    spec.joints[1].constraint = Some(1);
                    spec.joints[1].flags = joint_flags::POINT_CONSTRAINT;
                    spec.constraints.push(ColliderSpec {
                        node: 1,
                        kind: ColliderKind::Sphere { radius: 1.0 },
                        friction: 0.,
                    });
                    spec
                },
                |d| matches!(d, Diagnostic::UnsupportedPointConstraint { .. }),
            ),
        ];
        for (spec, wanted) in cases {
            let rig = Rig::new(vec![spec], two_bone_skeleton()?, Some(0))?;
            assert_eq!(rig.active_managers(), 1, "the manager is still simulated");
            assert_eq!(rig.specs().len(), 1, "its table is still readable");
            let named = rig
                .diagnostics()
                .iter()
                .find(|entry| wanted(entry))
                .copied()
                .ok_or_else(|| invalid("the branch was not diagnosed"))?;
            assert!(named.is_authored(), "{named:?} names an authored object");
        }
        // Trim and offset are ported, so a link that carries them is no longer
        // reported at all.
        for flags in [link_flags::TRIMMED, link_flags::OFFSET] {
            let mut spec = two_bone_manager([true, false]);
            spec.links[0].flags = link_flags::COLLISION | flags;
            let rig = Rig::new(vec![spec], two_bone_skeleton()?, Some(0))?;
            assert_eq!(rig.active_managers(), 1);
            assert!(
                !rig.diagnostics()
                    .iter()
                    .any(|d| matches!(d, Diagnostic::UnportedLinkCollision { .. })),
                "flags {flags:#04x} are ported: {:?}",
                rig.diagnostics()
            );
        }
        // Every simulated manager also reports the engine inputs this port has
        // no producer for.
        let rig = two_bone_rig()?;
        for wanted in [
            Diagnostic::GlobalCollisionListAbsent { manager: 0 },
            Diagnostic::GlobalConstraintListAbsent { manager: 0 },
            Diagnostic::WindEmittersAbsent { manager: 0 },
            Diagnostic::TimestepSubdivisionAbsent,
        ] {
            assert!(
                rig.diagnostics().contains(&wanted),
                "missing {wanted:?} in {:?}",
                rig.diagnostics()
            );
            assert!(!wanted.is_authored(), "{wanted:?} is an absent host input");
        }
        assert_eq!(rig.active_managers(), 1);
        Ok(())
    }

    #[test]
    fn the_plane_constraint_pushes_a_point_onto_its_offset_surface() {
        let origin = [0.0f32, 0., 0.];
        let normal = [0.0f32, 1., 0.];
        // Above the plane by more than the radius: no contact, no write.
        assert_eq!(
            dynamics::plane_constraint([0., 5., 0.], 1.0, origin, normal),
            None
        );
        // `d = dot(p - o, n) - r` is exactly zero at the offset surface, and
        // `c.le.s` makes zero a hit.
        assert_eq!(
            dynamics::plane_constraint([0., 1., 0.], 1.0, origin, normal),
            Some([0., 1., 0.])
        );
        // Below it: the point comes back to the surface along the normal.
        assert_eq!(
            dynamics::plane_constraint([3., -2., 4.], 1.0, origin, normal),
            Some([3., 1., 4.])
        );
    }

    #[test]
    fn the_limited_plane_refuses_a_contact_outside_its_window() {
        let origin = [0.0f32, 0., 0.];
        let normal = [0.0f32, 1., 0.];
        let inside = dynamics::limited_plane_constraint(
            [0., -2., 0.],
            1.0,
            origin,
            normal,
            [0., -2., 0.],
            10.0,
            10.0,
        );
        assert_eq!(inside, Some([0., 1., 0.]));
        // The limit is tested with the radius on each side, on local X …
        assert_eq!(
            dynamics::limited_plane_constraint(
                [9.5, -2., 0.],
                1.0,
                origin,
                normal,
                [9.5, -2., 0.],
                10.0,
                10.0,
            ),
            None
        );
        // … and on local Z, and it is the incoming point that is measured.
        assert_eq!(
            dynamics::limited_plane_constraint(
                [0., -2., -9.5],
                1.0,
                origin,
                normal,
                [0., -2., -9.5],
                10.0,
                10.0,
            ),
            None
        );
        // A point that never reaches the plane is refused before the window is
        // consulted at all.
        assert_eq!(
            dynamics::limited_plane_constraint(
                [0., 5., 0.],
                1.0,
                origin,
                normal,
                [0., 5., 0.],
                10.0,
                10.0,
            ),
            None
        );
    }

    /// A hierarchy whose parent chain closes is rejected before it is walked,
    /// the ordering `lycoris_dynamics_create` uses.
    #[test]
    fn a_parent_cycle_is_rejected_before_any_chain_is_followed() -> io::Result<()> {
        let channels = [node_at([0.; 3]), node_at([1., 0., 0.])];
        let cycle = Skeleton::new(&channels, &[Some(1), Some(0)], dynamics::IDENTITY);
        assert!(cycle.is_err(), "a two-node cycle is rejected");
        let outside = Skeleton::new(&channels, &[None, Some(9)], dynamics::IDENTITY);
        assert!(outside.is_err(), "an out-of-range parent is rejected");
        // A self parent is the FSS root spelling and normalises to no parent.
        let root = Skeleton::new(&channels, &[Some(0), Some(0)], dynamics::IDENTITY)?;
        assert_eq!(root.parent(0), None);
        Ok(())
    }
}

// ===========================================================================
// Optional captured dynamics state
// ===========================================================================

mod savestate_evidence {
    use super::*;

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
    fn half(memory: &[u8], address: usize) -> io::Result<i16> {
        memory
            .get(address..address + 2)
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map(i16::from_le_bytes)
            .ok_or_else(|| invalid("address outside EE RAM"))
    }
    fn byte(memory: &[u8], address: usize) -> io::Result<u8> {
        memory
            .get(address)
            .copied()
            .ok_or_else(|| invalid("address outside EE RAM"))
    }
    fn float(memory: &[u8], address: usize) -> io::Result<f32> {
        Ok(f32::from_bits(word(memory, address)?))
    }
    fn vector(memory: &[u8], address: usize) -> io::Result<[f32; 3]> {
        Ok([
            float(memory, address)?,
            float(memory, address + 4)?,
            float(memory, address + 8)?,
        ])
    }

    #[test]
    #[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
    fn live_hair_manager_matches_the_ported_layout_and_arithmetic() -> io::Result<()> {
        let path = extracted_savestate()?;
        let memory = std::fs::read(&path)?;
        let table = word(&memory, word(&memory, 0x0069_19D0 + 0x58)? as usize + 0x18)? as usize;
        assert_eq!(table, 0x0073_A240, "the hierarchy table");
        let manager = word(&memory, table + 16 + 8)? as usize;
        assert_eq!(manager, 0x0073_4090, "the manager object");

        // Manager header: joint count, collider count, group count, the
        // ik-after-collision and enable-world bytes, the blend and the force.
        let joints = half(&memory, manager + 0x14)?;
        assert_eq!(joints, 8, "+0x14 joint count");
        assert_eq!(half(&memory, manager + 0x16)?, 0, "+0x16 collider count");
        assert_eq!(half(&memory, manager + 0x18)?, 4, "+0x18 group count");
        assert_eq!(
            byte(&memory, manager + 0x1A)?,
            0,
            "+0x1A ik after collision"
        );
        assert_eq!(byte(&memory, manager + 0x1B)?, 0, "+0x1B enable world");
        assert_eq!(float(&memory, manager + 0x20)?, 0.0, "+0x20 blend");
        assert_eq!(
            vector(&memory, manager + 0x40)?,
            [0.0, -0.0, 0.0],
            "+0x40 force"
        );
        let base = word(&memory, manager + 0x24)? as usize;
        assert_eq!(base, 0x0073_A8F0, "+0x24 joint array");

        // Object pointer to node index, so the joint rows can be read as the
        // node indices this module's tables use.
        let mut objects = Vec::new();
        for index in 0..106usize {
            objects.push(word(&memory, table + 16 * index + 8)? as usize);
        }
        let index_of = |pointer: usize| -> io::Result<u32> {
            objects
                .iter()
                .position(|entry| *entry == pointer)
                .map(|value| value as u32)
                .ok_or_else(|| invalid("object outside the hierarchy table"))
        };

        // Joint rows, stride 0xA0.
        let mut nodes = Vec::new();
        let mut fixed = Vec::new();
        let mut groups = Vec::new();
        let mut targets = Vec::new();
        for joint in 0..joints as usize {
            let at = base + 0xA0 * joint;
            nodes.push(index_of(word(&memory, at + 4)? as usize)?);
            fixed.push(byte(&memory, at)? != 0);
            groups.push(byte(&memory, at + 2)?);
            targets.push(byte(&memory, at + 3)? != 0);

            assert_eq!(float(&memory, at + 0x3C)?, 1.0, "joint {joint} position.w");
            assert_eq!(float(&memory, at + 0x18)?, 2.0, "joint {joint} radius");
            assert_eq!(
                float(&memory, at + 0x20)?,
                60.0,
                "joint {joint} motion rate"
            );
            assert_eq!(float(&memory, at + 0x24)?, 1.0, "joint {joint} mass");
        }
        assert_eq!(nodes, vec![16, 12, 14, 18, 17, 15, 13, 19]);
        assert_eq!(
            fixed,
            vec![true, true, true, true, false, false, false, false]
        );
        assert_eq!(
            targets,
            vec![false, false, false, false, true, true, true, true]
        );
        // Fixed roots carry gravity | drag | rest blend | reset to rest; the
        // free tips carry gravity | drag | a point constraint | reset to rest.
        for joint in 0..4usize {
            assert_eq!(byte(&memory, base + 0xA0 * joint + 1)?, 0x27);
            assert_eq!(byte(&memory, base + 0xA0 * (joint + 4) + 1)?, 0x2B);
            assert_eq!(
                byte(&memory, base + 0xA0 * (joint + 4) + 1)? & joint_flags::POINT_CONSTRAINT,
                joint_flags::POINT_CONSTRAINT
            );
        }

        let mut pairs = Vec::new();
        for joint in 0..joints as usize {
            let at = base + 0xA0 * joint;
            let count = word(&memory, at + 0x14)? as usize;
            let list = word(&memory, at + 0x0C)? as usize;
            for slot in 0..count {
                let link = list + 0x40 * slot;
                assert_eq!(byte(&memory, link + 0x21)?, 0, "string link");
                assert_eq!(byte(&memory, link + 0x20)?, 0, "no collision flag");
                assert_eq!(float(&memory, link + 0x24)?, 2.0, "link radius");
                assert_eq!(float(&memory, link + 0x2C)?, 1.0, "link stiffness");
                let target = (word(&memory, link + 0x38)? as usize - base) / 0xA0;

                let rest = float(&memory, link + 0x28)?;
                assert!(rest > 13.0 && rest < 21.0, "rest length {rest}");
                pairs.push((joint as u32, target as u32));
            }
        }
        assert_eq!(pairs, vec![(0, 4), (1, 6), (2, 5), (3, 7)]);

        // Box point constraints: half extents at +0x220, friction at +0x214.
        for joint in 4..8usize {
            let constraint = word(&memory, base + 0xA0 * joint + 8)? as usize;
            assert_ne!(constraint, 0, "joint {joint} names a constraint");
            assert_eq!(vector(&memory, constraint + 0x220)?, [4.0, 10.0, 4.0]);
            assert_eq!(float(&memory, constraint + 0x214)?, 0.1);
        }

        let dt = 1.0f32 / 60.0;
        let inverse = 1.0f32 / dt;
        for joint in 0..joints as usize {
            let at = base + 0xA0 * joint;
            let position = vector(&memory, at + 0x30)?;
            let previous = vector(&memory, at + 0x40)?;
            let velocity = vector(&memory, at + 0x50)?;
            let friction = float(&memory, at + 0x1C)?;
            let scale = if friction > 0.0 {
                1.0 - friction.min(dynamics::FRICTION_LIMIT)
            } else {
                1.0
            };
            for lane in 0..3 {
                let want = (position[lane] * inverse - previous[lane] * inverse) * scale;
                close(
                    velocity[lane],
                    want,
                    2.0e-3,
                    &format!("joint {joint} lane {lane} velocity"),
                );
            }
        }
        // Contact friction actually reached three of the four tips, so the
        // scale above is exercised and not vacuous.
        let scaled = (0..joints as usize)
            .filter_map(|joint| float(&memory, base + 0xA0 * joint + 0x1C).ok())
            .filter(|friction| *friction > 0.0)
            .count();
        assert_eq!(scaled, 3, "three tips are in contact with their box");

        let parent_of = |node: u32| -> io::Result<Option<u32>> {
            let object = *objects
                .get(node as usize)
                .ok_or_else(|| invalid("node outside the table"))?;
            let parent = word(&memory, object + 0x208)? as usize;
            Ok(objects
                .iter()
                .position(|entry| *entry == parent && parent != 0)
                .map(|value| value as u32))
        };
        for node in &nodes {
            assert!(
                parent_of(*node)?.is_some(),
                "node {node} resolves its parent"
            );
        }
        let mut channels = Vec::new();
        let mut parents = Vec::new();
        for node in 0..106u32 {
            channels.push(node_at([0.; 3]));
            parents.push(parent_of(node)?);
        }
        let skeleton = Skeleton::new(&channels, &parents, dynamics::IDENTITY)?;
        let spec = ManagerSpec {
            node: 1,
            blend: 0.0,
            force: [0.; 3],
            joints: nodes
                .iter()
                .enumerate()
                .map(|(index, node)| {
                    joint(
                        *node,
                        fixed[index],
                        pairs.iter().filter(|(s, _)| *s as usize == index).count() as u32,
                    )
                })
                .collect(),
            links: pairs
                .iter()
                .map(|(source, target)| string_link(*source, *target))
                .collect(),
            collisions: Vec::new(),
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        };
        let rig = Rig::new(vec![spec], skeleton, None)?;
        let recomputed: Vec<u8> = (0..joints as usize)
            .filter_map(|joint| rig.joint_group(0, joint))
            .collect();
        assert_eq!(recomputed, groups, "CheckGroupLink numbering");
        assert_eq!(rig.manager_groups(0), Some(4), "group count");
        Ok(())
    }
}

// ===========================================================================
// Migration equivalence against native/dynamics.cpp — NOT engine evidence
// ===========================================================================

mod migration_equivalence {
    use super::*;

    /// `native/dynamics.cpp`'s `solve` distributes a contact with exactly the
    /// same branch structure and the same `t<.01`/`t>.99` substitutions, so the
    /// two agree bit for bit here.
    #[test]
    fn the_native_contact_distribution_agrees_bit_for_bit() -> io::Result<()> {
        fn native(
            positions: ([f32; 3], [f32; 3]),
            fixed: (bool, bool),
            normal: [f32; 3],
            t: f32,
            depth: f32,
        ) -> ([f32; 3], [f32; 3]) {
            let (mut source, mut target) = positions;
            if fixed.0 && fixed.1 {
                return (source, target);
            }
            let force = normal.map(|value| value * (((depth as f64) * 0.5) as f32));
            if !fixed.0 && !fixed.1 {
                for lane in 0..3 {
                    source[lane] += force[lane] * (1.0f64 - t as f64) as f32;
                    target[lane] += force[lane] * t;
                }
            } else if fixed.0 {
                let share = if t < 0.01 { 100.0 } else { 1.0 / t };
                for lane in 0..3 {
                    target[lane] += force[lane] * share;
                }
            } else {
                let share = if t > 0.99 { 100.0 } else { 1.0 / t };
                for lane in 0..3 {
                    source[lane] += force[lane] * share;
                }
            }
            (source, target)
        }
        for t in [0.0f32, 0.005, 0.01, 0.25, 0.5, 0.99, 0.995, 1.0] {
            for fixed in [(false, false), (true, false), (false, true), (true, true)] {
                let positions = ([1.0f32, -2.0, 3.0], [-4.0f32, 5.0, -6.0]);
                let normal = [0.6f32, -0.8, 0.0];
                let ported = dynamics::constraint_force(positions, fixed, normal, t, 1.5);
                let reference = native(positions, fixed, normal, t, 1.5);
                // Bit patterns, so the degenerate `t = 0` case (whose share is
                // an infinity in both) compares as the same result.
                assert_eq!(
                    (ported.0.map(f32::to_bits), ported.1.map(f32::to_bits)),
                    (reference.0.map(f32::to_bits), reference.1.map(f32::to_bits)),
                    "t {t} fixed {fixed:?}"
                );
            }
        }
        Ok(())
    }

    /// `native/dynamics.cpp` sums small dot and norm products in double, to
    /// match NumPy; the engine's `vadday`/`vmaddz` chain is f32 throughout.
    /// The two disagree, deliberately, and this records a case.
    #[test]
    fn the_native_double_dot_policy_differs_from_the_engine_float_chain() -> io::Result<()> {
        // Raw words, so the inputs are exactly the ones the divergence was
        // found at rather than whatever a decimal literal rounds to.
        let a = [0x3F07_75D5u32, 0x3E15_8EA0, 0x3F40_3EA1].map(f32::from_bits);
        let b = [0xBEBE_B8F9u32, 0x3EC7_FB82, 0x3E41_44FE].map(f32::from_bits);
        let engine = ((a[0] * b[0]) + (a[1] * b[1])) + a[2] * b[2];
        let native =
            ((f64::from(a[0] * b[0]) + f64::from(a[1] * b[1])) + f64::from(a[2] * b[2])) as f32;
        assert_ne!(
            engine.to_bits(),
            native.to_bits(),
            "engine {engine} native {native}"
        );
        // The gap is one ULP at this magnitude, which is what "explicit, not
        // blanket fast-math" buys: the choice is visible and testable.
        assert!((engine - native).abs() < 1.0e-7);
        Ok(())
    }

    /// The velocity grouping. `native/dynamics.cpp` writes
    /// `(pos(i) - load(s+3)) / float(dt)`; `Run` writes
    /// `position * (1/dt) - previous * (1/dt)`. This module follows `Run`.
    #[test]
    fn the_velocity_grouping_is_the_engine_form_not_the_native_one() -> io::Result<()> {
        let dt = 1.0f32 / 60.0;
        let inverse = 1.0f32 / dt;
        let position = 1.1f32;
        let previous = 2.3f32;
        let engine = position * inverse - previous * inverse;
        let native = (position - previous) / dt;
        assert_ne!(
            engine.to_bits(),
            native.to_bits(),
            "the two groupings differ"
        );

        // And the module takes the engine one. A rig with a fixed root and a
        // free tip, stepped once from a hand-placed position.
        let mut rig = two_bone_rig()?;
        assert!(rig.set_joint_position(0, 1, [10.0, -1.0, 0.0]));
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        let moved = joint_position(&rig, 0, 1)?;

        let previous = [10.0f32, -1.0, 0.0];
        let mut want = [0.0f32; 3];
        for lane in 0..3 {
            want[lane] = moved[lane] * inverse - previous[lane] * inverse;
        }
        assert_eq!(joint_velocity(&rig, 0, 1)?, want);
        Ok(())
    }

    /// The internal force's grouping. The engine normalises the delta with one
    /// `VDIV`/`vmulq` pair and then scales by `mass * (error/total)`; the
    /// native reference scales the raw delta by `error/distance` and weights
    /// with `mass/total`. Same value, different rounding, so the two are
    /// compared with a stated tolerance rather than for equality.
    #[test]
    fn the_native_string_grouping_agrees_only_to_a_stated_tolerance() -> io::Result<()> {
        fn native(
            positions: ([f32; 3], [f32; 3]),
            masses: (f32, f32),
            rest: f32,
        ) -> ([f32; 3], [f32; 3]) {
            let (mut source, mut target) = positions;
            let delta = [
                target[0] - source[0],
                target[1] - source[1],
                target[2] - source[2],
            ];
            let distance =
                f64::from(((delta[0] * delta[0]) + (delta[1] * delta[1])) + delta[2] * delta[2])
                    .sqrt();
            let error = distance - f64::from(rest);
            let sum = f64::from(masses.0) + f64::from(masses.1);
            let correction = delta.map(|value| value * (error / distance) as f32);
            for lane in 0..3 {
                source[lane] += correction[lane] * (f64::from(masses.1) / sum) as f32;
                target[lane] -= correction[lane] * (f64::from(masses.0) / sum) as f32;
            }
            (source, target)
        }
        let positions = ([0.3f32, -1.7, 2.9], [7.1f32, 4.4, -3.3]);
        let ported = dynamics::internal_force(positions, (false, false), (1.0, 3.0), 5.5, None)
            .ok_or_else(|| invalid("no correction"))?;
        let reference = native(positions, (1.0, 3.0), 5.5);
        for lane in 0..3 {
            close(
                ported.0[lane],
                reference.0[lane],
                1.0e-5,
                "string source grouping",
            );
            close(
                ported.1[lane],
                reference.1[lane],
                1.0e-5,
                "string target grouping",
            );
        }
        Ok(())
    }

    /// `native/dynamics.cpp` throws for a singular constraint matrix rather
    /// than inventing a point, and validates every parent before following any
    /// chain. Both become bounded errors here.
    #[test]
    fn a_degenerate_table_fails_bounded_rather_than_being_guessed() -> io::Result<()> {
        // A zero-length link: the engine's VDIV would produce infinity, so the
        // port skips it and says so.
        assert!(
            dynamics::internal_force(
                ([1., 2., 3.], [1., 2., 3.]),
                (false, false),
                (1.0, 1.0),
                5.0,
                None
            )
            .is_none()
        );
        // A joint naming a node outside the skeleton.
        let mut spec = two_bone_manager([true, false]);
        spec.joints[1].node = 9;
        assert!(Rig::new(vec![spec], two_bone_skeleton()?, None).is_err());
        Ok(())
    }
}

mod runtime_root {
    use super::*;

    fn translation(value: [f32; 3]) -> dynamics::Matrix {
        let mut matrix = dynamics::IDENTITY;
        for (row, value) in matrix.iter_mut().take(3).zip(value) {
            row[3] = value;
        }
        matrix
    }

    fn translation_of(matrix: &dynamics::Matrix) -> [f32; 3] {
        [matrix[0][3], matrix[1][3], matrix[2][3]]
    }

    /// A category-3 record: the authored block is junk the engine never reads,
    /// so a passing test cannot be passing because the values were harmless.
    fn root_channels(runtime_root: bool) -> NodeChannels {
        NodeChannels {
            position: [7., 8., 9.],
            rotation: [0.5, 0.5, 0.5, 0.5],
            scale: [0.; 3],
            pivot: translation([4., 5., 6.]),
            runtime_root,
        }
    }

    #[test]
    fn a_category_three_root_is_the_tick_matrix_and_no_authored_channel() -> io::Result<()> {
        let child = node_at([10., 0., 0.]);
        let root = translation([100., 200., 300.]);
        let mut skeleton = Skeleton::new(&[root_channels(true), child], &[None, Some(0)], root)?;
        assert!(skeleton.is_runtime_root(0), "node 0 is the runtime root");
        assert!(!skeleton.is_runtime_root(1), "the bone is not");

        assert_eq!(skeleton.world(0), root, "the root world is the tick matrix");
        assert_eq!(skeleton.render_world(0), root, "no pivot was composed");
        // The bone composes under it instead of being annihilated.
        close3(
            translation_of(&skeleton.world(1)),
            [110., 200., 300.],
            0.,
            "bone world",
        );

        // The **pose** does not reach it: `lycoris_render::pose`'s
        // `evaluate_tree_posed` skips the same node before applying a sampled
        // row, because the record's channels are not what poses that object.
        skeleton.begin_input(root);
        skeleton.input_position(0, [1000., 1000., 1000.], None);
        skeleton.input_position_axis(0, 1, 1000., None);
        skeleton.input_rotation(0, [0., 1., 0., 0.]);
        skeleton.input_scale(0, [3.; 3]);
        skeleton.commit_input();
        assert_eq!(skeleton.world(0), root, "a pose row does not move the root");
        close3(
            translation_of(&skeleton.world(1)),
            [110., 200., 300.],
            0.,
            "bone after a pose",
        );

        skeleton.set_position(0, [1., 2., 3.]);
        close3(
            translation_of(&skeleton.world(0)),
            [101., 202., 303.],
            1e-4,
            "root after SetPosition",
        );
        Ok(())
    }

    #[test]
    fn an_authored_zero_scale_block_is_unset_at_construction_and_at_commit() -> io::Result<()> {
        let mut zeroed = node_at([3., 4., 5.]);
        zeroed.scale = [0.; 3];
        let unit = node_at([3., 4., 5.]);
        let root = dynamics::IDENTITY;
        let mut a = Skeleton::new(&[zeroed], &[None], root)?;
        let mut b = Skeleton::new(&[unit], &[None], root)?;
        assert_eq!(
            a.world(0),
            b.world(0),
            "a zeroed authored scale block is unset, not a zero basis"
        );
        // And they still agree after a commit, which is the invariant the old
        // `Skeleton::new` broke: a node's local must not depend on whether a
        // tick happened to touch it.
        for skeleton in [&mut a, &mut b] {
            skeleton.begin_input(root);
            skeleton.input_rotation(0, [0., 0., 0., 1.]);
            skeleton.commit_input();
        }
        assert_eq!(a.world(0), b.world(0), "construction and commit agree");

        // A zero that arrives on a **channel** is still a real zero: the
        // `scale_from_pose` arm is not weakened by the construction rule.
        let mut posed = Skeleton::new(&[unit], &[None], root)?;
        posed.begin_input(root);
        posed.input_scale(0, [0.; 3]);
        posed.commit_input();
        let world = posed.world(0);
        for row in world.iter().take(3) {
            for value in row.iter().take(3) {
                assert_eq!(*value, 0., "a sampled zero scale still collapses the basis");
            }
        }
        Ok(())
    }

    fn anchor_rig(root: NodeChannels, bones: &[NodeChannels]) -> io::Result<Rig> {
        let mut channels = vec![root];
        channels.extend_from_slice(bones);
        let mut parents = vec![None];
        parents.extend(bones.iter().map(|_| Some(0u32)));
        let skeleton = Skeleton::new(&channels, &parents, translation([-233., 0., 219.]))?;
        let spec = ManagerSpec {
            node: 0,
            blend: 0.0,
            force: [0.; 3],
            joints: vec![joint(1, true, 1), joint(2, true, 0), joint(3, false, 0)],
            links: vec![string_link(0, 2)],
            collisions: Vec::new(),
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        };
        Rig::new(vec![spec], skeleton, None)
    }

    #[test]
    fn first_live_input_initializes_each_rig_in_its_placed_space() -> io::Result<()> {
        for (case, offset) in [[100., 20., -30.], [-250., 7., 410.]]
            .into_iter()
            .enumerate()
        {
            let skeleton = two_bone_skeleton()?;
            let mut rig = Rig::new(vec![two_bone_manager([true, false])], skeleton, Some(0))?;
            rig.defer_initialization_until_first_input();
            let placed = translation(offset);
            rig.skeleton_mut().begin_input(placed);
            rig.skeleton_mut().commit_input();
            rig.advance(Tick {
                tick: 0,
                root: placed,
                ..Tick::default()
            });
            close3(
                joint_position(&rig, 0, 0)?,
                offset,
                0.,
                &format!("rig {case} fixed joint"),
            );
            close3(
                joint_position(&rig, 0, 1)?,
                [offset[0] + 10., offset[1], offset[2]],
                0.,
                &format!("rig {case} free joint"),
            );
            close3(
                joint_velocity(&rig, 0, 1)?,
                [0.; 3],
                0.,
                &format!("rig {case} initial velocity"),
            );
        }
        Ok(())
    }

    #[test]
    fn later_input_keeps_persistent_joint_history() -> io::Result<()> {
        let mut spec = two_bone_manager([true, false]);
        spec.joints[0].link_count = 0;
        spec.links.clear();
        let mut rig = Rig::new(vec![spec], two_bone_skeleton()?, Some(0))?;
        rig.defer_initialization_until_first_input();
        let first = translation([100., 0., 0.]);
        rig.skeleton_mut().begin_input(first);
        rig.skeleton_mut().commit_input();
        rig.advance(Tick {
            tick: 0,
            root: first,
            ..Tick::default()
        });

        let moved = translation([200., 0., 0.]);
        rig.skeleton_mut().begin_input(moved);
        rig.skeleton_mut().commit_input();
        rig.advance(Tick {
            tick: 1,
            root: moved,
            ..Tick::default()
        });
        assert_ne!(
            joint_position(&rig, 0, 1)?,
            [210., 0., 0.],
            "the second Run must carry history rather than rebase the free joint"
        );
        assert_eq!(
            joint_velocity(&rig, 0, 1)?,
            [0.; 3],
            "an unlinked free joint keeps its prior motion state"
        );
        Ok(())
    }

    /// The shipped shape of a category-3 record: every authored field zero,
    /// which is what `model-inspect --evaluate-hierarchy` reads back out of
    /// node 0 of every character package. Composed verbatim it is a zero 3x3
    /// with a zero translation, so `multiply(root, local)` is the root's own
    /// translation and every descendant world transform collapses onto it.
    fn shipped_root(runtime_root: bool) -> NodeChannels {
        NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [0.; 3],
            pivot: [[0.; 4]; 4],
            runtime_root,
        }
    }

    #[test]
    fn the_anchors_are_the_bone_worlds_under_the_characters_root() -> io::Result<()> {
        let bones = [
            node_at([0., -150., 10.]),
            node_at([-12., -154., -2.]),
            node_at([0., -136., 12.]),
        ];
        let origin = [-233., 0., 219.];
        let with = anchor_rig(shipped_root(true), &bones)?;
        // Both halves of the one law reach the same answer on shipped data:
        // the category-3 marker, and — for a provider that cannot tell a
        // category — `authored_scale`'s "a zeroed authored block is unset".
        let unmarked = anchor_rig(shipped_root(false), &bones)?;
        // And the junk-channel record proves the marker really refuses the
        // authored block rather than being rescued by it being zero.
        let junk = anchor_rig(root_channels(true), &bones)?;
        for (index, bone) in bones.iter().enumerate() {
            let want = [
                bone.position[0] + origin[0],
                bone.position[1] + origin[1],
                bone.position[2] + origin[2],
            ];
            for (label, rig) in [("marked", &with), ("unmarked", &unmarked), ("junk", &junk)] {
                close3(
                    joint_position(rig, 0, index)?,
                    want,
                    1e-3,
                    &format!("{label} anchor {index}"),
                );
            }
        }
        // Distinct anchors, not one shared origin.
        for index in 1..bones.len() {
            assert_ne!(
                joint_position(&with, 0, 0)?,
                joint_position(&with, 0, index)?,
                "anchors 0 and {index} share a position"
            );
        }
        // The accessors the session report reads the anchors through.
        assert_eq!(with.manager_node(0), Some(0));
        assert_eq!(with.manager_joint_count(0), Some(3));
        assert_eq!(with.joint_node(0, 2), Some(3));
        assert_eq!(with.joint_fixed(0, 0), Some(true));
        assert_eq!(with.joint_fixed(0, 2), Some(false));
        assert_eq!(with.joint_node(0, 3), None, "past the manager's joints");
        Ok(())
    }

    #[test]
    fn a_shipped_rig_agrees_with_the_assets_hierarchy_evaluator() -> io::Result<()> {
        let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
            println!("skipped: LYCORIS_GAME_PATH is not set");
            return Ok(());
        };
        let path = PathBuf::from(path);
        if !path.exists() {
            println!("skipped: LYCORIS_GAME_PATH does not exist");
            return Ok(());
        }
        let limit = lycoris_formats::source::DEFAULT_READ_LIMIT;
        let source = lycoris_formats::source::open_source(&path, limit)?;
        let package = lycoris_formats::vfs::Vfs::new(source.as_ref(), limit as usize)
            .read(&"1207#0.43/1~0".parse().map_err(io::Error::other)?)?;
        let segments = lycoris_formats::chain::segments(&package, 65536)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| invalid("the package carries no FSS segment"))?;
        let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
        let root = tree
            .nodes
            .first()
            .ok_or_else(|| invalid("the tree has no nodes"))?;
        assert_eq!(root.category(), 3, "node 0 is the category-3 record");
        assert_eq!(
            root.local_transform()?.scale,
            [0.; 3],
            "and its authored scale block is zero"
        );

        let mut rig = dynamics::rig_from_tree(
            &tree,
            &segments,
            dynamics::IDENTITY,
            None,
            dynamics::tables::Limits::default(),
        )?;
        assert!(rig.active_managers() > 0, "1207 carries NDNC managers");
        assert!(
            rig.skeleton().is_runtime_root(0),
            "rig_from_tree marks the category-3 record"
        );
        assert_eq!(
            (1..rig.skeleton().nodes())
                .filter(|index| rig.skeleton().is_runtime_root(*index))
                .count(),
            0,
            "and marks nothing else"
        );

        let identity = lycoris_assets::transform::NodeMatrices {
            base: dynamics::IDENTITY,
            world: dynamics::IDENTITY,
        };
        let evaluated = lycoris_assets::transform::evaluate_tree(
            &tree,
            identity,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            65536,
        )?;
        let mut compared = 0usize;
        for (index, entry) in evaluated.iter().enumerate() {
            let Some(entry) = entry else { continue };
            let world = rig.skeleton_mut().world(index);
            for (row, want) in world.iter().take(3).zip(entry.base.iter()) {
                for (got, want) in row.iter().take(4).zip(want.iter()) {
                    close(*got, *want, 2e-3, &format!("node {index}"));
                }
            }
            compared += 1;
        }
        assert!(compared > 60, "compared {compared} nodes");

        // And the anchors are on the bones, not on the character's origin: the
        // eight joints of the hair manager are pairwise distinct.
        let manager = (0..rig.active_managers())
            .find(|manager| rig.manager_joint_count(*manager) == Some(8))
            .ok_or_else(|| invalid("no eight-joint manager"))?;
        let mut anchors = Vec::new();
        for joint in 0..8 {
            anchors.push(joint_position(&rig, manager, joint)?);
        }
        for (a, first) in anchors.iter().enumerate() {
            for second in anchors.iter().skip(a + 1) {
                assert_ne!(first, second, "two anchors share a position");
            }
        }
        Ok(())
    }
}

// ===========================================================================
// The pre-fold local-rotation law
// ===========================================================================

mod pre_fold_locals {
    use super::*;

    #[test]
    fn a_local_turn_written_before_the_fold_moves_every_anchor_below_it() -> io::Result<()> {
        // A quarter turn about +Y, the axis a head-look yaw turns about.
        let quarter = [0., (0.5f32).sqrt(), 0., (0.5f32).sqrt()];
        let build = || -> io::Result<Rig> {
            let nodes = [
                node_at([0., 0., 0.]),
                node_at([0., -100., 0.]),
                node_at([0., -20., 0.]),
                node_at([10., 0., 0.]),
                node_at([0., 14., 0.]),
            ];
            let parents = [None, Some(0), Some(1), Some(2), Some(3)];
            let skeleton = Skeleton::new(&nodes, &parents, dynamics::IDENTITY)?;
            let manager = ManagerSpec {
                node: 0,
                blend: 0.0,
                force: [0.; 3],
                joints: vec![joint(3, true, 1), joint(4, false, 0)],
                links: vec![string_link(0, 1)],
                collisions: Vec::new(),
                constraints: Vec::new(),
                ik_after_collision: false,
                root: None,
            };
            let mut rig = Rig::new(vec![manager], skeleton, None)?;

            rig.defer_initialization_until_first_input();
            Ok(rig)
        };

        // Without the turn the anchor is where the package put it, and the tip
        // hangs the authored fourteen units below it.
        let mut plain = build()?;
        {
            let skeleton = plain.skeleton_mut();
            skeleton.begin_input(dynamics::IDENTITY);
            skeleton.commit_input();
        }
        plain.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        close3(
            joint_position(&plain, 0, 0)?,
            [10., -120., 0.],
            1e-4,
            "anchor without the pre-fold turn",
        );
        close3(
            joint_position(&plain, 0, 1)?,
            [10., -106., 0.],
            1e-4,
            "tip without the pre-fold turn",
        );

        let mut turned = build()?;
        {
            let skeleton = turned.skeleton_mut();
            skeleton.begin_input(dynamics::IDENTITY);
            skeleton.commit_input();
            skeleton.set_rotation(2, quarter);
        }
        turned.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        close3(
            joint_position(&turned, 0, 0)?,
            [0., -120., 10.],
            1e-4,
            "anchor after the pre-fold turn",
        );
        close3(
            joint_position(&turned, 0, 1)?,
            [0., -106., 10.],
            2e-3,
            "tip after the pre-fold turn",
        );
        Ok(())
    }

    #[test]
    fn installing_the_same_solved_rotation_twice_lands_on_one_pose() -> io::Result<()> {
        let quarter = [0., (0.5f32).sqrt(), 0., (0.5f32).sqrt()];
        let nodes = [node_at([0., 0., 0.]), node_at([10., 0., 0.])];
        let mut skeleton = Skeleton::new(&nodes, &[None, Some(0)], dynamics::IDENTITY)?;
        skeleton.set_rotation(0, quarter);
        let once = skeleton.world(1);
        skeleton.set_rotation(0, quarter);
        let twice = skeleton.world(1);
        assert_eq!(once, twice, "an absolute local write cannot compound");
        Ok(())
    }
}

// ===========================================================================
// Optional captured head-look dynamics state
// ===========================================================================

/// Compare live anchor transforms with the game source's skeleton and dynamics.
mod look_chain_savestate_evidence {
    use super::*;

    fn dump() -> io::Result<PathBuf> {
        crate::common::references::path("head-look/eeMemory.bin")
    }

    fn word(memory: &[u8], address: usize) -> io::Result<u32> {
        memory
            .get(address..address + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| invalid("address outside EE RAM"))
    }
    fn half(memory: &[u8], address: usize) -> io::Result<i16> {
        memory
            .get(address..address + 2)
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map(i16::from_le_bytes)
            .ok_or_else(|| invalid("address outside EE RAM"))
    }
    fn byte(memory: &[u8], address: usize) -> io::Result<u8> {
        memory
            .get(address)
            .copied()
            .ok_or_else(|| invalid("address outside EE RAM"))
    }
    fn float(memory: &[u8], address: usize) -> io::Result<f32> {
        Ok(f32::from_bits(word(memory, address)?))
    }

    #[test]
    #[ignore = "requires LYCORIS_ENGINE_REFERENCES and LYCORIS_GAME_PATH"]
    fn live_rig_hangs_from_the_head_look_chain() -> io::Result<()> {
        let path = dump()?;
        let game = std::env::var_os("LYCORIS_GAME_PATH")
            .map(PathBuf::from)
            .ok_or_else(|| invalid("set LYCORIS_GAME_PATH to the game source"))?;
        let memory = std::fs::read(&path)?;

        // --- the package ------------------------------------------------
        let limit = lycoris_formats::source::DEFAULT_READ_LIMIT;
        let source = lycoris_formats::source::open_source(&game, limit)?;

        let package = lycoris_formats::vfs::Vfs::new(source.as_ref(), limit as usize)
            .read(&"1207#0.3/1~0".parse().map_err(io::Error::other)?)?;
        let segments = lycoris_formats::chain::segments(&package, 65536)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| invalid("the package carries no FSS segment"))?;
        let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
        assert_eq!(tree.nodes.len(), 122, "1207#0.3 node count");
        let specs = dynamics::tables::parse(&tree, &segments, dynamics::tables::Limits::default())?;
        assert_eq!(
            specs.iter().map(|spec| spec.node).collect::<Vec<_>>(),
            vec![115, 116, 117],
            "SpConDyn01..03"
        );

        // --- the live hierarchy -----------------------------------------
        // `[gpCharaManager slot 0 + 0x58]` is the model handler; `+0x18` is the
        // sixteen-byte node table with the object pointer at `+0x08`.
        let table = word(&memory, word(&memory, 0x0069_19D0 + 0x58)? as usize + 0x18)? as usize;
        assert_eq!(table, 0x0074_9F70, "Jack's hierarchy table");
        let mut objects = Vec::new();
        for index in 0..tree.nodes.len() {
            objects.push(word(&memory, table + 16 * index + 8)? as usize);
        }
        let index_of = |pointer: usize| -> io::Result<u32> {
            objects
                .iter()
                .position(|entry| *entry == pointer)
                .map(|value| value as u32)
                .ok_or_else(|| invalid("object outside the hierarchy table"))
        };

        // --- 1. the tables are not the difference ------------------------
        for spec in &specs {
            let manager = objects[spec.node as usize];
            assert_eq!(
                half(&memory, manager + 0x14)? as usize,
                spec.joints.len(),
                "manager {} joint count",
                spec.node
            );
            assert_eq!(
                half(&memory, manager + 0x16)? as usize,
                spec.collisions.len(),
                "manager {} collider count",
                spec.node
            );
            assert_eq!(
                byte(&memory, manager + 0x1A)? != 0,
                spec.ik_after_collision,
                "manager {} +0x1A",
                spec.node
            );
            let base = word(&memory, manager + 0x24)? as usize;
            for (index, joint) in spec.joints.iter().enumerate() {
                let at = base + 0xA0 * index;
                let what = format!("manager {} joint {index}", spec.node);
                assert_eq!(
                    index_of(word(&memory, at + 4)? as usize)?,
                    joint.node,
                    "{what} node"
                );
                assert_eq!(byte(&memory, at)? != 0, joint.fixed, "{what} fixed");
                assert_eq!(byte(&memory, at + 1)?, joint.flags, "{what} flags");
                close(
                    float(&memory, at + 0x10)?,
                    joint.rest_rate,
                    0.,
                    &format!("{what} rest rate"),
                );
                close(
                    float(&memory, at + 0x18)?,
                    joint.radius,
                    0.,
                    &format!("{what} radius"),
                );
                close(
                    float(&memory, at + 0x20)?,
                    joint.motion_rate,
                    0.,
                    &format!("{what} motion rate"),
                );
                close(
                    float(&memory, at + 0x24)?,
                    joint.mass,
                    0.,
                    &format!("{what} mass"),
                );
                close(
                    float(&memory, at + 0x28)?,
                    joint.drag,
                    0.,
                    &format!("{what} drag"),
                );
                assert_eq!(word(&memory, at + 0x14)?, joint.link_count, "{what} links");
            }

            let mut live = Vec::new();
            for (index, joint) in spec.joints.iter().enumerate() {
                let at = base + 0xA0 * index;
                let list = word(&memory, at + 0x0C)? as usize;
                for slot in 0..joint.link_count as usize {
                    let link = list + 0x40 * slot;
                    live.push((
                        index as u32,
                        ((word(&memory, link + 0x38)? as usize - base) / 0xA0) as u32,
                        byte(&memory, link + 0x21)?,
                        byte(&memory, link + 0x20)?,
                        float(&memory, link + 0x24)?,
                        float(&memory, link + 0x2C)?,
                    ));
                }
            }
            let mut parsed: Vec<_> = spec
                .links
                .iter()
                .map(|link| {
                    (
                        link.source,
                        link.target,
                        link.kind,
                        link.flags & link_flags::COLLISION,
                        link.radius,
                        link.stiffness,
                    )
                })
                .collect();
            parsed.sort_by_key(|entry| (entry.0, entry.1));
            live.sort_by_key(|entry| (entry.0, entry.1));
            assert_eq!(
                live, parsed,
                "manager {} link rows differ from the package's",
                spec.node
            );
        }
        // `SpConDyn03` is the one manager that carries a collider at all: the
        // `SpCdcCapsule01` body capsule, radius 19, which is what its two
        // collision-flagged cross links (`JOINT_CONNECTION+0x20` bit 0) test
        // against.
        let ponytail = specs
            .iter()
            .find(|spec| spec.node == 117)
            .ok_or_else(|| invalid("no SpConDyn03"))?;
        assert_eq!(ponytail.collisions.len(), 1, "SpConDyn03 collider count");
        assert_eq!(ponytail.collisions[0].node, 111, "SpCdcCapsule01");
        assert!(
            matches!(
                ponytail.collisions[0].kind,
                ColliderKind::Capsule { radius, .. } if radius == 19.0
            ),
            "the body capsule is radius 19: {:?}",
            ponytail.collisions[0].kind
        );
        assert_eq!(
            ponytail
                .links
                .iter()
                .filter(|link| link.flags & link_flags::COLLISION != 0)
                .count(),
            2,
            "two collision-flagged links"
        );

        // --- 2. every joint hangs from the head-look chain ---------------
        let hierarchy = tree.hierarchy()?;
        let named = |index: usize| -> String {
            tree.nodes
                .get(index)
                .and_then(|node| node.name)
                .map(|name| {
                    let end = name
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(name.len());
                    String::from_utf8_lossy(&name[..end]).to_string()
                })
                .unwrap_or_default()
        };
        let look = (0..tree.nodes.len())
            .find(|index| named(*index) == "LOOK")
            .ok_or_else(|| invalid("the package has no LOOK node"))?;
        assert_eq!(look, 31, "LOOK's node index");
        let mut chain = Vec::new();
        let mut walk = hierarchy.parents.get(look).copied().flatten();
        while chain.len() < 3 {
            let Some(node) = walk else { break };
            chain.push(node);
            walk = hierarchy.parents.get(node).copied().flatten();
        }
        assert_eq!(chain, vec![8, 7, 6], "the turned chain");
        assert_eq!(
            chain.iter().map(|node| named(*node)).collect::<Vec<_>>(),
            vec!["Bip01 Head", "Bip01 Neck", "Bip01 Spine1"]
        );
        let mut joints = 0usize;
        for spec in &specs {
            for joint in &spec.joints {
                joints += 1;
                let mut ancestor = Some(joint.node as usize);
                let mut found = false;
                while let Some(node) = ancestor {
                    if chain.contains(&node) {
                        found = true;
                        break;
                    }
                    ancestor = hierarchy.parents.get(node).copied().flatten();
                }
                assert!(
                    found,
                    "joint node {} ({}) does not descend from the head-look chain",
                    joint.node,
                    named(joint.node as usize)
                );
            }
        }
        assert_eq!(joints, 26, "Jack's joints in 501/1");

        let look_object = objects[look] as u32;
        let option = (2..memory.len() / 4)
            .map(|index| index * 4)
            .find(|address| {
                word(&memory, *address).ok() == Some(look_object)
                    && byte(&memory, address - 8 + 0x04).ok() == Some(0x03)
            })
            .map(|address| address - 8)
            .ok_or_else(|| invalid("no character option holds Jack's LOOK"))?;
        assert_eq!(option, 0x0086_9830, "Jack's live character option");
        assert_eq!(byte(&memory, option + 0x04)?, 0x03, "IK enabled and ease");
        close(float(&memory, option + 0x18)?, 0.0, 0., "target pitch");
        close(
            float(&memory, option + 0x1C)?,
            -0.785_398,
            1e-6,
            "target yaw",
        );
        let current = [
            float(&memory, option + 0x20)?,
            float(&memory, option + 0x24)?,
        ];
        close(current[0], -0.003_715, 1e-6, "current pitch");
        close(current[1], -0.736_609, 1e-6, "current yaw");
        assert!(
            current != [0., 0.],
            "the pre-fold turn is live on this frame"
        );

        // --- the frame the solver works in -------------------------------
        let mut compared = 0usize;
        for spec in &specs {
            let manager = objects[spec.node as usize];
            let base = word(&memory, manager + 0x24)? as usize;
            for (index, joint) in spec.joints.iter().enumerate() {
                if spec.links.iter().any(|link| link.source as usize == index) {
                    continue;
                }
                let at = base + 0xA0 * index;
                let object = objects[joint.node as usize];
                for (lane, offset) in [0x9C, 0xAC, 0xBC].into_iter().enumerate() {
                    assert_eq!(
                        word(&memory, at + 0x30 + 4 * lane)?,
                        word(&memory, object + offset)?,
                        "manager {} joint {index} lane {lane}",
                        spec.node
                    );
                }
                compared += 1;
            }
        }
        assert_eq!(compared, 10, "the ten leaf joints");
        Ok(())
    }
}

mod roster_census {
    use lycoris_engine::dynamics::{self, tables};
    use lycoris_formats::{chain, datacenter, source, ssf, vfs};
    use std::io;
    use std::path::PathBuf;

    const LIMIT: u64 = lycoris_formats::source::DEFAULT_READ_LIMIT;

    pub(super) struct PackageRig {
        pub authored_managers: usize,
        pub simulated_managers: usize,
        pub disabling: Vec<dynamics::Diagnostic>,
        pub manager_names: Vec<String>,
        pub joint_names: Vec<Vec<String>>,
        pub link_flag_union: u8,
        pub link_kinds: Vec<u8>,
        pub collider_types: Vec<u8>,
    }

    pub(super) fn name_of(tree: &ssf::Tree<'_>, index: usize) -> String {
        tree.nodes
            .get(index)
            .and_then(|node| node.name)
            .map(|raw| {
                let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                String::from_utf8_lossy(&raw[..end]).into_owned()
            })
            .unwrap_or_default()
    }

    pub(super) fn inspect(package: &[u8]) -> io::Result<Option<PackageRig>> {
        let segments = chain::segments(package, 65536)?;
        let Some(tree_segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
            return Ok(None);
        };
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        let specs = tables::parse(&tree, &segments, tables::Limits::default())?;
        if specs.is_empty() {
            return Ok(None);
        }
        let rig = dynamics::rig_from_tree(
            &tree,
            &segments,
            dynamics::IDENTITY,
            None,
            tables::Limits::default(),
        )?;
        let mut link_flag_union = 0u8;
        let mut link_kinds = Vec::new();
        let mut collider_types = Vec::new();
        let mut manager_names = Vec::new();
        let mut joint_names = Vec::new();
        for spec in &specs {
            manager_names.push(name_of(&tree, spec.node as usize));
            joint_names.push(
                spec.joints
                    .iter()
                    .map(|joint| name_of(&tree, joint.node as usize))
                    .collect(),
            );
            for link in &spec.links {
                link_flag_union |= link.flags;
                if !link_kinds.contains(&link.kind) {
                    link_kinds.push(link.kind);
                }
            }
            for collider in spec.collisions.iter().chain(spec.constraints.iter()) {
                let node_type = tree
                    .nodes
                    .get(collider.node as usize)
                    .map_or(0, |node| node.node_type());
                if !collider_types.contains(&node_type) {
                    collider_types.push(node_type);
                }
            }
        }
        let disabling = rig
            .diagnostics()
            .iter()
            .copied()
            .filter(|entry| entry.is_authored())
            .collect();
        Ok(Some(PackageRig {
            authored_managers: specs.len(),
            simulated_managers: rig.active_managers(),
            disabling,
            manager_names,
            joint_names,
            link_flag_union,
            link_kinds,
            collider_types,
        }))
    }

    pub(super) fn game_path() -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
        path.exists().then_some(path)
    }

    #[test]
    fn jacks_demon_mail_cape_is_one_manager_behind_a_limited_plane_constraint() -> io::Result<()> {
        let Some(path) = game_path() else {
            println!("skipped: LYCORIS_GAME_PATH is not set");
            return Ok(());
        };
        let source = source::open_source(&path, LIMIT)?;
        let address: vfs::Address = "1207#0.31/1~0".parse().map_err(io::Error::other)?;
        let package = vfs::Vfs::new(source.as_ref(), LIMIT as usize).read(&address)?;
        let segments = chain::segments(&package, 65536)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| io::Error::other("1207#0.31 carries no FSS segment"))?;
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        let specs = tables::parse(&tree, &segments, tables::Limits::default())?;
        assert_eq!(specs.len(), 1, "the package authors one manager");
        let spec = specs
            .first()
            .ok_or_else(|| io::Error::other("no manager"))?;
        assert_eq!(spec.joints.len(), 12, "two six-joint strands");
        let names: Vec<String> = spec
            .joints
            .iter()
            .map(|joint| name_of(&tree, joint.node as usize))
            .collect();
        assert!(
            names
                .iter()
                .all(|name| name.starts_with("DummyBom") || name.starts_with("Dummm")),
            "the manto chain, not hair: {names:?}"
        );
        assert_eq!(spec.constraints.len(), 1, "one point constraint");
        let constraint = spec
            .constraints
            .first()
            .ok_or_else(|| io::Error::other("no constraint"))?;
        let node_type = tree
            .nodes
            .get(constraint.node as usize)
            .map_or(0, |node| node.node_type());
        assert_eq!(
            node_type,
            tables::LIMITED_PLANE_NODE_TYPE,
            "the constraint node is a limited plane constraint"
        );
        assert!(
            matches!(constraint.kind, tables::ColliderKind::LimitedPlane { .. }),
            "and it decodes as one: {:?}",
            constraint.kind
        );

        let rig = || -> io::Result<dynamics::Rig> {
            dynamics::rig_from_tree(
                &tree,
                &segments,
                dynamics::IDENTITY,
                None,
                tables::Limits::default(),
            )
        };
        let mut cape = rig()?;
        if dynamics::scoped_diagnostic_rule_enabled() {
            assert_eq!(
                cape.active_managers(),
                1,
                "the manager is simulated: {:?}",
                cape.diagnostics()
            );
        } else {
            assert_eq!(
                cape.active_managers(),
                0,
                "LYCORIS_DYNAMICS_SCOPE=off keeps the old whole-manager refusal"
            );
            return Ok(());
        }

        cape.defer_initialization_until_first_input();
        let joints = cape.manager_joint_count(0).unwrap_or_default();
        let mut first: Vec<[f32; 3]> = Vec::new();
        let mut last: Vec<[f32; 3]> = Vec::new();
        let mut per_tick_moves = 0usize;
        let mut previous: Vec<[f32; 3]> = Vec::new();
        for tick in 1..=60u64 {
            let travel = tick as f32 * 3.0;
            let root = dynamics::root_matrix([0., 0., 0.], [travel, 0., 0.]);
            {
                let skeleton = cape.skeleton_mut();
                skeleton.begin_input(root);
                skeleton.commit_input();
            }
            cape.advance(dynamics::Tick {
                tick,
                sync: 1.0,
                root,
                ..dynamics::Tick::default()
            });
            let now: Vec<[f32; 3]> = (0..joints)
                .filter_map(|joint| cape.joint_position(0, joint))
                .collect();
            if tick == 1 {
                first = now.clone();
            }
            if !previous.is_empty()
                && now.iter().zip(&previous).any(|(a, b)| {
                    (a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs() > 1e-4
                })
            {
                per_tick_moves += 1;
            }
            previous = now.clone();
            last = now;
        }
        // Every joint has moved, and it moved on essentially every Run rather
        // than being dragged once by the root.
        let mut moved = 0usize;
        let mut worst = 0.0f32;
        for (a, b) in first.iter().zip(&last) {
            let distance =
                (((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)) + (b[2] - a[2]).powi(2)).sqrt();
            if distance > 1.0 {
                moved += 1;
            }
            worst = worst.max(distance);
        }
        println!(
            "1207#0.31 cape: {joints} joints, {moved} moved, largest travel {worst:.4} over 60 \
             Runs, {per_tick_moves} of 59 Runs changed a joint"
        );
        assert_eq!(moved, joints, "every cape joint follows the walk");
        assert!(per_tick_moves >= 55, "the chain integrates every Run");
        Ok(())
    }

    /// Every character package the disc ships, printed: how many managers the
    /// FSS tree authors and how many this port simulates.
    #[test]
    #[ignore = "walks every entity file lookup band"]
    fn the_roster_reports_every_authored_manager() -> io::Result<()> {
        let Some(path) = game_path() else {
            println!("skipped: LYCORIS_GAME_PATH is not set");
            return Ok(());
        };
        let source = source::open_source(&path, LIMIT)?;
        let mut center = datacenter::DataCenter::load(source.as_ref(), LIMIT as usize)?;
        let mut authored_total = 0usize;
        let mut simulated_total = 0usize;
        let mut refused_packages = 0usize;
        let mut packages = 0usize;
        for id in datacenter::entity_ids() {
            let Some(location) = datacenter::entity_lookup(id) else {
                continue;
            };
            let size = match source.size(location.disk) {
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for region in center
                .regions(id, size)?
                .into_iter()
                .filter(|region| region.kind == 0)
            {
                for entry in region.entries.into_iter().filter(|entry| entry.bytes != 0) {
                    let text = format!("{}#0.{}/1~0", location.disk.0, entry.slot);
                    let address: vfs::Address = text.parse().map_err(io::Error::other)?;
                    let Ok(package) = vfs::Vfs::new(source.as_ref(), LIMIT as usize).read(&address)
                    else {
                        continue;
                    };
                    let Ok(Some(facts)) = inspect(&package) else {
                        continue;
                    };
                    packages += 1;
                    authored_total += facts.authored_managers;
                    simulated_total += facts.simulated_managers;
                    if facts.simulated_managers < facts.authored_managers {
                        refused_packages += 1;
                    }
                    println!(
                        "ROW	{text}	{id}	{}	{}	{:#04x}	{:?}	{:?}	{:?}	{:?}	{:?}",
                        facts.authored_managers,
                        facts.simulated_managers,
                        facts.link_flag_union,
                        facts.link_kinds,
                        facts.collider_types,
                        facts.manager_names,
                        facts.joint_names,
                        facts.disabling,
                    );
                }
            }
        }
        println!(
            "roster census: {packages} packages carry NDNC, {authored_total} authored managers,              {simulated_total} simulated, {refused_packages} packages refuse at least one"
        );
        Ok(())
    }
}
