use super::*;

const PHONE: [f32; 2] = [2532.0, 1170.0];

fn centre(control: Control) -> [f32; 2] {
    layout(PHONE)
        .into_iter()
        .find(|widget| widget.control == control)
        .map(|widget| widget.center)
        .unwrap_or_default()
}

#[test]
fn fingers_press_buttons_and_slide_the_dpad() {
    let mut overlay = TouchOverlay::default();
    overlay.resize(PHONE);
    assert!(overlay.touch(1, Phase::Started, centre(Control::Button(CROSS))));
    assert!(overlay.touch(2, Phase::Started, centre(Control::Button(L2))));
    let dpad = centre(Control::Dpad);
    assert!(overlay.touch(3, Phase::Started, [dpad[0], dpad[1] - 100.0]));
    // Away from every control the touch is the menus'.
    assert!(!overlay.touch(4, Phase::Started, [PHONE[0] / 2.0, PHONE[1] / 2.0]));
    let state = overlay.state();
    assert!(state.buttons[CROSS] && state.buttons[L2] && !state.buttons[CIRCLE]);
    assert_eq!(state.axes[3], 1.0, "L2's trigger axis");
    assert_eq!(state.axes[4], -1.0, "R2's trigger axis rests");
    assert_eq!(state.hats[0], Some(0), "up");
    // Sliding right-down along the D-pad turns the hat.
    assert!(overlay.touch(3, Phase::Moved, [dpad[0] + 100.0, dpad[1] + 100.0]));
    assert_eq!(overlay.state().hats[0], Some(13500));
    assert!(overlay.touch(1, Phase::Ended, [0.0, 0.0]));
    assert!(!overlay.state().buttons[CROSS]);
}

#[test]
fn a_stick_follows_its_finger_within_the_unit_circle() {
    let mut overlay = TouchOverlay::default();
    overlay.resize(PHONE);
    let left = centre(Control::LeftStick);
    assert!(overlay.touch(7, Phase::Started, left));
    assert_eq!(
        [overlay.state().axes[0], overlay.state().axes[1]],
        [0.0, 0.0]
    );
    // Far past the rim, straight down: full down (Y is down-positive).
    assert!(overlay.touch(7, Phase::Moved, [left[0], left[1] + 5000.0]));
    let state = overlay.state();
    assert!(state.axes[0].abs() < 1e-6 && (state.axes[1] - 1.0).abs() < 1e-6);
    overlay.release();
    assert_eq!(overlay.state().axes[1], 0.0);
}
