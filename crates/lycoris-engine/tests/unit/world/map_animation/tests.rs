use super::*;

#[test]
fn the_evaluated_frame_is_one_behind_the_counter_a_savestate_holds() {
    let mut clock = MapAnimationClock::default();
    clock.setting_map();
    for _ in 0..408 {
        clock.run(1.0);
    }

    assert_eq!(clock.frame, 408.0);
    assert_eq!(clock.evaluated_frame(), Some(407.0));
}

#[test]
fn the_wrap_is_a_store_of_zero_and_not_a_modulus() {
    let mut clock = MapAnimationClock::default();
    clock.setting_map();
    clock.set_frame(WRAP_FRAME);
    clock.run(1.0);
    assert_eq!(clock.evaluated_frame(), Some(WRAP_FRAME));
    // WRAP_FRAME + 1.0 rounds back to WRAP_FRAME, so `c.le.s` holds.
    assert_eq!(clock.frame, WRAP_FRAME);

    // A step that clears the ulp does cross it, and the store is zero.
    clock.set_frame(WRAP_FRAME);
    clock.run(32.0);
    assert_eq!(clock.frame, 0.0);

    // A modulus would have kept the overflow; the engine does not.
    clock.set_frame(WRAP_FRAME);
    clock.run(1024.0);
    assert_eq!(clock.frame, 0.0);
}
