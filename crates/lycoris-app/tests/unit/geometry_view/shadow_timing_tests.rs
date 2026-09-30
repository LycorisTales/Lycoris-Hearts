use super::ShadowPreparationTiming;

#[test]
fn preparation_timing_reports_independent_bounded_windows() {
    let mut log = ShadowPreparationTiming::new();
    for value in 1..120 {
        assert!(log.record(f64::from(value), value == 1).is_none());
    }
    assert_eq!(log.record(120.0, true), Some((60.0, 114.0, 120.0, 2)));
    assert_eq!(log.windows, 1);
    for _ in 0..119 {
        assert!(log.record(0.5, false).is_none());
    }
    assert_eq!(log.record(0.5, false), Some((0.5, 0.5, 0.5, 0)));
    assert_eq!(log.windows, 2);
    assert_eq!(log.count, 0);
}
