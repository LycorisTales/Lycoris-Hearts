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

#[test]
fn a_billboard_that_is_also_a_compensated_parent_keeps_the_compensation() {
    // Character 1152's BillDummy01 (node 1, all axes) carries the orbs' discs
    // (here node 2, X and Y) and is their compensated parent.
    let dummy = *b"BillDummy01\0\0\0\0\0";
    let mut state = NodeBillboardState::default();
    state.install(
        [
            BillboardSource {
                node: 1,
                name: dummy,
                attributes: BILLBOARD_AXES,
                authored_rotation: [0.0, 0.0, 0.0, 1.0],
                compensation_parent: None,
            },
            BillboardSource {
                node: 2,
                name: *b"obe01\0\0\0\0\0\0\0\0\0\0\0",
                attributes: BILLBOARD_X | BILLBOARD_Y,
                authored_rotation: [0.0, 0.0, 0.0, 1.0],
                compensation_parent: Some((1, dummy)),
            },
        ],
        0,
    );
    let root = dynamics::root_quaternion([0.0, 2.5, 0.0]);
    state.compensate(root);
    let camera = dynamics::quaternion_rows(dynamics::root_quaternion([0.3, 0.8, 0.0]), [0.0; 3]);
    let mut overrides = NodeOverrides::default();
    state.run(&camera, &ActorPose::default(), &mut overrides);
    let inverse_root = [-root[0], -root[1], -root[2], root[3]];
    let last_for_dummy = state
        .rotations()
        .filter(|node| node.node == 1)
        .last()
        .map(|node| node.rotation);
    assert_eq!(last_for_dummy, Some(inverse_root));
    let overridden = overrides
        .rotation
        .iter()
        .rev()
        .find(|(node, _)| *node == 1)
        .map(|(_, rotation)| *rotation);
    assert_eq!(overridden, Some(inverse_root));
}
