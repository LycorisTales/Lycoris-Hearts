use super::DynamicsRig;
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

/// Each owned manager reads its owner's bits: `& 0x59` hides it, an owner
/// whose bits cannot be read leaves it running, and an unowned manager reads
/// nothing.
#[test]
fn hidden_manager_mask_reads_each_owners_flags_and_treats_errors_as_shown() {
    let owners = [Some(3), None, Some(5), Some(7), Some(9)];
    let mut read = Vec::new();
    let mask = super::stages::hidden_manager_mask(&owners, |node| {
        read.push(node);
        match node {
            3 => Ok(0x10),
            5 => Err(io::Error::other("unprepared layout")),
            7 => Ok(0x20),
            _ => Ok(0x41),
        }
    });
    assert_eq!(mask, 0b1_0001);
    assert_eq!(read, [3, 5, 7, 9]);
}
