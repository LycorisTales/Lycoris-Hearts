//! Render comparison tolerances, evaluated explicitly.
//!
//! For matched render comparisons,
//! projected displacement <= 0.1 pixel, image MAE <= 0.5 and p99 channel error
//! <= 2 on the 0-255 scale. Those thresholds apply to matched migration
//! fixtures, not to compressed console video, which needs its own trust floors.
//!
//! Two rules shape this module. An expected image is never re-recorded merely
//! because Rust differs, so a failure produces reasons rather than an offer to
//! update anything. And a capture that reached its numbers by reducing effects
//! or the sample count cannot back the gate at all, so capture eligibility is
//! checked before the measurements are believed.
//!
//! Projected displacement is kept separate from the image comparison and takes
//! point correspondences directly. The harness that produces correspondences —
//! projecting known model points through both pipelines — is later work; the
//! metric itself is implemented and tested here over supplied point lists.
use crate::{capture::CaptureReport, image::ComparisonReport};
use serde::{Deserialize, Serialize};
use std::io;

/// Identifies the report shape for consumers; bump on any incompatible change.
pub const GATE_SCHEMA: &str = "lycoris.gate.v1";
/// Plan section 6: image MAE on the 0-255 scale.
pub const MAX_IMAGE_MAE: f64 = 0.5;
/// Plan section 6: p99 channel error on the 0-255 scale.
pub const MAX_P99_CHANNEL_ERROR: u8 = 2;
/// Plan section 6: projected displacement, in pixels.
pub const MAX_PROJECTED_DISPLACEMENT_PIXELS: f64 = 0.1;
/// Recorded in every gate report so the reader does not have to remember it.
pub const POLICY: [&str; 3] = [
    "These tolerances apply to matched migration fixtures, not to compressed console video.",
    "Expected output is never updated merely because Rust differs; an evidence-backed accuracy change is recorded separately.",
    "A capture that reduced effects or its sample count cannot back this gate, whatever its numbers.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
}

impl Verdict {
    pub fn passed(self) -> bool {
        self == Verdict::Pass
    }
}

/// One threshold and what was actually measured against it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub name: String,
    /// `None` when the measure was not taken at all, which is recorded rather
    /// than reported as a zero that would look like a pass.
    pub observed: Option<f64>,
    pub limit: f64,
    pub within: bool,
    /// A sentence stating the comparison, suitable for a log line.
    pub statement: String,
}

/// The verdict, the measurements behind it and the reasons for a failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateReport {
    pub schema: String,
    pub verdict: Verdict,
    /// Empty on a pass. On a failure, one line per failing measure or
    /// disqualified capture.
    pub reasons: Vec<String>,
    pub measures: Vec<Measure>,
    pub image: ComparisonReport,
    pub displacement: Option<DisplacementReport>,

    pub captures: Vec<CaptureReport>,
    pub policy: Vec<String>,
}

impl GateReport {
    pub fn passed(&self) -> bool {
        self.verdict.passed()
    }
    /// Write the report as pretty JSON. Never overwrites an existing file.
    pub fn save(&self, path: &std::path::Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let mut writer = io::BufWriter::new(file);
        io::Write::write_all(&mut writer, &json)?;
        io::Write::write_all(&mut writer, b"\n")?;
        io::Write::flush(&mut writer)
    }
    pub fn load(path: &std::path::Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: gate report is not valid: {error}", path.display()),
            )
        })
    }
}

/// Optional evidence that strengthens a gate evaluation.
#[derive(Debug, Default, Clone, Copy)]
pub struct GateInputs<'a> {
    /// Projected displacement over point correspondences, when a harness
    /// produced them. Absent means the displacement tolerance was not measured,
    /// which is recorded rather than assumed satisfied.
    pub displacement: Option<&'a DisplacementReport>,

    pub captures: &'a [CaptureReport],
}

/// Evaluate an image comparison alone.
pub fn evaluate_image(image: &ComparisonReport) -> GateReport {
    evaluate(image, GateInputs::default())
}

/// Evaluate the plan's migration tolerances over a comparison, its captures and
/// an optional displacement measurement.
pub fn evaluate(image: &ComparisonReport, inputs: GateInputs<'_>) -> GateReport {
    let mut measures = Vec::new();
    let mut reasons = Vec::new();

    let mae_within = image.mae <= MAX_IMAGE_MAE;
    measures.push(Measure {
        name: "image_mae".to_owned(),
        observed: Some(image.mae),
        limit: MAX_IMAGE_MAE,
        within: mae_within,
        statement: format!(
            "image MAE {:.6} over {} against the migration tolerance {MAX_IMAGE_MAE}",
            image.mae, image.metric_channels
        ),
    });
    if !mae_within {
        reasons.push(format!(
            "image MAE {:.6} exceeds the migration tolerance {MAX_IMAGE_MAE} (plan section 6)",
            image.mae
        ));
    }

    let p99_within = image.p99 <= MAX_P99_CHANNEL_ERROR;
    measures.push(Measure {
        name: "p99_channel_error".to_owned(),
        observed: Some(f64::from(image.p99)),
        limit: f64::from(MAX_P99_CHANNEL_ERROR),
        within: p99_within,
        statement: format!(
            "p99 channel error {} on the 0-255 scale against the migration tolerance {MAX_P99_CHANNEL_ERROR}",
            image.p99
        ),
    });
    if !p99_within {
        reasons.push(format!(
            "p99 channel error {} exceeds the migration tolerance {MAX_P99_CHANNEL_ERROR} on the 0-255 scale (plan section 6)",
            image.p99
        ));
    }

    match inputs.displacement {
        Some(displacement) => {
            let within = displacement.max_pixels <= MAX_PROJECTED_DISPLACEMENT_PIXELS;
            measures.push(Measure {
                name: "projected_displacement".to_owned(),
                observed: Some(displacement.max_pixels),
                limit: MAX_PROJECTED_DISPLACEMENT_PIXELS,
                within,
                statement: format!(
                    "maximum projected displacement {:.6} px over {} correspondences against the migration tolerance {MAX_PROJECTED_DISPLACEMENT_PIXELS} px",
                    displacement.max_pixels, displacement.points
                ),
            });
            if !within {
                reasons.push(format!(
                    "maximum projected displacement {:.6} px exceeds the migration tolerance {MAX_PROJECTED_DISPLACEMENT_PIXELS} px over {} correspondences (plan section 6)",
                    displacement.max_pixels, displacement.points
                ));
            }
        }
        None => measures.push(Measure {
            name: "projected_displacement".to_owned(),
            observed: None,
            limit: MAX_PROJECTED_DISPLACEMENT_PIXELS,
            within: false,
            statement:
                "projected displacement not measured: no point correspondences were supplied"
                    .to_owned(),
        }),
    }

    for capture in inputs.captures {
        for reason in capture.gate_eligibility() {
            reasons.push(format!("{} ({}): {reason}", capture.model, capture.backend));
        }
    }

    GateReport {
        schema: GATE_SCHEMA.to_owned(),
        verdict: if reasons.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        reasons,
        measures,
        image: image.clone(),
        displacement: inputs.displacement.cloned(),
        captures: inputs.captures.to_vec(),
        policy: POLICY.iter().map(|line| (*line).to_owned()).collect(),
    }
}

/// One projected point measured on both sides, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Correspondence {
    pub expected: [f64; 2],
    pub actual: [f64; 2],
}

/// Projected displacement over a supplied set of correspondences.
///
/// Displacement is the Euclidean distance between the two projected positions,
/// in pixels. It is deliberately not derived from the images: two pictures can
/// agree pixel-for-pixel and still be built from a geometry that moved, and a
/// sub-pixel shift is invisible to MAE long before it is invisible to a viewer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplacementReport {
    pub schema: String,
    pub points: u64,
    pub mean_pixels: f64,
    pub p99_pixels: f64,
    pub max_pixels: f64,
    pub tolerance_pixels: f64,
    /// Correspondences whose displacement exceeds `tolerance_pixels`.
    pub over_tolerance: u64,
}

/// Measure projected displacement at the plan's tolerance.
pub fn projected_displacement(points: &[Correspondence]) -> io::Result<DisplacementReport> {
    projected_displacement_at(points, MAX_PROJECTED_DISPLACEMENT_PIXELS)
}

/// Measure projected displacement at an explicit tolerance.
///
/// An empty list is an error, not a vacuous pass: a gate that reports zero
/// displacement because nothing was measured is the failure mode the render
/// test audit records for skipped legacy comparisons.
pub fn projected_displacement_at(
    points: &[Correspondence],
    tolerance: f64,
) -> io::Result<DisplacementReport> {
    if points.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no_correspondences: displacement over an empty point list is not a measurement",
        ));
    }
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid_tolerance: {tolerance}"),
        ));
    }
    let mut distances = Vec::new();
    distances
        .try_reserve_exact(points.len())
        .map_err(|error| io::Error::other(format!("allocation_failed: {error}")))?;
    for (index, point) in points.iter().enumerate() {
        let coordinates = [
            point.expected[0],
            point.expected[1],
            point.actual[0],
            point.actual[1],
        ];
        if coordinates.iter().any(|value| !value.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("nonfinite_correspondence: point {index} carries {coordinates:?}"),
            ));
        }
        let dx = point.actual[0] - point.expected[0];
        let dy = point.actual[1] - point.expected[1];
        distances.push(dx.hypot(dy));
    }
    let over_tolerance = distances
        .iter()
        .filter(|distance| **distance > tolerance)
        .count() as u64;
    let sum: f64 = distances.iter().sum();
    let mean = sum / distances.len() as f64;
    distances.sort_by(|a, b| a.total_cmp(b));
    let max = distances.last().copied().unwrap_or(0.0);
    // Nearest-rank: the smallest observation at or above the 99th percentile.
    let rank = (distances.len() as u64)
        .saturating_mul(99)
        .div_ceil(100)
        .max(1);
    let p99 = distances
        .get(
            usize::try_from(rank)
                .unwrap_or(usize::MAX)
                .saturating_sub(1),
        )
        .copied()
        .unwrap_or(max);
    Ok(DisplacementReport {
        schema: "lycoris.displacement.v1".to_owned(),
        points: distances.len() as u64,
        mean_pixels: mean,
        p99_pixels: p99,
        max_pixels: max,
        tolerance_pixels: tolerance,
        over_tolerance,
    })
}

#[cfg(test)]
#[path = "../tests/unit/gate/tests.rs"]
mod tests;
