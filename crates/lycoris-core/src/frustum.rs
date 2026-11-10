//! The camera frustum as MakeViewFrustumPlane builds it and the sphere test
//! the VU0 micro programs at slots 16C/191 apply (USA ViewFrustumCulling
//! 1F3DA0). Shared by the renderer's object culling (`lycoris-assets`) and
//! the engine's character clip-out (`lycoris-engine`), which must not depend
//! on the renderer.
use std::io;

/// Row-major 4x4, the engine's and the renderer's common matrix layout.
pub type MatrixRows = [[f32; 4]; 4];

#[derive(Debug)]
pub struct FrustumPlanes {
    pub points: [[f32; 3]; 10],
    pub normals: [[f32; 3]; 10],
}

impl FrustumPlanes {
    pub fn classify_sphere(&self, center: [f32; 3], radius: f32) -> io::Result<SphereFrustumClass> {
        let distance = |index: usize| {
            let terms = std::array::from_fn::<_, 3, _>(|i| {
                (center[i] - self.points[index][i]) * self.normals[index][i]
            });
            if index == 2 || index == 5 {
                (terms[1] + terms[2]) + terms[0]
            } else {
                (terms[0] + terms[1]) + terms[2]
            }
        };
        classify_sphere_distances(std::array::from_fn(distance), radius, || {
            Ok(std::array::from_fn(|i| distance(i + 6)))
        })
    }

    /// Debug1C6100..1C6554. Explicit current projection fields; ordered host
    /// f32 normalization is not a claim of bit-exact VU reciprocal square root.
    pub fn from_camera_fields(
        world: &MatrixRows,
        viewport_290: [f32; 4],
        viewport_2a0: [f32; 4],
        scale_278: f32,
        ratio_27c: f32,
    ) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid frustum plane construction",
            )
        };
        if !world
            .iter()
            .flatten()
            .copied()
            .chain(viewport_290)
            .chain(viewport_2a0)
            .chain([scale_278, ratio_27c])
            .all(f32::is_finite)
            || ratio_27c == 0.
        {
            return Err(invalid());
        }
        let inverse_ratio = 1. / ratio_27c;
        let x = 0.5 * (viewport_2a0[0] - viewport_290[0]);
        let y = inverse_ratio * (0.5 * (viewport_2a0[1] - viewport_290[1]));
        let wide_x = f32::from_bits(0x44ff_0000);
        let wide_y = wide_x * inverse_ratio;
        let local = [
            [-x, -y, scale_278],
            [x, -y, scale_278],
            [x, y, scale_278],
            [-x, y, scale_278],
            [-x, -y, viewport_290[2]],
            [0., 0., viewport_2a0[2]],
            [-wide_x, -wide_y, scale_278],
            [wide_x, -wide_y, scale_278],
            [wide_x, wide_y, scale_278],
            [-wide_x, wide_y, scale_278],
        ];
        let points = local.map(|p| {
            std::array::from_fn(|r| {
                ((world[r][0] * p[0] + world[r][1] * p[1]) + world[r][2] * p[2]) + world[r][3]
            })
        });
        if !points.iter().flatten().all(|v| v.is_finite()) {
            return Err(invalid());
        }
        let eye = [world[0][3], world[1][3], world[2][3]];
        let sub = |a: [f32; 3], b: [f32; 3]| std::array::from_fn::<_, 3, _>(|i| a[i] - b[i]);
        let unit_cross = |a: [f32; 3], b: [f32; 3]| -> io::Result<[f32; 3]> {
            let c = [
                a[1] * b[2] - b[1] * a[2],
                a[2] * b[0] - b[2] * a[0],
                a[0] * b[1] - b[0] * a[1],
            ];
            let square = (c[0] * c[0] + c[1] * c[1]) + c[2] * c[2];
            if !square.is_finite() || square <= 0. {
                return Err(invalid());
            }
            let inverse = 1. / square.sqrt();
            let result = c.map(|v| v * inverse);
            if !result.into_iter().all(f32::is_finite) {
                return Err(invalid());
            }
            Ok(result)
        };
        let mut normals = [[0.; 3]; 10];
        for start in [0, 6] {
            for side in 0..4 {
                let p = points[start + side];
                let next = points[start + (side + 1) % 4];
                normals[start + side] = unit_cross(sub(p, eye), sub(next, p))?;
            }
        }
        normals[4] = unit_cross(sub(points[1], points[0]), sub(points[2], points[0]))?;
        normals[5] = normals[4].map(|v| -v);
        Ok(Self { points, normals })
    }
}

/// Geometric result of VU slots16C/191, before object flags/list publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SphereFrustumClass {
    Outside,
    NeedsClipping,
    Inside,
}

/// Signed inward plane distances in the engine's uploaded order. Slots16C/191
/// use sign flags, including negative zero, rather than scalar less-than tests.
/// Caller computes distances from the current world plane points/normals; this
/// does not build camera planes or perform projected-center/depth updates.
pub fn classify_sphere_distances(
    distances: [f32; 6],
    radius: f32,
    clipping_distances: impl FnOnce() -> io::Result<[f32; 4]>,
) -> io::Result<SphereFrustumClass> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "invalid sphere/frustum arithmetic",
        )
    };
    if !radius.is_finite() || radius < 0. || !distances.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    let outer = distances.map(|distance| distance + radius);
    if !outer.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    if outer.into_iter().any(f32::is_sign_negative) {
        return Ok(SphereFrustumClass::Outside);
    }
    // vi3 observes the current sign of the last Y/Z subtraction in slot16C.
    let near_far = [distances[4] - radius, distances[5] - radius];
    if !near_far.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    if near_far.into_iter().any(f32::is_sign_negative) {
        return Ok(SphereFrustumClass::NeedsClipping);
    }
    let secondary = clipping_distances()?;
    if !secondary.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    let inner = secondary.map(|distance| distance - radius);
    if !inner.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    Ok(if inner.into_iter().any(f32::is_sign_negative) {
        SphereFrustumClass::NeedsClipping
    } else {
        SphereFrustumClass::Inside
    })
}

/// The largest column length of a node's world matrix: the factor
/// CPolygonObject applies to its authored bounding radius.
pub fn bounding_radius_scale(world: &MatrixRows) -> io::Result<f32> {
    let mut squared = [0.; 3];
    for (column, output) in squared.iter_mut().enumerate() {
        *output = (world[0][column] * world[0][column] + world[1][column] * world[1][column])
            + world[2][column] * world[2][column];
    }
    if !squared.into_iter().all(f32::is_finite) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite bounding radius scale",
        ));
    }
    Ok(squared[0].max(squared[1]).max(squared[2]).sqrt())
}

/// A world-space sphere: the authored centre through `world`, the radius
/// scaled by [`bounding_radius_scale`].
pub fn world_sphere(
    world: &MatrixRows,
    center: [f32; 3],
    radius: f32,
) -> io::Result<([f32; 3], f32)> {
    let placed = std::array::from_fn(|axis| {
        let row = world[axis];
        ((row[0] * center[0] + row[1] * center[1]) + row[2] * center[2]) + row[3]
    });
    Ok((placed, radius * bounding_radius_scale(world)?))
}
