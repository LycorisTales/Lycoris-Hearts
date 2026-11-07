use super::*;
use crate::message::window::{
    MESSAGE_BOX_ID, MessageBoxParam, box_stage, push_offscreen_points, squeeze_points,
};

fn message_box(manager: &WindowRuntime) -> MessageBoxWindow {
    *manager
        .message_box_cursor_state()
        .expect("a live message box")
}

fn start_and_open(manager: &mut WindowRuntime) {
    let param = WindowParam::MessageBox(MessageBoxParam::defaults());
    assert!(manager.send(0, MESSAGE_BOX_ID, message::START, None));
    assert!(manager.send(0, MESSAGE_BOX_ID, message::SET_PARAMETER, Some(&param)));
    assert!(manager.send(0, MESSAGE_BOX_ID, message::OPEN, None));
}

#[test]
fn offscreen_points_move_out_by_half_the_frame() {
    // USA 2FF4D8..534: x < -319 / x >= 320 and y < -239 / y >= 240 only.
    assert_eq!(
        push_offscreen_points([-320, 0, 0, 0, 320, 0], [300, 100]),
        [-470, 0, 0, 0, 470, 0]
    );
    assert_eq!(
        push_offscreen_points([-319, -240, 319, 239, 0, 240], [300, 101]),
        [-319, -290, 319, 239, 0, 290]
    );
    // USA 2FF538..5CC: x only, times 0x3FAACCCD, truncated.
    assert_eq!(
        squeeze_points([-470, 7, 0, 7, 470, 7]),
        [-627, 7, 0, 7, 627, 7]
    );
}

#[test]
fn a_box_built_after_the_switch_to_16_9_squeezes_its_points() {
    let mut manager = WindowRuntime::default();
    manager.set_display_mode(true);
    start_and_open(&mut manager);
    let built = message_box(&manager);
    assert!(
        built.widescreen,
        "created and re-parameterised with the live bit"
    );
    assert_eq!(built.stage, box_stage::BUILD);
    let pushed = push_offscreen_points(built.points, built.layout().frame);
    manager.run(1, 1.0, None, None);
    let window = message_box(&manager);
    assert_eq!(window.stage, box_stage::OPENING);
    assert_eq!(window.points, squeeze_points(pushed));
    assert_ne!(window.points, pushed);
}

#[test]
fn a_box_not_yet_built_follows_a_switch_back_to_4_3() {
    let mut manager = WindowRuntime::default();
    manager.set_display_mode(true);
    start_and_open(&mut manager);
    manager.set_display_mode(false);
    let built = message_box(&manager);
    assert!(!built.widescreen);
    let pushed = push_offscreen_points(built.points, built.layout().frame);
    manager.run(1, 1.0, None, None);
    assert_eq!(message_box(&manager).points, pushed);
}
