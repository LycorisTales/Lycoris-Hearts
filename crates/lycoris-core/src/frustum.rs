//! The camera frustum and the sphere test the VU0 micro programs apply. Shared
//! by the renderer's object culling (`lycoris-assets`) and the engine's
//! character clip-out (`lycoris-engine`), which must not depend on the
//! renderer.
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

    /// A separating axis can be a face normal of either solid, or the
    /// cross product of a box edge and a frustum edge. Only called for
    /// sphere survivors which require clipping. Invalid inputs keep the
    /// conservative sphere decision.
    pub fn excludes_box(&self, world: &MatrixRows, low: [f32; 3], high: [f32; 3]) -> bool {
        type V = [f32; 3];
        fn dot(a: V, b: V) -> f32 {
            a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
        }
        fn cross(a: V, b: V) -> V {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        }
        fn sub(a: V, b: V) -> V {
            std::array::from_fn(|i| a[i] - b[i])
        }
        if (0..3).any(|i| low[i] > high[i]) {
            return false;
        }
        let half: V = sub(high, low).map(|d| d * 0.5);
        let local: V = std::array::from_fn(|i| low[i] + half[i]);
        let centre: V = std::array::from_fn(|i| {
            dot([world[i][0], world[i][1], world[i][2]], local) + world[i][3]
        });
        let edges: [V; 3] = std::array::from_fn(|i| std::array::from_fn(|j| world[j][i]));
        let radius = |axis: V| {
            (0..3)
                .map(|i| dot(axis, edges[i]).abs() * half[i])
                .sum::<f32>()
        };
        let mut inside = true;
        for i in 0..6 {
            let n = self.normals[i];
            let dist = dot(n, sub(centre, self.points[i]));
            let span = radius(n);
            if dist < -span {
                // Check the support point directly so cancellation between
                // centre distance and extent does not reject a tangent.
                let mut support = centre;
                for (edge, h) in edges.iter().zip(half) {
                    let step = h.copysign(dot(n, *edge));
                    for i in 0..3 {
                        support[i] += step * edge[i];
                    }
                }
                if dot(n, sub(support, self.points[i])) < 0. {
                    return true;
                }
            }
            inside &= dist >= span;
        }
        if inside {
            return false;
        }
        // Intersect consecutive side planes with near and far, relative
        // to the box centre to keep projections small.
        let mut corners = [[0.; 3]; 8];
        for i in 0..4 {
            let a = self.normals[i];
            let b = self.normals[(i + 1) % 4];
            let ray = cross(a, b);
            let denom = dot(ray, self.normals[4]);
            if denom == 0. || !denom.is_finite() {
                return false;
            }
            let origin = sub(self.points[(i + 1) % 4], centre);
            for end in 0..2 {
                let t = dot(
                    self.normals[4],
                    sub(self.points[4 + end], self.points[(i + 1) % 4]),
                ) / denom;
                corners[i + end * 4] = std::array::from_fn(|k| origin[k] + ray[k] * t);
            }
        }
        let separates = |axis: V| {
            let r = radius(axis);
            corners.iter().all(|&p| dot(axis, p) > r) || corners.iter().all(|&p| dot(axis, p) < -r)
        };
        for i in 0..3 {
            if separates(cross(edges[(i + 1) % 3], edges[(i + 2) % 3])) {
                return true;
            }
            for k in 0..4 {
                if separates(cross(edges[i], sub(corners[k + 4], corners[k]))) {
                    return true;
                }
                if k < 2 && separates(cross(edges[i], sub(self.points[k + 1], self.points[k]))) {
                    return true;
                }
            }
        }
        false
    }

    /// Explicit current projection fields; ordered host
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

/// Sphere classification before updating object flags or publishing the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SphereFrustumClass {
    Outside,
    NeedsClipping,
    Inside,
}

/// Signed inward plane distances in the engine's uploaded order. The plane
/// tests use sign flags, including negative zero, rather than scalar less-than.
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
    // Check the near and far planes for intersections before the side planes.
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

#[cfg(test)]
mod box_tests {
    use super::*;
    #[test]
    fn box_rejection_requires_separation() {
        let mut world = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        let planes = FrustumPlanes::from_camera_fields(
            &world,
            [-1., -1., 1., 1.],
            [1., 1., 10., 1.],
            1.,
            1.,
        )
        .unwrap();
        world[2][3] = 4.;
        for (x, rejected) in [(0., false), (6., false), (6.1, true)] {
            world[0][3] = x;
            assert_eq!(planes.excludes_box(&world, [-1.; 3], [1.; 3]), rejected);
        }
        // A diagonal rod beyond the top-right edge overlaps each face
        // separately. Its narrow axis separates the two convex solids.
        world[0] = [0.70710677, 0.70710677, 0., 6.];
        world[1] = [-0.70710677, 0.70710677, 0., 6.];
        assert!(planes.excludes_box(&world, [-4., -0.1, -0.1], [4., 0.1, 0.1]));
        world[0][3] = 4.;
        world[1][3] = 4.;
        assert!(!planes.excludes_box(&world, [-4., -0.1, -0.1], [4., 0.1, 0.1]));
    }
}

/// The largest column length of a node's world matrix: the factor a polygon
/// object applies to its authored bounding radius.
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
