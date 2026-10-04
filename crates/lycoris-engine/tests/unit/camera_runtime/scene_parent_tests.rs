use super::{CameraMode, CameraSystem, MoveFlags, MoveKind, MoveRecord, SceneObject, TickInput};

#[test]
fn native_parent_uses_the_target_base_and_keeps_its_pivot_out_of_the_child_origin() {
    let mut system = CameraSystem::new();
    let target = SceneObject {
        position: [100.0, -20.0, 300.0],
        pivot: [7.0, 8.0, 9.0, 1.0],
        basis: Some([[0.0, 0.0, 2.0], [0.0, 3.0, 0.0], [-4.0, 0.0, 0.0]]),
        scale: [4.0, 3.0, 2.0],
    };
    system.select_target_object(Some(target), None, false);
    system.set_camera_position([1.0, 2.0, 3.0]);
    system.bind_camera_target(true).unwrap();
    let frame = system.frame(&TickInput::default()).unwrap();
    assert_eq!(frame.eye, [106.0, -14.0, 296.0]);
    assert_eq!(frame.target, [118.0, 4.0, 272.0]);
    assert_eq!(
        [frame.world[0][3], frame.world[1][3], frame.world[2][3]],
        frame.eye
    );
    assert_eq!(system.camera().position, [1.0, 2.0, 3.0]);
    system.bind_camera_target(false).unwrap();
    assert_eq!(
        system.frame(&TickInput::default()).unwrap().eye,
        [1.0, 2.0, 3.0]
    );
}

#[test]
fn native_bound_camera_path_remains_local_while_the_live_capture_target_moves() {
    let mut system = CameraSystem::new();
    system.set_target_position([100.0, -100.0, 0.0]);
    system.set_camera_position([-3.0, -203.0, 333.0]);
    system.bind_camera_target(true).unwrap();
    system.move_camera_etc(
        MoveKind::CameraPosition,
        MoveFlags(1),
        &[
            MoveRecord::position([-3, -203, 333], 0),
            MoveRecord::position([-163, -503, 663], 180),
        ],
    );
    system.set_target_position([200.0, -100.0, 50.0]);
    let frame = system.run(&TickInput::default()).unwrap();
    let local = system.camera().world_position();
    assert_eq!(
        frame.eye,
        [200.0 + local[0], -100.0 + local[1], 50.0 + local[2]]
    );
    assert!(system.slot(MoveKind::CameraPosition).is_some());
    assert_eq!(system.mode(), CameraMode::PointToPoint);
    system.bind_camera_target(false).unwrap();
    assert_eq!(system.mode(), CameraMode::PointToPoint);
    assert!(system.slot(MoveKind::CameraPosition).is_some());
    assert_eq!(system.frame(&TickInput::default()).unwrap().eye, local);
}

#[test]
fn native_retargeting_changes_look_at_without_rebinding_the_camera_parent() {
    let mut system = CameraSystem::new();
    system.set_target_position([100.0, 0.0, 0.0]);
    system.set_camera_position([10.0, -20.0, 30.0]);
    system.bind_camera_target(true).unwrap();
    system.set_camera_target(Some([1000.0, 2000.0, 3000.0]));
    system.set_target_position([2000.0, 3000.0, 4000.0]);
    assert!(system.camera_has_parent());
    assert!(!system.camera_parent_follows_target());
    let frame = system.frame(&TickInput::default()).unwrap();
    assert_eq!(frame.eye, [110.0, -20.0, 30.0]);
    assert_eq!(frame.target, [2000.0, 3000.0, 4000.0]);
    let clone = system.clone();
    let mut words = Vec::new();
    let mut cloned_words = Vec::new();
    system.fold_scene_parent_digest(&mut |word| words.push(word));
    clone.fold_scene_parent_digest(&mut |word| cloned_words.push(word));
    assert_eq!(words, cloned_words);
    system.bind_camera_target(false).unwrap();
    let mut detached_words = Vec::new();
    system.fold_scene_parent_digest(&mut |word| detached_words.push(word));
    assert_ne!(words, detached_words);
    system.bind_camera_target(true).unwrap();
    assert_eq!(
        system.frame(&TickInput::default()).unwrap().eye,
        [2010.0, 2980.0, 4030.0]
    );
    // Native SelectCamera explicitly clears +208 even if the object is the same.
    system.select_camera(None, None);
    assert!(!system.camera_has_parent());
    assert_eq!(system.camera().position, [10.0, -20.0, 30.0]);
}

#[test]
fn a_position_only_parent_is_explicitly_unqualified() {
    let mut system = CameraSystem::new();
    system.select_target_object(
        Some(SceneObject {
            position: [10.0, 20.0, 30.0],
            basis: None,
            ..SceneObject::default()
        }),
        None,
        false,
    );
    assert!(system.bind_camera_target(true).is_err());
    assert!(!system.camera_has_parent());
    system.bind_camera_target(false).unwrap();
}

#[test]
fn authored_battle_pan_captures_the_subject_facing_and_retains_it_after_one_tick() {
    let mut system = CameraSystem::new();
    system.arm_capture(1.0);
    system.set_capture_offset([0.0, -100.0, 0.0], true);
    system.set_capture_posture([0.0; 3], false);
    system.set_camera_target_coefficient(1.0, 0.0);
    system.set_camera_position([-3.0, -203.0, 333.0]);
    system.bind_camera_target(true).unwrap();
    let world =
        crate::dynamics::root_matrix([0.0, std::f32::consts::FRAC_PI_2, 0.0], [100.0, 0.0, 200.0]);
    let input = TickInput {
        capture_source: Some(super::CapturedObject {
            world,
            ground_height: None,
        }),
        ..TickInput::default()
    };
    let frame = system.run(&input).unwrap();
    for (actual, expected) in frame.eye.into_iter().zip([433.0, -303.0, 203.0]) {
        assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
    }
    let retained = system.target().basis;
    let mut later = input;
    later.capture_source.as_mut().unwrap().world = crate::dynamics::IDENTITY;
    system.run(&later).unwrap();
    assert_eq!(
        system.target().basis,
        retained,
        "one-frame capture must retain subject facing"
    );
}

#[test]
fn capture_posture_preserves_signed_target_scale_and_changes_retained_digest() {
    let mut system = CameraSystem::new();
    system.select_target_object(
        Some(SceneObject {
            scale: [-2.0, 3.0, 4.0],
            ..SceneObject::default()
        }),
        None,
        false,
    );
    system.arm_capture(3.0);
    system.set_capture_posture([0.0; 3], false);
    system.set_camera_position([0.0, -100.0, 300.0]);
    let input = TickInput {
        capture_source: Some(super::CapturedObject {
            world: crate::dynamics::IDENTITY,
            ground_height: None,
        }),
        ..TickInput::default()
    };
    system.run(&input).unwrap();
    assert_eq!(
        system.target().basis,
        Some([[-2.0, 0.0, 0.0], [-0.0, 3.0, 0.0], [-0.0, 0.0, 4.0]])
    );
    let mut baseline = Vec::new();
    system.fold_capture_offset_digest(&mut |word| baseline.push(word));
    system.set_capture_posture([0.0, 0.5, 0.0], false);
    let mut changed = Vec::new();
    system.fold_capture_offset_digest(&mut |word| changed.push(word));
    assert_ne!(baseline, changed);
}

#[test]
fn disabled_posture_capture_still_folds_its_retained_offset() {
    let mut first = CameraSystem::new();
    first.set_capture_posture([0.0, 0.25, 0.0], false);
    first.capture.enable_posture(false, false, false);
    let mut second = first.clone();
    second.set_capture_posture([0.0, 0.75, 0.0], false);
    second.capture.enable_posture(false, false, false);
    let mut a = Vec::new();
    let mut b = Vec::new();
    first.fold_capture_offset_digest(&mut |value| a.push(value));
    second.fold_capture_offset_digest(&mut |value| b.push(value));
    assert_ne!(a, b);
}
