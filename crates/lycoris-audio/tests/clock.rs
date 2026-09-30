use lycoris_audio::clock::{ClockError, SampleClock, tick_to_sample};

#[test]
fn clock_is_deterministic_and_seekable() {
    let mut clock = SampleClock::try_new(48_000).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(clock.sample_rate(), 48_000);
    clock.advance(10).unwrap_or_else(|e| panic!("{e}"));
    clock.seek(800);
    clock.advance(25).unwrap_or_else(|e| panic!("{e}"));
    clock.seek(10);
    assert_eq!(clock.position(), 10);
}

#[test]
fn rational_tick_conversion_floors() {
    assert_eq!(
        tick_to_sample(1, 48_000, 60, 1).unwrap_or_else(|e| panic!("{e}")),
        800
    );
    assert_eq!(
        tick_to_sample(5, 48_000, 60_000, 1001).unwrap_or_else(|e| panic!("{e}")),
        4004
    );
}

#[test]
fn overflow_leaves_clock_unchanged() {
    let mut clock = SampleClock::try_new(1).unwrap_or_else(|e| panic!("{e}"));
    clock.seek(u64::MAX - 1);
    assert_eq!(clock.advance(2), Err(ClockError::Overflow));
    assert_eq!(clock.position(), u64::MAX - 1);
    assert_eq!(SampleClock::try_new(0), Err(ClockError::ZeroSampleRate));
    assert_eq!(
        tick_to_sample(u64::MAX, u32::MAX, 1, 1),
        Err(ClockError::Overflow)
    );
}
