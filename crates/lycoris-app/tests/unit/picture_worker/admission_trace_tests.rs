#[test]
fn cache_hit_trace_preserves_first_and_counts_without_a_log_per_actor_run() {
    let mut count = 0;
    let reported: Vec<_> = (1..=20_000)
        .filter(|_| super::admission_trace::sample_repetition(&mut count))
        .collect();
    assert_eq!(count, 20_000);
    assert_eq!(reported, (0..15).map(|bit| 1 << bit).collect::<Vec<_>>());
    count = u64::MAX;
    assert!(!super::admission_trace::sample_repetition(&mut count));
    assert_eq!(count, u64::MAX);
}
