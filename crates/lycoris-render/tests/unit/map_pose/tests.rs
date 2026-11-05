use super::*;

fn one_node_pose() -> crate::pose::ScenePose {
    let mut pose = crate::pose::ScenePose::stored();
    assert!(pose.restart(0, 1, 0.0).is_ok(), "one-node pose");
    pose
}

/// The two halves split the lanes; neither is a substitute for the other.
/// A moved colour-rate lane moves the colour half and a moved position
/// moves the geometry half, and `pose_digest` moves with either.
#[test]
fn the_two_digest_halves_separate_the_colour_lanes_from_the_geometry() {
    let pose = one_node_pose();
    let base = pose_digest_parts(&pose);
    let whole = pose_digest(&pose);

    let mut coloured = one_node_pose();
    if let Some(node) = coloured.node_mut(0) {
        node.rgba_colour = Some([0.5, 0.25, 0.125]);
    }
    let moved = pose_digest_parts(&coloured);
    assert_eq!(
        moved.geometry, base.geometry,
        "a colour lane is not geometry"
    );
    assert_ne!(
        moved.colour, base.colour,
        "a colour lane moves the colour half"
    );
    assert_ne!(pose_digest(&coloured), whole);

    let mut placed = one_node_pose();
    if let Some(node) = placed.node_mut(0) {
        node.position = Some([1.0, 2.0, 3.0]);
    }
    let moved = pose_digest_parts(&placed);
    assert_ne!(
        moved.geometry, base.geometry,
        "a position moves the geometry half"
    );
    assert_eq!(moved.colour, base.colour, "a position is not colour");
    assert_ne!(pose_digest(&placed), whole);
}

#[test]
fn dynamic_parent_link_changes_geometry_identity_and_restart_clears_it() {
    let mut pose = one_node_pose();
    let baseline = pose_digest(&pose);
    let base_parts = pose_digest_parts(&pose);
    pose.node_mut(0).unwrap().link_parent = Some(0);
    assert_ne!(pose_digest(&pose), baseline);
    assert_ne!(pose_digest_parts(&pose).geometry, base_parts.geometry);
    assert_eq!(pose_digest_parts(&pose).colour, base_parts.colour);
    pose.restart(0, 1, 1.0).unwrap();
    assert_eq!(pose_digest(&pose), baseline);
}
#[test]
fn setting_maps_two_tables_put_every_track_in_exactly_one_state() {
    assert_eq!(MapTrackClock::for_name("WLD_TL01"), MapTrackClock::DayFrame);
    assert_eq!(
        MapTrackClock::for_name("WLD_hari01"),
        MapTrackClock::DayFrame
    );
    // The other seven prefixes halt and never register.
    for name in [
        "EVA_DOOR02",
        "RailCam01",
        "AnimCam01Target",
        "BttlCam03",
        "FocusDepth",
        "LFlareStr",
        "LGlareStr",
    ] {
        assert_eq!(
            MapTrackClock::for_name(name),
            MapTrackClock::Halted,
            "{name}"
        );
    }

    for name in HALTED_NAMES {
        assert_eq!(
            MapTrackClock::for_name(name),
            MapTrackClock::Halted,
            "{name}"
        );
    }
    // Everything else is the map's own counter.
    for name in [
        "P_fire01",
        "spot_stove01",
        "Omni_c01",
        "kasann02",
        "shadow01h",
    ] {
        assert_eq!(
            MapTrackClock::for_name(name),
            MapTrackClock::MapAnimation,
            "{name}"
        );
    }
}

#[test]
fn map_billboard_nodes_turn_to_the_camera_from_the_authored_rotation() -> io::Result<()> {
    use lycoris_engine::{dynamics, node_billboard};
    let authored = dynamics::root_quaternion([0.1, 0.2, 0.3]);
    let billboards = MapBillboards {
        tree_offset: 16,
        node_count: 3,
        nodes: vec![(2, 0x34, authored)],
        compensated: Vec::new(),
    };
    let camera = dynamics::quaternion_rows(dynamics::root_quaternion([0.2, 0.7, 0.0]), [1.0; 3]);
    let mut pose = ScenePose::stored();
    billboards.apply(&mut pose, &camera)?;
    let turned =
        node_billboard::billboard_rotation(authored, node_billboard::camera_euler(&camera), 0x34);
    assert_eq!(pose.node(2).rotation, Some(turned));
    assert_ne!(Some(authored), Some(turned));
    assert!(!pose.applies_to(32));
    Ok(())
}

#[test]
fn a_billboard_s_turned_parent_is_compensated_to_the_world_axes() -> io::Result<()> {
    use lycoris_engine::dynamics;
    let turn = dynamics::root_quaternion([0.0, 0.6, 0.0]);
    let billboards = MapBillboards {
        tree_offset: 16,
        node_count: 3,
        nodes: vec![(2, 0x70, [0.0, 0.0, 0.0, 1.0])],
        compensated: vec![(1, vec![(0, turn)])],
    };
    let camera = dynamics::quaternion_rows(dynamics::root_quaternion([0.2, 0.7, 0.0]), [1.0; 3]);
    let mut pose = ScenePose::stored();
    billboards.apply(&mut pose, &camera)?;
    let parent = pose.node(1).rotation.expect("the parent is compensated");
    let (above, own) = (
        dynamics::quaternion_rows(turn, [0.0; 3]),
        dynamics::quaternion_rows(parent, [0.0; 3]),
    );
    for row in 0..3 {
        for column in 0..3 {
            let world: f32 = (0..3).map(|k| above[row][k] * own[k][column]).sum();
            let identity = if row == column { 1.0 } else { 0.0 };
            assert!((world - identity).abs() < 1e-5, "{row},{column}: {world}");
        }
    }
    Ok(())
}
