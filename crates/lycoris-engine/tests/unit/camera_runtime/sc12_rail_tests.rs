use super::*;

#[test]
fn sc12_native_motion_or_covers_animation_and_each_of_eight_slots() -> io::Result<()> {
    let mut animation = CameraSystem::new();
    animation.mode = CameraMode::Animation;
    assert!(animation.is_movement_waiting());
    for index in 0..8 {
        let mut system = CameraSystem::new();
        let kind = MoveKind::from_index(index).unwrap();
        let record = if kind.is_vector() {
            MoveRecord::position([1, 2, 3], 10)
        } else {
            MoveRecord::scalar(1.0, 10)
        };
        system.move_camera_etc(kind, MoveFlags(0), &[record]);
        assert!(system.slot(kind).is_some(), "slot {index}");
        assert!(system.is_movement_waiting(), "slot {index}");
    }
    let mut system = CameraSystem::new();
    system.move_camera_rail(true, 60.0)?;
    system.clear_mode();
    assert!(
        system.rail_busy(),
        "mode changes alone do not call rail Release"
    );
    assert!(!system.is_movement_waiting());
    system.set_suspended(true);
    assert!(system.is_suspended());
    assert!(system.rail_busy());
    Ok(())
}
