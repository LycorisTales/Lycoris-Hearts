use super::*;

#[test]
fn interactive_stall_keeps_next_sequential_tick_without_speedup() {
    let mut field = FixedStepClock::new(TickRate::default());
    let mut viewer = field;
    field.advance(Duration::from_secs(4));
    viewer.advance(Duration::from_secs(4));
    assert_eq!(paced_control_due(false, &mut viewer), 240);
    assert_eq!(paced_control_due(true, &mut field), 1);
    assert_eq!(
        field.executed(),
        0,
        "host time correction executes no engine tick"
    );
    field.completed();
    assert_eq!(field.executed(), 1);
    assert_eq!(field.due(), 0);
    assert!(field.until_next() >= Duration::from_millis(16));
    field.advance(Duration::from_millis(17));
    assert_eq!(paced_control_due(true, &mut field), 1);
    field.completed();
    assert_eq!(field.executed(), 2);
    assert_eq!(field.due(), 0);
}

#[test]
fn control_boundaries_preserve_owed_runs_when_debt_is_retained() {
    let mut clock = FixedStepClock::new(TickRate::default());
    clock.advance(Duration::from_secs(4));
    assert_eq!(clock.due(), FixedStepClock::MAX_DEBT_TICKS);
    assert_eq!(control_boundary_batch(false, clock.due()), 240);
    let mut boundaries = 0;
    while clock.due() != 0 {
        assert_eq!(control_boundary_batch(true, clock.due()), 1);
        clock.completed();
        boundaries += 1;
    }
    assert_eq!(boundaries, 240);
    assert_eq!(clock.executed(), 240);
    assert_eq!(clock.debt_ticks(), 0.0);
    assert_eq!(control_boundary_batch(true, 0), 0);
}
