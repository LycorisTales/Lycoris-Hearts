//! Recovered projection state, independent of camera posture/target ownership.
use crate::{
    shadow::{CameraProjectionFields, PreparedShadowCamera},
    skin::MatrixRows,
};
use lycoris_formats::camera::CameraRecord;
use std::io;

/// Retained camera fields used by manager fog culling. Fog coefficients and
/// rendering colour are separate; this is not the full camera fog renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraFogCullingFields {
    pub enabled_544: u8,
    pub rate_554: f32,
    pub field_558: f32,
    pub field_55c: f32,
    pub maximum_560: f32,
}

impl CameraFogCullingFields {
    pub fn from_constructor() -> Self {
        //75AC overwrites the earlier55C=1000 store with255.
        Self {
            enabled_544: 0,
            rate_554: 0.,
            field_558: 10000.,
            field_55c: 255.,
            maximum_560: 255.,
        }
    }
    pub fn prepare(&self) -> io::Result<PreparedFogCulling> {
        PreparedFogCulling::from_camera_fields(
            self.enabled_544,
            self.rate_554,
            self.field_558,
            self.field_55c,
            self.maximum_560,
        )
    }
}

/// Main-camera fog classification inputs, prepared once before object traversal.
#[derive(Debug, Clone, Copy)]
pub struct PreparedFogCulling {
    threshold: Option<f32>,
}

impl PreparedFogCulling {
    /// Reconstitute an already prepared threshold carried across a renderer
    /// boundary. `None` is disabled; `Some` is the exact value produced by
    /// [`Self::from_camera_fields`].
    pub fn from_threshold(threshold: Option<f32>) -> io::Result<Self> {
        if threshold.is_some_and(|value| !value.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite fog culling threshold",
            ));
        }
        Ok(Self { threshold })
    }

    pub fn from_camera_fields(
        enabled_544: u8,
        rate_554: f32,
        field_558: f32,
        field_55c: f32,
        maximum_560: f32,
    ) -> io::Result<Self> {
        if enabled_544 == 0 {
            return Ok(Self { threshold: None });
        }
        if ![rate_554, field_558, field_55c, maximum_560]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite fog culling fields",
            ));
        }
        let threshold = if maximum_560 < 255. {
            f32::from_bits(0xe0ad_78ec)
        } else {
            field_55c + rate_554 * (field_558 - field_55c)
        };
        if !threshold.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "fog culling threshold overflow",
            ));
        }
        Ok(Self {
            threshold: Some(threshold),
        })
    }

    #[must_use]
    pub fn threshold(&self) -> Option<f32> {
        self.threshold
    }

    #[must_use]
    pub fn always(&self) -> bool {
        self.threshold
            .is_some_and(|value| value.to_bits() == 0xe0ad_78ec)
    }

    /// None means rejected sphere: retain byte67. Accepted disabled fog clears
    /// the byte; enabled fog compares threshold <= center-Z plus radius.
    pub fn sphere_update(&self, sphere: &PreparedFrustumSphere) -> io::Result<Option<bool>> {
        if sphere.class == SphereFrustumClass::Outside {
            return Ok(None);
        }
        let Some(threshold) = self.threshold else {
            return Ok(Some(false));
        };
        if !sphere.far_depth.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite fog sphere depth",
            ));
        }
        Ok(Some(threshold <= sphere.far_depth))
    }
}

/// VU1A facing coefficient. Caller resolves alternate-parent flag4000 before
/// choosing object_world. Uses inverse camera view without projection scaling.
pub fn facing_coefficient(inverse_view: &MatrixRows, object_world: &MatrixRows) -> io::Result<f32> {
    let invalid = || io::Error::new(io::ErrorKind::Unsupported, "invalid facing arithmetic");
    if !inverse_view
        .iter()
        .flatten()
        .chain(object_world.iter().flatten())
        .all(|v| v.is_finite())
    {
        return Err(invalid());
    }
    let position: [f32; 3] = std::array::from_fn(|r| {
        let row = inverse_view[r];
        ((row[0] * object_world[0][3] + row[1] * object_world[1][3]) + row[2] * object_world[2][3])
            + row[3]
    });
    let normal: [f32; 3] = std::array::from_fn(|r| {
        let row = inverse_view[r];
        (row[0] * object_world[0][2] + row[1] * object_world[1][2]) + row[2] * object_world[2][2]
    });
    let squared = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2];
    let p2 = squared(position);
    let n2 = squared(normal);
    if !p2.is_finite() || !n2.is_finite() || p2 <= 0. || n2 <= 0. {
        return Err(invalid());
    }
    let ip = 1. / p2.sqrt();
    let inn = 1. / n2.sqrt();
    // VU normalizes position first, then multiplies direction and its inverse
    // length into the component products before the final ordered sum.
    let terms: [f32; 3] = std::array::from_fn(|i| (normal[i] * (position[i] * ip)) * inn);
    let result = (terms[0] + terms[1]) + terms[2];
    if !result.is_finite() {
        return Err(invalid());
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FacingGate {
    Rejected,
    /// None means no call to the object's virtual54 fade setter.
    Continue {
        fade: Option<f32>,
    },
}

pub fn facing_gate(
    coefficient: f32,
    fade_enabled: bool,
    fade_range: f32,
) -> io::Result<FacingGate> {
    if !coefficient.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "invalid facing coefficient",
        ));
    }
    if coefficient > 0. {
        return Ok(FacingGate::Rejected);
    }
    let fade = if fade_enabled {
        if !fade_range.is_finite() || fade_range <= 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid facing fade range",
            ));
        }
        let distance = -coefficient;
        Some(if distance < fade_range {
            let value = distance * (1. / fade_range);
            if !value.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "invalid facing fade arithmetic",
                ));
            }
            value.min(1.)
        } else {
            1.
        })
    } else {
        None
    };
    Ok(FacingGate::Continue { fade })
}

/// One evaluated camera snapshot for VU16C/191 sphere preparation.
#[derive(Debug)]
pub struct PreparedFrustumCamera {
    pub planes: FrustumPlanes,
    pub culling_transform: MatrixRows,
    pub inverse_view: MatrixRows,
}

/// Distinct manager exits: skipped/special objects do not enter the ordinary
/// sphere path. Rejected objects set bit10 but retain prior sphere outputs.
#[derive(Debug)]
pub enum ObjectFrustumPreparation {
    Skipped,
    Special,
    /// Resolved after special object's matrix and virtual4C work. Copy local20
    /// verbatim to70; byte68 controls whether local Z replaces retained depth.
    SpecialReady {
        local_position: [f32; 4],
        preserve_depth: bool,
    },
    Rejected,
    Sphere {
        sphere: PreparedFrustumSphere,
        fade: Option<f32>,
    },
}

/// Ordinary-object gate ordering from207498..207918. `camera` is the selected
/// per-object camera (None represents an attached manager without a camera).
/// Caller handles an absent main camera before traversing the manager list.
/// Facing callback resolves linked-parent4000 fallback only when flag2 is set;
/// sphere callback evaluates bounds only after earlier gates have admitted it.
pub fn prepare_object_frustum(
    flags: u16,
    camera: Option<&PreparedFrustumCamera>,
    fade_range: f32,
    facing_world: impl FnOnce(bool) -> io::Result<MatrixRows>,
    bounds: impl FnOnce() -> io::Result<([f32; 3], f32)>,
) -> io::Result<ObjectFrustumPreparation> {
    if flags & 0x49 != 0 {
        return Ok(ObjectFrustumPreparation::Skipped);
    }
    if flags & 0x400 != 0 {
        return Ok(ObjectFrustumPreparation::Special);
    }
    let Some(camera) = camera else {
        return Ok(ObjectFrustumPreparation::Rejected);
    };
    let fade = if flags & 2 != 0 {
        let world = facing_world(flags & 0x4000 != 0)?;
        match facing_gate(
            facing_coefficient(&camera.inverse_view, &world)?,
            flags & 0x800 != 0,
            fade_range,
        )? {
            FacingGate::Rejected => return Ok(ObjectFrustumPreparation::Rejected),
            FacingGate::Continue { fade } => fade,
        }
    } else {
        None
    };
    let (center, radius) = bounds()?;
    Ok(ObjectFrustumPreparation::Sphere {
        sphere: camera.prepare_sphere(center, radius)?,
        fade,
    })
}

/// VU6/8/9 outputs. Projected XY have no viewport-center offset; W retains
/// the world sphere radius. Only accepted objects publish near_depth to +84.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedFrustumSphere {
    pub class: SphereFrustumClass,
    pub projected_center: [f32; 4],
    pub near_depth: f32,
    pub far_depth: f32,
}

impl PreparedFrustumCamera {
    /// Ordered host-f32 version of VU16C. Zero-depth division and nonfinite
    /// results are diagnosed rather than approximating VU saturation behavior.
    pub fn prepare_sphere(
        &self,
        center: [f32; 3],
        radius: f32,
    ) -> io::Result<PreparedFrustumSphere> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid frustum sphere projection",
            )
        };
        if !center.into_iter().all(f32::is_finite) || !radius.is_finite() || radius < 0. {
            return Err(invalid());
        }
        let view: [f32; 3] = std::array::from_fn(|r| {
            let row = self.culling_transform[r];
            ((row[0] * center[0] + row[1] * center[1]) + row[2] * center[2]) + row[3]
        });
        if !view.into_iter().all(f32::is_finite) || view[2] == 0. {
            return Err(invalid());
        }
        let inverse_depth = 1. / view[2];
        let projected_center = [
            view[0] * inverse_depth,
            view[1] * inverse_depth,
            view[2],
            radius,
        ];
        let near_depth = view[2] - radius;
        let far_depth = view[2] + radius;
        if !projected_center
            .into_iter()
            .chain([inverse_depth, near_depth, far_depth])
            .all(f32::is_finite)
        {
            return Err(invalid());
        }
        Ok(PreparedFrustumSphere {
            class: self.planes.classify_sphere(center, radius)?,
            projected_center,
            near_depth,
            far_depth,
        })
    }
}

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

pub fn requested_camera_name(kind: u32, number: u32) -> Option<[u8; 9]> {
    if number == 0 {
        return None;
    }
    let mut name =
        [*b"AnimCam00", *b"RailCam00", *b"BttlCam00", *b"MirrCam00"][(kind & 3) as usize];
    name[7] = (number / 10).wrapping_add(48) as u8;
    name[8] = (number % 10 + 48) as u8;
    Some(name)
}

pub fn search_camera<Id: Copy>(
    tree: &lycoris_formats::ssf::Tree<'_>,
    handlers: &[Option<Id>],
    name: Option<&[u8]>,
) -> io::Result<Option<Id>> {
    let query = name.filter(|n| n.first().copied().unwrap_or(0) != 0);
    if query.is_some() && tree.flags & 1 == 0 {
        return Ok(None);
    }
    if handlers.len() != tree.nodes.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "camera handler table length mismatch",
        ));
    }
    for (node, handler) in tree.nodes.iter().zip(handlers) {
        if !matches!(node.category(), 0 | 2) || node.node_type() != 3 {
            continue;
        }
        if let Some(query) = query {
            let stored = node.name.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "camera name missing from named tree",
                )
            })?;
            let mut equal = true;
            for i in 0..16 {
                let a = query.get(i).copied().unwrap_or(0);
                let b = stored.get(i).copied().unwrap_or(0);
                if a != b {
                    equal = false;
                    break;
                }
                if a == 0 {
                    break;
                }
            }
            if !equal {
                continue;
            }
        }
        return Ok(*handler);
    }
    Ok(None)
}

pub fn loaded_rotation(authored: [f32; 4]) -> io::Result<[f32; 4]> {
    let original = crate::transform::quaternion_translation_rows(authored, [0.; 3]);
    let mut remapped = [[0.; 4]; 4];
    for row in 0..3 {
        remapped[row][0] = original[row][0];
        remapped[row][1] = -original[row][2];
        remapped[row][2] = original[row][1];
    }
    remapped[3][3] = 1.;
    crate::transform::quaternion_from_rows(&remapped)
}

pub fn apply_target_world(
    matrices: &mut crate::transform::NodeMatrices,
    target_position: [f32; 3],
    roll: f32,
) -> io::Result<()> {
    let position = [
        matrices.world[0][3],
        matrices.world[1][3],
        matrices.world[2][3],
    ];
    let direction = std::array::from_fn(|i| target_position[i] - position[i]);
    let frame = crate::shadow::look_at_unrolled(position, direction)?;
    let [cosine, sine] = crate::trig::precious_sincos(roll)?;
    let rotation = [
        [cosine, sine, 0., 0.],
        [-sine, cosine, 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let mut world = crate::transform::multiply_rows(&frame, &rotation);

    for i in 0..3 {
        world[i][3] = position[i];
    }
    if !world.iter().flatten().all(|v| v.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite camera target matrix",
        ));
    }
    matrices.world = world;
    Ok(())
}

#[derive(Debug)]
pub struct BoundCamera {
    pub node_index: usize,
    pub segment_index: usize,
    pub target_node: Option<usize>,
    pub target_roll: Option<f32>,
    pub record: CameraRecord,
}

pub fn bind(
    tree: &lycoris_formats::ssf::Tree<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
    max_cameras: usize,
) -> io::Result<Vec<BoundCamera>> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut cameras = Vec::new();
    for (node_index, node) in tree.nodes.iter().enumerate() {
        if !matches!(node.category(), 0 | 2) || node.node_type() != 3 {
            continue;
        }
        if cameras.len() >= max_cameras {
            return Err(invalid("scene camera budget exceeded"));
        }
        let segment_index = node
            .referenced_segment(segments)?
            .ok_or_else(|| invalid("camera node references missing segment"))?;
        let payload = segments[segment_index]
            .data
            .get(16..)
            .ok_or_else(|| invalid("truncated camera chain header"))?;
        let record = lycoris_formats::camera::parse(payload)?;
        let target_node = if record.target_node == 0 {
            None
        } else {
            let target = record.target_node as usize;
            if target >= tree.nodes.len() {
                return Err(invalid("camera target outside FSS tree"));
            }
            Some(target)
        };
        let target_roll = if target_node.is_some() {
            Some(node.floats::<1>(0x24)?[0])
        } else {
            None
        };
        cameras.try_reserve(1).map_err(io::Error::other)?;
        cameras.push(BoundCamera {
            node_index,
            segment_index,
            target_node,
            target_roll,
            record,
        });
    }
    Ok(cameras)
}

fn system_aspect_chopped(width: i16, height: i16) -> f32 {
    /// The next `f32` toward zero.
    fn toward_zero(value: f32) -> f32 {
        let bits = value.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        if magnitude == 0 {
            return value;
        }
        f32::from_bits((bits & 0x8000_0000) | (magnitude - 1))
    }
    /// `mul.s`: `f32 * f32` needs 48 significand bits, so `f64` is exact.
    fn mul(a: f32, b: f32) -> f32 {
        let exact = f64::from(a) * f64::from(b);
        let nearest = exact as f32;
        if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        }
    }
    /// `div.s`, corrected against the residual `a - q * b` (exact in `f64`).
    fn div(a: f32, b: f32) -> f32 {
        let (a64, b64) = (f64::from(a), f64::from(b));
        let nearest = (a64 / b64) as f32;
        if !nearest.is_finite() || nearest == 0.0 {
            return nearest;
        }
        let residual = a64 - f64::from(nearest) * b64;
        if residual != 0.0 && (residual < 0.0) != (a64 < 0.0) {
            toward_zero(nearest)
        } else {
            nearest
        }
    }
    div(
        mul(
            f32::from_bits(0x3faa_aaab),
            mul(f32::from_bits(0x3f89_2492), f32::from(height)),
        ),
        f32::from(width),
    )
}

#[derive(Debug, Clone, Copy)]
pub struct CameraProjectionState {
    pub fog: CameraFogCullingFields,
    /// Retained vertical correction, copied with the active camera basis.
    pub ratio_27c: f32,
    pub viewport_290: [f32; 4],
    pub viewport_2a0: [f32; 4],
    pub scale_254: f32,
    pub scale_258: f32,
    pub angle_260: f32,
    pub field_274: f32,
    pub flag_3dd: u8,
}

impl CameraProjectionState {
    pub fn background_defaults(width: i16, height: i16) -> Self {
        let half_width = i32::from(width) / 2;
        let half_height = i32::from(height) / 2;
        Self {
            fog: CameraFogCullingFields::from_constructor(),
            ratio_27c: system_aspect_chopped(width, height),
            viewport_290: [
                (2048 - half_width) as f32,
                (2048 - half_height) as f32,
                100.,
                1.,
            ],
            viewport_2a0: [
                (2048 + half_width) as f32,
                (2048 + half_height) as f32,
                f32::from_bits(0x4b7f_e3d0),
                1.,
            ],
            scale_254: 1.,
            scale_258: 1.,
            angle_260: f32::from_bits(0x3f32_b8c2),
            field_274: 0.5,
            flag_3dd: 1,
        }
    }

    pub fn from_loaded_basis(basis: &Self, record: &CameraRecord) -> Self {
        let mut result = *basis;
        result.apply_payload(record);
        result
    }

    pub fn apply_payload(&mut self, record: &CameraRecord) {
        if record.use_offsets != 0 {
            self.flag_3dd = 0;
            self.viewport_290[2] = record.offset_298;
            self.viewport_2a0[2] = record.offset_2a8;
        }
        self.field_274 = record.field_274;
        self.angle_260 = record.angle_260;
    }

    pub fn shadow_camera(&self, evaluated_world: &MatrixRows) -> io::Result<PreparedShadowCamera> {
        PreparedShadowCamera::from_evaluated_world(
            evaluated_world,
            &CameraProjectionFields {
                field_254: self.scale_254,
                field_258: self.scale_258,
                angle_260: self.angle_260,
                viewport_290: self.viewport_290[0],
                viewport_2a0: self.viewport_2a0[0],
            },
        )
    }

    pub fn frustum_planes(&self, evaluated_world: &MatrixRows) -> io::Result<FrustumPlanes> {
        Ok(self.prepare_frustum(evaluated_world)?.planes)
    }
    pub fn prepare_frustum(
        &self,
        evaluated_world: &MatrixRows,
    ) -> io::Result<PreparedFrustumCamera> {
        let shadow = self.shadow_camera(evaluated_world)?;
        let planes = FrustumPlanes::from_camera_fields(
            evaluated_world,
            self.viewport_290,
            self.viewport_2a0,
            shadow.scale_278,
            self.ratio_27c,
        )?;
        Ok(PreparedFrustumCamera {
            planes,
            culling_transform: shadow.culling_transform,
            inverse_view: crate::skin::inverse_rotate_matrix(evaluated_world),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraFogRenderFields {
    pub colour_540: u32,
    pub enabled_544: u8,
    pub coefficient_a_548: f32,
    pub coefficient_b_54c: f32,
    pub far_rate_550: f32,
    pub near_rate_554: f32,
    pub far_558: f32,
    pub near_55c: f32,
    pub max_560: f32,
    pub min_564: f32,
}

#[must_use]
pub fn non_linear_fog_coefficient(min: f32, max: f32, z0: f32, z1: f32) -> (f32, f32) {
    let span = z1 - z0;
    let a = 0.5 * ((min + max) + ((min - max) * (z1 + z0)) / span);
    let b = ((z1 * z0) * (max - min)) / span;
    (a, b)
}

impl CameraFogRenderFields {
    #[must_use]
    pub fn from_constructor() -> Self {
        Self {
            colour_540: 0,
            enabled_544: 0,
            coefficient_a_548: 0.0,
            coefficient_b_54c: 0.0,
            far_rate_550: 0.0,
            near_rate_554: 0.0,
            far_558: 10000.0,
            near_55c: 255.0,
            max_560: 255.0,
            min_564: 0.0,
        }
    }

    #[must_use]
    pub fn attach_data_reset(mut self) -> Self {
        self.enabled_544 = 0;
        self.set_fog_near_rate(0.0);
        self.set_fog_far_rate(1.0);
        self
    }

    pub fn set_fog_parameter(&mut self, colour: u32, min: f32, max: f32, near: f32, far: f32) {
        self.colour_540 = colour;
        self.min_564 = min;
        self.max_560 = max;
        self.near_55c = near;
        self.far_558 = far;
        self.recompute();
    }

    pub fn set_fog_near_rate(&mut self, rate: f32) {
        self.near_rate_554 = rate;
        self.recompute();
    }

    pub fn set_fog_far_rate(&mut self, rate: f32) {
        self.far_rate_550 = rate;
        self.recompute();
    }

    /// The shared tail of the three setters above: `span = far - near`,
    /// `z0 = near + nearRate*span`, `z1 = near + farRate*span`, then
    /// [`non_linear_fog_coefficient`] with `min = +0x564`, `max = +0x560`.
    fn recompute(&mut self) {
        let span = self.far_558 - self.near_55c;
        let z0 = self.near_55c + self.near_rate_554 * span;
        let z1 = self.near_55c + self.far_rate_550 * span;
        let (a, b) = non_linear_fog_coefficient(self.min_564, self.max_560, z0, z1);
        self.coefficient_a_548 = a;
        self.coefficient_b_54c = b;
    }

    #[must_use]
    pub fn coefficients_are_engine_state(&self) -> bool {
        self.enabled_544 != 0
    }

    /// `FOGCOL`'s three bytes, in GS order.
    #[must_use]
    pub fn colour_bytes(&self) -> [u8; 3] {
        [
            (self.colour_540 & 0xff) as u8,
            ((self.colour_540 >> 8) & 0xff) as u8,
            ((self.colour_540 >> 16) & 0xff) as u8,
        ]
    }

    /// The culling half of the same block, so one value answers both stages.
    #[must_use]
    pub fn culling_fields(&self) -> CameraFogCullingFields {
        CameraFogCullingFields {
            enabled_544: self.enabled_544,
            rate_554: self.near_rate_554,
            field_558: self.far_558,
            field_55c: self.near_55c,
            maximum_560: self.max_560,
        }
    }
}
