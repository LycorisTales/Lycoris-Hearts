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
