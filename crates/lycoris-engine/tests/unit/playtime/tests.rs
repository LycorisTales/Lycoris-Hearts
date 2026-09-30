use super::*;
#[test]
fn checkpoint_retains_fraction_and_native_saturation() {
    let mut clock = PlayTime::new(PlayTime::MAX_SECONDS - 1);
    for _ in 0..59 {
        clock.advance();
    }
    let saved = clock;
    assert_eq!(clock.seconds(), PlayTime::MAX_SECONDS - 1);
    clock.advance();
    assert_eq!(clock.seconds(), PlayTime::MAX_SECONDS);
    for _ in 0..60 {
        clock.advance();
    }
    assert_eq!(clock.seconds(), PlayTime::MAX_SECONDS);
    let mut restored = saved;
    restored.advance();
    assert_eq!(restored, clock);
    let mut above = PlayTime::new(u32::MAX);
    for _ in 0..60 {
        above.advance();
    }
    assert_eq!(above.seconds(), u32::MAX);
}
