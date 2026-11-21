#![allow(clippy::approx_constant)]
use lycoris_engine::dynamics::{
    self, NodeChannels, Rig, Skeleton, Tick,
    tables::{
        ColliderKind, ColliderSpec, JointSpec, LinkSpec, ManagerSpec, joint_flags, link_flags,
    },
};
use std::io;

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

/// A root at the origin and one child ten units out.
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

#[test]
fn recomposing_after_a_direct_rotation_uses_the_unchanged_input() -> io::Result<()> {
    let mut skeleton = two_bone_skeleton()?;
    let input = [0., 0.707_106_77, 0., 0.707_106_77];
    let pose = |skeleton: &mut Skeleton| {
        skeleton.begin_input(dynamics::IDENTITY);
        skeleton.input_rotation(0, input);
        skeleton.commit_input();
        skeleton.world(1)
    };
    let posed = pose(&mut skeleton);
    skeleton.set_rotation(0, [0., 0., 0., 1.]);
    assert_ne!(skeleton.world(1), posed);
    assert_eq!(pose(&mut skeleton), posed);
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

/// One string link between a fixed root and a free tip, no colliders and no
/// constraints.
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

    /// The whole chain in order: drag 0.5, velocity `(6, 0, 0)`, one 60 Hz
    /// tick, gravity and drag flags only.
    #[test]
    fn external_force_is_gravity_then_force_then_drag_then_velocity() -> io::Result<()> {
        let dt = 1.0f32 / 60.0;
        let flags = joint_flags::GRAVITY | joint_flags::DRAG;
        let moved = dynamics::external_force([0.; 3], [6., 0., 0.], [0.; 3], 0.5, dt, flags);
        close3(moved, [0.05, 980.0 / 3600.0, 0.0], 1e-6, "external force");

        // The external force on VU0: ACC = 0 + 0, `vmsubax` ACC - 6 * (0.5 *
        // dt), `vmaddx` ACC + 6 * dt.
        use lycoris_engine::vu0;
        let drag = vu0::mul(0.5, dt);
        let expected_x = vu0::madd(vu0::msub(vu0::add(0.0, 0.0), 6.0, drag), 6.0, dt);
        assert_eq!(moved[0], expected_x);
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
        // The gravity vector's y is +980, so the engine's gravity pulls towards +Y; the live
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
        // The string force stepped on the VU0 model: VSQRT 400 =
        // 20, VDIV 1 / 20 = 0x3D4CCCCC (truncated), unit x = 20 * that =
        // 0x3F7FFFFF; share = div.s 10 / (1 + 0) = 10; target x = 20 * 1 -
        // unit * 10, where the product chops to 0x411FFFFF and 20 - it is
        // exactly 0x41200001.
        assert_eq!(moved.1[0].to_bits(), 0x4120_0001);
        assert_eq!(moved.1[1..], [0.0, 0.0]);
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

    /// Presenting the same tick returns the same overrides and never steps.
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

    /// A joint's links run together, joints in table order, wherever the
    /// table interleaves them: a branch joint finishes turning before the
    /// chain under its first branch is solved.
    #[test]
    fn links_run_by_source_joint_whatever_their_table_order() -> io::Result<()> {
        let nodes = [
            node_at([0., 0., 0.]),
            node_at([10., 0., 0.]),
            node_at([10., 0., 0.]),
            node_at([0., 0., 10.]),
            node_at([10., 0., 0.]),
        ];
        let parents = [None, Some(0), Some(1), Some(1), Some(2)];
        let run = |links: Vec<LinkSpec>| -> io::Result<Vec<[f32; 3]>> {
            let mut skeleton = Skeleton::new(&nodes, &parents, dynamics::IDENTITY)?;
            skeleton.begin_input(dynamics::IDENTITY);
            skeleton.commit_input();
            let mut joints = vec![
                joint(0, true, 1),
                joint(1, false, 2),
                joint(2, false, 1),
                joint(3, false, 0),
                joint(4, false, 0),
            ];
            for spec in &mut joints[1..] {
                spec.flags = joint_flags::GRAVITY | joint_flags::DRAG;
                spec.drag = 0.1;
            }
            joints[1].flags |= joint_flags::RESET_TO_REST | joint_flags::REST_BLEND;
            joints[1].rest_rate = 5.0;
            let spec = ManagerSpec {
                node: 0,
                blend: 0.0,
                force: [0.; 3],
                joints,
                links,
                collisions: Vec::new(),
                constraints: Vec::new(),
                ik_after_collision: false,
                root: None,
            };
            let mut rig = Rig::new(vec![spec], skeleton, Some(0))?;
            for tick in 1..=30_u64 {
                rig.advance(Tick {
                    tick,
                    ..Tick::default()
                });
            }
            (0..5).map(|joint| joint_position(&rig, 0, joint)).collect()
        };
        let interleaved = run(vec![
            string_link(0, 1),
            string_link(1, 2),
            string_link(2, 4),
            string_link(1, 3),
        ])?;
        let grouped = run(vec![
            string_link(0, 1),
            string_link(1, 2),
            string_link(1, 3),
            string_link(2, 4),
        ])?;
        let tip = interleaved[4];
        assert!(tip[1] > 0.0, "the chain fell: {tip:?}");
        assert_eq!(interleaved, grouped);
        Ok(())
    }

    /// A landscape-flagged joint that falls through the ground is lifted to
    /// rest one radius above it, and the contact friction halves its velocity;
    /// ground below the joint, or none, leaves the fall alone.
    #[test]
    fn a_landscape_joint_rests_on_the_ground_it_falls_through() -> io::Result<()> {
        use lycoris_engine::particles::random::ParticleRandom;
        let fall = dynamics::GRAVITY * ((1.0f32 / 60.0) * (1.0 / 60.0));
        let run = |ground: Option<f32>| -> io::Result<([f32; 3], [f32; 3], Vec<[f32; 3]>)> {
            let mut skeleton = Skeleton::new(&[node_at([0.; 3])], &[None], dynamics::IDENTITY)?;
            skeleton.begin_input(dynamics::IDENTITY);
            skeleton.commit_input();
            let mut free = joint(0, false, 0);
            free.flags = joint_flags::GRAVITY | joint_flags::LANDSCAPE;
            let spec = ManagerSpec {
                node: 0,
                blend: 0.0,
                force: [0.; 3],
                joints: vec![free],
                links: Vec::new(),
                collisions: Vec::new(),
                constraints: Vec::new(),
                ik_after_collision: false,
                root: None,
            };
            let mut rig = Rig::new(vec![spec], skeleton, None)?;
            let mut random = ParticleRandom::new(13, 0);
            let mut probes = Vec::new();
            rig.advance_with_force_emitters(
                Tick {
                    tick: 1,
                    ..Tick::default()
                },
                &[],
                &mut random,
                &mut |point| {
                    dynamics::background_landscape(point, |probe| {
                        probes.push(probe);
                        ground
                    })
                },
            );
            let position = joint_position(&rig, 0, 0)?;
            let velocity = joint_velocity(&rig, 0, 0)?;
            Ok((position, velocity, probes))
        };
        let (position, velocity, probes) = run(Some(0.0))?;
        // The lowest point (radius 2) is probed 50 units higher.
        assert_eq!(probes.len(), 1);
        close3(probes[0], [0.0, fall + 2.0 - 50.0, 0.0], 1e-4, "probe");
        close3(position, [0.0, -2.0, 0.0], 1e-6, "resting on the ground");
        // (position - previous) / dt, halved by the 0.5 contact friction.
        close(velocity[1], -60.0, 1e-3, "damped velocity");
        for ground in [Some(10.0), None] {
            let (position, _, _) = run(ground)?;
            close3(position, [0.0, fall, 0.0], 1e-5, "free fall");
        }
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
        // And the velocity carries the friction scale exactly: `div.s` 1 / dt,
        // then on VU0: ACC = position * 1/dt (`vmulax`), ACC - previous * 1/dt
        // (`vmsubx`), times `sub.s` 1 - `min.s`(1.9, friction) (`vmulx`).
        use lycoris_engine::{camera_runtime::r5900, vu0};
        let dt = 1.0f32 / 60.0;
        let inverse = r5900::div(1.0, dt);
        // 1 - 0.25 is exact.
        let scale = 1.0f32 - 0.25f32.min(dynamics::FRICTION_LIMIT);
        let previous = [10.0f32, 0., 0.];
        let mut want = [0.0f32; 3];
        for lane in 0..3 {
            want[lane] = vu0::mul(
                vu0::msub(vu0::mul(position[lane], inverse), previous[lane], inverse),
                scale,
            );
        }
        assert_eq!(joint_velocity(&rig, 0, 1)?, want);
        Ok(())
    }

    /// A local-space sphere test: the centre enters the source node's frame
    /// and each lane is multiplied by `(rl + rc) / divisor`, where the divisor
    /// is `sx*rl + rc`, `sy*rl` and `sz*rl + delta.z` (the register lanes an
    /// earlier load left behind).
    #[test]
    fn a_local_space_link_scales_the_sphere_centre_per_lane() -> io::Result<()> {
        let channels = [
            node_at([0., 0., 0.]),
            node_at([10., 0., 0.]),
            node_at([5., 0.5, 0.]),
        ];
        let skeleton = Skeleton::new(&channels, &[None, Some(0), Some(0)], dynamics::IDENTITY)?;
        let mut link = string_link(0, 1);
        link.radius = 1.0;
        link.scale = [1.0; 3];
        link.flags = link_flags::COLLISION | link_flags::LOCAL_SPACE;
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
        rig.advance(Tick {
            tick: 1,
            ..Tick::default()
        });
        // y lane: 0.5 * 3 / 1 = 1.5 from the link, inside the reach of 3, so
        // the tip is pushed away from the sphere (downward) and both joints
        // take half the friction.
        close(
            rig.joint_friction(0, 1)
                .ok_or_else(|| invalid("no joint"))?,
            0.25,
            0.0,
            "target friction",
        );
        let position = joint_position(&rig, 0, 1)?;
        assert!(position[1] < 0.0, "pushed off the sphere: {position:?}");
        Ok(())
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
    /// the ordering dynamics creation uses.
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

mod runtime_root {
    use super::*;

    fn translation(value: [f32; 3]) -> dynamics::Matrix {
        let mut matrix = dynamics::IDENTITY;
        for (row, value) in matrix.iter_mut().take(3).zip(value) {
            row[3] = value;
        }
        matrix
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
}

#[test]
fn move_all_joints_carries_every_joint_point() -> io::Result<()> {
    let mut rig = Rig::new(
        vec![two_bone_manager([true, false])],
        two_bone_skeleton()?,
        Some(0),
    )?;
    let before = [joint_position(&rig, 0, 0)?, joint_position(&rig, 0, 1)?];
    rig.move_all_joints([10.0, -5.0, 2.0]);
    for (joint, start) in before.into_iter().enumerate() {
        close3(
            joint_position(&rig, 0, joint)?,
            [start[0] + 10.0, start[1] - 5.0, start[2] + 2.0],
            0.0,
            "moved joint",
        );
    }
    Ok(())
}

#[test]
fn segment_squared_distance_follows_csegment_regions() {
    use lycoris_engine::dynamics::segment_squared_distance;
    // Region 0: crossing segments, det 16, s = t = 8 / 16, distance
    // c + (s * -2 + t * -2) = 1.
    assert_eq!(
        segment_squared_distance([0.0; 3], [2.0, 0.0, 0.0], [1.0, -1.0, 1.0], [0.0, 2.0, 0.0]),
        (1.0, 0.5, 0.5)
    );
    // Parallel (det 0 < 0x3727C5AC), a01 <= 0 and -b0 >= a00:
    // s = 1, t = 0, c + (a00 + 2 b0) = 10 + (1 - 6).
    assert_eq!(
        segment_squared_distance([0.0; 3], [1.0, 0.0, 0.0], [3.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        (5.0, 1.0, 0.0)
    );
}

#[test]
fn standard_ik_turn_follows_the_vu0_sequence() {
    use lycoris_engine::vu0;
    // The IK turn: unit (1,0,0) and (0,1,0), dot 0, cross
    // d x c = (0, 0, -1), s = 2 + 0 * 2, VSQRT, VDIV 1 / w, w * 0.5.
    let turn = dynamics::ik_turn([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).expect("turns");
    let w = vu0::mul(1.0, vu0::sqrt(2.0));
    let q = vu0::div(1.0, w);
    assert_eq!(turn[..2], [0.0, 0.0]);
    assert_eq!(turn[2].to_bits(), vu0::mul(-1.0, q).to_bits());
    assert_eq!(turn[3].to_bits(), vu0::mul(w, 0.5).to_bits());
    // dot not below 0x3F7FFFFE: no turn. A zero vector is not refused.
    assert!(dynamics::ik_turn([1.0, 0.0, 0.0], [3.0, 0.0, 0.0]).is_none());
    assert!(dynamics::ik_turn([0.0; 3], [0.0, 1.0, 0.0]).is_some());
}

#[test]
fn internal_force_keeps_a_zero_length_link_and_uses_vu0_lanes() {
    use lycoris_engine::vu0;
    // The string force: VDIV 1 / 0 is +Fmax, the zero delta keeps
    // both ends in place instead of skipping the link.
    let p = [1.0, 2.0, 3.0];
    assert_eq!(
        dynamics::internal_force((p, p), (false, false), (1.0, 1.0), 5.0, None),
        Some((p, p))
    );
    // Free ends, masses (1, 3), rest 2, distance 4: share = (4 - 2) / 4,
    // unit = 4 * VDIV 1 / 4, source + unit * 3 share, target - unit * share.
    let moved = dynamics::internal_force(
        ([0.0; 3], [0.0, 4.0, 0.0]),
        (false, false),
        (1.0, 3.0),
        2.0,
        None,
    )
    .expect("moves");
    let unit = vu0::mul(4.0, vu0::div(1.0, 4.0));
    assert_eq!(moved.0[1], vu0::madd(0.0, unit, 1.5));
    assert_eq!(moved.1[1], vu0::msub(4.0, unit, 0.5));
}

#[test]
fn fast_slerp_blends_on_vu0_with_the_micro_sines() {
    use lycoris_engine::vu0;
    // Identical unit quaternions take the 0.01 arm (acos(1) is below it):
    // ACC = b t, + a (1 - t), then the micro normalise.
    let a = [0.0, 0.0, 0.0, 1.0];
    let out = dynamics::fast_slerp(a, a, 0.25);
    let w = vu0::madd(vu0::mul(1.0, 0.25), 1.0, 0.75);
    assert_eq!(out, vu0::micro_normalize4([0.0, 0.0, 0.0, w]));
    // A quarter turn about z takes the sine arm.
    let b = [
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let half = dynamics::fast_slerp(a, b, 0.5);
    assert!((half[2] - 0.3826834).abs() < 1e-4, "{half:?}");
}
