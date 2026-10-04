use super::{
    CharacterMove, ThrowParams, TickInput, VibrationCount, VibrationParams, move_state,
    straight_set_param,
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
fn vibration_reaches_zero_output_before_releasing_next_tick() {
    let mut movement = CharacterMove::new();
    assert!(movement.vibration_position(VibrationParams {
        attribute: 1,
        count: VibrationCount::Frames(2.0),
        field_0c: 0.0,
        field_10: std::f32::consts::FRAC_PI_2,
        field_14: 0.0,
        field_18: 10.0,
        field_1c: 0.0,
        field_20: 0.0,
        field_24: 0.0,
    }));
    let first = movement.run(&input([0.0; 3]));
    assert!((first.world_position.unwrap()[0] - 10.0).abs() < 0.0001);
    let second = movement.run(&input([10.0, 0.0, 0.0]));
    assert_eq!(second.state, move_state::VIBRATION);
    assert_eq!(second.world_position, Some([0.0, 0.0, 0.0]));
    let third = movement.run(&input([0.0; 3]));
    assert_eq!(third.state, move_state::IDLE);
    assert_eq!(movement.vibration(), None);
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
    let second = movement.run(&input([0.0; 3]));
    assert_eq!(second.world_position, Some([0.0, 0.0, 1.0]));
    assert_eq!(second.state, move_state::THROW_TO_POINT);
    let third = movement.run(&input([0.0, 0.0, 1.0]));
    assert_eq!(third.world_position, Some([0.0; 3]));
    assert_eq!(third.state, move_state::IDLE);
}

#[test]
fn clear_interrupts_vector_and_camera_without_erasing_native_pending_quad() {
    let mut movement = CharacterMove::new();
    movement.straight_move(straight_set_param(
        [0.0, 0.0, 0.0, 1.0],
        Some([0.0, 0.0, 2.0, 1.0]),
        None,
        None,
        5.0,
    ));
    movement.catch_camera_position(super::catch_camera_params([2.0, 1.0, 3.0, 6.0]));
    // A missing camera frame blocks the tick; remove catch to get a
    // nonzero pending straight output, then arm it again before Clear.
    movement.catch_camera_position(None);
    movement.run(&input([0.0; 3]));
    movement.catch_camera_position(super::catch_camera_params([2.0, 1.0, 3.0, 6.0]));
    movement.clear();
    assert_eq!(movement.state(), move_state::IDLE);
    assert_eq!(movement.straight(), None);
    assert_eq!(movement.catch_camera(), None);
    assert!(movement.has_special_state());
}

#[test]
fn vibration_noise_uses_shared_lcg_and_retains_sign_latch() {
    let mut movement = CharacterMove::new();
    assert!(movement.vibration_position(VibrationParams {
        attribute: 1,
        count: VibrationCount::Frames(2.0),
        field_0c: 0.0,
        field_10: std::f32::consts::FRAC_PI_2,
        field_14: 0.0,
        field_18: 10.0,
        field_1c: 0.0,
        field_20: 5.0,
        field_24: 1.0,
    }));
    let refused = movement.run(&input([0.0; 3]));
    assert_eq!(refused.world_position, None);
    assert_eq!(movement.vibration().unwrap().field_0c, 0.0);
    let mut seed = 0;
    let first = movement.run_with_special(&input([0.0; 3]), None, Some(&mut seed), None);
    assert_eq!(seed, 0x4750_2932);
    assert_eq!(movement.vibration().unwrap().attribute & (1 << 31), 1 << 31);
    assert!((first.world_position.unwrap()[0] - 41.31286).abs() < 0.0001);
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
    // about 0.00005. Native therefore accepts the second candidate.
    let mut threshold = CharacterMove::new();
    threshold.catch_camera_position(super::catch_camera_params([3.0, 0.0, 1.0, 100.0]));
    threshold.run_with_special(&input([10.0, 0.0, 5.0]), None, None, Some(&camera));
    let changed =
        threshold.run_with_special(&input([10.000_05, 0.0, 5.0]), None, None, Some(&camera));
    assert!(changed.world_position.unwrap()[0] > 10.000_02);
}

#[test]
fn attached_root_special_target_starts_from_local_translation() {
    let mut movement = CharacterMove::new();
    assert!(movement.throw_position_to_point(ThrowParams {
        attribute: 0,
        field_08: 0.0,
        field_0c: 1.0,
        field_10: 0.0,
        field_14: 0.0,
        field_18: 0.0,
        field_1c: 0.0,
        field_20: 0.0,
        field_24: 0.5,
    }));
    let outcome = movement.run_with_special_root(
        &input([100.0, 0.0, 0.0]),
        [3.0, 0.0, 0.0],
        None,
        None,
        None,
    );
    assert_eq!(outcome.world_position, Some([3.0, 0.0, 0.0]));
}

#[test]
fn catch_tail_adds_raw_world_differ_to_local_root() {
    let mut movement = CharacterMove::new();
    let mut finishing = super::catch_camera_params([1.0, 1.0, 3.0, 6.0]).unwrap();
    finishing.field_40 = 0.0; // Reached zero in the preceding Run.
    movement.catch_camera_position(Some(finishing));
    let mut tick = input([100.0, 0.0, 0.0]);
    tick.root_delta = [5.0, 0.0, 0.0];
    let outcome = movement.run_with_special_root(&tick, [3.0, 0.0, 0.0], None, None, None);
    assert_eq!(outcome.world_position, Some([8.0, 0.0, 0.0]));
    assert_eq!(movement.catch_camera(), None);
}

#[test]
fn downward_throw_needs_ground_and_bound_threshold_ends_it() {
    let mut movement = CharacterMove::new();
    assert!(movement.throw_position(ThrowParams {
        attribute: 0,
        field_08: 1.0,
        field_0c: -1.0,
        field_10: 0.0,
        field_14: 0.0,
        field_18: 0.0,
        field_1c: -100.0,
        field_20: 0.0,
        field_24: 0.4,
    }));
    let missing = movement.run(&input([0.0; 3]));
    assert_eq!(missing.state, move_state::THROW);
    assert_eq!(missing.world_position, None);
    assert_eq!(movement.throw().unwrap().field_08, 1.0);
    let mut ground = |_point| Some(5.0);
    let contact = movement.run_with_ground(&input([0.0; 3]), Some(&mut ground));
    assert_eq!(contact.state, move_state::IDLE);
    assert_eq!(contact.world_position, Some([0.0, 5.0, 0.0]));
    assert_eq!(movement.throw(), None);
}

#[test]
fn native_stop_releases_special_controllers_but_preserves_other_native_owners() {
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
    // Retained native pointers can coexist independently of current state.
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
