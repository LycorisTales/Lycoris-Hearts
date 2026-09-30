//! Producing the point correspondences the projected-displacement metric needs.
//!
//! `gate::projected_displacement` measures Euclidean pixel distance over a list
//! of [`gate::Correspondence`]s. This module produces those pairs in matrix
//! space or image space.
//!
//! **Matrix space.** [`matrix_correspondences`] projects a scene's landmark
//! points — node pivots and authored bounding-sphere centres — through two
//! camera descriptions and pairs them by id. It answers "did the transform
//! change?" and is exact: no picture, no sampling, no threshold. This is the
//! camera comparison applies even when the two views use different cameras.
//!
//! **Image space.** [`image_correspondences`] finds each landmark's local
//! intensity peak and centroid in a small window of two actual captures. It
//! answers "did the pixels move?", which is the question a matrix comparison
//! cannot answer at all: two pipelines can agree on every matrix and still
//! rasterise, resolve or clip differently. It is a sampled measurement with
//! stated limits (below), not a second opinion of equal authority.
//!
//! Both halves report what they could not measure. A landmark that is
//! off-screen, behind the near plane, or sitting in a window with no contrast
//! is named in `excluded` with a reason and is **not** counted; the alternative
//! — quietly dropping it — is how a displacement of zero comes to mean "nothing
//! was measured", which `gate::projected_displacement` already refuses for an
//! empty list and which this module refuses one landmark at a time.
//!
//! ## The pixel convention
//!
//! Verified against the capture path, not assumed:
//!
//! 1. `crates/lycoris-app/src/geometry_view.wgsl` sets `@builtin(position)` to
//!    `clip_rows · (point, 1)`, so clip space is `projection · view · world`.
//! 2. `crates/lycoris-app/src/inspection_camera.rs` builds `clip[3] = [0,0,0,1]`,
//!    so `w == 1` on that path; the rule below still divides by `w` so a
//!    perspective camera description works unchanged.
//! 3. wgpu clip space is `-w <= x, y <= w` and `0 <= z <= w`, with NDC `+Y` at
//!    the **top** of the picture.
//! 4. `GeometryView::read_pixels` copies the resolved texture straight into the
//!    readback buffer and `export_png` writes those rows in order, with no
//!    flip. PNG row 0 is therefore framebuffer row 0, which is NDC `y = +1`.
//!
//! So, with `ndc = clip.xyz / clip.w`:
//!
//! ```text
//! pixel_x = (ndc_x * 0.5 + 0.5) * width
//! pixel_y = (0.5 - ndc_y * 0.5) * height
//! ```
//!
//! Pixel `(i, j)` covers `[i, i+1) x [j, j+1)` and its centre is
//! `(i + 0.5, j + 0.5)`. [`ndc_to_pixel`] is that rule and nothing else.
//!
//! The **Y orientation** falls out of it and is pinned by
//! `y_orientation_is_verified_against_a_synthetic_capture` in
//! `tests/correspondence.rs`: increasing NDC y moves *up* the picture, so it
//! moves towards row 0. Note what that means for the inspection camera's world
//! space: its view row 1 is `[sp*sy, -cp, -sp*cy]`, so at zero pitch world `+Y`
//! maps to view/NDC `-Y` and therefore *down* the picture — the game's Y axis
//! points down, and `inspection_camera.rs`'s own test pins exactly that
//! (`view · (10, 22, 30, 1) == (0, -1, 0, 1)` about centre `(10, 20, 30)`).
//! [`inspection_camera`] here reproduces that transform in `f64` and
//! `the_inspection_transform_matches_the_app` re-pins both of its numbers, so
//! a change to the app's camera breaks this module's test rather than silently
//! shifting every measurement.
//!
//! ## Limits
//!
//! - The app builds its matrices in `f32` and the GPU applies them in `f32`.
//!   This module works in `f64`, so a matrix-space displacement is exact for
//!   the descriptions it is given but cannot resolve the pipeline's own
//!   `f32` rounding, which is of order `1e-4` pixels at 1280 wide. Numbers
//!   below that are noise, not agreement.
//! - The image-space window is anchored on the **reference** prediction in both
//!   pictures. A shift comparable to the window radius has already carried the
//!   feature partly out of the window, so it is reported as
//!   `shift_exceeds_window` instead of being reported as a smaller number than
//!   it is. The matrix-space measurement is the one to read in that case.
//! - The image-space number is an **estimator**, not an exact position. It is
//!   exact for an isolated feature inside the window — which is what
//!   `y_orientation_is_verified_against_a_synthetic_capture` pins — and biased
//!   by window truncation on a smooth gradient, where `peak_on_window_border`
//!   is set. It always reports exactly zero for two identical pictures, and it
//!   always detects motion; treat its magnitude as an order, not a calibration.
//! - A flat window cannot be told from an occluded landmark. Both are reported
//!   as `flat_window`, and neither is counted.
//! - A report read back from JSON is not bit-identical to the one written:
//!   `serde_json`'s parser here can be one unit in the last place out, which
//!   `json_reads_back_a_projected_coordinate_to_within_one_ulp` pins. Compare a
//!   loaded report by tolerance, never with `==`.
use crate::{
    gate::{self, Correspondence, DisplacementReport},
    image::Rgba8,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io, path::Path};

/// Identifies the landmark-list shape for consumers; bump on any incompatible
/// change.
pub const LANDMARK_SCHEMA: &str = "lycoris.landmarks.v1";
/// Identifies the camera-description shape for consumers.
pub const CAMERA_SCHEMA: &str = "lycoris.camera_description.v1";
/// Identifies the correspondence-measurement shape for consumers.
pub const CORRESPONDENCE_SCHEMA: &str = "lycoris.correspondence.v1";
/// The inspection projection's fixed aspect, as `inspection_camera.rs` builds
/// it and as `geometry_view::CaptureTarget::validate` enforces. It does **not**
/// follow the capture size: a 640x360 capture uses the same projection.
pub const INSPECTION_ASPECT: (u32, u32) = (1280, 720);
/// `inspection_camera.rs`'s clip scale before zoom and aspect.
pub const INSPECTION_CLIP_SCALE: f64 = 1.8;
/// Default half-width of the image-space search window, in pixels. Nine pixels
/// across: wide enough to hold a resolved edge, narrow enough that a shift over
/// the tolerance leaves it instead of being tracked.
pub const DEFAULT_WINDOW_RADIUS: u32 = 4;

/// A row-major 4x4 matrix, applied as `row · (x, y, z, 1)`, matching
/// `lycoris_assets::skin::MatrixRows` and the WGSL camera uniform.
pub type Matrix = [[f64; 4]; 4];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Landmark {
    /// Stable within one scene, and the only thing the two sides are paired on.
    pub id: String,
    pub world: [f64; 3],
}

/// A named set of landmarks with the provenance needed to trust it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LandmarkSet {
    pub schema: String,
    /// VFS address of the model the landmarks came from, when there is one.
    pub model: Option<String>,
    /// How the points were produced, in words. A landmark list with no stated
    /// producer is a list of numbers.
    pub producer: Option<String>,
    pub notes: Vec<String>,
    pub landmarks: Vec<Landmark>,
}

impl LandmarkSet {
    /// Refuse a set that cannot be paired or projected.
    pub fn validate(&self) -> io::Result<()> {
        if self.schema != LANDMARK_SCHEMA {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "landmark_schema_mismatch: {:?}, expected {LANDMARK_SCHEMA:?}",
                    self.schema
                ),
            ));
        }
        if self.landmarks.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no_landmarks: an empty landmark set is not a measurement",
            ));
        }
        let mut seen = BTreeSet::new();
        for landmark in &self.landmarks {
            if landmark.id.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "empty_landmark_id: landmarks are paired by id",
                ));
            }
            if !seen.insert(landmark.id.as_str()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "duplicate_landmark_id: {:?} appears more than once, so pairing is ambiguous",
                        landmark.id
                    ),
                ));
            }
            if !landmark.world.iter().all(|value| value.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "nonfinite_landmark: {:?} carries {:?}",
                        landmark.id, landmark.world
                    ),
                ));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let value: Self = read_json(path, "landmark set")?;
        value.validate()?;
        Ok(value)
    }

    /// Write as pretty JSON. Never overwrites, for the reason `image::Rgba8`
    /// does not: a shared output path means two runs read each other's work.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json(path, self)
    }
}

/// One side's camera, as the two matrices the capture path actually uploads
/// plus the viewport those matrices are rasterised into.
///
/// `view` and `projection` are kept apart rather than pre-multiplied so a
/// difference can be attributed: the same world seen from a moved eye is a
/// `view` change, a re-derived lens is a `projection` change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraDescription {
    pub schema: String,
    /// Which side this is, in words, for the report and its failures.
    pub label: String,
    pub width: u32,
    pub height: u32,
    /// World to view.
    pub view: Matrix,
    /// View to clip.
    pub projection: Matrix,
    pub notes: Vec<String>,
}

impl CameraDescription {
    /// World to clip: `projection · view`.
    pub fn world_to_clip(&self) -> Matrix {
        multiply(&self.projection, &self.view)
    }

    pub fn validate(&self) -> io::Result<()> {
        if self.schema != CAMERA_SCHEMA {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "camera_schema_mismatch: {:?}, expected {CAMERA_SCHEMA:?}",
                    self.schema
                ),
            ));
        }
        if self.width == 0 || self.height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "camera_viewport_empty: {} is {}x{}",
                    self.label, self.width, self.height
                ),
            ));
        }
        if !self
            .view
            .iter()
            .flatten()
            .chain(self.projection.iter().flatten())
            .all(|value| value.is_finite())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("camera_matrix_nonfinite: {}", self.label),
            ));
        }
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let value: Self = read_json(path, "camera description")?;
        value.validate()?;
        Ok(value)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json(path, self)
    }
}

/// Why a projected landmark is or is not usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandmarkStatus {
    /// Inside the clip volume, so a pixel position exists.
    OnScreen,
    /// Outside the viewport in x or y, or past the far plane.
    OffScreen,
    /// `w <= 0`, or nearer than the near plane. There is no pixel to compare.
    BehindCamera,
    /// A non-finite clip position: the transform, not the point, is wrong.
    Degenerate,
}

impl LandmarkStatus {
    pub fn usable(self) -> bool {
        self == LandmarkStatus::OnScreen
    }
    pub fn reason(self) -> &'static str {
        match self {
            LandmarkStatus::OnScreen => "on_screen",
            LandmarkStatus::OffScreen => "off_screen",
            LandmarkStatus::BehindCamera => "behind_camera",
            LandmarkStatus::Degenerate => "degenerate_clip_position",
        }
    }
}

/// One landmark seen through one camera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Projected {
    pub id: String,
    pub status: LandmarkStatus,
    /// Pixel coordinates under the rule in the module docs. Present whatever
    /// the status, so an off-screen landmark can still be located by eye; only
    /// an `OnScreen` one is ever counted.
    pub pixel: [f64; 2],
    pub ndc: [f64; 3],
    pub clip_w: f64,
}

/// NDC to pixel coordinates. See the module docs; this is the whole rule.
pub fn ndc_to_pixel(ndc: [f64; 2], width: u32, height: u32) -> [f64; 2] {
    [
        (ndc[0] * 0.5 + 0.5) * f64::from(width),
        (0.5 - ndc[1] * 0.5) * f64::from(height),
    ]
}

/// Project one world point through one camera.
pub fn project(camera: &CameraDescription, id: &str, world: [f64; 3]) -> Projected {
    let clip = transform_point(&camera.world_to_clip(), world);
    let degenerate = !clip.iter().all(|value| value.is_finite()) || clip[3] == 0.0;
    if degenerate {
        return Projected {
            id: id.to_owned(),
            status: LandmarkStatus::Degenerate,
            pixel: [f64::NAN, f64::NAN],
            ndc: [f64::NAN; 3],
            clip_w: clip[3],
        };
    }
    let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
    let pixel = ndc_to_pixel([ndc[0], ndc[1]], camera.width, camera.height);
    let status = if clip[3] < 0.0 || ndc[2] < 0.0 {
        LandmarkStatus::BehindCamera
    } else if ndc[0] < -1.0 || ndc[0] > 1.0 || ndc[1] < -1.0 || ndc[1] > 1.0 || ndc[2] > 1.0 {
        LandmarkStatus::OffScreen
    } else {
        LandmarkStatus::OnScreen
    };
    Projected {
        id: id.to_owned(),
        status,
        pixel,
        ndc,
        clip_w: clip[3],
    }
}

/// Project a whole landmark list through one camera, in list order.
pub fn project_landmarks(
    landmarks: &[Landmark],
    camera: &CameraDescription,
) -> io::Result<Vec<Projected>> {
    camera.validate()?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(landmarks.len())
        .map_err(|error| io::Error::other(format!("allocation_failed: {error}")))?;
    for landmark in landmarks {
        if !landmark.world.iter().all(|value| value.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "nonfinite_landmark: {:?} carries {:?}",
                    landmark.id, landmark.world
                ),
            ));
        }
        output.push(project(camera, &landmark.id, landmark.world));
    }
    Ok(output)
}

/// A landmark that was not measured, and why. Never silently dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Excluded {
    pub id: String,
    pub reason: String,
}

/// One measured pair, kept beside the aggregate so a single bad landmark can
/// be named rather than inferred from a maximum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedLandmark {
    pub id: String,
    pub reference: [f64; 2],
    pub candidate: [f64; 2],
    pub pixels: f64,
}

/// Correspondences derived from the two transforms alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatrixCorrespondences {
    pub schema: String,
    pub reference_label: String,
    pub candidate_label: String,
    pub landmarks: u64,
    /// Exactly what `gate::projected_displacement` consumes.
    pub points: Vec<Correspondence>,
    pub paired: Vec<PairedLandmark>,
    pub excluded: Vec<Excluded>,
}

impl MatrixCorrespondences {
    /// Measure at the plan's 0.1-pixel tolerance.
    pub fn measure(&self) -> io::Result<DisplacementReport> {
        gate::projected_displacement(&self.points)
    }
}

/// Project every landmark through both cameras and pair the survivors by id.
///
/// A landmark usable on one side but not the other is excluded and named with
/// both statuses: an object that left the frame is itself a difference, and
/// burying it in a pass would be the failure mode the render-test audit records.
pub fn matrix_correspondences(
    landmarks: &[Landmark],
    reference: &CameraDescription,
    candidate: &CameraDescription,
) -> io::Result<MatrixCorrespondences> {
    if landmarks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no_landmarks: an empty landmark set is not a measurement",
        ));
    }
    let mut seen = BTreeSet::new();
    for landmark in landmarks {
        if !seen.insert(landmark.id.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("duplicate_landmark_id: {:?}", landmark.id),
            ));
        }
    }
    let left = project_landmarks(landmarks, reference)?;
    let right = project_landmarks(landmarks, candidate)?;
    let mut points = Vec::new();
    let mut paired = Vec::new();
    let mut excluded = Vec::new();
    for (one, two) in left.iter().zip(&right) {
        if one.status.usable() && two.status.usable() {
            let dx = two.pixel[0] - one.pixel[0];
            let dy = two.pixel[1] - one.pixel[1];
            points.push(Correspondence {
                expected: one.pixel,
                actual: two.pixel,
            });
            paired.push(PairedLandmark {
                id: one.id.clone(),
                reference: one.pixel,
                candidate: two.pixel,
                pixels: dx.hypot(dy),
            });
        } else {
            excluded.push(Excluded {
                id: one.id.clone(),
                reason: format!(
                    "{} in {}, {} in {}",
                    one.status.reason(),
                    reference.label,
                    two.status.reason(),
                    candidate.label
                ),
            });
        }
    }
    Ok(MatrixCorrespondences {
        schema: CORRESPONDENCE_SCHEMA.to_owned(),
        reference_label: reference.label.clone(),
        candidate_label: candidate.label.clone(),
        landmarks: landmarks.len() as u64,
        points,
        paired,
        excluded,
    })
}

/// One landmark measured on actual pixels, in both pictures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageLandmark {
    pub id: String,
    /// The reference-predicted pixel both windows are centred on.
    pub anchor: [f64; 2],
    pub expected_centroid: [f64; 2],
    pub actual_centroid: [f64; 2],
    /// Brightest sample in each window, as integer pixel coordinates.
    pub expected_peak: [u32; 2],
    pub actual_peak: [u32; 2],
    /// The brightest sample sits on the window's edge, so the window is on a
    /// slope rather than over an isolated feature. The centroid still tracks a
    /// shift; its absolute position is a property of the window, not of a
    /// feature, so this flag is a diagnostic rather than a disqualification.
    pub peak_on_window_border: bool,
    /// Distance from the anchor to the expected picture's own centroid. Not
    /// part of the gate: it says how well the landmark names a visible feature,
    /// which is a property of the landmark, not of the migration.
    pub anchor_residual_pixels: f64,
    pub pixels: f64,
}

/// Correspondences measured on two captures rather than on two transforms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageCorrespondences {
    pub schema: String,
    pub window_radius: u32,
    pub width: u32,
    pub height: u32,
    pub points: Vec<Correspondence>,
    pub measured: Vec<ImageLandmark>,
    pub excluded: Vec<Excluded>,
    /// The method, carried in the report so a reader need not find this file.
    pub method: String,
}

impl ImageCorrespondences {
    pub fn measure(&self) -> io::Result<DisplacementReport> {
        gate::projected_displacement(&self.points)
    }
}

/// The window measurement, stated once so both pictures use the same words.
const METHOD: &str = concat!(
    "Around the reference-predicted pixel of each landmark, take a square window of ",
    "2*radius+1 pixels. Score each sample by R+G+B on the 0..765 scale, subtract the ",
    "window minimum, and take the weighted centroid of the pixel centres. The window is ",
    "anchored at the same place in both pictures, so the centroid difference is the shift ",
    "of the pixels themselves. A window that leaves the image, a window with no contrast ",
    "(occluded, background, or a genuinely uniform surface — these are not distinguished), ",
    "and a shift larger than the window radius are reported and not counted."
);

/// Measure each landmark's local peak and centroid in two captures.
///
/// `projected` is the **reference** projection; its pixels anchor both windows.
/// Pass the output of [`project_landmarks`] for the reference camera.
pub fn image_correspondences(
    projected: &[Projected],
    expected: &Rgba8,
    actual: &Rgba8,
    window_radius: u32,
) -> io::Result<ImageCorrespondences> {
    if expected.width() != actual.width() || expected.height() != actual.height() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "image_size_mismatch: expected {}x{}, actual {}x{}; matched fixtures are never resampled to compare",
                expected.width(),
                expected.height(),
                actual.width(),
                actual.height()
            ),
        ));
    }
    if window_radius == 0 || window_radius > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("window_radius_out_of_range: {window_radius}"),
        ));
    }
    if projected.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no_landmarks: an empty landmark set is not a measurement",
        ));
    }
    let mut points = Vec::new();
    let mut measured = Vec::new();
    let mut excluded = Vec::new();
    for landmark in projected {
        if !landmark.status.usable() {
            excluded.push(Excluded {
                id: landmark.id.clone(),
                reason: landmark.status.reason().to_owned(),
            });
            continue;
        }
        let (left, right) = match (
            window(expected, landmark.pixel, window_radius),
            window(actual, landmark.pixel, window_radius),
        ) {
            (Ok(left), Ok(right)) => (left, right),
            (Err(reason), _) => {
                excluded.push(Excluded {
                    id: landmark.id.clone(),
                    reason: format!("expected picture: {reason}"),
                });
                continue;
            }
            (_, Err(reason)) => {
                excluded.push(Excluded {
                    id: landmark.id.clone(),
                    reason: format!("actual picture: {reason}"),
                });
                continue;
            }
        };
        let dx = right.centroid[0] - left.centroid[0];
        let dy = right.centroid[1] - left.centroid[1];
        let pixels = dx.hypot(dy);
        // Both windows sit at the same place, so a shift comparable to the
        // window has already carried the feature partly out of it and the
        // number would understate the truth. Say so rather than report it.
        if pixels > f64::from(window_radius) {
            excluded.push(Excluded {
                id: landmark.id.clone(),
                reason: format!(
                    "shift_exceeds_window: the centroids are {pixels:.6} px apart, more than the {window_radius}-pixel window radius, so the anchored window understates the shift; the matrix-space measurement is the one to read"
                ),
            });
            continue;
        }
        points.push(Correspondence {
            expected: left.centroid,
            actual: right.centroid,
        });
        measured.push(ImageLandmark {
            id: landmark.id.clone(),
            anchor: landmark.pixel,
            expected_centroid: left.centroid,
            actual_centroid: right.centroid,
            expected_peak: left.peak,
            actual_peak: right.peak,
            peak_on_window_border: left.peak_on_border || right.peak_on_border,
            anchor_residual_pixels: (left.centroid[0] - landmark.pixel[0])
                .hypot(left.centroid[1] - landmark.pixel[1]),
            pixels,
        });
    }
    Ok(ImageCorrespondences {
        schema: CORRESPONDENCE_SCHEMA.to_owned(),
        window_radius,
        width: expected.width(),
        height: expected.height(),
        points,
        measured,
        excluded,
        method: METHOD.to_owned(),
    })
}

/// One window's peak and contrast-weighted centroid.
struct Window {
    peak: [u32; 2],
    peak_on_border: bool,
    centroid: [f64; 2],
}

/// Measure one window, or say why it cannot be measured.
fn window(image: &Rgba8, anchor: [f64; 2], radius: u32) -> Result<Window, String> {
    // The anchor is a continuous position; the window is centred on the pixel
    // containing it. `floor` rather than `round` so the pixel that owns the
    // position is the pixel chosen, and the last column/row cannot be stepped
    // past by an anchor sitting exactly on the far edge.
    let centre_x = anchor[0].floor();
    let centre_y = anchor[1].floor();
    if !centre_x.is_finite() || !centre_y.is_finite() || centre_x < 0.0 || centre_y < 0.0 {
        return Err(format!("anchor_outside_image: {anchor:?}"));
    }
    let centre_x = (centre_x as u32).min(image.width().saturating_sub(1));
    let centre_y = (centre_y as u32).min(image.height().saturating_sub(1));
    let (Some(x0), Some(y0)) = (centre_x.checked_sub(radius), centre_y.checked_sub(radius)) else {
        return Err(format!(
            "window_out_of_bounds: a {}-pixel radius around ({centre_x}, {centre_y}) leaves the image",
            radius
        ));
    };
    let (x1, y1) = (centre_x + radius, centre_y + radius);
    if x1 >= image.width() || y1 >= image.height() {
        return Err(format!(
            "window_out_of_bounds: a {radius}-pixel radius around ({centre_x}, {centre_y}) leaves the {}x{} image",
            image.width(),
            image.height()
        ));
    }
    let sample = |x: u32, y: u32| -> Result<f64, String> {
        let pixel = image
            .pixel(x, y)
            .ok_or_else(|| format!("pixel_unreadable: ({x}, {y})"))?;
        Ok(f64::from(pixel[0]) + f64::from(pixel[1]) + f64::from(pixel[2]))
    };
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    let mut peak = [centre_x, centre_y];
    let mut peak_value = f64::NEG_INFINITY;
    let mut peak_distance = f64::INFINITY;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let value = sample(x, y)?;
            minimum = minimum.min(value);
            maximum = maximum.max(value);
            let distance = (f64::from(x) + 0.5 - anchor[0]).hypot(f64::from(y) + 0.5 - anchor[1]);
            // Ties go to the sample nearest the anchor, then to the lowest row
            // and column, so the peak is a function of the pixels alone.
            if value > peak_value || (value == peak_value && distance < peak_distance) {
                peak_value = value;
                peak_distance = distance;
                peak = [x, y];
            }
        }
    }
    if maximum <= minimum || !maximum.is_finite() {
        return Err(format!(
            "flat_window: every sample in the {}x{} window is {minimum}, so no feature can be located (occluded, background, or a uniform surface — this method does not distinguish them)",
            radius * 2 + 1,
            radius * 2 + 1
        ));
    }
    // A peak on the edge means the window is on a slope rather than over an
    // isolated feature. Recorded, not refused: the centroid of an anchored
    // window still moves with the pixels, and refusing every sloped window
    // would throw away most of a smoothly shaded model.
    let peak_on_border = peak[0] == x0 || peak[0] == x1 || peak[1] == y0 || peak[1] == y1;
    let mut weight = 0.0;
    let mut sum = [0.0, 0.0];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let value = sample(x, y)? - minimum;
            weight += value;
            sum[0] += value * (f64::from(x) + 0.5);
            sum[1] += value * (f64::from(y) + 0.5);
        }
    }
    if weight <= 0.0 || !weight.is_finite() {
        return Err("flat_window: the contrast weights sum to zero".to_owned());
    }
    Ok(Window {
        peak,
        peak_on_border,
        centroid: [sum[0] / weight, sum[1] / weight],
    })
}

/// The whole measurement, in the shape a report file carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplacementMeasurement {
    pub schema: String,
    pub model: Option<String>,
    pub landmark_producer: Option<String>,
    pub reference: CameraDescription,
    pub candidate: CameraDescription,
    /// The plan's tolerance, restated so the file stands alone.
    pub tolerance_pixels: f64,
    /// Always present: the transforms can always be compared.
    pub matrix_space: DisplacementReport,
    pub matrix_correspondences: MatrixCorrespondences,
    /// Present only when two captures were supplied.
    pub image_space: Option<DisplacementReport>,
    pub image_correspondences: Option<ImageCorrespondences>,
    pub notes: Vec<String>,
}

impl DisplacementMeasurement {
    /// True when every measurement taken is inside the plan's tolerance. A
    /// measurement that was not taken is not a pass and is not counted here;
    /// `gate::evaluate` is what decides, and it is given `matrix_space`.
    pub fn within_tolerance(&self) -> bool {
        self.matrix_space.max_pixels <= gate::MAX_PROJECTED_DISPLACEMENT_PIXELS
            && self
                .image_space
                .as_ref()
                .is_none_or(|report| report.max_pixels <= gate::MAX_PROJECTED_DISPLACEMENT_PIXELS)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json(path, self)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        read_json(path, "displacement measurement")
    }
}

/// Build the whole measurement from landmarks, two cameras and an optional pair
/// of captures.
pub fn measure(
    landmarks: &LandmarkSet,
    reference: &CameraDescription,
    candidate: &CameraDescription,
    captures: Option<(&Rgba8, &Rgba8)>,
    window_radius: u32,
) -> io::Result<DisplacementMeasurement> {
    landmarks.validate()?;
    reference.validate()?;
    candidate.validate()?;
    let mut notes = Vec::new();
    if reference.width != candidate.width || reference.height != candidate.height {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "camera_viewport_mismatch: {} is {}x{} and {} is {}x{}; a displacement in pixels is meaningless across two viewport sizes",
                reference.label,
                reference.width,
                reference.height,
                candidate.label,
                candidate.width,
                candidate.height
            ),
        ));
    }
    let matrix = matrix_correspondences(&landmarks.landmarks, reference, candidate)?;
    if matrix.points.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "no_usable_landmarks: all {} landmarks were excluded ({} reasons recorded); a displacement of zero here would mean nothing was measured",
                landmarks.landmarks.len(),
                matrix.excluded.len()
            ),
        ));
    }
    let matrix_space = matrix.measure()?;
    if !matrix.excluded.is_empty() {
        notes.push(format!(
            "{} of {} landmarks were not usable in both cameras and are listed in matrix_correspondences.excluded",
            matrix.excluded.len(),
            landmarks.landmarks.len()
        ));
    }
    let (image_space, image) = match captures {
        Some((expected, actual)) => {
            if expected.width() != reference.width || expected.height() != reference.height {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "capture_viewport_mismatch: the captures are {}x{} but the cameras describe {}x{}",
                        expected.width(),
                        expected.height(),
                        reference.width,
                        reference.height
                    ),
                ));
            }
            let projected = project_landmarks(&landmarks.landmarks, reference)?;
            let measured = image_correspondences(&projected, expected, actual, window_radius)?;
            if measured.points.is_empty() {
                notes.push(format!(
                    "image-space measurement located no landmark: all {} were excluded; the matrix-space number stands alone",
                    measured.excluded.len()
                ));
                (None, Some(measured))
            } else {
                if !measured.excluded.is_empty() {
                    notes.push(format!(
                        "{} landmarks were not located in the pictures and are listed in image_correspondences.excluded",
                        measured.excluded.len()
                    ));
                }
                let report = measured.measure()?;
                (Some(report), Some(measured))
            }
        }
        None => {
            notes.push(
                "no captures were supplied, so displacement is a transform comparison only; it cannot see a rasterisation difference".to_owned(),
            );
            (None, None)
        }
    };
    Ok(DisplacementMeasurement {
        schema: CORRESPONDENCE_SCHEMA.to_owned(),
        model: landmarks.model.clone(),
        landmark_producer: landmarks.producer.clone(),
        reference: reference.clone(),
        candidate: candidate.clone(),
        tolerance_pixels: gate::MAX_PROJECTED_DISPLACEMENT_PIXELS,
        matrix_space,
        matrix_correspondences: matrix,
        image_space,
        image_correspondences: image,
        notes,
    })
}

/// The app's inspection camera, rebuilt in `f64`.
///
/// Degrees and a linear zoom, matching `capture::CaptureCamera` and
/// `geometry_view::Camera`. `centre` and `extent` are the bounds
/// `GeometryView::new_with_target` derives from every triangle-referenced
/// vertex it uploads, shadow instances included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InspectionCamera {
    pub yaw: f64,
    pub pitch: f64,
    pub zoom: f64,
}

impl Default for InspectionCamera {
    fn default() -> Self {
        Self {
            yaw: 30.0,
            pitch: 0.0,
            zoom: 1.0,
        }
    }
}

/// Reproduce `lycoris-app/src/inspection_camera.rs` as a camera description.
///
/// The ranges are the app's own, refused rather than clamped. The projection's
/// aspect term is [`INSPECTION_ASPECT`] and does **not** follow `width`/`height`:
/// the inspection projection's aspect is fixed, which is why the app refuses a
/// capture whose size does not share it.
pub fn inspection_camera(
    label: &str,
    camera: InspectionCamera,
    centre: [f64; 3],
    extent: f64,
    width: u32,
    height: u32,
) -> io::Result<CameraDescription> {
    if !(-180.0..=180.0).contains(&camera.yaw)
        || !(-89.0..=89.0).contains(&camera.pitch)
        || !(0.1..=8.0).contains(&camera.zoom)
        || !extent.is_finite()
        || extent <= 0.0
        || !centre.iter().all(|value| value.is_finite())
    {
        return Err(io::Error::other(format!(
            "invalid inspection camera/bounds: {camera:?}, centre {centre:?}, extent {extent}"
        )));
    }
    let (sy, cy) = camera.yaw.to_radians().sin_cos();
    let (sp, cp) = camera.pitch.to_radians().sin_cos();
    let basis = [
        [cy, 0.0, sy],
        [sp * sy, -cp, -sp * cy],
        [-cp * sy, -sp, cp * cy],
    ];
    let mut view = [[0.0; 4]; 4];
    view[3][3] = 1.0;
    for (row, source) in basis.iter().enumerate() {
        for (column, value) in source.iter().enumerate() {
            view[row][column] = value / extent;
        }
        view[row][3] =
            -((view[row][0] * centre[0] + view[row][1] * centre[1]) + view[row][2] * centre[2]);
    }
    let aspect = f64::from(INSPECTION_ASPECT.1) / f64::from(INSPECTION_ASPECT.0);
    let mut projection = [[0.0; 4]; 4];
    projection[0][0] = camera.zoom * INSPECTION_CLIP_SCALE * aspect;
    projection[1][1] = camera.zoom * INSPECTION_CLIP_SCALE;
    projection[2][2] = 0.5;
    // `inspection_camera.rs` adds 0.5 to the composed clip row after scaling;
    // with `view[3] == [0, 0, 0, 1]` that is exactly this translation term.
    projection[2][3] = 0.5;
    projection[3][3] = 1.0;
    let description = CameraDescription {
        schema: CAMERA_SCHEMA.to_owned(),
        label: label.to_owned(),
        width,
        height,
        view,
        projection,
        notes: vec![format!(
            "inspection camera yaw {} pitch {} zoom {}, centre {centre:?}, extent {extent}; projection aspect fixed at {}:{}",
            camera.yaw, camera.pitch, camera.zoom, INSPECTION_ASPECT.0, INSPECTION_ASPECT.1
        )],
    };
    description.validate()?;
    Ok(description)
}

fn multiply(left: &Matrix, right: &Matrix) -> Matrix {
    let mut output = [[0.0; 4]; 4];
    for (row, target) in output.iter_mut().enumerate() {
        for (column, value) in target.iter_mut().enumerate() {
            *value = (0..4).map(|k| left[row][k] * right[k][column]).sum();
        }
    }
    output
}

fn transform_point(matrix: &Matrix, point: [f64; 3]) -> [f64; 4] {
    let mut output = [0.0; 4];
    for (value, row) in output.iter_mut().zip(matrix) {
        *value = row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3];
    }
    output
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path, what: &str) -> io::Result<T> {
    let bytes = std::fs::read(path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {what} is not valid: {error}", path.display()),
        )
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let file = std::fs::File::create_new(path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    let mut writer = io::BufWriter::new(file);
    io::Write::write_all(&mut writer, &json)?;
    io::Write::write_all(&mut writer, b"\n")?;
    io::Write::flush(&mut writer)
}

#[cfg(test)]
#[path = "../tests/unit/correspondence/tests.rs"]
mod tests;
