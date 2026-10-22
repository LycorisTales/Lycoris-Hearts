use super::*;

#[allow(clippy::approx_constant)]
fn baseline() -> LegacyBaseline {
    LegacyBaseline {
        schema: "legacy-cpu-baseline/1".to_owned(),
        source: "baseline.log".to_owned(),
        producer: "baseline-recorder".to_owned(),
        event: BASELINE_EVENT.to_owned(),
        first_tick: BASELINE_WINDOW.0,
        last_tick: BASELINE_WINDOW.1,
        runs: 2112,
        update: Statistic::new(Some(5.383), Some(7.571)),
        publication: Statistic::new(Some(1.242), Some(1.461)),
        wall_total: Statistic::new(Some(6.626), Some(8.693)),
        picture_preparation: Statistic::new(Some(2.155), Some(4.172)),
        upload_and_submission: Statistic::new(Some(0.952), Some(1.568)),
        simulation_thread_cpu: Statistic::new(Some(6.28), Some(7.42)),
        machine: "reference test machine".to_owned(),
        caveats: vec!["one run".to_owned()],
    }
}

fn measurement(run_mean: f64, run_p95: f64) -> RustMeasurement {
    RustMeasurement {
        event: BASELINE_EVENT.to_owned(),
        backend: "dx12".to_owned(),
        window_name: "legacy_window".to_owned(),
        first_tick: BASELINE_WINDOW.0,
        last_tick: BASELINE_WINDOW.1,
        runs: 2112,
        script_world: Statistic::new(Some(0.10), Some(0.20)),
        animation_dynamics: Statistic::new(Some(0.05), Some(0.10)),
        publication: Statistic::new(Some(0.02), Some(0.04)),
        update_half: Statistic::new(Some(0.15), Some(0.28)),
        run_total: Statistic::new(Some(run_mean), Some(run_p95)),
        picture_preparation: Some(Statistic::new(Some(0.014), Some(0.02))),
        upload_submit: Some(Statistic::new(Some(0.9), Some(1.17))),
        cpu_proxy: "exclusive wall time on the dedicated simulation thread; not thread CPU \
                    time"
            .to_owned(),
        calibrated: true,
        machine: "candidate test machine".to_owned(),
    }
}

#[test]
fn a_different_event_is_refused_rather_than_qualified() {
    let mut wrong = measurement(1.0, 2.0);
    wrong.event = "501/1".to_owned();
    let refusal = compare(&baseline(), &wrong).err();
    assert!(matches!(
        refusal,
        Some(ComparisonRefusal::EventMismatch { .. })
    ));
}

#[test]
fn the_verdict_arithmetic_is_legacy_over_rust_on_matched_statistics()
-> Result<(), ComparisonRefusal> {
    let verdict = compare(&baseline(), &measurement(1.0, 2.0))?;
    // Combined: 6.626 / 1.0 and 8.693 / 2.0.
    assert_eq!(verdict.overall.mean_ratio, Some(6.626));
    assert_eq!(verdict.overall.p95_ratio, Some(8.693 / 2.0));
    assert!(verdict.meets_exit);
    // The halves are matched, not the budget rows.
    let update = &verdict.halves[0];
    assert_eq!(update.legacy.mean_ms, Some(5.383));
    assert_eq!(update.rust.mean_ms, Some(0.15));
    let publication = &verdict.halves[1];
    assert_eq!(publication.legacy.p95_ms, Some(1.461));
    // Picture preparation is present but never a term in a ratio.
    assert!(verdict.picture_preparation_rust.is_some());
    assert!(
        verdict
            .halves
            .iter()
            .all(|half| !half.half.contains("picture"))
    );
    Ok(())
}

#[test]
fn an_uncalibrated_window_cannot_meet_the_exit_however_good_the_ratio()
-> Result<(), ComparisonRefusal> {
    let mut uncalibrated = measurement(0.1, 0.2);
    uncalibrated.calibrated = false;
    let verdict = compare(&baseline(), &uncalibrated)?;
    assert_eq!(verdict.overall.meets_exit, Some(true));
    assert!(!verdict.meets_exit);
    assert!(
        verdict
            .reasons
            .iter()
            .any(|reason| reason.contains("NOT calibrated"))
    );
    Ok(())
}
