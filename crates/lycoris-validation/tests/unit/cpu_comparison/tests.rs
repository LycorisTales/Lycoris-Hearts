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
fn a_ratio_needs_both_sides_and_a_positive_denominator() {
    assert_eq!(ratio(Some(6.0), Some(3.0)), Some(2.0));
    assert_eq!(ratio(Some(6.0), Some(0.0)), None);
    assert_eq!(ratio(None, Some(3.0)), None);
    assert_eq!(ratio(Some(6.0), None), None);
    assert_eq!(ratio(Some(f64::NAN), Some(3.0)), None);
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
fn a_different_window_is_refused_rather_than_qualified() {
    let mut wrong = measurement(1.0, 2.0);
    wrong.last_tick = 599;
    let refusal = compare(&baseline(), &wrong).err();
    match refusal {
        Some(ComparisonRefusal::WindowMismatch { legacy, rust }) => {
            assert_eq!(legacy, (40, 2151));
            assert_eq!(rust, (40, 599));
        }
        other => panic!("expected a window refusal, got {other:?}"),
    }
}

#[test]
fn an_empty_window_is_refused() {
    let mut empty = measurement(1.0, 2.0);
    empty.runs = 0;
    assert!(matches!(
        compare(&baseline(), &empty).err(),
        Some(ComparisonRefusal::NoRuns { .. })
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

#[test]
fn a_ratio_under_two_does_not_meet_the_exit() -> Result<(), ComparisonRefusal> {
    // 6.626 / 4.0 = 1.66x mean; 8.693 / 4.0 = 2.17x p95. Both are required.
    let verdict = compare(&baseline(), &measurement(4.0, 4.0))?;
    assert_eq!(verdict.overall.meets_exit, Some(false));
    assert!(!verdict.meets_exit);
    Ok(())
}

#[test]
fn an_unmeasured_half_never_passes() -> Result<(), ComparisonRefusal> {
    let mut unmeasured = measurement(1.0, 2.0);
    unmeasured.run_total = Statistic::new(None, None);
    let verdict = compare(&baseline(), &unmeasured)?;
    assert_eq!(verdict.overall.meets_exit, None);
    assert!(!verdict.meets_exit);
    Ok(())
}

#[test]
fn baseline_json_preserves_measurements_and_machine_metadata() -> io::Result<()> {
    let expected = baseline();
    let mut value = serde_json::json!({
        "schema": expected.schema,
        "profile": {"event": expected.event},
        "live_per_run_baseline": {
            "source": expected.source,
            "producer": expected.producer,
            "measured_tick_range": [expected.first_tick, expected.last_tick],
            "runs": expected.runs,
            "update_control_and_world": expected.update,
            "publication_capture": expected.publication,
            "wall_total": expected.wall_total,
            "picture_preparation_reported_separately": {"total": expected.picture_preparation},
            "upload_and_submission_reported_separately": {"total": expected.upload_and_submission},
            "simulation_thread_cpu": expected.simulation_thread_cpu,
            "caveats": expected.caveats,
        }
    });
    let parsed = LegacyBaseline::from_json(&value)?;
    assert_eq!(parsed.event, expected.event);
    assert_eq!((parsed.first_tick, parsed.last_tick), BASELINE_WINDOW);
    assert_eq!(parsed.runs, expected.runs);
    assert_eq!(parsed.update, expected.update);
    assert_eq!(parsed.publication, expected.publication);
    assert_eq!(parsed.wall_total, expected.wall_total);
    assert_eq!(parsed.picture_preparation, expected.picture_preparation);
    assert_eq!(parsed.machine, "unspecified");

    value["profile"]["context"] =
        serde_json::json!({"cpu_model": "test processor", "gpu": "test adapter"});
    let parsed = LegacyBaseline::from_json(&value)?;
    let context: serde_json::Value = serde_json::from_str(&parsed.machine)?;
    assert_eq!(context, value["profile"]["context"]);

    value["machine"] = serde_json::json!("explicit reference machine");
    assert_eq!(
        LegacyBaseline::from_json(&value)?.machine,
        "explicit reference machine"
    );
    Ok(())
}
