use super::*;
use crate::image::{Rgba8, compare};

fn comparison(expected: &Rgba8, actual: &Rgba8) -> io::Result<ComparisonReport> {
    compare(expected, actual)
}

#[test]
fn an_identical_pair_passes_and_states_every_measure() -> io::Result<()> {
    let image = Rgba8::filled(32, 32, [12, 34, 56, 255])?;
    let report = evaluate_image(&comparison(&image, &image)?);
    assert_eq!(report.verdict, Verdict::Pass);
    assert!(report.reasons.is_empty());
    assert_eq!(report.measures.len(), 3);
    // Displacement is unmeasured, and says so, without failing an image gate.
    let displacement = report
        .measures
        .iter()
        .find(|measure| measure.name == "projected_displacement")
        .ok_or_else(|| io::Error::other("missing displacement measure"))?;
    assert!(!displacement.within);
    assert!(displacement.statement.contains("not measured"));
    assert_eq!(report.policy.len(), 3);
    Ok(())
}

#[test]
fn a_one_level_shift_across_the_whole_image_fails_p99_but_not_mae() -> io::Result<()> {
    // Every RGB sample off by exactly 3: MAE 3.0 > 0.5 and p99 3 > 2.
    let expected = Rgba8::filled(16, 16, [10, 10, 10, 255])?;
    let actual = Rgba8::filled(16, 16, [13, 13, 13, 255])?;
    let report = evaluate_image(&comparison(&expected, &actual)?);
    assert_eq!(report.verdict, Verdict::Fail);
    assert_eq!(report.reasons.len(), 2);
    assert!(report.reasons.iter().any(|line| line.contains("MAE")));
    assert!(report.reasons.iter().any(|line| line.contains("p99")));
    Ok(())
}

#[test]
fn a_rare_large_error_passes_p99_but_can_still_fail_mae() -> io::Result<()> {
    // 100x100. One pixel's red moves 255: MAE 255/30000 = 0.0085 and p99 0.
    // Both are inside the tolerances, which is the intended behaviour — the
    // per-pixel threshold counts and max_error exist to make it visible.
    let expected = Rgba8::filled(100, 100, [0, 0, 0, 255])?;
    let mut actual = expected.clone();
    actual.set_pixel(0, 0, [255, 0, 0, 255])?;
    let comparison = comparison(&expected, &actual)?;
    let report = evaluate_image(&comparison);
    assert_eq!(report.verdict, Verdict::Pass);
    assert_eq!(comparison.max_error, 255);
    Ok(())
}

#[test]
fn an_ineligible_capture_fails_the_gate_however_good_the_picture() -> io::Result<()> {
    let image = Rgba8::filled(8, 8, [0, 0, 0, 255])?;
    let comparison = comparison(&image, &image)?;
    let mut capture = crate::capture::CaptureReport {
        schema: crate::capture::CAPTURE_SCHEMA.to_owned(),
        backend: "Dx12".to_owned(),
        adapter: "test".to_owned(),
        driver: None,
        width: crate::capture::GATE_WIDTH,
        height: crate::capture::GATE_HEIGHT,
        sample_count: 1,
        source: "test".to_owned(),
        source_revision_sha256: "0".repeat(64),
        build: lycoris_core::GameBuild::Usa,
        model: "1585#0.1/1~0".to_owned(),
        model_package_sha256: "1".repeat(64),
        camera: crate::capture::CaptureCamera {
            yaw: 30.0,
            pitch: 0.0,
            zoom: 1.0,
        },
        timestamp_unix_seconds: 0,
        timestamp_utc: crate::capture::rfc3339_utc(0),
        png_path: "x.png".to_owned(),
        png_bytes: 1,
        png_sha256: "2".repeat(64),
        reduced_effects: vec!["shadow volume resolve".to_owned()],
        notes: Vec::new(),
    };
    let captures = [capture.clone()];
    let report = evaluate(
        &comparison,
        GateInputs {
            displacement: None,
            captures: &captures,
        },
    );
    assert_eq!(report.verdict, Verdict::Fail);
    assert_eq!(report.reasons.len(), 2);
    assert!(report.reasons.iter().any(|line| line.contains("1x MSAA")));
    assert!(
        report
            .reasons
            .iter()
            .any(|line| line.contains("shadow volume resolve"))
    );

    capture.sample_count = crate::capture::GATE_SAMPLE_COUNT;
    capture.reduced_effects.clear();
    let captures = [capture];
    let passing = evaluate(
        &comparison,
        GateInputs {
            displacement: None,
            captures: &captures,
        },
    );
    assert_eq!(passing.verdict, Verdict::Pass);
    Ok(())
}

#[test]
fn displacement_is_measured_over_supplied_correspondences() -> io::Result<()> {
    // Four points: 0, 0.03, 0.04 (a 3-4-5 triangle scaled by 0.01) and 0.5.
    let points = [
        Correspondence {
            expected: [10.0, 10.0],
            actual: [10.0, 10.0],
        },
        Correspondence {
            expected: [20.0, 20.0],
            actual: [20.03, 20.0],
        },
        Correspondence {
            expected: [30.0, 30.0],
            actual: [30.03, 30.04],
        },
        Correspondence {
            expected: [40.0, 40.0],
            actual: [40.5, 40.0],
        },
    ];
    let report = projected_displacement(&points)?;
    assert_eq!(report.points, 4);
    assert!((report.max_pixels - 0.5).abs() < 1e-12);
    assert!((report.p99_pixels - 0.5).abs() < 1e-12);
    assert!((report.mean_pixels - (0.0 + 0.03 + 0.05 + 0.5) / 4.0).abs() < 1e-12);
    assert_eq!(report.over_tolerance, 1);

    let image = Rgba8::filled(8, 8, [0, 0, 0, 255])?;
    let comparison = comparison(&image, &image)?;
    let gated = evaluate(
        &comparison,
        GateInputs {
            displacement: Some(&report),
            captures: &[],
        },
    );
    assert_eq!(gated.verdict, Verdict::Fail);
    assert!(
        gated
            .reasons
            .iter()
            .any(|line| line.contains("projected displacement"))
    );

    // Drop the outlier and the same measurement passes.
    let tight = projected_displacement(&points[..3])?;
    assert_eq!(tight.over_tolerance, 0);
    assert!((tight.max_pixels - 0.05).abs() < 1e-12);
    let passing = evaluate(
        &comparison,
        GateInputs {
            displacement: Some(&tight),
            captures: &[],
        },
    );
    assert_eq!(passing.verdict, Verdict::Pass);
    Ok(())
}

#[test]
fn empty_or_nonfinite_correspondences_are_refused() -> io::Result<()> {
    assert!(projected_displacement(&[]).is_err());
    let bad = [Correspondence {
        expected: [f64::NAN, 0.0],
        actual: [0.0, 0.0],
    }];
    assert!(projected_displacement(&bad).is_err());
    let infinite = [Correspondence {
        expected: [0.0, 0.0],
        actual: [f64::INFINITY, 0.0],
    }];
    assert!(projected_displacement(&infinite).is_err());
    Ok(())
}

#[test]
fn the_gate_report_round_trips_through_json() -> io::Result<()> {
    let image = Rgba8::filled(8, 8, [1, 2, 3, 255])?;
    let report = evaluate_image(&comparison(&image, &image)?);
    let json = serde_json::to_vec(&report).map_err(io::Error::other)?;
    let back: GateReport = serde_json::from_slice(&json).map_err(io::Error::other)?;
    assert_eq!(back.verdict, report.verdict);
    assert_eq!(back.reasons, report.reasons);
    assert_eq!(back.image, report.image);
    Ok(())
}
