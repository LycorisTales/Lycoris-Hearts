use super::*;

#[test]
fn an_unsettled_or_halted_clock_neither_evaluates_nor_advances() {
    let mut clock = MapAnimationClock::default();
    clock.run(1.0);
    assert_eq!(clock.evaluated_frame(), None);
    assert_eq!(clock.frame, 0.0);

    clock.setting_map();
    clock.run(1.0);
    assert_eq!(clock.evaluated_frame(), Some(0.0));
    assert_eq!(clock.frame, 1.0);

    clock.set_halt(HALT_SCENE_ENVIRONMENT, HALT_SCENE_ENVIRONMENT);
    for _ in 0..60 {
        clock.run(1.0);
    }
    assert_eq!(clock.evaluated_frame(), Some(0.0));
    assert_eq!(clock.frame, 1.0);

    clock.set_halt(0, 0xff);
    clock.run(1.0);
    assert_eq!(clock.evaluated_frame(), Some(1.0));
    assert_eq!(clock.frame, 2.0);
    clock.detach();
    assert_eq!(clock.evaluated_frame(), None);
}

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

#[test]
fn detach_zeroes_the_record_and_setting_map_restarts_it_at_frame_zero() {
    let mut clock = MapAnimationClock::default();
    clock.setting_map();
    for _ in 0..100 {
        clock.run(1.0);
    }
    assert_eq!(clock.frame, 100.0);

    clock.detach();
    assert_eq!(clock.frame, 0.0);
    assert_eq!(clock.speed, 0.0);
    assert!(!clock.settled);
    clock.run(1.0);
    assert_eq!(clock.frame, 0.0);

    clock.setting_map();
    clock.run(1.0);
    assert_eq!(clock.evaluated_frame(), Some(0.0));
    assert_eq!(clock.frame, 1.0);
}

#[test]
fn the_halt_byte_follows_set_halt_flags_own_arithmetic() {
    let mut clock = MapAnimationClock::default();
    clock.set_halt(HALT_SCRIPT, HALT_SCRIPT);
    assert_eq!(clock.halt_byte(), HALT_SCRIPT);
    clock.set_halt(HALT_SCENE_ENVIRONMENT, HALT_SCENE_ENVIRONMENT);
    assert_eq!(clock.halt_byte(), HALT_SCRIPT | HALT_SCENE_ENVIRONMENT);

    clock.set_halt(0, HALT_SCRIPT);
    assert_eq!(clock.halt_byte(), HALT_SCENE_ENVIRONMENT);
}
