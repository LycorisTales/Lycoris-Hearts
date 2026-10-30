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

/// CCameraManager::Run (1B5E5C..1B5EF4) and MakeCameraMatrix (1B506C,
/// 1B5080) read the lens's stored +0x3D4, +0x3D8 and depth words.
#[test]
fn stored_dof_words_reach_the_layer_counts_ceiling_and_screen_depth() {
    let unstored = state(true, true);
    assert_eq!(unstored.shift_ceiling(), 3);
    assert_eq!(unstored.depth_3d0, Z_AT_NEAR_3D0);
    let mut stored = lens(true, true);
    stored.word_3d4 = Some(5);
    stored.stored_3d8[0] = Some(12);
    stored.depth_3cc = Some(0x10);
    stored.depth_3d0 = Some(0x00ff_ffff);
    let state = FocusDepthState::from_lens(&stored, 614.4, 38.4);
    assert_eq!(state.layers_behind(), 4);
    assert_eq!(state.layers_front(), 2);
    assert_eq!(state.shift_ceiling(), 8);
    let (a, b) = state.console_screen_transform().unwrap();
    assert!(((a + b / state.far_z) - 16.0).abs() < 1.0);
    stored.word_3d4 = Some(u32::MAX);
    let state = FocusDepthState::from_lens(&stored, 614.4, 38.4);
    assert_eq!(state.layers_behind(), 0);
    assert_eq!(state.layers_front(), 0);
}
