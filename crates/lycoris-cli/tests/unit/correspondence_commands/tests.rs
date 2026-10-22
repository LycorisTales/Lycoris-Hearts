use super::*;
use lycoris_validation::correspondence::DEFAULT_WINDOW_RADIUS;

/// Per-invocation scratch directory, as `capture_commands` uses.
fn scratch(name: &str) -> io::Result<std::path::PathBuf> {
    let directory = std::env::temp_dir().join(format!(
        "lycoris_correspondence_{}_{name}",
        std::process::id()
    ));
    if directory.exists() {
        std::fs::remove_dir_all(&directory)?;
    }
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

#[test]
fn one_capture_without_the_other_is_refused() -> io::Result<()> {
    let directory = scratch("halfpair")?;
    let landmarks = directory.join("landmarks.json");
    let camera = directory.join("camera.json");
    LandmarkSet {
        schema: correspondence::LANDMARK_SCHEMA.to_owned(),
        model: None,
        producer: Some("test".to_owned()),
        notes: Vec::new(),
        landmarks: vec![Landmark {
            id: "a".to_owned(),
            world: [0.0, 0.0, 0.0],
        }],
    }
    .save(&landmarks)?;
    correspondence::inspection_camera(
        "reference",
        InspectionCamera::default(),
        [0.0; 3],
        1.0,
        1280,
        720,
    )?
    .save(&camera)?;
    let error = displacement(&DisplacementArgs {
        landmarks,
        reference_camera: camera.clone(),
        candidate_camera: camera,
        expected: Some(directory.join("only.png")),
        actual: None,
        report: directory.join("report.json"),
        window_radius: DEFAULT_WINDOW_RADIUS,
    })
    .err()
    .ok_or_else(|| io::Error::other("half a capture pair must be refused"))?
    .to_string();
    assert!(error.contains("capture_pair_incomplete"), "{error}");
    std::fs::remove_dir_all(&directory)
}
