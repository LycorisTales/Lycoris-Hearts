//! The projected-displacement producer, measured against known answers.
//!
//! Every synthetic case here has an answer worked out by hand from the pixel
//! rule in `correspondence`'s module docs, so a failure names the convention
//! that moved rather than a number that drifted.
use lycoris_validation::{
    correspondence::{
        self, CAMERA_SCHEMA, CameraDescription, DEFAULT_WINDOW_RADIUS, LANDMARK_SCHEMA, Landmark,
        LandmarkSet, LandmarkStatus,
    },
    gate::{self, GateInputs},
    image::Rgba8,
};
use std::io;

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
