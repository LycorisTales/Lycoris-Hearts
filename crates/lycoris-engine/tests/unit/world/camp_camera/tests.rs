use super::*;
use crate::world::camera::DisplayOption;

#[test]
fn push_installs_fresh_camera_and_pop_restores_field_value() {
    let mut field = SessionCamera::default();
    field.scene_map = Some(328);
    field.display_option = DisplayOption::from_config_byte(0xAB);
    field.system.lens_mut().angle_260 = 47.5;
    field.system.set_environment_colour(0x123456);
    field.stats.frames = 31;
    field.rail_frame = 8.25;
    let expected = field.clone();

    let snapshot = CampCameraSnapshot::push(&mut field);
    assert_eq!(snapshot.saved(), &expected);
    assert_eq!(field.scene_map, Some(328));
    assert_eq!(field.display_option.config_byte, 0xAB);
    assert_ne!(field.system.lens().angle_260, 47.5);
    assert_eq!(field.stats.frames, 0);
    assert_eq!(field.rail_frame, 0.0);

    field.system.lens_mut().angle_260 = 13.0;
    field.stats.frames = 7;
    snapshot.pop(&mut field);
    assert_eq!(field, expected);
}

#[test]
fn pop_retains_global_display_option_changed_during_camp() {
    let mut field = SessionCamera::default();
    field.system.lens_mut().angle_260 = 51.0;
    let snapshot = CampCameraSnapshot::push(&mut field);
    field.display_option = DisplayOption::from_config_byte(0x03);
    snapshot.pop(&mut field);
    assert_eq!(field.system.lens().angle_260, 51.0);
    assert_eq!(field.display_option.config_byte, 0x03);
}
