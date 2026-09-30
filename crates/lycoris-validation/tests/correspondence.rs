//! The projected-displacement producer, measured against known answers.
//!
//! Every synthetic case here has an answer worked out by hand from the pixel
//! rule in `correspondence`'s module docs, so a failure names the convention
//! that moved rather than a number that drifted. The real-asset case at the end
//! uses explicitly supplied capture fixtures. Missing configured inputs are
//! errors so an incomplete comparison cannot appear to pass.
use lycoris_validation::{
    correspondence::{
        self, CAMERA_SCHEMA, CameraDescription, DEFAULT_WINDOW_RADIUS, LANDMARK_SCHEMA, Landmark,
        LandmarkSet, LandmarkStatus,
    },
    gate::{self, GateInputs},
    image::Rgba8,
};
use std::{io, path::PathBuf};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// An orthographic camera with an explicit NDC translation, so a shift of a
/// known number of pixels can be constructed rather than approximated.
///
/// View is the identity, so a landmark's world coordinates are its NDC before
/// the translation: world `(0, 0, 0.5)` sits at the centre of the picture,
/// inside a `0 <= z <= 1` clip volume.
fn camera(label: &str, ndc_offset: [f64; 3]) -> CameraDescription {
    CameraDescription {
        schema: CAMERA_SCHEMA.to_owned(),
        label: label.to_owned(),
        width: WIDTH,
        height: HEIGHT,
        view: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        projection: [
            [1.0, 0.0, 0.0, ndc_offset[0]],
            [0.0, 1.0, 0.0, ndc_offset[1]],
            [0.0, 0.0, 1.0, ndc_offset[2]],
            [0.0, 0.0, 0.0, 1.0],
        ],
        notes: Vec::new(),
    }
}

/// The NDC translation that moves a point exactly `pixels` to the right.
fn horizontal_shift(pixels: f64) -> [f64; 3] {
    [pixels * 2.0 / f64::from(WIDTH), 0.0, 0.0]
}

fn landmarks(points: &[(&str, [f64; 3])]) -> LandmarkSet {
    LandmarkSet {
        schema: LANDMARK_SCHEMA.to_owned(),
        model: None,
        producer: Some("synthetic fixture".to_owned()),
        notes: Vec::new(),
        landmarks: points
            .iter()
            .map(|(id, world)| Landmark {
                id: (*id).to_owned(),
                world: *world,
            })
            .collect(),
    }
}

fn spread() -> LandmarkSet {
    landmarks(&[
        ("centre", [0.0, 0.0, 0.5]),
        ("upper left", [-0.5, 0.5, 0.5]),
        ("lower right", [0.6, -0.7, 0.5]),
        ("edge", [0.9, 0.0, 0.5]),
    ])
}

#[test]
fn identical_cameras_give_exactly_zero_displacement() -> io::Result<()> {
    let reference = camera("reference", [0.0; 3]);
    let set = spread();
    let measurement = correspondence::measure(
        &set,
        &reference,
        &reference.clone(),
        None,
        DEFAULT_WINDOW_RADIUS,
    )?;
    assert_eq!(measurement.matrix_space.points, 4);
    assert_eq!(measurement.matrix_space.mean_pixels, 0.0);
    assert_eq!(measurement.matrix_space.p99_pixels, 0.0);
    assert_eq!(measurement.matrix_space.max_pixels, 0.0);
    assert_eq!(measurement.matrix_space.over_tolerance, 0);
    assert!(measurement.matrix_correspondences.excluded.is_empty());
    assert!(measurement.within_tolerance());
    // Zero here is a measurement, not an absence: four points were compared.
    assert_eq!(measurement.matrix_correspondences.paired.len(), 4);
    Ok(())
}

#[test]
fn a_five_hundredths_of_a_pixel_shift_is_measured_and_passes() -> io::Result<()> {
    let reference = camera("reference", [0.0; 3]);
    let candidate = camera("candidate", horizontal_shift(0.05));
    let set = spread();
    let measurement =
        correspondence::measure(&set, &reference, &candidate, None, DEFAULT_WINDOW_RADIUS)?;
    assert_eq!(measurement.matrix_space.points, 4);
    for pair in &measurement.matrix_correspondences.paired {
        assert!(
            (pair.pixels - 0.05).abs() < 1e-9,
            "{} moved {} px",
            pair.id,
            pair.pixels
        );
        // The shift is horizontal, so the row must not have moved at all.
        assert_eq!(pair.reference[1], pair.candidate[1]);
    }
    assert!((measurement.matrix_space.max_pixels - 0.05).abs() < 1e-9);
    assert!((measurement.matrix_space.mean_pixels - 0.05).abs() < 1e-9);
    assert_eq!(measurement.matrix_space.over_tolerance, 0);
    assert!(measurement.within_tolerance());

    // And the plan's gate accepts it: 0.05 px is inside the 0.1 px tolerance.
    let flat = Rgba8::filled(8, 8, [0, 0, 0, 255])?;
    let comparison = lycoris_validation::image::compare(&flat, &flat)?;
    let gated = gate::evaluate(
        &comparison,
        GateInputs {
            displacement: Some(&measurement.matrix_space),
            captures: &[],
        },
    );
    assert!(gated.passed(), "{:?}", gated.reasons);
    Ok(())
}

#[test]
fn a_one_pixel_shift_exceeds_the_tolerance_and_fails_the_gate() -> io::Result<()> {
    let reference = camera("reference", [0.0; 3]);
    let candidate = camera("candidate", horizontal_shift(1.0));
    let set = spread();
    let measurement =
        correspondence::measure(&set, &reference, &candidate, None, DEFAULT_WINDOW_RADIUS)?;
    assert!((measurement.matrix_space.max_pixels - 1.0).abs() < 1e-9);
    assert_eq!(measurement.matrix_space.over_tolerance, 4);
    assert!(!measurement.within_tolerance());

    let flat = Rgba8::filled(8, 8, [0, 0, 0, 255])?;
    let comparison = lycoris_validation::image::compare(&flat, &flat)?;
    let gated = gate::evaluate(
        &comparison,
        GateInputs {
            displacement: Some(&measurement.matrix_space),
            captures: &[],
        },
    );
    assert!(!gated.passed());
    assert!(
        gated
            .reasons
            .iter()
            .any(|reason| reason.contains("projected displacement")),
        "{:?}",
        gated.reasons
    );
    Ok(())
}

#[test]
fn off_screen_and_behind_camera_landmarks_are_reported_and_not_counted() -> io::Result<()> {
    let reference = camera("reference", [0.0; 3]);
    let candidate = camera("candidate", horizontal_shift(0.05));
    let set = landmarks(&[
        ("on screen", [0.0, 0.0, 0.5]),
        // NDC x = 2: past the right edge of the clip volume.
        ("right of frame", [2.0, 0.0, 0.5]),
        // NDC y = -1.4: below the bottom edge.
        ("below frame", [0.0, -1.4, 0.5]),
        // NDC z = -0.5: nearer than the near plane, so there is no pixel.
        ("behind the near plane", [0.0, 0.0, -0.5]),
        // NDC z = 1.6: past the far plane.
        ("beyond the far plane", [0.0, 0.0, 1.6]),
    ]);

    let projected = correspondence::project_landmarks(&set.landmarks, &reference)?;
    let status = |id: &str| {
        projected
            .iter()
            .find(|point| point.id == id)
            .map(|point| point.status)
    };
    assert_eq!(status("on screen"), Some(LandmarkStatus::OnScreen));
    assert_eq!(status("right of frame"), Some(LandmarkStatus::OffScreen));
    assert_eq!(status("below frame"), Some(LandmarkStatus::OffScreen));
    assert_eq!(
        status("behind the near plane"),
        Some(LandmarkStatus::BehindCamera)
    );
    assert_eq!(
        status("beyond the far plane"),
        Some(LandmarkStatus::OffScreen)
    );

    let measurement =
        correspondence::measure(&set, &reference, &candidate, None, DEFAULT_WINDOW_RADIUS)?;
    // One of five is counted; the other four are named, not dropped.
    assert_eq!(measurement.matrix_space.points, 1);
    assert_eq!(measurement.matrix_correspondences.excluded.len(), 4);
    for excluded in &measurement.matrix_correspondences.excluded {
        assert!(
            excluded.reason.contains("off_screen") || excluded.reason.contains("behind_camera"),
            "{excluded:?}"
        );
    }
    assert!(
        measurement
            .notes
            .iter()
            .any(|note| note.contains("not usable in both cameras")),
        "{:?}",
        measurement.notes
    );

    // Every landmark unusable is an error, never a displacement of zero.
    let all_gone = landmarks(&[("gone", [4.0, 0.0, 0.5])]);
    let error = correspondence::measure(
        &all_gone,
        &reference,
        &candidate,
        None,
        DEFAULT_WINDOW_RADIUS,
    )
    .err()
    .ok_or_else(|| io::Error::other("a set with no usable landmark must be refused"))?;
    assert!(error.to_string().contains("no_usable_landmarks"));
    Ok(())
}

#[test]
fn y_orientation_is_verified_against_a_synthetic_capture() -> io::Result<()> {
    // A 64x36 picture with a single bright pixel. The window's contrast weights
    // are zero everywhere except that pixel, so the centroid is exactly its
    // centre — which makes the pixel-centre and Y-orientation conventions
    // directly checkable rather than approximately so.
    const W: u32 = 64;
    const H: u32 = 36;
    let bright = (40u32, 8u32);
    let mut picture = Rgba8::filled(W, H, [0, 0, 0, 255])?;
    picture.set_pixel(bright.0, bright.1, [255, 255, 255, 255])?;

    // The NDC position of that pixel's centre, inverted from the pixel rule.
    let ndc_x = (f64::from(bright.0) + 0.5) / f64::from(W) * 2.0 - 1.0;
    let ndc_y = 1.0 - (f64::from(bright.1) + 0.5) / f64::from(H) * 2.0;
    // The pixel is in the top half, so its NDC y must be positive. This is the
    // orientation claim: NDC +Y is the top of the picture, and PNG row 0 is the
    // top row because the capture path copies the texture back without a flip.
    assert!(bright.1 < H / 2);
    assert!(ndc_y > 0.0, "ndc_y {ndc_y}");

    let mut aimed = camera("synthetic", [ndc_x, ndc_y, 0.0]);
    aimed.width = W;
    aimed.height = H;
    let set = landmarks(&[("bright", [0.0, 0.0, 0.5])]);

    let projected = correspondence::project_landmarks(&set.landmarks, &aimed)?;
    let point = projected
        .first()
        .ok_or_else(|| io::Error::other("nothing projected"))?;
    assert_eq!(point.status, LandmarkStatus::OnScreen);
    assert!((point.pixel[0] - (f64::from(bright.0) + 0.5)).abs() < 1e-9);
    assert!((point.pixel[1] - (f64::from(bright.1) + 0.5)).abs() < 1e-9);

    // The image-space producer finds the same place from the pixels alone.
    let measured = correspondence::image_correspondences(
        &projected,
        &picture,
        &picture,
        DEFAULT_WINDOW_RADIUS,
    )?;
    let located = measured
        .measured
        .first()
        .ok_or_else(|| io::Error::other("the bright pixel was not located"))?;
    assert_eq!(located.expected_peak, [bright.0, bright.1]);
    assert_eq!(
        located.expected_centroid,
        [f64::from(bright.0) + 0.5, f64::from(bright.1) + 0.5]
    );
    assert!(located.anchor_residual_pixels < 1e-9);
    assert_eq!(measured.measure()?.max_pixels, 0.0);

    // Move the bright pixel one row DOWN and the measured displacement must be
    // +1 in y. An inverted convention would give -1 and this would fail.
    let mut moved = Rgba8::filled(W, H, [0, 0, 0, 255])?;
    moved.set_pixel(bright.0, bright.1 + 1, [255, 255, 255, 255])?;
    let shifted =
        correspondence::image_correspondences(&projected, &picture, &moved, DEFAULT_WINDOW_RADIUS)?;
    let pair = shifted
        .measured
        .first()
        .ok_or_else(|| io::Error::other("the moved pixel was not located"))?;
    assert_eq!(
        pair.actual_centroid[1] - pair.expected_centroid[1],
        1.0,
        "a pixel drawn one row lower must measure as +1 in y"
    );
    assert_eq!(pair.actual_centroid[0], pair.expected_centroid[0]);
    assert_eq!(shifted.measure()?.max_pixels, 1.0);

    // A landmark on the flat background is reported, not counted as agreement.
    let mut background = camera("background", [-0.5, -0.5, 0.0]);
    background.width = W;
    background.height = H;
    let elsewhere = correspondence::project_landmarks(&set.landmarks, &background)?;
    let flat = correspondence::image_correspondences(
        &elsewhere,
        &picture,
        &picture,
        DEFAULT_WINDOW_RADIUS,
    )?;
    assert!(flat.points.is_empty());
    assert!(
        flat.excluded
            .first()
            .is_some_and(|excluded| excluded.reason.contains("flat_window")),
        "{:?}",
        flat.excluded
    );

    // A landmark whose window would run off the edge is reported too, rather
    // than measured over a truncated window that would bias the centroid.
    let mut corner = camera("corner", [-0.95, -0.95, 0.0]);
    corner.width = W;
    corner.height = H;
    let at_corner = correspondence::project_landmarks(&set.landmarks, &corner)?;
    let clipped = correspondence::image_correspondences(
        &at_corner,
        &picture,
        &picture,
        DEFAULT_WINDOW_RADIUS,
    )?;
    assert!(clipped.points.is_empty());
    assert!(
        clipped
            .excluded
            .first()
            .is_some_and(|excluded| excluded.reason.contains("window_out_of_bounds")),
        "{:?}",
        clipped.excluded
    );
    Ok(())
}

fn captures_directory() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_CAPTURE_FIXTURES").map(PathBuf::from)
}

#[test]
fn the_supplied_dx12_and_vulkan_captures_measure_zero_displacement() -> io::Result<()> {
    let Some(directory) = captures_directory() else {
        return Ok(());
    };
    for model in ["1209", "1585"] {
        let dx12 = directory.join(format!("model-{model}-dx12.png"));
        let vulkan = directory.join(format!("model-{model}-vulkan.png"));
        let landmarks = directory.join(format!("model-{model}-landmarks.json"));
        let camera_path = directory.join(format!("model-{model}-camera.json"));
        let set = LandmarkSet::load(&landmarks)?;
        let mut reference = CameraDescription::load(&camera_path)?;
        reference.label = format!("model {model} dx12");
        let mut candidate = reference.clone();
        candidate.label = format!("model {model} vulkan");
        let expected = Rgba8::load(&dx12)?;
        let actual = Rgba8::load(&vulkan)?;
        assert_eq!(expected.width(), lycoris_validation::capture::GATE_WIDTH);
        assert_eq!(expected.height(), lycoris_validation::capture::GATE_HEIGHT);

        let measurement = correspondence::measure(
            &set,
            &reference,
            &candidate,
            Some((&expected, &actual)),
            DEFAULT_WINDOW_RADIUS,
        )?;
        let matrix = &measurement.matrix_space;
        println!(
            "model {model}: {} of {} landmarks paired, matrix-space max {:.6} px",
            matrix.points,
            set.landmarks.len(),
            matrix.max_pixels
        );
        assert!(matrix.points > 0, "model {model} paired no landmark");
        assert_eq!(matrix.max_pixels, 0.0);
        assert_eq!(matrix.over_tolerance, 0);

        let image = measurement
            .image_space
            .as_ref()
            .ok_or_else(|| io::Error::other(format!("model {model}: no landmark was located")))?;
        let details = measurement
            .image_correspondences
            .as_ref()
            .ok_or_else(|| io::Error::other("image correspondences missing"))?;
        println!(
            "  image space: {} located, {} not located, max {:.6} px",
            image.points,
            details.excluded.len(),
            image.max_pixels
        );
        for excluded in &details.excluded {
            println!("    not located: {} ({})", excluded.id, excluded.reason);
        }
        assert!(image.points > 0, "model {model} located no landmark");
        assert_eq!(image.max_pixels, 0.0);
        assert!(measurement.within_tolerance());
    }
    Ok(())
}
