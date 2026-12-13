use super::{PadState, bit};

#[test]
fn window_direction_repeat_uses_the_twelve_three_timing() {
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
    assert_eq!(state.window_held_frames_bits, 0);
    assert_eq!(f32::from_bits(state.window_repeat_debt_bits), 3.);
}

#[test]
fn window_repeat_covers_shoulders_and_retains_phase_across_animation_and_release() {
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

/// A newly pressed button (mask 0xFF0F) drops the directions of that frame
/// from both words, so the button acts.
#[test]
fn a_new_button_press_drops_the_directions_for_that_run() {
    use super::window_input_from_words;
    use crate::message::window::WindowInput;
    const L2: u16 = 0x0100;
    const L1: u16 = 0x0400;
    assert_eq!(
        window_input_from_words(bit::DOWN, bit::DOWN, None),
        Some(WindowInput::Down)
    );
    assert_eq!(
        window_input_from_words(bit::CROSS | bit::DOWN, bit::CROSS | bit::DOWN, None),
        Some(WindowInput::Confirm)
    );
    // A held direction's repeat pulse on the Run Circle goes down.
    assert_eq!(
        window_input_from_words(bit::CIRCLE, bit::CIRCLE | bit::UP, None),
        Some(WindowInput::Cancel)
    );
    // A button no semantic input stands for still drops them.
    assert_eq!(window_input_from_words(L2, L2 | bit::UP, None), None);
    assert_eq!(
        window_input_from_words(L1 | bit::UP, L1 | bit::UP, Some(WindowInput::PreviousTab)),
        Some(WindowInput::PreviousTab)
    );
    assert_eq!(
        window_input_from_words(0, bit::UP | bit::DOWN, None),
        Some(WindowInput::Up)
    );
}

#[test]
fn held_repeat_uses_fractional_time_and_carries_negative_debt() {
    for (speed, expected) in [
        (0x3f26_6667, vec![0, 20, 26, 32, 37]),
        (0x3f59_999a, vec![0, 16, 21, 26, 30, 35]),
    ] {
        let mut pad = PadState::default();
        let ticks: Vec<_> = (0..=37)
            .filter(|&t| {
                pad.window_repeat_with_sync(
                    bit::DOWN,
                    if t == 0 { bit::DOWN } else { 0 },
                    f32::from_bits(speed),
                ) != 0
            })
            .collect();
        assert_eq!(ticks, expected);
    }
}
