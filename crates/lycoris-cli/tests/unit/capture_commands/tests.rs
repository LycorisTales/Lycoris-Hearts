use super::*;
use lycoris_validation::image::Rgba8;

/// Per-invocation scratch directory: process id plus a name, so two runs of
/// the suite never share an output path.
fn scratch(name: &str) -> io::Result<std::path::PathBuf> {
    let directory = std::env::temp_dir().join(format!(
        "lycoris_capture_commands_{}_{name}",
        std::process::id()
    ));
    if directory.exists() {
        std::fs::remove_dir_all(&directory)?;
    }
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

#[test]
fn compare_then_enforce_passes_on_an_identical_pair() -> io::Result<()> {
    let directory = scratch("identical")?;
    let image = Rgba8::filled(64, 36, [20, 30, 40, 255])?;
    let expected = directory.join("expected.png");
    let actual = directory.join("actual.png");
    image.save(&expected)?;
    image.save(&actual)?;
    let report = directory.join("report.json");
    let heatmap = directory.join("heatmap.png");
    compare(
        &expected,
        &actual,
        &report,
        Some(&heatmap),
        None,
        SCALE_POLICY_NONE,
    )?;
    assert!(heatmap.is_file());
    enforce(&report).map_err(|error| io::Error::other(error.to_string()))?;
    // The report path is per-invocation and never reused.
    assert!(compare(&expected, &actual, &report, None, None, SCALE_POLICY_NONE).is_err());
    std::fs::remove_dir_all(&directory)
}

#[test]
fn a_mask_excludes_its_rectangles_and_the_report_counts_them() -> io::Result<()> {
    let directory = scratch("masked")?;
    let expected_image = Rgba8::filled(64, 32, [20, 30, 40, 255])?;
    let mut actual_image = expected_image.clone();
    for y in 0..8 {
        for x in 0..16 {
            actual_image.set_pixel(x, y, [220, 30, 40, 255])?;
        }
    }
    let expected = directory.join("expected.png");
    let actual = directory.join("actual.png");
    expected_image.save(&expected)?;
    actual_image.save(&actual)?;

    // Without the mask the difference fails the gate.
    let open = directory.join("open.json");
    compare(&expected, &actual, &open, None, None, SCALE_POLICY_NONE)?;
    assert!(enforce(&open).is_err());

    let mask_path = directory.join("hud.mask.json");
    std::fs::write(
        &mask_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": "lycoris.image.mask.v1",
            "note": "the differing corner",
            "regions": [{
                "name": "corner", "frame": [64, 32],
                "x": 0, "y": 0, "width": 16, "height": 8,
                "note": "synthetic"
            }]
        }))
        .map_err(io::Error::other)?,
    )?;
    let masked = directory.join("masked.json");
    compare(
        &expected,
        &actual,
        &masked,
        None,
        Some(&mask_path),
        SCALE_POLICY_NONE,
    )?;
    let loaded = gate::GateReport::load(&masked)?;
    assert_eq!(loaded.image.masked_pixels, 128);
    assert_eq!(loaded.image.differing_pixels, 0);
    assert_eq!(
        loaded.image.mask_note.as_deref(),
        Some("the differing corner")
    );
    enforce(&masked).map_err(|error| io::Error::other(error.to_string()))?;
    std::fs::remove_dir_all(&directory)
}

#[test]
fn differing_sizes_and_unknown_scale_policies_are_refused() -> io::Result<()> {
    let directory = scratch("scale")?;
    let expected = directory.join("expected.png");
    let actual = directory.join("actual.png");
    Rgba8::filled(640, 448, [0, 0, 0, 255])?.save(&expected)?;
    Rgba8::filled(640, 224, [0, 0, 0, 255])?.save(&actual)?;
    let report = directory.join("report.json");
    let mismatch = compare(&expected, &actual, &report, None, None, SCALE_POLICY_NONE)
        .err()
        .ok_or_else(|| io::Error::other("a size mismatch must be refused"))?
        .to_string();
    assert!(mismatch.contains("image_size_mismatch"));
    assert!(mismatch.contains("console's own size"));
    assert!(!report.exists());

    let unknown = compare(&expected, &expected, &report, None, None, "fit")
        .err()
        .ok_or_else(|| io::Error::other("an unknown scale policy must be refused"))?
        .to_string();
    assert!(unknown.contains("scale_policy_unknown"));
    assert!(!report.exists());
    std::fs::remove_dir_all(&directory)
}

#[test]
fn enforce_fails_and_names_the_measure_when_a_picture_diverges() -> io::Result<()> {
    let directory = scratch("diverged")?;
    let expected_image = Rgba8::filled(64, 36, [20, 30, 40, 255])?;
    let actual_image = Rgba8::filled(64, 36, [24, 30, 40, 255])?;
    let expected = directory.join("expected.png");
    let actual = directory.join("actual.png");
    expected_image.save(&expected)?;
    actual_image.save(&actual)?;
    let report = directory.join("report.json");
    compare(&expected, &actual, &report, None, None, SCALE_POLICY_NONE)?;
    let failure = enforce(&report)
        .err()
        .ok_or_else(|| io::Error::other("a diverged pair must fail the gate"))?
        .to_string();
    assert!(failure.contains("capture_gate_failed"));
    let loaded = gate::GateReport::load(&report)?;
    // Red moves by 4 on every pixel: MAE = 4/3 over the pooled RGB samples.
    assert!((loaded.image.mae - 4.0 / 3.0).abs() < 1e-12);
    assert_eq!(loaded.image.p99, 4);
    assert_eq!(loaded.reasons.len(), 2);
    std::fs::remove_dir_all(&directory)
}

#[test]
fn a_missing_input_fails_by_path() -> io::Result<()> {
    let directory = scratch("missing")?;
    let report = directory.join("report.json");
    let error = compare(
        &directory.join("absent.png"),
        &directory.join("absent.png"),
        &report,
        None,
        None,
        SCALE_POLICY_NONE,
    )
    .err()
    .ok_or_else(|| io::Error::other("a missing input must fail"))?;
    assert!(error.to_string().contains("absent.png"));
    assert!(!report.exists());
    std::fs::remove_dir_all(&directory)
}
