//! USA CalcNearestPoint/NearestLandscape (0x3CE120/0x3CE180).
use crate::combat::movement::LandscapeLine;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiLandscapePoint {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub line_index: usize,
}

/// Directed edges retain CLandscapeLineIterator order. Only the inward side
/// is considered; equal-distance edges retain the first source edge.
pub fn nearest_landscape_point(
    lines: &[LandscapeLine],
    point: [f32; 3],
) -> io::Result<Option<AiLandscapePoint>> {
    if !point.into_iter().all(f32::is_finite) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "non-finite CalcNearestPoint input",
        ));
    }
    let mut nearest: Option<AiLandscapePoint> = None;
    for (line_index, line) in lines.iter().enumerate() {
        // 3CE230 skips the remainder of an excluded native group.
        if line
            .attribute
            .is_some_and(|bytes| u16::from_le_bytes(bytes) & 0x8007 != 0)
        {
            continue;
        }
        if !line.start.into_iter().chain(line.end).all(f32::is_finite) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite battlefield edge",
            ));
        }
        let dx = line.end[0] - line.start[0];
        let dz = line.end[1] - line.start[1];
        let length = (dx * dx + dz * dz).sqrt();
        // Native normalization makes these edges NaN, so they never improve
        // the strict minimum. Preserve that defined comparison outcome.
        if length == 0.0 {
            continue;
        }
        // 3CE29C..3CE2FC: (end - start) x (0,1,0), then normalized. The
        // plane at 3CE3D0 is measured from the iterator's first vertex.
        let normal = [-dz / length, 0.0, dx / length];
        let from_start = [point[0] - line.start[0], point[2] - line.start[1]];
        let signed = normal[0] * from_start[0] + normal[2] * from_start[1];
        if signed < 0.0 || nearest.is_some_and(|old| signed > old.distance) {
            continue;
        }
        let tangent = [dx / length, dz / length];
        let start_projection = tangent[0] * from_start[0] + tangent[1] * from_start[1];
        let end_projection =
            -tangent[0] * (point[0] - line.end[0]) - tangent[1] * (point[2] - line.end[1]);
        let (candidate, distance) = if start_projection < 0.0 {
            let candidate = [line.start[0], point[1], line.start[1]];
            (
                candidate,
                (from_start[0] * from_start[0] + from_start[1] * from_start[1]).sqrt(),
            )
        } else if end_projection < 0.0 {
            let delta = [point[0] - line.end[0], point[2] - line.end[1]];
            (
                [line.end[0], point[1], line.end[1]],
                (delta[0] * delta[0] + delta[1] * delta[1]).sqrt(),
            )
        } else {
            (
                [
                    point[0] - normal[0] * signed,
                    point[1],
                    point[2] - normal[2] * signed,
                ],
                signed,
            )
        };
        if distance < nearest.map_or(f32::from_bits(0x7eff_ffff), |old| old.distance) {
            nearest = Some(AiLandscapePoint {
                point: candidate,
                normal,
                distance,
                line_index,
            });
        }
    }
    Ok(nearest)
}
