use super::{PadState, bit};

#[test]
fn window_direction_repeat_uses_the_native_twelve_three_timing() {
    let mut state = PadState::default();
    assert_eq!(
        state.window_direction_edges(bit::DOWN, bit::DOWN),
        bit::DOWN
    );
    for held_sample in 1..=12 {
        assert_eq!(
            state.window_direction_edges(bit::DOWN, 0),
            0,
            "initial-delay sample {held_sample}"
        );
    }
    assert_eq!(state.window_direction_edges(bit::DOWN, 0), bit::DOWN);
    for interval_sample in 1..=3 {
        assert_eq!(
            state.window_direction_edges(bit::DOWN, 0),
            0,
            "repeat-interval sample {interval_sample}"
        );
    }
    assert_eq!(state.window_direction_edges(bit::DOWN, 0), bit::DOWN);
    assert_eq!(state.window_direction_edges(0, 0), 0);
    assert_eq!(state.window_repeat_held, 0);
    assert_eq!(state.window_repeat_delay, 0);
    assert_eq!(state.window_repeat_interval, 3);
}

#[test]
fn usa_readpad_repeats_shoulders_and_retains_phase_across_animation_and_release() {
    let mut pad = PadState::default();
    let ticks: Vec<_> = (0..40)
        .filter(|tick| pad.window_repeat_edges(0x200, if *tick == 0 { 0x200 } else { 0 }) != 0)
        .collect();
    assert_eq!(ticks, [0, 13, 17, 21, 25, 29, 33, 37]);
    // A consumer refusing a pulse must not reset the shared pad clock.
    assert_eq!(pad.window_repeat_edges(0, 0), 0);
    assert_eq!(pad.window_repeat_edges(0x100, 0x100), 0x100);
    for _ in 0..13 {
        assert_eq!(pad.window_repeat_edges(0x100, 0), 0);
    }
    assert_eq!(pad.window_repeat_edges(0x100, 0), 0x100);
}
