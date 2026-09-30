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
fn the_console_screen_transform_is_the_savestate_s_matrix_row() {
    let state = state(true, true);
    let Some((a, b)) = state.console_screen_transform() else {
        panic!("38.4 and 16770000 are a valid pair of planes");
    };
    assert!((a - -36.015_568).abs() < 1e-2, "m[2][2] {a}");
    assert!((b - 603_981_060.0).abs() < 2e3, "m[3][2] {b}");
    // `filter+0x4B0 = 18.98306` live.
    let scaled = (a + b / state.clamped_focus()) / 65536.0;
    assert!((scaled - 18.983_06).abs() < 5e-3, "+0x4B0 {scaled}");
}

#[test]
fn the_reduced_back_frame_is_the_savestate_s_128_by_89() {
    let mut state = state(true, true);
    state.window_height = 416.0;
    state.ratio_27c = 1.031_745_9;
    assert_eq!(state.reduced_frame(), (128, 89));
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

/// `501_01 - Jack Hair` reads `+0x3E0 = 1`, `+0x3E1 = 0`: the far side
/// only, `+0x4CC = 0`.
#[test]
fn behind_only_camera_publishes_no_front_layers() {
    let state = state(true, false);
    assert!(state.active());
    assert_eq!(state.layers_behind(), 2);
    assert_eq!(state.layers_front(), 0);
}

#[test]
fn field_camera_is_inactive() {
    let state = state(false, false);
    assert!(!state.active());
    assert_eq!(state.layers_behind(), 0);
    assert_eq!(state.layers_front(), 0);
}

#[test]
fn off_is_inactive() {
    assert!(!FocusDepthState::off().active());
    assert_eq!(FocusDepthState::default(), FocusDepthState::off());
}
