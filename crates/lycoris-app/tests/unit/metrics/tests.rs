use super::*;

#[test]
fn percentile_matches_numpy_linear_interpolation() {
    assert_eq!(percentile(&[10.0, 20.0], 0.95), Some(19.5));
    assert_eq!(percentile(&[12.0], 0.95), Some(12.0));
    assert_eq!(percentile(&[], 0.95), None);
    let mut totals = vec![6.0; 19];
    totals.extend([10.0, 20.0]);
    assert_eq!(percentile(&totals, 0.95), Some(10.0));
}

/// One refusal case: tick tags, per-interval picture cost, Run rows, and
/// the refusal the join must record for them.
type RefusalCase = (
    &'static [i64],
    &'static [Option<f64>],
    &'static [(i64, Option<f64>)],
    Rejection,
);

#[test]
fn incomplete_or_uncalibrated_cannot_pass() -> Result<(), String> {
    let examples: [RefusalCase; 5] = [
        (
            &[0, 1, 1],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.))],
            Rejection::NonconsecutivePicture,
        ),
        (
            &[0, 2, 3],
            &[None, Some(1.), Some(1.)],
            &[(2, Some(1.)), (3, Some(1.))],
            Rejection::NonconsecutivePicture,
        ),
        (
            &[0, 1, 2],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.))],
            Rejection::MissingRun,
        ),
        (
            &[0, 1, 2],
            &[None, None, Some(1.)],
            &[(1, Some(1.)), (2, Some(1.))],
            Rejection::MissingPresenter,
        ),
        (
            &[0, 1, 2],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.)), (1, Some(1.)), (2, Some(1.))],
            Rejection::DuplicateRun,
        ),
    ];
    for (ticks, picture, runs, reason) in examples {
        let report = correlated_cpu_report(
            ticks,
            &[0., 0.001, 0.002],
            picture,
            runs,
            0,
            true,
            COMBINED_BUDGET_MS,
        )?;
        assert!(
            report.rejected.contains_key(&reason),
            "{reason:?} was not recorded: {:?}",
            report.rejected
        );
        assert!(!report.passed);
    }
    let report = correlated_cpu_report(
        &[0, 1],
        &[0., 0.001],
        &[None, Some(1.)],
        &[(1, Some(1.))],
        0,
        false,
        COMBINED_BUDGET_MS,
    )?;
    assert!(report.complete);
    assert!(!report.passed, "an uncalibrated clock cannot pass");
    Ok(())
}

#[test]
fn the_run_and_picture_gate_keeps_every_ported_refusal_rule() -> Result<(), String> {
    // Three tags, two matched intervals, one Run and one picture each: the
    // same matching `correlated_cpu_report` performs, with no GUI lane.
    let report = combined_run_picture_report(
        &[0, 1, 2],
        &[None, Some(1.0), Some(4.0)],
        &[(1, Some(4.0)), (2, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert_eq!(report.matched, 2);
    assert!(report.complete);
    // Summed per interval before the percentile: both totals are 5, so p95 is 5.
    assert_eq!(report.p95_ms, Some(5.0));
    assert!(report.passed);
    // An uncalibrated window cannot pass however good the numbers are.
    let uncalibrated = combined_run_picture_report(
        &[0, 1, 2],
        &[None, Some(1.0), Some(4.0)],
        &[(1, Some(4.0)), (2, Some(1.0))],
        0,
        false,
        COMBINED_BUDGET_MS,
    )?;
    assert!(!uncalibrated.passed);
    // A skipped tick is a refusal, not a reduced denominator.
    let skipped = combined_run_picture_report(
        &[0, 2],
        &[None, Some(1.0)],
        &[(2, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert!(!skipped.complete);
    assert_eq!(
        skipped.rejected.get(&Rejection::NonconsecutivePicture),
        Some(&1)
    );
    Ok(())
}
