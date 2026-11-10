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

#[test]
fn get_euler_takes_the_unclamped_asinf_operand() {
    // GetEuler 1EAC78: micro 0x106 normalises column 2 = (0, 1.5, 1) first
    // (squares, (0 + 1.5*1.5) + 1*1, RSQRT, mulq), then asinf 121660 of the
    // normalised [1][2] (no clamp) and neg.s (1EAC94..1EAC9C). After the
    // normalise the operand cannot exceed 1 (the truncating RSQRT of a sum
    // that includes the lane's own square), so the (x-x)/(x-x) arm is not
    // reachable through GetEuler.
    use crate::fall_control::ee;
    let mut matrix = dynamics::quaternion_rows([0.0, 0.0, 0.0, 1.0], [0.0; 3]);
    matrix[1][2] = 1.5;
    let square = crate::vu0::madd(
        crate::vu0::madd(crate::vu0::mul(0.0, 0.0), 1.5, 1.5),
        1.0,
        1.0,
    );
    let operand = crate::vu0::mul(1.5, crate::vu0::rsqrt(1.0, square));
    assert!(operand <= 1.0);
    let euler = matrix_to_euler(&matrix);
    assert_eq!(
        euler[0].to_bits(),
        ee::neg(crate::particles::frame::sdk_asin(operand)).to_bits()
    );
}

#[test]
fn get_euler_normalises_the_columns_first() {
    // CVector::GetEuler 1EAC78: VU0 micro 0x106 normalises every column
    // before asinf, so a uniformly scaled frame reads the same angles. The
    // roll is fast_acosf(m11 / cos x) (1EACC0..1EACDC): at roll 0 that
    // operand sits at 1, where one ulp moves acos by ~3.5e-4, so a nonzero
    // roll is used.
    let rotation = dynamics::quaternion_rows(dynamics::root_quaternion([0.3, 0.5, 0.7]), [0.0; 3]);
    let mut scaled = rotation;
    for row in scaled.iter_mut().take(3) {
        for value in row.iter_mut().take(3) {
            *value *= 3.0;
        }
    }
    let plain = matrix_to_euler(&rotation);
    let wide = matrix_to_euler(&scaled);
    for axis in 0..3 {
        assert!(
            (plain[axis] - wide[axis]).abs() < 1e-4,
            "{plain:?} {wide:?}"
        );
    }
}
