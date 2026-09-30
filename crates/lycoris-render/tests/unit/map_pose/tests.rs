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
fn the_geometry_half_moves_with_the_paint_identity() {
    let mut pose = one_node_pose();
    if let Some(node) = pose.node_mut(0) {
        node.colour_rate = [1.0; 4];
        node.colour_rate_written = true;
    }
    let opaque = (pose_digest_parts(&pose).geometry, pose.paint_identity());

    if let Some(node) = pose.node_mut(0) {
        node.colour_rate = [1.0, 1.0, 1.0, 0.5];
    }
    let faded = (pose_digest_parts(&pose).geometry, pose.paint_identity());
    assert_ne!(faded.1, opaque.1, "crossing alpha < 1 rebuilds the plan");
    assert_ne!(
        faded.0, opaque.0,
        "so it must also move the geometry half, or a colour-lane rewrite would keep the              plan the previous picture was planned under"
    );

    let mut pose = one_node_pose();
    if let Some(node) = pose.node_mut(0) {
        node.visibility = Some(0.8);
    }
    let visible = (pose_digest_parts(&pose).geometry, pose.paint_identity());
    if let Some(node) = pose.node_mut(0) {
        node.visibility = Some(0.2);
    }
    let hidden = (pose_digest_parts(&pose).geometry, pose.paint_identity());
    assert_ne!(hidden.1, visible.1);
    assert_ne!(hidden.0, visible.0);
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
fn partial_scale_changes_geometry_identity_and_restart_clears_it() {
    let mut pose = one_node_pose();
    let baseline = pose_digest(&pose);
    let base_parts = pose_digest_parts(&pose);
    pose.node_mut(0).unwrap().scale_axis[1] = Some(0.0);
    let zero = pose_digest(&pose);
    assert_ne!(zero, baseline);
    assert_ne!(pose_digest_parts(&pose).geometry, base_parts.geometry);
    assert_eq!(pose_digest_parts(&pose).colour, base_parts.colour);
    pose.node_mut(0).unwrap().scale_axis[1] = Some(-0.0);
    assert_ne!(pose_digest(&pose), zero);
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
fn a_halted_prefix_is_a_prefix_and_a_halted_name_is_exact() {
    assert_eq!(
        MapTrackClock::for_name("EVA_anything_at_all"),
        MapTrackClock::Halted
    );

    assert_eq!(
        MapTrackClock::for_name("AmbientColor2"),
        MapTrackClock::MapAnimation
    );
}
