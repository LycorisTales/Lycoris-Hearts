use super::{CameraSystem, SceneObject, TickInput};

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
