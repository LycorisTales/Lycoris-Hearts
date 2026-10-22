use super::*;

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 2.0e-6,
        "{actual} != {expected}"
    );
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
