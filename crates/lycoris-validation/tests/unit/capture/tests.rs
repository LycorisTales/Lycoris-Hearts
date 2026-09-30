use super::*;

fn gate_report() -> CaptureReport {
    CaptureReport {
        schema: CAPTURE_SCHEMA.to_owned(),
        backend: "Dx12".to_owned(),
        adapter: "test adapter".to_owned(),
        driver: None,
        width: GATE_WIDTH,
        height: GATE_HEIGHT,
        sample_count: GATE_SAMPLE_COUNT,
        source: "usa_release".to_owned(),
        source_revision_sha256: "0".repeat(64),
        build: GameBuild::Usa,
        model: "1585#0.1/1~0".to_owned(),
        model_package_sha256: "1".repeat(64),
        camera: CaptureCamera {
            yaw: 30.0,
            pitch: 0.0,
            zoom: 1.0,
        },
        timestamp_unix_seconds: 1_757_116_800,
        timestamp_utc: rfc3339_utc(1_757_116_800),
        png_path: "model-1585-dx12.png".to_owned(),
        png_bytes: 37326,
        png_sha256: "2".repeat(64),
        reduced_effects: Vec::new(),
        notes: Vec::new(),
    }
}

#[test]
fn a_complete_gate_configuration_is_eligible() -> io::Result<()> {
    assert!(gate_report().gate_eligibility().is_empty());
    Ok(())
}

#[test]
fn a_reduced_sample_count_or_effect_disqualifies_the_capture() -> io::Result<()> {
    let mut reduced = gate_report();
    reduced.sample_count = 1;
    let reasons = reduced.gate_eligibility();
    assert_eq!(reasons.len(), 1);
    assert!(
        reasons
            .first()
            .is_some_and(|reason| reason.contains("1x MSAA"))
    );

    let mut dropped = gate_report();
    dropped.reduced_effects = vec!["stencil shadow pass".to_owned()];
    assert!(!dropped.gate_eligible());
    assert!(
        dropped
            .gate_eligibility()
            .first()
            .is_some_and(|reason| reason.contains("stencil shadow pass"))
    );

    let mut small = gate_report();
    small.width = 640;
    small.height = 360;
    assert!(
        small
            .gate_eligibility()
            .iter()
            .any(|reason| reason.contains("640x360"))
    );
    Ok(())
}

#[test]
fn an_unidentified_picture_is_not_eligible() -> io::Result<()> {
    let mut report = gate_report();
    report.png_sha256 = String::new();
    report.model_package_sha256 = "short".to_owned();
    assert_eq!(report.gate_eligibility().len(), 2);
    Ok(())
}

#[test]
fn the_report_round_trips_through_json() -> io::Result<()> {
    let report = gate_report();
    let json = serde_json::to_vec(&report).map_err(io::Error::other)?;
    let back: CaptureReport = serde_json::from_slice(&json).map_err(io::Error::other)?;
    assert_eq!(back, report);
    Ok(())
}

#[test]
fn utc_rendering_matches_known_instants() -> io::Result<()> {
    assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(rfc3339_utc(951_868_800), "2000-03-01T00:00:00Z");
    assert_eq!(rfc3339_utc(1_757_116_800), "2025-09-06T00:00:00Z");
    assert_eq!(rfc3339_utc(1_757_203_199), "2025-09-06T23:59:59Z");
    Ok(())
}
