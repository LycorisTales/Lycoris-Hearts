use super::*;

fn lens(behind: bool, front: bool) -> CameraLens {
    let mut lens = CameraLens::background_defaults(576, 416);
    lens.manager_3e0 = behind;
    lens.manager_3e1 = front;
    lens.distance_244 = 485.472_47;
    lens.field_250 = 0.720_001;
    lens
}

fn state(behind: bool, front: bool) -> FocusDepthState {
    FocusDepthState::from_lens(&lens(behind, front), 614.4, 38.4)
}

#[test]
fn the_focus_distance_is_clamped_to_the_far_plane() {
    let mut state = state(true, true);
    state.focus_distance = 0.0;
    assert!((state.clamped_focus() - FOCUS_FLOOR).abs() < f32::EPSILON);
    state.focus_distance = 1e9;
    assert!((state.clamped_focus() - state.far_z).abs() < f32::EPSILON);
}

#[test]
fn event_camera_publishes_two_layers_a_side() {
    let state = state(true, true);
    assert!(state.active());
    assert_eq!(state.layers_behind(), 2);
    assert_eq!(state.layers_front(), 2);
    assert!((state.window_width - 576.0).abs() < f32::EPSILON);
}
