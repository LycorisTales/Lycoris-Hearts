use super::{
    CharacterMove, ThrowParams, TickInput, VibrationCount, VibrationParams, move_state,
    straight_set_param, throw_set_param_to_point,
};

fn input(position: [f32; 3]) -> TickInput {
    TickInput {
        sync_count: 1.0,
        position,
        posture_yaw: 0.0,
        root_delta: [0.0; 3],
        collision_attribute: 0,
        idle_request: None,
        motion_switch_present: true,
    }
}

#[test]
fn waypoint_speed_rounds_before_storage_and_motion_start() {
    // The scaled speed falls just below 700 and truncates to 699.
    for (raw, stored) in [(700u16, 699u16), (750, 750), (1300, 1299), (1500, 1500)] {
        let mut movement = CharacterMove::new();
        movement.alloc_buffer(1, 1).unwrap();
        movement
            .set_point_data(
                0,
                Some([1., 0., 2.]),
                32,
                3,
                f32::from(raw) / super::SPEED_SCALE,
                0,
            )
            .unwrap();
        assert_eq!(movement.points()[0].speed, stored);
        movement.set_point_data(0, None, 32, 3, -1.0, 0).unwrap();
        let start = movement.move_start(0, 0.0, &input([0.; 3]));
        assert_eq!(start.motion.unwrap().play_speed, f32::from(stored) / 1000.0);
    }
}

#[test]
fn straight_accumulates_vector_and_finishes_on_next_length_check() {
    let mut movement = CharacterMove::new();
    assert!(movement.straight_move(straight_set_param(
        [0.0, 0.0, 0.0, 1.0],
        Some([0.0, 0.0, 2.0, 1.0]),
        None,
        None,
        5.0,
    )));
    let first = movement.run(&input([0.0; 3]));
    assert_eq!(first.direct_differ, Some([0.0, 0.0, 2.0]));
    assert_eq!(first.state, move_state::STRAIGHT);
    let mut restored = movement.clone();
    let second = movement.run(&input([0.0; 3]));
    assert_eq!(second.direct_differ, Some([0.0, 0.0, 4.0]));
    assert_eq!(second, restored.run(&input([0.0; 3])));
    let completion = movement.run(&input([0.0; 3]));
    assert_eq!(completion.direct_differ, Some([0.0; 3]));
    assert_eq!(completion.state, move_state::IDLE);
    assert_eq!(movement.straight(), None);
}

#[test]
fn throw_to_point_releases_after_limit_and_retracts_pending_output() {
    let mut movement = CharacterMove::new();
    assert!(movement.throw_position_to_point(ThrowParams {
        attribute: 0,
        field_08: 0.0,
        field_0c: 2.0 / 60.0,
        field_10: 0.0,
        field_14: 0.0,
        field_18: 0.0,
        field_1c: 0.0,
        field_20: 60.0,
        field_24: 0.5,
    }));
    let first = movement.run(&input([0.0; 3]));
    assert_eq!(first.world_position, Some([0.0; 3]));
    assert_eq!(first.state, move_state::THROW_TO_POINT);
    // The throw's update: mul.s 60 * (1/60) chops to 1.0, and the z lane is
    // that times fast_cosf(0) (the fast sine/cosine's z lane):
    // its degree-9 sine polynomial at pi/2 steps to 0x3F80001E, not 1.0.
    let reach = f32::from_bits(0x3f80_001e);
    let second = movement.run(&input([0.0; 3]));
    assert_eq!(second.world_position, Some([0.0, 0.0, reach]));
    assert_eq!(second.state, move_state::THROW_TO_POINT);
    let third = movement.run(&input([0.0, 0.0, reach]));
    assert_eq!(third.world_position, Some([0.0; 3]));
    assert_eq!(third.state, move_state::IDLE);
}

#[test]
fn catch_camera_keeps_screen_bearing_and_releases_one_tick_after_countdown() {
    let camera = crate::camera_runtime::CameraFrame {
        world: crate::dynamics::IDENTITY,
        eye: [0.0; 3],
        target: [0.0, 0.0, 1.0],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 0.5,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 100.0,
        scale_y: 100.0,
        near_z: 1.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    };
    let mut movement = CharacterMove::new();
    movement.catch_camera_position(super::catch_camera_params([2.0, 1.0, 3.0, 6.0]));
    let missing = movement.run(&input([2.0, 0.0, 4.0]));
    assert_eq!(missing.world_position, None);
    assert_eq!(movement.catch_camera().unwrap().field_40, 2.0);
    let first = movement.run_with_special(&input([2.0, 0.0, 4.0]), None, None, Some(&camera));
    assert_eq!(first.world_position, Some([2.5, 0.0, 5.0]));
    let second = movement.run_with_special(&input([2.5, 0.0, 5.0]), None, None, Some(&camera));
    assert_eq!(second.world_position, Some([3.0, 0.0, 6.0]));
    assert_eq!(movement.catch_camera().unwrap().field_40, 0.0);
    let last = movement.run_with_special(&input([3.0, 0.0, 6.0]), None, None, Some(&camera));
    assert_eq!(last.world_position, Some([3.0, 0.0, 6.0]));
    assert!(movement.catch_camera().is_none());

    // Squared lengths differ by about 0.0012, but plain lengths by
    // about 0.00005. The second candidate is therefore accepted.
    let mut threshold = CharacterMove::new();
    threshold.catch_camera_position(super::catch_camera_params([3.0, 0.0, 1.0, 100.0]));
    threshold.run_with_special(&input([10.0, 0.0, 5.0]), None, None, Some(&camera));
    let changed =
        threshold.run_with_special(&input([10.000_05, 0.0, 5.0]), None, None, Some(&camera));
    assert!(changed.world_position.unwrap()[0] > 10.000_02);
}

#[test]
fn stop_releases_special_controllers_but_preserves_other_owners() {
    let mut movement = CharacterMove::new();
    assert_eq!(movement.move_position([0.0; 3], [5.0; 3], 10.0, 1.0), 0);
    let position_rate = movement.position_rate();
    movement.move_pause(2, &input([0.0; 3]));
    let straight = straight_set_param(
        [0.0, 0.0, 0.0, 1.0],
        Some([0.0, 0.0, 2.0, 1.0]),
        None,
        None,
        5.0,
    );
    assert!(movement.straight_move(straight));
    movement.run(&input([0.0; 3]));
    let pending = movement.special_pending;
    movement.catch_camera_position(super::catch_camera_params([2.0, 1.0, 3.0, 6.0]));
    let catch = movement.catch_camera();
    // Stored pointers can coexist independently of current state.
    movement.throw = Some(ThrowParams {
        attribute: 0,
        field_08: 0.0,
        field_0c: 1.0,
        field_10: 0.0,
        field_14: 0.0,
        field_18: 0.0,
        field_1c: 0.0,
        field_20: 1.0,
        field_24: 0.5,
    });
    movement.vibration = Some(VibrationParams {
        attribute: 1,
        count: VibrationCount::Frames(2.0),
        field_0c: 0.0,
        field_10: 0.0,
        field_14: 0.0,
        field_18: 10.0,
        field_1c: 0.0,
        field_20: 0.0,
        field_24: 0.0,
    });
    let controllers = (movement.vibration(), movement.throw(), movement.straight());
    assert_eq!(movement.move_pause(1, &input([0.0; 3])).result, 1);
    assert_eq!(
        (movement.vibration(), movement.throw(), movement.straight()),
        controllers
    );
    assert_eq!(movement.move_pause(0, &input([0.0; 3])).result, 0);
    assert_eq!(
        (movement.vibration(), movement.throw(), movement.straight()),
        controllers
    );
    let mut restored = movement.clone();
    assert_eq!(
        movement.move_pause(2, &input([0.0; 3])),
        restored.move_pause(2, &input([0.0; 3]))
    );
    assert_eq!(
        (movement.vibration(), movement.throw(), movement.straight()),
        (None, None, None)
    );
    assert_eq!(movement.position_rate(), position_rate);
    assert_eq!(movement.catch_camera(), catch);
    assert_eq!(movement.special_pending, pending);
    assert_eq!(movement.state(), move_state::IDLE);
}

#[test]
fn throw_to_point_zero_divisors_solve_as_the_ee_does() {
    // The throw's parameter setup: a jump straight up divides by speed * 0.
    // div.s gives Fmax by the sign product, held as f32::MAX; the setup's 0 /
    // speed is a zero time limit.
    let up = throw_set_param_to_point(0, [0.0, -50.0, 0.0], true, 300.0, 980.0, 0.5);
    assert_eq!(
        (up.field_1c, up.field_20, up.field_0c),
        (f32::MAX, 300.0, 0.0)
    );
    let down = throw_set_param_to_point(0, [0.0, 50.0, 0.0], true, 300.0, 980.0, 0.5);
    assert_eq!(down.field_1c, -f32::MAX);
    // 0/0 is +Fmax too.
    let still = throw_set_param_to_point(0, [0.0; 3], false, 300.0, 980.0, 0.5);
    assert_eq!((still.field_20, still.field_0c), (0.0, f32::MAX));
    // A zero speed leaves Fmax and the setup divides by that word:
    // 5 / Fmax underflows to zero.
    let slow = throw_set_param_to_point(0, [3.0, 0.0, 4.0], false, 0.0, 980.0, 0.5);
    assert_eq!((slow.field_20, slow.field_0c), (f32::MAX, 0.0));
}

#[test]
fn throw_to_point_unreachable_height_takes_the_ee_root() {
    // sqrt.s of -4899975 (25 - 4900000) is the root of 4899975.
    let params = throw_set_param_to_point(0, [3.0, -100.0, 4.0], false, 1.0, 980.0, 0.5);
    assert_eq!(params.field_20, (-5.0 + 4_899_975.0f32.sqrt()) / -200.0);
}

#[test]
fn throw_tick_clamps_the_fmax_rise_as_mul_s_does() {
    // The throw's update: mul.s of the Fmax word the setup left by a two second
    // clock clamps at Fmax, held as f32::MAX. The 0.5 * 980 * 2 * 2 that sub.s
    // takes off is far below its last place, and neg.s stores the height.
    let mut movement = CharacterMove::new();
    assert!(movement.throw_position_to_point(ThrowParams {
        attribute: 0,
        field_08: 2.0,
        field_0c: f32::MAX,
        field_10: 980.0,
        field_14: 0.0,
        field_18: 0.0,
        field_1c: f32::MAX,
        field_20: 0.0,
        field_24: 0.5,
    }));
    let first = movement.run(&input([0.0; 3]));
    assert_eq!(first.world_position, Some([0.0, -f32::MAX, 0.0]));
    assert_eq!(first.state, move_state::THROW_TO_POINT);
}
