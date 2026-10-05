use lycoris_engine::{
    actors::ActorId,
    animation_driver::{TRACK_NAME_BYTES, TrackMorphWrite, TrackPose},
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
fn billboard_only_publication_builds_a_pose_without_a_running_clip() -> io::Result<()> {
    let package = tree_package(&["Root", "Glow"])?;
    let rotation = [0.4, 0.5, 0.6, 0.7];
    let mut published = publication(Vec::new());
    assert!(published.clip.is_none());
    published.billboards.push(PublishedBillboardRotation {
        node: 1,
        name: track("Glow", TrackPose::default()).name,
        rotation,
    });
    let (pose, _) = bridge(&package, &published)?;
    assert_eq!(pose.node_count(), 2);
    assert_eq!(pose.node(1).rotation, Some(rotation));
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
fn actor_movebox_retarget_uses_exact_name_and_preserves_missing_bindings() -> io::Result<()> {
    let package = tree_package(&["Root", "movebox", "MoveBoxExtra"])?;
    let value = TrackPose {
        position: Some([2.0, 3.0, 4.0]),
        ..TrackPose::default()
    };
    let published = publication(vec![
        track("MoveBox", value),
        track("movebox", value),
        track("MoveBoxExtra", value),
    ]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(
        (stats.tracks, stats.bound, stats.unbound, stats.cursor),
        (3, 2, 1, 2)
    );
    assert_eq!(pose.bindings()[0].node, None);
    assert_eq!(pose.unbound_tracks(), 1);
    assert_eq!(pose.node(1).position, value.position);
    assert_eq!(pose.node(2).position, value.position);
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

/// Every lane the session publishes reaches the node its track's name binds,
/// and the lanes it does not publish leave the node's authored value alone.
#[test]
fn a_published_track_writes_the_node_its_name_binds() -> io::Result<()> {
    let package = tree_package(&["Root", "Hips", "Head"])?;
    let published = publication(vec![
        track(
            "Head",
            TrackPose {
                position: Some([1.0, 2.0, 3.0]),
                rotation: Some([0.0, 0.5, 0.0, 0.8660254]),
                scale: Some([2.0, 2.0, 2.0]),
                visibility: Some(0.25),
                colour_rate: [0.5, 0.6, 0.7, 0.8],
                colour_rate_written: true,
                ..TrackPose::default()
            },
        ),
        track(
            "Hips",
            TrackPose {
                position_axis: [None, Some(9.0), None],
                ..TrackPose::default()
            },
        ),
    ]);
    let (pose, stats) = bridge(&package, &published)?;

    assert_eq!(pose.frame(), 12.5, "the published frame is carried through");
    assert_eq!(
        pose.refusals(),
        2,
        "the session's own refusals are carried, not recounted"
    );
    assert_eq!((stats.tracks, stats.bound, stats.unbound), (2, 2, 0));

    let head = pose.node(2);
    assert_eq!(head.position, Some([1.0, 2.0, 3.0]));
    assert_eq!(head.rotation, Some([0.0, 0.5, 0.0, 0.8660254]));
    assert_eq!(head.scale, Some([2.0, 2.0, 2.0]));
    assert_eq!(head.visibility, Some(0.25));
    assert!(head.colour_rate_written);
    assert_eq!(head.colour_rate, [0.5, 0.6, 0.7, 0.8]);

    assert_eq!(head.rgba_colour, None);
    assert_eq!(head.rgba_alpha, None);
    assert_eq!(head.texture_shift, [None; 4]);

    // The per-axis lane is kept in its own slot (defect D007) and only patches
    // the lane it names.
    let hips = pose.node(1);
    assert_eq!(hips.position, None);
    assert_eq!(hips.position_axis, [None, Some(9.0), None]);
    let composed = hips.local_transform(lycoris_formats::ssf::TransformChannels {
        position: [4.0, 5.0, 6.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    });
    assert_eq!(composed.position, [4.0, 9.0, 6.0]);

    // A node no track named keeps the identity.
    assert_eq!(pose.node(0), lycoris_render::pose::NodePose::default());
    Ok(())
}

#[test]
fn a_track_that_names_no_node_is_dropped_and_counted() -> io::Result<()> {
    let package = tree_package(&["Root", "Hips"])?;
    let published = publication(vec![
        track(
            "Absent",
            TrackPose {
                position: Some([7.0, 7.0, 7.0]),
                ..TrackPose::default()
            },
        ),
        track(
            "Root",
            TrackPose {
                scale: Some([3.0, 3.0, 3.0]),
                ..TrackPose::default()
            },
        ),
    ]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!((stats.tracks, stats.bound, stats.unbound), (2, 1, 1));
    assert_eq!(pose.unbound_tracks(), 1);
    assert_eq!(pose.node(0).scale, Some([3.0, 3.0, 3.0]));
    assert_eq!(
        pose.node(1),
        lycoris_render::pose::NodePose::default(),
        "an unbound track is never redirected to another node"
    );
    Ok(())
}

#[test]
fn the_cursor_reaches_a_later_node_of_a_repeated_name() -> io::Result<()> {
    let package = tree_package(&["Box25", "other", "Box25"])?;
    let published = publication(vec![
        track("other", TrackPose::default()),
        track(
            "Box25",
            TrackPose {
                visibility: Some(0.0),
                ..TrackPose::default()
            },
        ),
    ]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.cursor, 2);
    assert_eq!(pose.cursor(), 2);
    assert_eq!(pose.node(0).visibility, None);
    assert_eq!(pose.node(2).visibility, Some(0.0));
    Ok(())
}

/// Two tracks of one name bind the same node — the cursor stores the matched
/// index, not the next one — and the later track wins the lane.
#[test]
fn two_tracks_of_one_name_bind_the_same_node_and_the_later_one_wins() -> io::Result<()> {
    let package = tree_package(&["Root", "Bone"])?;
    let published = publication(vec![
        track(
            "Bone",
            TrackPose {
                position: Some([1.0, 0.0, 0.0]),
                visibility: Some(1.0),
                ..TrackPose::default()
            },
        ),
        track(
            "Bone",
            TrackPose {
                position: Some([0.0, 0.0, 5.0]),
                ..TrackPose::default()
            },
        ),
    ]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.overwritten, 1, "the repeat is counted, not hidden");
    assert_eq!(pose.node(1).position, Some([0.0, 0.0, 5.0]));
    assert_eq!(
        pose.node(1).visibility,
        Some(1.0),
        "a lane the later track does not drive keeps the earlier track's write"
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

#[test]
fn per_axis_rotation_without_an_axis_two_lane_keeps_the_authored_quaternion() -> io::Result<()> {
    let package = tree_package(&["Root"])?;
    let published = publication(vec![track(
        "Root",
        TrackPose {
            rotation_axis: [Some(0.5), Some(0.25), None],
            ..TrackPose::default()
        },
    )]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.rotation_axis_lanes, 2);
    assert_eq!(stats.rotation_axis_applied, 0);
    assert_eq!(stats.rotation_axis_unconverted, 1);
    assert_eq!(pose.node(0).rotation, None);
    Ok(())
}

/// A track that binds no node is named, not merely counted: the roster is what
/// says *which* part of a skeleton a picture drew at its rest pose.
#[test]
fn an_unbound_track_is_named_in_the_stats() -> io::Result<()> {
    let package = tree_package(&["Root", "Bip01"])?;
    let published = publication(vec![
        track("Bip01", TrackPose::default()),
        track("Weapon70", TrackPose::default()),
    ]);
    let (_pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.unbound, 1);
    assert_eq!(stats.unbound_named, 1);
    let name = stats.unbound_names.first().copied().unwrap_or_default();
    let end = name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len());
    assert_eq!(name.get(..end), Some(&b"Weapon70"[..]));
    Ok(())
}

/// A pose bridged against one tree is not silently applied to another.
#[test]
fn a_bridged_pose_is_scoped_to_the_tree_it_bound_against() -> io::Result<()> {
    let package = tree_package(&["Root"])?;
    let published = publication(vec![track("Root", TrackPose::default())]);
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .first()
        .ok_or_else(|| other("fixture package is empty"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let (pose, _) = ScenePose::from_published(
        &tree,
        segment.offset,
        &published::PublishedActor::from_pose(&published),
    )?;
    assert!(pose.applies_to(segment.offset));
    assert!(!pose.applies_to(segment.offset + 0x100));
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

#[allow(clippy::excessive_precision)]
const MAP312_OBJECT_MATRIX: [[f32; 4]; 4] = [
    [-0.99549400806427, 0.0, -0.0948256328701973, 205.24469],
    [0.0, 1.0, 0.0, 2070.0],
    [0.0948256328701973, 0.0, -0.99549400806427, -2860.0054],
    [0.0, 0.0, 0.0, 1.0],
];
#[allow(clippy::excessive_precision)]
const MAP312_QUATERNION: [f32; 4] = [0.0, -0.9988728761672974, 0.0, -0.04746631905436516];

#[test]
fn the_placement_reproduces_the_map312_object_matrix() -> io::Result<()> {
    let yaw = MAP312_OBJECT_MATRIX[0][2].atan2(MAP312_OBJECT_MATRIX[0][0]);
    let quaternion = published::posture_quaternion(Posture::from_yaw(yaw))?;
    // The tolerance is 1e-4 because the yaw itself is recovered from rows the
    // savestate stores as `f32` and is turned back into a half-angle by the
    // engine's own `precious_sincos`; the check is that the composition is the
    // same rotation, not that two float paths agree bit for bit.
    for (lane, (recorded, composed)) in MAP312_QUATERNION.iter().zip(quaternion.iter()).enumerate()
    {
        let (recorded, composed) = (*recorded, *composed);
        assert!(
            (composed - recorded).abs() < 1e-4 || (composed + recorded).abs() < 1e-4,
            "quaternion lane {lane}: composed {composed}, recorded {recorded}"
        );
    }
    let placement = Placement {
        position: Vector3::new(
            MAP312_OBJECT_MATRIX[0][3],
            MAP312_OBJECT_MATRIX[1][3],
            MAP312_OBJECT_MATRIX[2][3],
        ),
        posture: Posture::from_yaw(yaw),
    };
    let root = published::placement_matrix(placement)?;
    for (row, (recorded_row, composed_row)) in MAP312_OBJECT_MATRIX
        .iter()
        .zip(root.world.iter())
        .enumerate()
    {
        for (column, (recorded, composed)) in
            recorded_row.iter().zip(composed_row.iter()).enumerate()
        {
            assert!(
                (composed - recorded).abs() < 1e-4,
                "row {row} column {column}: composed {composed}, recorded {recorded}"
            );
        }
    }

    assert_eq!(root.base[3], [0.0, 0.0, 0.0, 1.0]);
    for row in 0..3 {
        assert_eq!(root.base[row], root.world[row]);
    }
    Ok(())
}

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

#[test]
fn a_pitch_or_roll_posture_is_named_rather_than_hidden() -> io::Result<()> {
    assert!(published::posture_is_yaw_only(Posture::from_yaw(1.0)));
    let tilted = Posture {
        pitch: 0.2,
        yaw: 1.0,
        roll: 0.0,
    };
    assert!(!published::posture_is_yaw_only(tilted));
    // It still composes: reporting is not refusing.
    let root = published::placement_matrix(Placement {
        position: Vector3::new(-243.0, -48.0, 3.0),
        posture: Posture {
            pitch: -0.034906585,
            yaw: -2.565634,
            roll: 1.4660766,
        },
    })?;
    assert!(root.world.iter().flatten().all(|value| value.is_finite()));
    let console = [
        [-0.106568284, -0.83208525, -0.54431367, -243.0],
        [-0.9939161, 0.1044647, 0.03489947, -48.0],
        [0.027822286, 0.5447213, -0.8381556, 3.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for (actual, expected) in root.world.iter().flatten().zip(console.iter().flatten()) {
        assert!((actual - expected).abs() < 1e-5, "{actual} vs {expected}");
    }
    Ok(())
}

/// A placement that cannot compose is refused rather than drawn at the origin.
#[test]
fn a_nonfinite_placement_is_refused() {
    let placement = Placement {
        position: Vector3::new(f32::NAN, 0.0, 0.0),
        posture: Posture::default(),
    };
    assert!(published::placement_matrix(placement).is_err());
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
fn bound_eye_uv_reaches_exact_duplicate_named_node_without_a_track() -> io::Result<()> {
    use lycoris_engine::{animation_colour::ColourObjectId, head_look::eye::EyeUvOutput};
    let package = tree_package(&["Root", "MorphObject", "MorphObject"])?;
    let (segments, offset) = tree_of(&package)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let published = publication(Vec::new());
    let eye_uv = EyeUvOutput {
        object: ColourObjectId {
            tree_offset: offset,
            node: 1,
        },
        pair: [0.375, -0.125],
    };
    let (pose, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: None,
            eye_uv: Some(&eye_uv),
            face: None,
        },
    )?;
    assert_eq!(stats.eye_uv_nodes, 1);
    assert_eq!(pose.node(1).texture_shift[..2], [Some(0.375), Some(-0.125)]);
    assert_eq!(pose.node(2).texture_shift, [None; 4]);
    let mut stored = ScenePose::stored();
    assert!(published::apply_eye_uv(
        &mut stored,
        &tree,
        offset,
        &eye_uv
    )?);
    assert_eq!(
        stored.node(1).texture_shift[..2],
        [Some(0.375), Some(-0.125)]
    );
    let elsewhere = EyeUvOutput {
        object: ColourObjectId {
            tree_offset: offset + 16,
            node: 1,
        },
        pair: [0.5, 0.5],
    };
    assert!(!published::apply_eye_uv(
        &mut stored,
        &tree,
        offset,
        &elsewhere
    )?);
    assert_eq!(
        stored.node(1).texture_shift[..2],
        [Some(0.375), Some(-0.125)]
    );
    Ok(())
}

#[test]
fn the_published_uv_shift_lanes_reach_the_node() -> io::Result<()> {
    let package = tree_package(&["MorphObject", "Bip01 Head"])?;
    let driven = TrackPose {
        uv_shift: [Some(0.046875), Some(-0.0234375), None, Some(0.5)],
        ..TrackPose::default()
    };
    let published = publication(vec![
        track("MorphObject", driven),
        track("Bip01 Head", TrackPose::default()),
    ]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.uv_shift_lanes, 3);
    assert_eq!(stats.uv_shift_tracks, 1);
    assert_eq!(
        pose.node(0).texture_shift,
        [Some(0.046875), Some(-0.0234375), None, Some(0.5)]
    );
    assert_eq!(pose.node(1).texture_shift, [None; 4]);

    let lanes = pose.node(0).texture_shift;
    let shift = lycoris_render::uv_shift::UvShift::new([
        lanes[0].unwrap_or_default(),
        lanes[1].unwrap_or_default(),
        lanes[2].unwrap_or_default(),
        lanes[3].unwrap_or_default(),
    ]);
    assert_eq!(
        shift.pair(lycoris_render::uv_shift::ShiftPair::First),
        [0.046875, -0.0234375]
    );
    Ok(())
}

#[test]
fn a_published_animation_morph_write_reaches_its_bound_node() -> io::Result<()> {
    let package = tree_package(&["flag", "other"])?;
    let rows = vec![
        track("flag", TrackPose::default()),
        track("other", TrackPose::default()),
    ];
    let mut published = publication(Vec::new());
    published.tracks = lycoris_engine::session::PosePage::shared_with_morphs(
        rows,
        vec![TrackMorphWrite {
            track: 0,
            channel: 3,
            target_id: 7,
            weight: 42.5,
        }],
    );
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.morph_weights, 1);
    assert_eq!(pose.morph_weight(0, 7), Some(42.5));
    assert_eq!(pose.morph_weight(1, 7), None);
    let write = pose
        .morph_writes()
        .first()
        .ok_or_else(|| io::Error::other("published morph write missing"))?;
    assert_eq!((write.track, write.channel, write.node), (0, 3, 0));
    Ok(())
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

#[test]
fn two_morph_object_nodes_route_to_the_first() -> io::Result<()> {
    let package = tree_package(&["Bip01", "MorphObject", "MorphObject"])?;
    let published = publication(vec![track("Bip01", TrackPose::default())]);
    let face = lycoris_engine::face::FacePresentation {
        actor: published.actor,
        face_number: 3,
        pending_face: 0xff,
        flags: 1,
        blink_channel: 5,
        speak_mask: 6,
        blink_timer: 0.0,
        speak_timer: 0.0,
        weights: vec![lycoris_engine::face::MorphWeight {
            channel: 9,
            morph_id: 8,
            weight: 100.0,
        }],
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
    assert_eq!(stats.morph_weights, 1);
    // `500/13`'s own row for Jack: expression 3 is channel 9, morph id 8.
    assert_eq!(pose.morph_weight(1, 8), Some(100.0));
    assert_eq!(pose.morph_weight(2, 8), None);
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
fn a_cleared_ik_bit_or_a_missing_look_node_turns_nothing() -> io::Result<()> {
    let mut weights = [0.0f32; lycoris_engine::head_look::MAX_JOINTS];
    weights[0] = 1.0;
    let published = publication(vec![track("Bip01 Head", TrackPose::default())]);
    let package = tree_package_with_parents(&["Bip01 Head", "LOOK"], &[None, Some(0)])?;
    let (segments, offset) = tree_of(&package)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;

    let idle = look_publication(lycoris_engine::head_look::flags::EASE, 1, weights);
    let (_, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: Some(&idle),
            eye_uv: None,
            face: None,
        },
    )?;
    assert_eq!(stats.head_look_joints, 0, "the IK bit is clear");

    let armed = look_publication(
        lycoris_engine::head_look::flags::IK_ENABLED | lycoris_engine::head_look::flags::EASE,
        1,
        weights,
    );
    let (_, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: Some(&armed),
            eye_uv: None,
            face: None,
        },
    )?;
    assert_eq!(stats.head_look_joints, 1);

    let no_look = tree_package(&["Bip01 Head"])?;
    let (segments, offset) = tree_of(&no_look)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == offset)
        .ok_or_else(|| other("fixture tree vanished"))?;
    let tree = ssf::parse(segment, 4096, 4096)?;
    let (_, stats) = ScenePose::from_published(
        &tree,
        offset,
        &published::PublishedActor {
            pose: &published,
            head_look: Some(&armed),
            eye_uv: None,
            face: None,
        },
    )?;
    assert_eq!(stats.head_look_joints, 0);
    assert_eq!(stats.head_look_without_look_node, 1);
    Ok(())
}

#[test]
fn the_published_rgba_quad_reaches_the_node_the_modifier_tints() -> io::Result<()> {
    let package = tree_package(&["Root", "lelf02_body"])?;
    let wing = TrackPose {
        rgba: [Some(0.215_97), Some(1.473_3), Some(0.326_14), Some(0.7)],
        ..TrackPose::default()
    };
    let published = publication(vec![track("lelf02_body", wing)]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.rgba_lanes, 4);
    assert_eq!(stats.rgba_tracks, 1);
    let node = pose.node(1);
    // The authored quad is replaced lane by lane, exactly as each handler's own
    // single store leaves it.
    let scaled = node.rgba_scale([1.0; 4]);
    assert!((scaled[0] - 0.215_97).abs() < 1e-6, "wing r {}", scaled[0]);
    assert!((scaled[1] - 1.473_3).abs() < 1e-6, "wing g {}", scaled[1]);
    assert!((scaled[2] - 0.326_14).abs() < 1e-6, "wing b {}", scaled[2]);
    assert!((scaled[3] - 0.7).abs() < 1e-6, "wing a {}", scaled[3]);

    // A lane the row does not carry keeps the modifier's authored value: ids
    // 68/69/70 re-insert the target's own `+0x4C` (`swc1 f0, 0x67c(sp)` and its
    // two twins), so an RGB-only clip never touches the alpha.
    let rgb_only = TrackPose {
        rgba: [Some(0.112_24), Some(0.471_88), Some(1.606_36), None],
        ..TrackPose::default()
    };
    let (rgb_pose, rgb_stats) =
        bridge(&package, &publication(vec![track("lelf02_body", rgb_only)]))?;
    assert_eq!(rgb_stats.rgba_lanes, 3);
    let kept = rgb_pose.node(1).rgba_scale([9.0, 9.0, 9.0, 0.25]);
    assert!((kept[2] - 1.606_36).abs() < 1e-6);
    assert!(
        (kept[3] - 0.25).abs() < 1e-6,
        "the authored alpha survives an RGB-only write"
    );

    let (plain, plain_stats) = bridge(
        &package,
        &publication(vec![track("lelf02_body", TrackPose::default())]),
    )?;
    assert_eq!(plain_stats.rgba_lanes, 0);
    assert_eq!(plain_stats.rgba_tracks, 0);
    assert_eq!(
        plain.node(1).rgba_scale([0.5, 0.25, 0.125, 1.0]),
        [0.5, 0.25, 0.125, 1.0]
    );
    Ok(())
}

/// The published path must retain the kind-5 modifier lanes that the direct
/// source-pose path already applies. These are the exact DEBUG state values on
/// 660/3's disk-2410 `Wave01` at effect frame 126.
#[test]
fn the_published_uv_modifier_pair_reaches_the_wave_node() -> io::Result<()> {
    let package = tree_package(&["Root", "Wave01"])?;
    let wave = TrackPose {
        uv_modifier: [Some(0.857_142_8), Some(0.0)],
        ..TrackPose::default()
    };
    let published = publication(vec![track("Wave01", wave)]);
    let (pose, stats) = bridge(&package, &published)?;
    assert_eq!(stats.uv_modifier_lanes, 2);
    assert_eq!(stats.uv_modifier_tracks, 1);
    assert_eq!(pose.node(1).uv_modifier, [Some(0.857_142_8), Some(0.0)]);

    let plain = publication(vec![track("Wave01", TrackPose::default())]);
    let (pose, stats) = bridge(&package, &plain)?;
    assert_eq!(stats.uv_modifier_lanes, 0);
    assert_eq!(stats.uv_modifier_tracks, 0);
    assert_eq!(pose.node(1).uv_modifier, [None; 2]);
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

#[test]
fn persistent_object_colours_reject_wrong_node_identity() -> io::Result<()> {
    use lycoris_engine::{animation_colour::ColourObjectId, session::PublishedObjectColour};
    let package = tree_package(&["Mesh"])?;
    let mut published = publication(Vec::new());
    published.object_colours = Some(vec![PublishedObjectColour {
        object: ColourObjectId {
            tree_offset: 0,
            node: 0,
        },
        name: track("Wrong", TrackPose::default()).name,
        value: [0.5; 4],
        value_written: true,
        persistence_flags_59d: None,
    }]);
    assert!(
        bridge(&package, &published)
            .unwrap_err()
            .to_string()
            .contains("identity mismatch")
    );
    published.object_colours.as_mut().unwrap()[0].object.node = 1;
    assert!(
        bridge(&package, &published)
            .unwrap_err()
            .to_string()
            .contains("outside tree")
    );
    Ok(())
}

#[test]
fn persistence_publication_does_not_write_colour_and_changes_only_paint_cache() -> io::Result<()> {
    use lycoris_engine::{animation_colour::ColourObjectId, session::PublishedObjectColour};
    let package = tree_package(&["Mesh"])?;
    let mut published = publication(Vec::new());
    let (before, _) = bridge(&package, &published)?;
    published.object_colours = Some(vec![PublishedObjectColour {
        object: ColourObjectId {
            tree_offset: 0,
            node: 0,
        },
        name: track("Mesh", TrackPose::default()).name,
        value: [0.5; 4],
        value_written: false,
        persistence_flags_59d: Some(1),
    }]);
    let (after, _) = bridge(&package, &published)?;
    assert!(!after.node(0).colour_rate_written);
    assert_eq!(after.node(0).colour_rate, [1.0; 4]);
    assert_eq!(after.node(0).persistence_flags_59d, Some(1));
    let before = lycoris_render::map_pose::pose_digest_parts(&before);
    let after = lycoris_render::map_pose::pose_digest_parts(&after);
    assert_eq!(before.geometry, after.geometry);
    assert_ne!(before.colour, after.colour);
    Ok(())
}

/// The actual Jack model from the USA source contains the LOOK ancestry the
/// clone copy consumes. This is a direct clone publication fixture: 500/13
/// has active head look but no authored portrait creation in the bounded scan.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_jack_model_consumes_replaced_and_restored_clone_chain() -> io::Result<()> {
    use lycoris_core::DiskIndex;
    use lycoris_session_assets::SourceAssets;
    use std::path::Path;
    let source = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&source))?;
    let package = assets
        .selected_model_chain_for_probe(DiskIndex(1207), Some(43))?
        .ok_or_else(|| other("Jack's USA model package absent"))?;
    let segments = chain::segments(package, 65_536)?;
    let (segment, tree) = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .filter_map(|segment| {
            ssf::parse(segment, 65_536, 65_536).ok().and_then(|tree| {
                tree.nodes
                    .iter()
                    .any(|node| node.name.is_some_and(|name| name.starts_with(b"LOOK")))
                    .then_some((segment, tree))
            })
        })
        .next()
        .ok_or_else(|| other("Jack's USA model has no LOOK tree"))?;
    let look = tree
        .nodes
        .iter()
        .position(|node| node.name.is_some_and(|name| name.starts_with(b"LOOK")))
        .ok_or_else(|| other("LOOK node disappeared"))?;
    let hierarchy = tree.hierarchy()?;
    let mut ancestors = Vec::new();
    let mut parent = hierarchy.parents.get(look).copied().flatten();
    while ancestors.len() < 3 {
        let index = parent.ok_or_else(|| other("Jack LOOK chain shorter than RCAD's 3 joints"))?;
        ancestors.push(index);
        parent = hierarchy.parents.get(index).copied().flatten();
    }
    let published = publication(Vec::new());
    let mut look_state = look_publication(0, 3, [0.0; lycoris_engine::head_look::MAX_JOINTS]);
    let mut copied = lycoris_engine::session::CopiedLookChain {
        len: 3,
        rotations: [[0.0, 0.0, 0.0, 1.0]; lycoris_engine::head_look::MAX_JOINTS],
    };
    let first = [
        [0.0, 0.1, 0.0, 0.994_987_4],
        [0.0, 0.2, 0.0, 0.979_795_9],
        [0.0, 0.3, 0.0, 0.953_939_2],
    ];
    let replacement = [
        [0.1, 0.0, 0.0, 0.994_987_4],
        [0.2, 0.0, 0.0, 0.979_795_9],
        [0.3, 0.0, 0.0, 0.953_939_2],
    ];
    for rotations in [first, replacement, first] {
        copied.rotations[..3].copy_from_slice(&rotations);
        look_state.copied_chain = Some(copied);
        let (pose, stats) = ScenePose::from_published(
            &tree,
            segment.offset,
            &published::PublishedActor {
                pose: &published,
                head_look: Some(&look_state),
                eye_uv: None,
                face: None,
            },
        )?;
        assert_eq!(stats.head_look_joints, 3);
        for (index, rotation) in ancestors.iter().zip(rotations) {
            assert_eq!(pose.node(*index).rotation, Some(rotation));
        }
    }
    Ok(())
}

#[test]
fn retained_rgba_reaches_a_fresh_picture_with_no_sampled_channel() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::ColourObjectId,
        session::{PosePage, PublishedRgbaModifier},
    };
    let mut package = tree_package(&["Logo", "Logo", "RGBA"])?;
    let modifier_at = 32 + 2 * NODE_SIZE;
    package[modifier_at + 0x0f] = lycoris_formats::physique::NODE_RGBA;
    put_u32(&mut package, modifier_at + 4, 1)?;
    let mut value = publication(Vec::new());
    let row = PublishedRgbaModifier {
        mesh: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        modifier: ColourObjectId {
            tree_offset: 0,
            node: 2,
        },
        value: [0.25, 0.5, 0.75, 1.0],
    };
    value.tracks = PosePage::shared_with_rgba_modifiers(Vec::new(), vec![row]);
    let (pose, _) = bridge(&package, &value)?;
    assert_eq!(pose.node(1).rgba_scale([1.0, 1.0, 1.0, 0.0]), row.value);
    assert_eq!(
        pose.node(0).rgba_scale([1.0, 1.0, 1.0, 0.0]),
        [1.0, 1.0, 1.0, 0.0]
    );
    assert_eq!(pose.node(1).effective_colour_rate(), [1.0; 4]);
    let first_parts = lycoris_render::map_pose::pose_digest_parts(&pose);
    let mut faded = row;
    faded.value[3] = 0.5;
    value.tracks = PosePage::shared_with_rgba_modifiers(Vec::new(), vec![faded]);
    let (faded_pose, _) = bridge(&package, &value)?;
    let faded_parts = lycoris_render::map_pose::pose_digest_parts(&faded_pose);
    assert_eq!(first_parts.geometry, faded_parts.geometry);
    assert_ne!(first_parts.colour, faded_parts.colour);
    assert_eq!(pose.node(1).visibility, faded_pose.node(1).visibility);
    assert_eq!(
        pose.node(1).extends_transparent(),
        faded_pose.node(1).extends_transparent()
    );
    let mut wrong = row;
    wrong.mesh.node = 0;
    value.tracks = PosePage::shared_with_rgba_modifiers(Vec::new(), vec![wrong]);
    assert!(bridge(&package, &value).is_err());
    Ok(())
}

#[test]
fn retained_visibility_reaches_fresh_picture_by_exact_identity_without_enabling_gate()
-> io::Result<()> {
    use lycoris_engine::{
        animation_colour::ColourObjectId,
        session::{PosePage, PublishedObjectVisibility},
    };
    let mut package = tree_package(&["Joint", "Joint"])?;
    // The second object's authored gate and hidden value mirror the aura.
    put_u32(&mut package, 32 + NODE_SIZE + 0x1c, 8)?;
    put_u32(&mut package, 32 + NODE_SIZE + 0x20, 0.0f32.to_bits())?;
    let mut value = publication(Vec::new());
    let row = PublishedObjectVisibility {
        object: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        name: track("Joint", TrackPose::default()).name,
        value: 1.0,
    };
    let foreign = PublishedObjectVisibility {
        object: ColourObjectId {
            tree_offset: 64,
            node: 0,
        },
        value: 0.0,
        ..row
    };
    value.tracks = PosePage::shared_with_object_visibilities(Vec::new(), vec![foreign, row]);
    let (pose, _) = bridge(&package, &value)?;
    assert_eq!(
        pose.node(0).visibility,
        None,
        "same name in another tree must not alias"
    );
    assert_eq!(pose.node(1).visibility, Some(1.0));
    assert!(
        !pose.node(1).visibility_gate_enabled,
        "retained values do not force a native gate"
    );
    assert_eq!(bridge(&package, &value)?.0.node(1), pose.node(1));
    let visible_digest = *value.tracks.digest();
    value.tracks = PosePage::shared_with_object_visibilities(
        Vec::new(),
        vec![PublishedObjectVisibility { value: 0.0, ..row }],
    );
    let (hidden, _) = bridge(&package, &value)?;
    assert_eq!(hidden.node(1).visibility, Some(0.0));
    assert_ne!(value.tracks.digest(), &visible_digest);
    assert_ne!(hidden.paint_identity(), pose.paint_identity());
    let mut wrong = row;
    wrong.name[0] = b'X';
    value.tracks = PosePage::shared_with_object_visibilities(Vec::new(), vec![wrong]);
    assert!(
        bridge(&package, &value).is_err(),
        "strict model identity stays enforced"
    );
    value.tracks = PosePage::shared_with_object_visibilities(
        Vec::new(),
        vec![PublishedObjectVisibility {
            object: ColourObjectId {
                tree_offset: 0,
                node: 0,
            },
            value: 0.0,
            ..row
        }],
    );
    let (ungated, _) = bridge(&package, &value)?;
    assert_eq!(ungated.node(0).visibility, Some(0.0));
    assert!(
        !ungated.node(0).visibility_gate_enabled,
        "un-gated authored objects remain un-gated"
    );
    Ok(())
}
