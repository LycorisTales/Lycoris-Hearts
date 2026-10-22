use super::select_intent;
use crate::pad::Ps2PadState;

#[test]
fn all_full_cardinals_and_diagonals_select_running_equally() {
    for axes in [
        [0, 128],
        [255, 128],
        [128, 0],
        [128, 255],
        [0, 0],
        [0, 255],
        [255, 0],
        [255, 255],
    ] {
        let pad = Ps2PadState {
            connected: true,
            sticks: [axes[0], axes[1], 128, 128],
            ..Ps2PadState::default()
        };
        let [x, y] = pad.native_stick_position();
        let radius = x.hypot(y).min(90.);
        assert!((radius - 90.).abs() < 0.00001, "axes={axes:?}");
        let intent = select_intent(0., y.atan2(x), radius, true, 0, 1, 1);
        assert_eq!(
            (intent.motion, intent.group, intent.rate),
            (2, 1, 1.),
            "axes={axes:?}"
        );
    }
}
