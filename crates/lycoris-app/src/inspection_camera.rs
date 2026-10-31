//! Shared inspection transform for receiver geometry and world-space shadows.
use lycoris_assets::skin::MatrixRows;

pub fn matrices(
    camera: crate::geometry_view::Camera,
    center: [f32; 3],
    extent: f32,
) -> std::io::Result<(MatrixRows, MatrixRows)> {
    if !(-180.0..=180.0).contains(&camera.yaw)
        || !(-89.0..=89.0).contains(&camera.pitch)
        || !(0.1..=8.0).contains(&camera.zoom)
        || !extent.is_finite()
        || extent <= 0.
        || !center.iter().all(|v| v.is_finite())
    {
        return Err(std::io::Error::other("invalid inspection camera/bounds"));
    }
    let (sy, cy) = camera.yaw.to_radians().sin_cos();
    let (sp, cp) = camera.pitch.to_radians().sin_cos();
    let basis = [
        [cy, 0., sy],
        [sp * sy, -cp, -sp * cy],
        [-cp * sy, -sp, cp * cy],
    ];
    let mut view = [[0.; 4]; 4];
    view[3][3] = 1.;
    for row in 0..3 {
        for col in 0..3 {
            view[row][col] = basis[row][col] / extent;
        }
        view[row][3] =
            -((view[row][0] * center[0] + view[row][1] * center[1]) + view[row][2] * center[2]);
    }
    let mut clip = view;
    for (row, scale) in [camera.zoom * 1.8 * 720. / 1280., camera.zoom * 1.8, 0.5]
        .into_iter()
        .enumerate()
    {
        for value in &mut clip[row] {
            *value *= scale;
        }
    }
    clip[2][3] += 0.5;
    if !view
        .iter()
        .flatten()
        .chain(clip.iter().flatten())
        .all(|v| v.is_finite())
    {
        return Err(std::io::Error::other("inspection transform overflow"));
    }
    Ok((clip, view))
}

#[cfg(test)]
#[path = "../tests/unit/inspection_camera/tests.rs"]
mod tests;

/// A model's placement for inspection: a position and `(pitch, yaw, roll)`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ModelTransform {
    pub position: [f32; 3],
    /// Degrees, in the engine's own `(pitch, yaw, roll)` order.
    pub rotation: [f32; 3],
}
impl ModelTransform {
    pub fn root(self) -> std::io::Result<lycoris_assets::transform::NodeMatrices> {
        lycoris_render::published::placement_matrix(lycoris_engine::placement::Placement {
            position: lycoris_engine::placement::Vector3::new(
                self.position[0],
                self.position[1],
                self.position[2],
            ),
            posture: lycoris_engine::placement::Posture {
                pitch: self.rotation[0].to_radians(),
                yaw: self.rotation[1].to_radians(),
                roll: self.rotation[2].to_radians(),
            },
        })
    }
}
