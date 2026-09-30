use super::{DynamicsRig, search_name_cached};
use crate::dynamics::tables::{JointSpec, ManagerSpec};
use crate::{
    animation_driver::{ActorPose, TRACK_NAME_BYTES},
    dynamics::{self, NodeChannels, Rig, Skeleton},
};
use std::io;

fn name(value: &[u8]) -> [u8; TRACK_NAME_BYTES] {
    let mut out = [0; TRACK_NAME_BYTES];
    for (slot, byte) in out.iter_mut().zip(value) {
        *slot = *byte;
    }
    out
}

#[test]
fn duplicate_track_names_advance_through_duplicate_nodes_and_wrap() {
    let nodes = [
        name(b"root"),
        name(b"Box25"),
        name(b"other"),
        name(b"Box25"),
    ];
    let query = name(b"Box25");
    assert_eq!(search_name_cached(&nodes, &query, 0), Some(1));
    assert_eq!(search_name_cached(&nodes, &query, 2), Some(3));
    assert_eq!(search_name_cached(&nodes, &query, 3), Some(3));
    assert_eq!(search_name_cached(&nodes, &name(b"root"), 3), Some(0));
    assert_eq!(search_name_cached(&nodes, &name(b"missing"), 2), None);
}

#[test]
fn sampled_manager_blend_reaches_the_bound_manager_before_run() -> io::Result<()> {
    let skeleton = Skeleton::new(
        &[NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        }],
        &[None],
        dynamics::IDENTITY,
    )?;
    let manager = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.0; 3],
        joints: vec![JointSpec {
            node: 0,
            constraint: None,
            mass: 1.0,
            radius: 1.0,
            motion_rate: 1.0,
            drag: 0.0,
            rest_rate: 0.0,
            fixed: true,
            flags: 0,
            link_count: 0,
        }],
        links: Vec::new(),
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let mut bound = DynamicsRig::new(
        Rig::new(vec![manager], skeleton, None)?,
        vec![name(b"SpConDyn01")],
    );
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"SpConDyn01");
    if let Some(row) = pose.row_mut(0) {
        row.dynamics_blend = Some(0.375);
    }
    bound.bind(&pose, None);
    bound.apply_blend_controls(&pose);
    assert_eq!(bound.rig.manager_blend(0), Some(0.375));
    Ok(())
}

/// SAF323's generic object binding resolves by name, then only collision
/// objects participate in the rig. A live zero replaces authored friction,
/// and the object word survives a later frame with no write and a clone.
#[test]
fn bound_limited_plane_friction_updates_and_survives_clone() -> io::Result<()> {
    use crate::dynamics::tables::{ColliderKind, ColliderSpec};
    let node = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: dynamics::IDENTITY,
        runtime_root: false,
    };
    let skeleton = Skeleton::new(&[node, node], &[None, Some(0)], dynamics::IDENTITY)?;
    let limited = ColliderSpec {
        node: 1,
        kind: ColliderKind::LimitedPlane {
            limit_x: 4.0,
            limit_z: 3.0,
        },
        friction: 0.75,
    };
    let manager = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.0; 3],
        joints: vec![JointSpec {
            node: 0,
            constraint: Some(1),
            mass: 1.0,
            radius: 1.0,
            motion_rate: 1.0,
            drag: 0.0,
            rest_rate: 0.0,
            fixed: true,
            flags: 0,
            link_count: 0,
        }],
        links: Vec::new(),
        collisions: vec![limited],
        constraints: vec![limited],
        ik_after_collision: false,
        root: None,
    };
    let mut bound = DynamicsRig::new(
        Rig::new(vec![manager], skeleton, None)?,
        vec![name(b"SpConDyn01"), name(b"SpCdcLimPln01")],
    );
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"SpCdcLimPln01");
    pose.row_mut(0).unwrap().collision_friction = Some(0.0);
    bound.bind(&pose, None);
    bound.apply_friction_controls(&pose);
    let spec = &bound.rig.specs()[0];
    assert_eq!(spec.collisions[0].friction, 0.0);
    assert_eq!(spec.constraints[0].friction, 0.0);
    pose.row_mut(0).unwrap().collision_friction = None;
    bound.apply_friction_controls(&pose);
    assert_eq!(bound.rig.specs()[0].collisions[0].friction, 0.0);
    let cloned = bound.fresh_clone_at_root(dynamics::IDENTITY)?;
    assert_eq!(cloned.rig.specs()[0].constraints[0].friction, 0.0);
    assert!(cloned.rig.friction_written());
    let mut world = super::World::new(
        lycoris_core::GameBuild::Usa,
        super::PlaybackPolicy::default(),
    );
    let id = match world.actors.create(1210, 0, None, 0)? {
        crate::actors::CreateOutcome::Created(id) => id,
        outcome => {
            return Err(io::Error::other(format!(
                "unexpected actor outcome: {outcome:?}"
            )));
        }
    };
    world.actors.get_mut(id).unwrap().dynamics = Some(Box::new(cloned));
    let digest = world.seeded_digest("snapshot".into());
    let mut restored = world.clone();
    assert_eq!(restored.seeded_digest("snapshot".into()), digest);
    assert_eq!(
        restored
            .actors
            .get(id)
            .unwrap()
            .dynamics
            .as_ref()
            .unwrap()
            .rig
            .specs()[0]
            .collisions[0]
            .friction,
        0.0,
    );
    restored
        .actors
        .get_mut(id)
        .unwrap()
        .dynamics
        .as_mut()
        .unwrap()
        .rig
        .set_collider_friction(1, 0.25);
    assert_ne!(restored.seeded_digest("snapshot".into()), digest);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .dynamics
            .as_ref()
            .unwrap()
            .rig
            .specs()[0]
            .collisions[0]
            .friction,
        0.0,
    );
    Ok(())
}

#[test]
fn a_fresh_clone_rig_rebases_the_copied_hierarchy_without_advancing() -> io::Result<()> {
    let source_root = dynamics::root_matrix([0.0; 3], [100.0, 0.0, 0.0]);
    let skeleton = Skeleton::new(
        &[NodeChannels {
            position: [2.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        }],
        &[None],
        source_root,
    )?;
    let manager = ManagerSpec {
        node: 0,
        blend: 1.0,
        force: [0.0; 3],
        joints: vec![JointSpec {
            node: 0,
            constraint: None,
            mass: 1.0,
            radius: 1.0,
            motion_rate: 1.0,
            drag: 0.0,
            rest_rate: 0.0,
            fixed: true,
            flags: 0,
            link_count: 0,
        }],
        links: Vec::new(),
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let mut source = DynamicsRig::new(
        Rig::new(vec![manager], skeleton, None)?,
        vec![name(b"hair")],
    );
    let _ = source.rig.advance(dynamics::Tick {
        tick: 480,
        root: source_root,
        ..dynamics::Tick::default()
    });
    let cloned = source.fresh_clone_at_root(dynamics::IDENTITY)?;
    assert_eq!(source.rig.last_tick(), Some(480));
    assert_eq!(cloned.rig.last_tick(), None, "construction is not a Run");
    assert_eq!(source.rig.outputs()[0].world[0][3], 102.0);
    assert_eq!(
        cloned.rig.outputs()[0].world[0][3],
        2.0,
        "the copied live local is retained under the clone's root"
    );
    Ok(())
}

#[test]
fn movebox_controllers_are_not_applied_again_to_the_dynamics_hierarchy() -> io::Result<()> {
    let nodes = [
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: dynamics::IDENTITY,
            runtime_root: true,
        },
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        },
    ];
    let skeleton = Skeleton::new(
        &nodes,
        &[None, Some(0)],
        dynamics::root_matrix([0.0; 3], [0.0, 0.0, 70.0]),
    )?;
    let manager = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.0; 3],
        joints: vec![JointSpec {
            node: 1,
            constraint: None,
            mass: 1.0,
            radius: 1.0,
            motion_rate: 1.0,
            drag: 0.0,
            rest_rate: 0.0,
            fixed: true,
            flags: 0,
            link_count: 0,
        }],
        links: Vec::new(),
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let mut bound = DynamicsRig::new(
        Rig::new(vec![manager], skeleton, None)?,
        vec![name(b"Root"), name(b"MoveBox")],
    );
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"MoveBox");
    bound.bind(&pose, None);
    let locked = bound.locked_root_for_track(Some(0));
    assert_eq!(locked, Some(1));

    let placed = dynamics::root_matrix([0.0; 3], [0.0, 0.0, 70.0]);
    let skeleton = bound.rig.skeleton_mut();
    skeleton.begin_input(placed);
    if !crate::animation_driver::is_motion_proxy_track(0, Some(0), Some(0)) {
        skeleton.input_position(1, [0.0, 0.0, 70.0], locked);
        skeleton.input_rotation(1, [0.0, 1.0, 0.0, 0.0]);
    }
    skeleton.commit_input();
    let world = skeleton.world(1);
    assert_eq!(
        [world[0][3], world[1][3], world[2][3]],
        [0.0, 0.0, 70.0],
        "the character placement contains the travel exactly once"
    );
    assert_eq!(
        [world[0][0], world[0][2], world[2][0], world[2][2]],
        [1.0, 0.0, 0.0, 1.0],
        "the character placement contains the turn exactly once"
    );
    assert!(crate::animation_driver::is_motion_proxy_track(
        4,
        Some(3),
        Some(4)
    ));
    Ok(())
}
