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
