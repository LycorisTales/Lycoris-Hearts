use lycoris_engine::{
    actors::ActorId,
    animation_driver::{TRACK_NAME_BYTES, TrackPose},
    placement::{Placement, Posture, Vector3},
    session::{
        ActorPosePresentation, PublishedBillboardRotation, PublishedDynamicsMatrix, PublishedTrack,
    },
};
use lycoris_formats::{chain, ssf};
use lycoris_render::{
    pose::{ScenePose, name_hash},
    published::{self, PublishedPoses},
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const NODE_SIZE: usize = 0xa0;

fn put_u16(data: &mut [u8], at: usize, value: u16) -> io::Result<()> {
    data.get_mut(at..at + 2)
        .ok_or_else(|| other("fixture u16 out of range"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn put_u32(data: &mut [u8], at: usize, value: u32) -> io::Result<()> {
    data.get_mut(at..at + 4)
        .ok_or_else(|| other("fixture u32 out of range"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// One `FSS\0` segment, alone in its package: `opcode 2` with the names flag
/// and the node count, then one `0xa0`-byte record per node carrying its
/// authored local channels, its `+0x84` name hash and its `+0x90` name.
fn tree_package(names: &[&str]) -> io::Result<Vec<u8>> {
    let payload = 16 + 4 + 8 + 4 + NODE_SIZE * names.len() + 4;
    let length = (payload + 15) & !15;
    let mut data = vec![0u8; length];
    data.get_mut(..4)
        .ok_or_else(|| other("fixture too small"))?
        .copy_from_slice(b"FSS\0");
    put_u32(
        &mut data,
        4,
        u32::try_from(length - 16).map_err(io::Error::other)?,
    )?;
    // next_delta = 0: this is the whole chain.
    let mut cursor = 16;
    put_u32(&mut data, cursor, 2)?;
    put_u32(&mut data, cursor + 4, 1)?;
    put_u32(
        &mut data,
        cursor + 8,
        u32::try_from(names.len()).map_err(io::Error::other)?,
    )?;
    cursor += 12;
    put_u32(&mut data, cursor, 3)?;
    cursor += 4;
    for (index, name) in names.iter().enumerate() {
        let at = cursor + index * NODE_SIZE;
        put_u16(
            &mut data,
            at,
            u16::try_from(NODE_SIZE).map_err(io::Error::other)?,
        )?;
        put_u16(&mut data, at + 2, 0x90)?;
        put_u32(&mut data, at + 4, u32::MAX)?;
        *data
            .get_mut(at + 0x0f)
            .ok_or_else(|| other("node record too small"))? = 1;
        // Authored quaternion `+0x24` w, position `+0x34`, scale `+0x44`.
        put_u32(&mut data, at + 0x24 + 12, 1.0f32.to_bits())?;
        for axis in 0..3 {
            put_u32(&mut data, at + 0x44 + axis * 4, 1.0f32.to_bits())?;
        }
        put_u32(&mut data, at + 0x1c, 0)?;
        put_u32(&mut data, at + 0x20, 1.0f32.to_bits())?;
        put_u32(&mut data, at + 0x84, name_hash(name.as_bytes()))?;
        for (byte, value) in name.bytes().enumerate().take(15) {
            *data
                .get_mut(at + 0x90 + byte)
                .ok_or_else(|| other("node name out of range"))? = value;
        }
    }
    cursor += NODE_SIZE * names.len();
    put_u32(&mut data, cursor, 1)?;
    Ok(data)
}

fn track(name: &str, pose: TrackPose) -> PublishedTrack {
    let mut bytes = [0u8; TRACK_NAME_BYTES];
    for (slot, value) in bytes.iter_mut().zip(name.bytes()) {
        *slot = value;
    }
    PublishedTrack { name: bytes, pose }
}

fn publication(tracks: Vec<PublishedTrack>) -> ActorPosePresentation {
    ActorPosePresentation {
        actor: ActorId {
            index: 3,
            generation: 1,
        },
        clip: None,
        frame: 12.5,
        blend: 0.0,
        refusals: 2,
        blended_channels: 0,
        unbound_channels: 0,
        cut_channels: 0,
        link_parents: Vec::new(),
        target_rolls: Vec::new(),
        tracks: lycoris_engine::session::PosePage::shared(tracks),
        billboards: Vec::new(),
        object_colours: None,
        dynamics: Vec::new(),
        truncated: 0,
    }
}

/// Bind one publication against a package built from `names`, returning the
/// pose and what the bridge counted.
fn bridge(
    package: &[u8],
    published: &ActorPosePresentation,
) -> io::Result<(ScenePose, published::PublishedPoseStats)> {
    let segments = chain::segments(package, 64)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture package carries no tree"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    ScenePose::from_published(
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(published),
    )
}

#[test]
fn retained_transform_reaches_a_fresh_picture_and_exact_duplicate_node() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::ColourObjectId,
        session::{PosePage, PublishedLocalTransform},
    };
    let package = tree_package(&["Joint", "Joint"])?;
    let mut value = publication(Vec::new());
    let local = PublishedLocalTransform {
        object: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        name: track("Joint", TrackPose::default()).name,
        position: [2., 3., 4.],
        rotation: [0., 0., 0.6, 0.8],
        scale: [1., 2., 1.],
    };
    value.tracks = PosePage::shared_with_local_transforms(Vec::new(), vec![local]);
    let (pose, _) = bridge(&package, &value)?;
    assert_eq!(
        pose.node(0).rotation,
        None,
        "same-named sibling must not inherit the write"
    );
    assert_eq!(pose.node(1).rotation, Some(local.rotation));
    assert_eq!(pose.node(1).position, Some(local.position));
    // A renderer that missed every earlier picture still reconstructs this Run.
    assert_eq!(bridge(&package, &value)?.0.node(1), pose.node(1));
    let mut wrong = local;
    wrong.name[0] = b'X';
    value.tracks = PosePage::shared_with_local_transforms(Vec::new(), vec![wrong]);
    assert!(
        bridge(&package, &value).is_err(),
        "strict model identity remains enforced"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The pose bridge
// ---------------------------------------------------------------------------

#[test]
fn published_billboard_rotation_wins_after_the_sampled_local_rotation() -> io::Result<()> {
    let package = tree_package(&["Root", "Glow"])?;
    let sampled = [0.1, 0.2, 0.3, 0.9];
    let billboard = [0.4, 0.5, 0.6, 0.7];
    let mut published = publication(vec![track(
        "Glow",
        TrackPose {
            rotation: Some(sampled),
            ..TrackPose::default()
        },
    )]);
    published.billboards.push(PublishedBillboardRotation {
        node: 1,
        name: track("Glow", TrackPose::default()).name,
        rotation: billboard,
    });
    let (pose, _) = bridge(&package, &published)?;
    assert_eq!(pose.node(1).rotation, Some(billboard));
    Ok(())
}

#[test]
fn actor_movebox_keeps_authored_trs_without_changing_raw_motion_or_neighbor_pose() -> io::Result<()>
{
    let mut package = tree_package(&["Root", "MoveBox", "Hips"])?;
    let movebox = 32 + NODE_SIZE;
    for (offset, values) in [
        (0x24, &[0.0f32, 0.6, 0.0, 0.8][..]),
        (0x34, &[4.0, 5.0, 6.0][..]),
        (0x44, &[2.0, 3.0, 4.0][..]),
    ] {
        for (axis, value) in values.iter().enumerate() {
            put_u32(&mut package, movebox + offset + axis * 4, value.to_bits())?;
        }
    }
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .first()
        .ok_or_else(|| other("missing fixture tree"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let authored = tree.nodes[1].local_transform()?;
    let raw_motion = TrackPose {
        position: Some([100.0, 200.0, 300.0]),
        rotation: Some([0.0, 1.0, 0.0, 0.0]),
        scale: Some([7.0; 3]),
        position_axis: [Some(900.0), None, None],
        visibility: Some(0.0),
        colour_rate: [0.25; 4],
        colour_rate_written: true,
        ..TrackPose::default()
    };
    let first = publication(vec![
        track("MoveBox", raw_motion),
        track("MoveBox", raw_motion),
        track(
            "Hips",
            TrackPose {
                position: Some([8.0, 9.0, 10.0]),
                ..TrackPose::default()
            },
        ),
    ]);
    let (mut pose, stats) = ScenePose::from_published(
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(&first),
    )?;
    assert_eq!(
        (
            stats.tracks,
            stats.bound,
            stats.unbound,
            stats.overwritten,
            stats.cursor
        ),
        (3, 3, 0, 1, 2)
    );
    assert_eq!(pose.node(1), lycoris_render::pose::NodePose::default());
    assert_eq!(pose.node(1).local_transform(authored), authored);
    assert_eq!(pose.node(2).position, Some([8.0, 9.0, 10.0]));
    assert_eq!(
        first.tracks[0].pose, raw_motion,
        "raw root motion must survive the render bridge"
    );
    assert_eq!(pose.bindings()[0].node, Some(1));
    assert_eq!(pose.bindings()[1].node, Some(1));

    let later_motion = TrackPose {
        position: Some([400.0, 500.0, 600.0]),
        ..raw_motion
    };
    let mut later = publication(vec![
        track(
            "Hips",
            TrackPose {
                scale: Some([0.5; 3]),
                ..TrackPose::default()
            },
        ),
        track("MoveBox", later_motion),
    ]);
    later.frame = 13.5;
    let later_stats = published::write_published(
        &mut pose,
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(&later),
    )?;
    assert_eq!(
        (later_stats.bound, later_stats.unbound, later_stats.cursor),
        (2, 0, 1)
    );
    assert_eq!(pose.frame(), 13.5);
    assert_eq!(pose.node(1).local_transform(authored), authored);
    assert_eq!(
        pose.node(2).position,
        None,
        "reused pose must clear the previous frame"
    );
    assert_eq!(pose.node(2).scale, Some([0.5; 3]));
    assert_eq!(later.tracks[1].pose, later_motion);
    assert_eq!(first.tracks[0].pose, raw_motion);
    Ok(())
}

#[test]
fn dynamics_run_001cdc70_publishes_composed_matrix_without_recomposition() -> io::Result<()> {
    let package = tree_package(&["Root", "Hair01"])?;
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .first()
        .ok_or_else(|| other("missing fixture tree"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let mut published = publication(vec![track(
        "Hair01",
        TrackPose {
            position: Some([100.0, 200.0, 300.0]),
            ..TrackPose::default()
        },
    )]);
    let base = [
        [0.0, 0.0, 1.0, 7.0],
        [0.0, 1.0, 0.0, 8.0],
        [-1.0, 0.0, 0.0, 9.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut world = base;
    world[0][3] = 11.0;
    published.dynamics.push(PublishedDynamicsMatrix {
        node: 1,
        name: track("Hair01", TrackPose::default()).name,
        base,
        world,
    });
    let (pose, _) = ScenePose::from_published(
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(&published),
    )?;
    let identity = lycoris_assets::transform::NodeMatrices {
        base: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        world: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };
    let matrices = lycoris_render::pose::evaluate_tree_posed(
        &tree,
        segment.offset,
        identity,
        lycoris_assets::transform::ScaleFlagMode::Authored,
        4096,
        &pose,
    )?;
    let hair = matrices
        .get(1)
        .and_then(Option::as_ref)
        .ok_or_else(|| other("dynamic node was not evaluated"))?;
    assert_eq!(hair.base, base);
    assert_eq!(hair.world, world);
    assert_ne!(
        hair.world[0][3], 100.0,
        "local animation was not recomposed"
    );
    Ok(())
}

#[test]
fn a_per_axis_rotation_lane_converts_through_max_euler() -> io::Result<()> {
    let package = tree_package(&["Root"])?;
    let published = publication(vec![track(
        "Root",
        TrackPose {
            rotation_axis: [Some(0.5), None, Some(0.25)],
            position: Some([1.0, 1.0, 1.0]),
            position_axis: [Some(2.0), None, None],
            ..TrackPose::default()
        },
    )]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.rotation_axis_lanes, 2);
    assert_eq!(stats.rotation_axis_applied, 1);
    assert_eq!(stats.rotation_axis_unconverted, 0);
    assert_eq!(stats.mixed_position_tracks, 1);
    let expected = lycoris_assets::animation::max_euler_quaternion([0.5, 0.0, 0.25])?;
    assert_eq!(
        pose.node(0).rotation,
        Some(expected),
        "the axis-2 channel converts the whole triple and replaces the quaternion"
    );
    // The mixed track still applies both halves, lane over whole position.
    let composed = pose
        .node(0)
        .local_transform(lycoris_formats::ssf::TransformChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        });
    assert_eq!(composed.position, [2.0, 1.0, 1.0]);
    Ok(())
}

// ---------------------------------------------------------------------------
// The reusable set
// ---------------------------------------------------------------------------

/// The set is the caller's reusable scratch: a second picture of the same
/// shape re-fills the slots the first left behind, and a smaller picture does
/// not release them.
#[test]
fn the_pose_set_reuses_its_slots_across_pictures() -> io::Result<()> {
    let package = tree_package(&["Root", "Bone"])?;
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .first()
        .ok_or_else(|| other("fixture package is empty"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let published = publication(vec![track(
        "Bone",
        TrackPose {
            position: Some([1.0, 2.0, 3.0]),
            ..TrackPose::default()
        },
    )]);

    let mut poses = PublishedPoses::default();
    poses.begin();
    for _ in 0..3 {
        poses.push_published(
            &tree,
            segment.offset,
            &published::PublishedActor::from_pose(&published),
        )?;
    }
    assert_eq!((poses.len(), poses.retained()), (3, 3));

    // A second picture with fewer actors rewinds without releasing a slot.
    poses.begin();
    assert_eq!((poses.len(), poses.retained()), (0, 3));
    let (index, stats) = poses.push_published(
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(&published),
    )?;
    assert_eq!(index, 0);
    assert_eq!(stats.bound, 1);
    assert_eq!((poses.len(), poses.retained()), (1, 3));
    assert!(
        poses.get(1).is_none(),
        "a rewound slot is not this picture's"
    );
    assert_eq!(
        poses.get(0).map(|pose| pose.node(1).position),
        Some(Some([1.0, 2.0, 3.0])),
        "the reused slot holds this picture's pose, not the previous one's"
    );

    // An actor the animation stage sampled nothing for is the stored pose, and
    // it too reuses a slot.
    let stored = poses.push_stored()?;
    assert_eq!(stored, 1);
    assert_eq!(poses.retained(), 3);
    assert!(poses.get(stored).is_some_and(ScenePose::is_stored));
    Ok(())
}

// ---------------------------------------------------------------------------
// The placement composition
// ---------------------------------------------------------------------------

#[test]
fn the_composed_matrix_agrees_with_the_movement_step() -> io::Result<()> {
    for yaw in [0.0f32, 0.5, 1.5707964, 2.5, std::f32::consts::PI, -1.0, 6.0] {
        let placement = Placement {
            position: Vector3::new(10.0, 20.0, 30.0),
            posture: Posture::from_yaw(yaw),
        };
        let root = published::placement_matrix(placement)?;
        let forward: [f32; 3] = std::array::from_fn(|row| {
            let r = root.world[row];
            ((r[0] * 0.0 + r[1] * 0.0) + r[2] * 4.0) + r[3]
        });
        let step = lycoris_engine::movement::rotate_local_step([0.0, 0.0, 4.0], 0.0, yaw);
        for (axis, (composed, (origin, moved))) in forward
            .iter()
            .zip([10.0f32, 20.0, 30.0].iter().zip(step.iter()))
            .enumerate()
        {
            let expected = origin + moved;
            assert!(
                (composed - expected).abs() < 1e-4,
                "yaw {yaw} axis {axis}: composed {composed}, movement {expected}"
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The UV shift, the face's morph weights and the head-look chain
// ---------------------------------------------------------------------------

/// [`tree_package`] with an explicit parent for each node, so a chain can be
/// walked. `parents[i]` is `None` for a root.
fn tree_package_with_parents(names: &[&str], parents: &[Option<usize>]) -> io::Result<Vec<u8>> {
    let mut data = tree_package(names)?;
    let base = 16 + 12 + 4;
    for (index, parent) in parents.iter().enumerate() {
        let at = base + index * NODE_SIZE + 4;
        let value = match parent {
            Some(parent) => u32::try_from(*parent).map_err(io::Error::other)?,
            None => u32::MAX,
        };
        put_u32(&mut data, at, value)?;
    }
    Ok(data)
}

fn tree_of(package: &[u8]) -> io::Result<(Vec<chain::Segment<'_>>, usize)> {
    let segments = chain::segments(package, 64)?;
    let offset = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture package carries no tree"))?
        .offset;
    Ok((segments, offset))
}

#[test]
fn the_face_weights_bind_to_the_morph_object_node() -> io::Result<()> {
    let package = tree_package(&["Bip01", "MorphObject"])?;
    let published = publication(vec![track("Bip01", TrackPose::default())]);
    let face = lycoris_engine::face::FacePresentation {
        actor: published.actor,
        face_number: 0,
        pending_face: 0xff,
        flags: 1,
        blink_channel: 5,
        speak_mask: 6,
        blink_timer: 0.0,
        speak_timer: 0.0,
        weights: vec![
            lycoris_engine::face::MorphWeight {
                channel: 5,
                morph_id: 4,
                weight: 100.0,
            },
            lycoris_engine::face::MorphWeight {
                channel: 2,
                morph_id: 1,
                weight: 37.5,
            },
        ],
        texture_frames: Vec::new(),
    };
    let (segments, offset) = tree_of(&package)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let (pose, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: None,
            eye_uv: None,
            face: Some(&face),
        },
    )?;
    assert_eq!(stats.morph_weights, 2);
    // Node 1 is `MorphObject`; node 0 is not addressed at all.
    assert_eq!(pose.morph_weight(1, 4), Some(100.0));
    assert_eq!(pose.morph_weight(1, 1), Some(37.5));
    assert_eq!(pose.morph_weight(0, 4), None);
    Ok(())
}

fn look_publication(
    flags: u8,
    joints: u8,
    weights: [f32; lycoris_engine::head_look::MAX_JOINTS],
) -> lycoris_engine::session::HeadLookPresentation {
    lycoris_engine::session::HeadLookPresentation {
        flags,
        raw: [0.0; 2],
        target: [0.0; 2],
        current: [-0.02, 0.05],
        counters: [15.0; 2],
        duration: 0.0,
        gaze: [0.0; 2],
        joints: 0,
        chain: Some(lycoris_engine::session::LookChain {
            joints,
            weights,
            axis_z: false,
        }),
        copied_chain: None,
    }
}

#[test]
fn the_head_look_chain_turns_looks_parents_and_skips_a_zero_weight() -> io::Result<()> {
    // Neck1 -> Neck -> Head -> LOOK, so LOOK's chain nearest-first is
    // Head, Neck, Neck1.
    let package = tree_package_with_parents(
        &["Bip01 Neck1", "Bip01 Neck", "Bip01 Head", "LOOK", "Other"],
        &[None, Some(0), Some(1), Some(2), None],
    )?;
    let published = publication(vec![track("Bip01 Head", TrackPose::default())]);
    let mut weights = [0.0f32; lycoris_engine::head_look::MAX_JOINTS];
    weights[0] = 0.6;
    weights[1] = 0.0;
    weights[2] = 0.3;
    let head_look = look_publication(
        lycoris_engine::head_look::flags::IK_ENABLED | lycoris_engine::head_look::flags::EASE,
        3,
        weights,
    );
    let (segments, offset) = tree_of(&package)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let (pose, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: Some(&head_look),
            eye_uv: None,
            face: None,
        },
    )?;
    // Two joints turned: `Bip01 Head` (weight 0.6) and `Bip01 Neck1`
    // (weight 0.3). `Bip01 Neck`'s zero weight is skipped and still walked
    // through, so the third joint is the grandparent and not the parent.
    assert_eq!(stats.head_look_joints, 2);
    assert_eq!(stats.head_look_without_look_node, 0);
    assert!(pose.node(2).rotation.is_some(), "Bip01 Head turned");
    assert!(pose.node(1).rotation.is_none(), "zero weight turns nothing");
    assert!(pose.node(0).rotation.is_some(), "Bip01 Neck1 turned");
    assert!(pose.node(3).rotation.is_none(), "LOOK itself never turns");
    // D007: the solve writes the virtual `+0x34` quaternion and nothing else.
    assert_eq!(pose.node(2).position, None);
    assert_eq!(pose.node(2).position_axis, [None; 3]);
    Ok(())
}

/// A clone consumes the master's solved quaternions by LOOK-parent ordinal.
/// Its own option flags/current cannot trigger a second solve.
#[test]
fn a_clone_renders_the_copied_master_chain_without_solving_again() -> io::Result<()> {
    let package = tree_package_with_parents(
        &["Root", "Neck", "Head", "LOOK", "Other"],
        &[None, Some(0), Some(1), Some(2), None],
    )?;
    let (segments, offset) = tree_of(&package)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let published = publication(vec![track("Head", TrackPose::default())]);
    let mut look = look_publication(0, 3, [0.0; lycoris_engine::head_look::MAX_JOINTS]);
    look.current = [0.9, -0.8]; // stale clone option must be irrelevant.
    let mut copied = lycoris_engine::session::CopiedLookChain {
        len: 3,
        rotations: [[0.0, 0.0, 0.0, 1.0]; lycoris_engine::head_look::MAX_JOINTS],
    };
    copied.rotations[0] = [0.1, 0.2, 0.3, 0.9];
    copied.rotations[1] = [0.2, 0.3, 0.4, 0.8];
    copied.rotations[2] = [0.3, 0.4, 0.5, 0.7];
    look.copied_chain = Some(copied);
    let (pose, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: Some(&look),
            eye_uv: None,
            face: None,
        },
    )?;
    assert_eq!(stats.head_look_joints, 3);
    assert_eq!(pose.node(2).rotation, Some(copied.rotations[0]));
    assert_eq!(pose.node(1).rotation, Some(copied.rotations[1]));
    assert_eq!(pose.node(0).rotation, Some(copied.rotations[2]));
    assert_eq!(pose.node(3).rotation, None);
    assert_eq!(pose.node(4).rotation, None);
    Ok(())
}

#[test]
fn persistent_object_colours_do_not_rebind_duplicate_names_or_other_trees() -> io::Result<()> {
    use lycoris_engine::{animation_colour::ColourObjectId, session::PublishedObjectColour};
    let package = tree_package(&["Mesh", "Mesh"])?;
    let mut published = publication(vec![track(
        "Mesh",
        TrackPose {
            colour_rate: [0.9; 4],
            colour_rate_written: true,
            ..TrackPose::default()
        },
    )]);
    let colour = PublishedObjectColour {
        object: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        name: track("Mesh", TrackPose::default()).name,
        value: [0.2, 0.3, 0.4, 0.5],
        value_written: true,
        persistence_flags_59d: None,
    };
    published.object_colours = Some(vec![
        colour,
        PublishedObjectColour {
            object: ColourObjectId {
                tree_offset: 4096,
                node: 0,
            },
            value: [0.7; 4],
            ..colour
        },
    ]);
    let (pose, _) = bridge(&package, &published)?;
    assert!(
        !pose.node(0).colour_rate_written,
        "sampled name must not write a different object"
    );
    assert_eq!(pose.node(1).colour_rate, colour.value);
    assert!(pose.node(1).colour_rate_written);
    // No current clip or sample is needed to carry the retained object value.
    published.tracks = lycoris_engine::session::PosePage::shared(Vec::new());
    let (gap, _) = bridge(&package, &published)?;
    assert_eq!(gap.node(1).colour_rate, colour.value);
    let before = lycoris_render::map_pose::pose_digest_parts(&gap);
    published.object_colours.as_mut().unwrap()[0].value[3] = 0.25;
    let (changed, _) = bridge(&package, &published)?;
    let after = lycoris_render::map_pose::pose_digest_parts(&changed);
    assert_eq!(before.geometry, after.geometry);
    assert_ne!(
        before.colour, after.colour,
        "colour-only output must invalidate cached paint content"
    );
    published.object_colours = Some(Vec::new());
    let (reset, _) = bridge(&package, &published)?;
    assert!(!reset.node(1).colour_rate_written);
    Ok(())
}
