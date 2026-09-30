use super::*;

/// An orthographic camera over a 1280x720 viewport, with an optional NDC
/// translation so a known sub-pixel shift can be constructed exactly.
fn shifted(label: &str, ndc_offset: [f64; 2]) -> CameraDescription {
    let mut projection = [[0.0; 4]; 4];
    projection[0][0] = 1.0;
    projection[1][1] = 1.0;
    projection[2][2] = 1.0;
    projection[0][3] = ndc_offset[0];
    projection[1][3] = ndc_offset[1];
    projection[3][3] = 1.0;
    CameraDescription {
        schema: CAMERA_SCHEMA.to_owned(),
        label: label.to_owned(),
        width: 1280,
        height: 720,
        view: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        projection,
        notes: Vec::new(),
    }
}

#[test]
fn the_pixel_rule_maps_the_ndc_corners_to_the_picture_corners() -> io::Result<()> {
    assert_eq!(ndc_to_pixel([-1.0, 1.0], 1280, 720), [0.0, 0.0]);
    assert_eq!(ndc_to_pixel([1.0, -1.0], 1280, 720), [1280.0, 720.0]);
    assert_eq!(ndc_to_pixel([0.0, 0.0], 1280, 720), [640.0, 360.0]);
    // NDC +Y is the top of the picture, so a larger y is a smaller row.
    let high = ndc_to_pixel([0.0, 0.5], 1280, 720);
    let low = ndc_to_pixel([0.0, -0.5], 1280, 720);
    assert!(high[1] < low[1]);
    Ok(())
}

#[test]
fn the_inspection_transform_matches_the_app() -> io::Result<()> {
    // The two numbers `lycoris-app/src/inspection_camera.rs` pins in its own
    // test, recomputed here so a change there fails this file.
    let camera = inspection_camera(
        "reference",
        InspectionCamera {
            yaw: 0.0,
            pitch: 0.0,
            zoom: 1.0,
        },
        [10.0, 20.0, 30.0],
        2.0,
        1280,
        720,
    )?;
    let view = transform_point(&camera.view, [10.0, 22.0, 30.0]);
    for (value, expected) in view.iter().zip([0.0, -1.0, 0.0, 1.0]) {
        assert!((value - expected).abs() < 1e-12, "{view:?}");
    }
    let clip = transform_point(&camera.world_to_clip(), [10.0, 20.0, 30.0]);
    for (value, expected) in clip.iter().zip([0.0, 0.0, 0.5, 1.0]) {
        assert!((value - expected).abs() < 1e-12, "{clip:?}");
    }
    // World +Y is down the picture at zero pitch: the game's Y points down.
    let above = project(&camera, "above", [10.0, 22.0, 30.0]);
    let centre = project(&camera, "centre", [10.0, 20.0, 30.0]);
    assert!(above.pixel[1] > centre.pixel[1]);
    assert!(
        inspection_camera("bad", InspectionCamera::default(), [0.0; 3], 0.0, 1280, 720).is_err()
    );
    Ok(())
}

#[test]
fn duplicate_and_empty_landmark_sets_are_refused() -> io::Result<()> {
    let camera = shifted("reference", [0.0, 0.0]);
    assert!(matrix_correspondences(&[], &camera, &camera).is_err());
    let duplicated = [
        Landmark {
            id: "a".to_owned(),
            world: [0.0; 3],
        },
        Landmark {
            id: "a".to_owned(),
            world: [0.1, 0.0, 0.0],
        },
    ];
    assert!(matrix_correspondences(&duplicated, &camera, &camera).is_err());
    Ok(())
}

#[test]
fn a_viewport_mismatch_between_the_two_cameras_is_refused() -> io::Result<()> {
    let reference = shifted("reference", [0.0, 0.0]);
    let mut candidate = shifted("candidate", [0.0, 0.0]);
    candidate.width = 640;
    candidate.height = 360;
    let set = LandmarkSet {
        schema: LANDMARK_SCHEMA.to_owned(),
        model: None,
        producer: None,
        notes: Vec::new(),
        landmarks: vec![Landmark {
            id: "a".to_owned(),
            world: [0.0, 0.0, 0.5],
        }],
    };
    let error = measure(&set, &reference, &candidate, None, DEFAULT_WINDOW_RADIUS)
        .err()
        .ok_or_else(|| io::Error::other("a viewport mismatch must be refused"))?;
    assert!(error.to_string().contains("camera_viewport_mismatch"));
    Ok(())
}

#[test]
fn the_measurement_round_trips_through_json() -> io::Result<()> {
    let reference = shifted("reference", [0.0, 0.0]);
    let set = LandmarkSet {
        schema: LANDMARK_SCHEMA.to_owned(),
        model: Some("1209#0.1/1~0".to_owned()),
        producer: Some("test".to_owned()),
        notes: Vec::new(),
        landmarks: vec![Landmark {
            id: "a".to_owned(),
            world: [0.25, -0.25, 0.5],
        }],
    };
    let measurement = measure(&set, &reference, &reference, None, DEFAULT_WINDOW_RADIUS)?;
    let json = serde_json::to_vec(&measurement).map_err(io::Error::other)?;
    let back: DisplacementMeasurement = serde_json::from_slice(&json).map_err(io::Error::other)?;
    assert_eq!(back, measurement);
    assert!(back.within_tolerance());
    Ok(())
}
