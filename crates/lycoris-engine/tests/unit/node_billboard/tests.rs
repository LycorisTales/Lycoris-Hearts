use super::*;

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 2.0e-6,
        "{actual} != {expected}"
    );
}

#[test]
fn state1_camera_world_reproduces_the_cached_euler() {
    let world = [
        [0.944_952_55, -0.094_545_47, -0.313_250_48, 172.0],
        [0.0, 0.957_345_2, -0.288_946_57, -115.0],
        [0.327_207_45, 0.273_040_77, 0.904_645_8, -371.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let actual = camera_euler(&world);
    close(actual[0], 0.293_126_29);
    close(actual[1], -0.333_346_75);
    close(actual[2], 0.0);
}

#[test]
fn disabled_axes_come_from_the_previous_local_quaternion() {
    let authored = dynamics::root_quaternion([0.2, 0.4, 0.3]);
    let mut state = NodeBillboardState::default();
    state.install(
        [BillboardSource {
            node: 4,
            name: *b"billboard\0\0\0\0\0\0\0",
            attributes: BILLBOARD_X,
            authored_rotation: authored,
            compensation_parent: None,
        }],
        0,
    );
    let pose = ActorPose::default();
    let mut overrides = NodeOverrides::default();
    state.run(&dynamics::IDENTITY, &pose, &mut overrides);
    let Some(first) = state.rotations().next().map(|node| node.rotation) else {
        panic!("missing billboard");
    };
    let euler = matrix_to_euler(&dynamics::quaternion_rows(first, [0.0; 3]));
    close(euler[0], 0.0);
    assert!(euler[2].abs() > 0.1, "disabled Z was zeroed: {euler:?}");

    overrides.reset();
    state.run(&dynamics::IDENTITY, &pose, &mut overrides);
    let Some(second) = state.rotations().next().map(|node| node.rotation) else {
        panic!("missing billboard");
    };
    assert_eq!(
        second,
        billboard_rotation(first, [0.0; 3], BILLBOARD_X),
        "the next Run must start from the previous post-billboard local"
    );

    // Actor checkpoints clone both the billboard local and the last
    // successful pose-sample serial. With no new controller sample, a
    // restored copy takes the same retained-local next step.
    let mut restored = state.clone();
    overrides.reset();
    state.run(&dynamics::IDENTITY, &pose, &mut overrides);
    let mut restored_overrides = NodeOverrides::default();
    restored.run(&dynamics::IDENTITY, &pose, &mut restored_overrides);
    assert_eq!(state, restored);
}

#[test]
fn compensation_parent_cancels_the_character_root_before_child_fold() {
    let root = dynamics::root_quaternion([0.0, -0.890_117_94, 0.0]);
    let mut state = NodeBillboardState::default();
    state.install(
        [BillboardSource {
            node: 3,
            name: *b"circle\0\0\0\0\0\0\0\0\0\0",
            attributes: BILLBOARD_X | BILLBOARD_Y,
            authored_rotation: [0.0, 0.0, 0.0, 1.0],
            compensation_parent: Some((1, *b"movebox\0\0\0\0\0\0\0\0\0")),
        }],
        0,
    );
    let mut overrides = NodeOverrides::default();
    state.compensate(root);
    state.run(&dynamics::IDENTITY, &ActorPose::default(), &mut overrides);
    let Some(parent) = state.rotations().next() else {
        panic!("missing compensation");
    };
    assert_eq!(parent.node, 1);
    assert_eq!(parent.rotation, [-root[0], -root[1], -root[2], root[3]]);
    let world = dynamics::multiply(
        &dynamics::quaternion_rows(root, [0.0; 3]),
        &dynamics::quaternion_rows(parent.rotation, [0.0; 3]),
    );
    for (actual, expected) in world
        .iter()
        .flatten()
        .zip(dynamics::IDENTITY.iter().flatten())
    {
        close(*actual, *expected);
    }
}
