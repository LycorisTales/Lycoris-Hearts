use super::*;
use lycoris_validation::correspondence::DEFAULT_WINDOW_RADIUS;

fn game_data() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from)
}

fn captures() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_CAPTURE_FIXTURES").map(std::path::PathBuf::from)
}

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

/// The wave-1 pair end to end: landmarks from the render crate's scene
/// build, the capture path's own inspection camera, and both producers over
/// the two checked-in captures. DX12 and Vulkan were rendered from the same
/// transform, so the matrix-space answer must be exactly zero; they are also
/// byte-identical, so the image-space answer must be too. What the test
/// actually proves is that a measurement happened: the correspondence count
/// is asserted non-zero on both sides.
#[test]
fn the_wave_one_captures_measure_zero_displacement_on_real_landmarks() -> io::Result<()> {
    let (Some(source), Some(directory)) = (game_data(), captures()) else {
        return Ok(());
    };
    let dx12 = directory.join("model-1209-dx12.png");
    let vulkan = directory.join("model-1209-vulkan.png");
    if !source.is_dir() || !dx12.is_file() || !vulkan.is_file() {
        println!(
            "skipped: {} or the wave-1 1209 captures are absent; no real-asset displacement was measured",
            source.display()
        );
        return Ok(());
    }
    let model = "1209#0.1/1~0";
    let opened = open_source(&source, DEFAULT_READ_LIMIT).map_err(io::Error::other)?;
    let address = model.parse().map_err(io::Error::other)?;
    let package = vfs::Vfs::new(opened.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let scene = scene_landmarks(&package, model)?;
    assert!(
        scene.set.landmarks.len() >= 2,
        "the scene build produced {} landmarks",
        scene.set.landmarks.len()
    );
    let reference = correspondence::inspection_camera(
        "dx12",
        InspectionCamera::default(),
        scene.centre,
        scene.extent,
        lycoris_validation::capture::GATE_WIDTH,
        lycoris_validation::capture::GATE_HEIGHT,
    )?;
    let mut candidate = reference.clone();
    candidate.label = "vulkan".to_owned();
    let expected = lycoris_validation::image::Rgba8::load(&dx12)?;
    let actual = lycoris_validation::image::Rgba8::load(&vulkan)?;
    let measurement = correspondence::measure(
        &scene.set,
        &reference,
        &candidate,
        Some((&expected, &actual)),
        DEFAULT_WINDOW_RADIUS,
    )?;
    print_report(&measurement);
    assert!(measurement.matrix_space.points > 0);
    assert_eq!(measurement.matrix_space.max_pixels, 0.0);
    assert_eq!(measurement.matrix_space.over_tolerance, 0);
    let image = measurement
        .image_space
        .as_ref()
        .ok_or_else(|| io::Error::other("no landmark was located in the wave-1 captures"))?;
    assert!(image.points > 0);
    assert_eq!(image.max_pixels, 0.0);
    assert!(measurement.within_tolerance());

    let directory = scratch("wave1")?;
    let path = directory.join("displacement.json");
    measurement.save(&path)?;
    let back = DisplacementMeasurement::load(&path)?;
    assert_eq!(back.matrix_space, measurement.matrix_space);
    assert_eq!(back.image_space, measurement.image_space);
    assert_eq!(
        back.matrix_correspondences.paired.len(),
        measurement.matrix_correspondences.paired.len()
    );
    for (loaded, original) in back
        .matrix_correspondences
        .points
        .iter()
        .zip(&measurement.matrix_correspondences.points)
    {
        for axis in 0..2 {
            assert!((loaded.expected[axis] - original.expected[axis]).abs() < 1e-9);
            assert!((loaded.actual[axis] - original.actual[axis]).abs() < 1e-9);
        }
    }
    std::fs::remove_dir_all(&directory)
}

/// The export command writes both files, refuses to overwrite either, and
/// the camera it writes frames the model the capture path would frame.
#[test]
fn the_export_writes_landmarks_and_a_camera_without_overwriting() -> io::Result<()> {
    let Some(source) = game_data() else {
        return Ok(());
    };
    if !source.is_dir() {
        println!("skipped: {} is absent", source.display());
        return Ok(());
    }
    let directory = scratch("export")?;
    let landmarks = directory.join("landmarks.json");
    let camera = directory.join("camera.json");
    let args = LandmarkArgs {
        game_path: source,
        model: "1209#0.1/1~0".to_owned(),
        output: landmarks.clone(),
        camera_output: Some(camera.clone()),
        yaw: 30.0,
        pitch: 0.0,
        zoom: 1.0,
        capture_size: vec![
            lycoris_validation::capture::GATE_WIDTH,
            lycoris_validation::capture::GATE_HEIGHT,
        ],
    };
    export_landmarks(&args).map_err(|error| io::Error::other(error.to_string()))?;
    let loaded = LandmarkSet::load(&landmarks)?;
    assert_eq!(loaded.model.as_deref(), Some("1209#0.1/1~0"));
    assert!(!loaded.landmarks.is_empty());
    let loaded_camera = CameraDescription::load(&camera)?;
    assert_eq!(loaded_camera.width, lycoris_validation::capture::GATE_WIDTH);
    // A second run into the same directory must refuse, not silently reuse.
    assert!(export_landmarks(&args).is_err());
    std::fs::remove_dir_all(&directory)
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
