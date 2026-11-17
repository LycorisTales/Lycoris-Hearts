pub mod tables;
pub mod world_lists;

use std::cell::Cell;
use std::cmp::Ordering;
use std::io;
use tables::{ColliderKind, ColliderSpec, ManagerSpec, joint_flags, link_flags};

pub type Matrix = [[f32; 4]; 4];

/// The identity, used for a rig whose root the caller has not supplied.
pub const IDENTITY: Matrix = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

pub const GRAVITY: f32 = 980.0;

pub const FIXED_END_LIMIT: f32 = 100.0;

pub const CONSTRAINT_HALF: f32 = 0.5;

pub const CAPSULE_AXIS: [f32; 3] = [0., -1., 0.];

pub const SNAP_BLEND: f32 = f32::from_bits(0x3F7F_F972);

pub const STRONG_BLEND: f32 = f32::from_bits(0x3F73_3333);

pub const RATE_EPSILON: f32 = f32::from_bits(0x3586_37BD);

pub const IK_DOT_LIMIT: f32 = f32::from_bits(0x3F7F_FFFE);

pub const FIXED_SOURCE_LIMIT: f32 = f32::from_bits(0x3C23_D70A);

pub const FIXED_TARGET_LIMIT: f32 = f32::from_bits(0x3F7D_70A4);

pub const FAST_SLERP_ANGLE_EPSILON: f32 = f32::from_bits(0x3C23_D70A);

pub const PARALLEL_EPSILON: f32 = 1e-5;

pub const FRICTION_LIMIT: f32 = 1.9;

pub const NO_GROUP: u8 = 0xFF;
/// The halt mask on the owning object's flags (`andi 0x59`).
pub const HALT_MASK: u16 = 0x59;

/// How far above a joint's lowest point the background's height query starts.
pub const LANDSCAPE_PROBE_RISE: f32 = 50.0;

/// The friction a background landscape contact adds to the joint.
pub const LANDSCAPE_FRICTION: f32 = 0.5;

/// A landscape contact: the surface height the joint's lowest point is lifted
/// to, and the friction the contact adds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LandscapeHit {
    pub height: f32,
    pub friction: f32,
}

/// The background's landscape test. The ground height is looked up
/// `LANDSCAPE_PROBE_RISE` above the point; a surface above the point (y grows
/// downward) is a hit. `height` answers `None` where no landscape covers the
/// query.
pub fn background_landscape(
    point: [f32; 3],
    height: impl FnOnce([f32; 3]) -> Option<f32>,
) -> Option<LandscapeHit> {
    use crate::fall_control::ee;
    let probe = [point[0], ee::sub(point[1], LANDSCAPE_PROBE_RISE), point[2]];
    let height = height(probe)?;
    (height < point[1]).then_some(LandscapeHit {
        height,
        friction: LANDSCAPE_FRICTION,
    })
}

/// Every new manager copies this into its world-list switch; nothing changes
/// it, so no manager reads the world lists.
pub const DEFAULT_ENABLE_WORLD: bool = false;

/// A world-list collider or point constraint with its node's world-with-pivot
/// matrix this Run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldCollider {
    pub spec: ColliderSpec,
    pub matrix: Matrix,
}

/// The world lists as a Run hands them to the managers. A `None` is a hole,
/// or an entry whose matrix has no answer; either is skipped.
#[derive(Debug, Default, Clone, Copy)]
pub struct WorldInputs<'a> {
    pub collisions: &'a [Option<WorldCollider>],
    pub constraints: &'a [Option<WorldCollider>],
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Engine behaviour that is not reproduced, reported with context rather than
/// silently kept as an animation-only outfit.
///
/// Reporting is all a diagnostic does: the manager that carries it is still
/// simulated, and only the named branch is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Diagnostic {
    /// Not emitted by current rigs; saved rigs may still carry it.
    LandscapeConstraint {
        manager: u32,
        joint: u32,
    },

    UnportedLinkCollision {
        manager: u32,
        link: u32,
        flags: u8,
    },

    UnknownLinkKind {
        manager: u32,
        link: u32,
        kind: u8,
    },
    /// An FSS node type whose collider construction has not been settled.
    UnsupportedCollider {
        manager: u32,
        node: u32,
        node_type: u8,
    },

    UnsupportedPointConstraint {
        manager: u32,
        node: u32,
        node_type: u8,
    },

    /// Not emitted by current rigs; saved rigs may still carry it.
    GlobalCollisionListAbsent {
        manager: u32,
    },

    /// Not emitted by current rigs; saved rigs may still carry it.
    GlobalConstraintListAbsent {
        manager: u32,
    },

    WindEmittersAbsent {
        manager: u32,
    },

    TimestepSubdivisionAbsent,
    /// A link whose endpoints coincide. The engine divides by zero here; the link
    /// is skipped and reported instead.
    DegenerateLink {
        manager: u32,
        link: u32,
    },
    /// A contact whose normal has zero length, for the same reason.
    DegenerateContact {
        manager: u32,
        link: u32,
    },
}

impl Diagnostic {
    /// The manager this diagnostic belongs to, when it names one.
    pub fn manager(self) -> Option<u32> {
        match self {
            Self::LandscapeConstraint { manager, .. }
            | Self::UnportedLinkCollision { manager, .. }
            | Self::UnknownLinkKind { manager, .. }
            | Self::UnsupportedCollider { manager, .. }
            | Self::UnsupportedPointConstraint { manager, .. }
            | Self::GlobalCollisionListAbsent { manager }
            | Self::GlobalConstraintListAbsent { manager }
            | Self::WindEmittersAbsent { manager }
            | Self::DegenerateLink { manager, .. }
            | Self::DegenerateContact { manager, .. } => Some(manager),
            Self::TimestepSubdivisionAbsent => None,
        }
    }

    /// Whether the diagnostic names one authored object — a joint, a link or a
    /// collider node — rather than an engine-wide input with no producer here.
    ///
    /// It is **not** a refusal: nothing stops the manager. It exists so a report
    /// can separate "this model authored something that is skipped" from "there
    /// is no world wind list at all".
    pub fn is_authored(self) -> bool {
        matches!(
            self,
            Self::LandscapeConstraint { .. }
                | Self::UnportedLinkCollision { .. }
                | Self::UnknownLinkKind { .. }
                | Self::UnsupportedCollider { .. }
                | Self::UnsupportedPointConstraint { .. }
        )
    }
}

// ---------------------------------------------------------------------------
// Matrix and quaternion arithmetic, in the engine's order
// ---------------------------------------------------------------------------

/// The VU0 matrix multiply's row product, matching
/// `lycoris_assets::transform::multiply_rows` term for term.
pub fn multiply(left: &Matrix, right: &Matrix) -> Matrix {
    let mut result = [[0.; 4]; 4];
    for (row, output) in result.iter_mut().enumerate() {
        for (column, value) in output.iter_mut().enumerate() {
            let mut acc = right[0][column] * left[row][0];
            acc += right[1][column] * left[row][1];
            acc += right[2][column] * left[row][2];
            *value = acc + right[3][column] * left[row][3];
        }
    }
    result
}

/// The VU0 quaternion-to-matrix micro (`0xE5`): the transposed Hamilton form
/// the engine composes with, in the micro program's VU0 order
/// ([`crate::vu0::micro_quaternion_matrix`]).
pub fn quaternion_rows(q: [f32; 4], position: [f32; 3]) -> Matrix {
    crate::vu0::micro_quaternion_matrix(q, position)
}

const ROOT_QUATERNION_SLOTS: usize = 256;

/// The angle words and the quaternion words they convert to.
type RootQuaternionEntry = Option<([u32; 3], [u32; 4])>;

thread_local! {
    static ROOT_QUATERNIONS: [Cell<RootQuaternionEntry>; ROOT_QUATERNION_SLOTS] =
        const { [const { Cell::new(None) }; ROOT_QUATERNION_SLOTS] };
}

fn root_quaternion_slot(key: [u32; 3]) -> usize {
    let mixed = key[0] ^ key[1].rotate_left(11) ^ key[2].rotate_left(22);
    (mixed.wrapping_mul(0x9E37_79B1) >> 24) as usize
}

/// A pure function of the three angle words; repeats come from a small
/// per-thread table keyed by the exact words.
#[must_use]
pub fn root_quaternion(euler: [f32; 3]) -> [f32; 4] {
    let key = euler.map(f32::to_bits);
    ROOT_QUATERNIONS.with(|table| {
        let cell = &table[root_quaternion_slot(key)];
        if let Some((_, words)) = cell.get().filter(|(stored, _)| *stored == key) {
            return words.map(f32::from_bits);
        }
        let quaternion = root_quaternion_uncached(euler);
        cell.set(Some((key, quaternion.map(f32::to_bits))));
        quaternion
    })
}

fn root_quaternion_uncached(euler: [f32; 3]) -> [f32; 4] {
    // Euler to quaternion: each unit rotation is the precise sincos of
    // mul.s 0.5 * angle, mul.s of the axis by the sine. The normalisation
    // after each unit rotation and after the products is VU0 micro 0xCE
    // (`crate::vu0::micro_normalize4`).
    use crate::fall_control::ee;
    let unit = |axis: [f32; 3], angle: f32| -> [f32; 4] {
        let half = ee::mul(0.5, angle);
        let [cosine, sine] =
            crate::head_look::precious_sincos(half).unwrap_or_else(|_| [half.cos(), half.sin()]);
        crate::vu0::micro_normalize4([
            ee::mul(axis[0], sine),
            ee::mul(axis[1], sine),
            ee::mul(axis[2], sine),
            cosine,
        ])
    };
    // Each lane a mul.s, mula.s/madd.s, adda.s and msub.s (w: mula.s,
    // msub.s, suba.s, msub.s).
    let product = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        let [ax, ay, az, aw] = a;
        let [bx, by, bz, bw] = b;
        [
            ee::sub(
                ee::add(ee::mul(ay, bz), ee::add(ee::mul(aw, bx), ee::mul(bw, ax))),
                ee::mul(az, by),
            ),
            ee::sub(
                ee::add(ee::mul(az, bx), ee::add(ee::mul(aw, by), ee::mul(bw, ay))),
                ee::mul(ax, bz),
            ),
            ee::sub(
                ee::add(ee::mul(ax, by), ee::add(ee::mul(aw, bz), ee::mul(bw, az))),
                ee::mul(ay, bx),
            ),
            ee::sub(
                ee::sub(ee::sub(ee::mul(aw, bw), ee::mul(ax, bx)), ee::mul(ay, by)),
                ee::mul(az, bz),
            ),
        ]
    };
    let x = unit([-1., 0., 0.], euler[0]);
    let y = unit([0., -1., 0.], euler[1]);
    let z = unit([0., 0., 1.], euler[2]);

    crate::vu0::micro_normalize4(product(z, product(x, y)))
}

#[must_use]
pub fn root_matrix(euler: [f32; 3], position: [f32; 3]) -> Matrix {
    quaternion_rows(root_quaternion(euler), position)
}

pub(crate) fn normalize(q: [f32; 4]) -> [f32; 4] {
    let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if length == 0. || !length.is_finite() {
        return [0., 0., 0., 1.];
    }
    let inverse = 1. / length;
    q.map(|value| value * inverse)
}

pub fn inverse_rotate(matrix: &Matrix) -> Matrix {
    let mut result = [[0.; 4]; 4];
    for (row, output) in result.iter_mut().take(3).enumerate() {
        for (column, value) in output.iter_mut().take(3).enumerate() {
            *value = matrix[column][row];
        }
        let mut translation = matrix[0][row] * matrix[0][3];
        translation += matrix[1][row] * matrix[1][3];
        translation += matrix[2][row] * matrix[2][3];
        output[3] = -translation;
    }
    result[3][3] = 1.;
    result
}

pub fn transform_point(matrix: &Matrix, point: [f32; 3]) -> [f32; 3] {
    let mut out = [0.; 3];
    for (row, value) in out.iter_mut().enumerate() {
        let m = matrix[row];
        let mut acc = m[0] * point[0] + m[1] * point[1];
        acc += m[2] * point[2];
        *value = acc + m[3];
    }
    out
}

/// The rotation-only product, used for a direction rather than a point.
pub fn transform_direction(matrix: &Matrix, direction: [f32; 3]) -> [f32; 3] {
    let mut out = [0.; 3];
    for (row, value) in out.iter_mut().enumerate() {
        let m = matrix[row];
        let acc = m[0] * direction[0] + m[1] * direction[1];
        *value = acc + m[2] * direction[2];
    }
    out
}

/// `c.lt.s` semantics: an unordered compare is false, so NaN is never "less".
fn less(a: f32, b: f32) -> bool {
    matches!(a.partial_cmp(&b), Some(Ordering::Less))
}

/// `c.le.s` semantics, with the same unordered rule.
fn less_equal(a: f32, b: f32) -> bool {
    matches!(a.partial_cmp(&b), Some(Ordering::Less | Ordering::Equal))
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// `vmul.xyz` then `vadday.x`/`vmaddz.x`: `(x*x + y*y) + z*z`, all f32.
fn square_length(a: [f32; 3]) -> f32 {
    ((a[0] * a[0]) + (a[1] * a[1])) + a[2] * a[2]
}

/// Fast slerp. The dot is a COP1 mula.s/madd.s/adda.s chain and the angle is
/// the fast acos of it, or of its neg.s when negative. Below 0.01 (`c.lt.s`
/// 0x3C23D70A) the weights are (`sub.s` 1 - t, t); otherwise `sub.s`/`mul.s`
/// (theta (1 - t), theta t, theta) go through the fast three-sine (VU0 micro
/// 0x13D/0x143/0x14F, [`crate::vu0::micro_fast_sin3`]) and Q = VDIV 1 / sin
/// theta. The blend is VU0: ACC = b * w_b (`vmulay`), then `vmsubx` (negative
/// dot) or `vmaddx` a * w_a, times Q on the sine arm (`vmulq`); the result is
/// normalised with the same sequence as micro 0xCE.
pub fn fast_slerp(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    use crate::{fall_control::ee, vu0};
    let dot = ee::add(
        ee::add(
            ee::mul(a[2], b[2]),
            ee::add(ee::mul(a[1], b[1]), ee::mul(a[0], b[0])),
        ),
        ee::mul(a[3], b[3]),
    );
    let flip = ee::lt(dot, 0.0);
    let theta = crate::particles::frame::fast_acos(if flip { ee::neg(dot) } else { dot });
    let blend = |wa: f32, wb: f32| -> [f32; 4] {
        std::array::from_fn(|lane| {
            let acc = vu0::mul(b[lane], wb);
            if flip {
                vu0::msub(acc, a[lane], wa)
            } else {
                vu0::madd(acc, a[lane], wa)
            }
        })
    };
    let out = if ee::lt(theta, FAST_SLERP_ANGLE_EPSILON) {
        blend(ee::sub(1.0, s), s)
    } else {
        let rest = ee::sub(1.0, s);
        let sines = vu0::micro_fast_sin3([ee::mul(theta, rest), ee::mul(theta, s), theta]);
        let q = vu0::div(1.0, sines[2]);
        blend(sines[0], sines[1]).map(|lane| vu0::mul(lane, q))
    };
    vu0::micro_normalize4(out)
}

/// Matrix to quaternion. The scale is not stripped and no Euler angles are
/// involved before producing the quaternion used by PRS.
pub fn quaternion_from_matrix(matrix: &Matrix) -> [f32; 4] {
    // All COP1: add.s trace, `c.lt.s 1`, sqrt.s, mul.s 2 and 0.25, one
    // div.s 1/twice, sub.s/add.s then mul.s.
    use crate::fall_control::ee;
    let trace = ee::add(
        matrix[3][3],
        ee::add(matrix[2][2], ee::add(matrix[0][0], matrix[1][1])),
    );
    if !ee::lt(trace, 1.0) {
        let twice = ee::mul(2.0, ee::sqrt(trace));
        let reciprocal = ee::div(1.0, twice);
        [
            ee::mul(reciprocal, ee::sub(matrix[1][2], matrix[2][1])),
            ee::mul(reciprocal, ee::sub(matrix[2][0], matrix[0][2])),
            ee::mul(reciprocal, ee::sub(matrix[0][1], matrix[1][0])),
            ee::mul(0.25, twice),
        ]
    } else {
        // `c.le.s` picks the largest diagonal.
        let mut i = if ee::le(matrix[0][0], matrix[1][1]) {
            1
        } else {
            0
        };
        if !ee::le(matrix[2][2], matrix[i][i]) {
            i = 2;
        }
        let j = (i + 1) % 3;
        let k = (j + 1) % 3;
        let root = ee::sqrt(ee::add(
            1.0,
            ee::sub(ee::sub(matrix[i][i], matrix[j][j]), matrix[k][k]),
        ));
        let twice = ee::mul(2.0, root);
        let reciprocal = ee::div(1.0, twice);
        let mut result = [0.0; 4];
        result[i] = ee::mul(0.25, twice);
        result[j] = ee::mul(reciprocal, ee::add(matrix[i][j], matrix[j][i]));
        result[k] = ee::mul(reciprocal, ee::add(matrix[i][k], matrix[k][i]));
        result[3] = ee::mul(reciprocal, ee::sub(matrix[j][k], matrix[k][j]));
        result
    }
}

pub fn quaternion_multiply(turn: [f32; 4], q: [f32; 4]) -> [f32; 4] {
    let (x, y, z, w) = (turn[0], turn[1], turn[2], turn[3]);
    let (bx, by, bz, bw) = (q[0], q[1], q[2], q[3]);
    [
        w * bx + x * bw + y * bz - z * by,
        w * by + y * bw + z * bx - x * bz,
        w * bz + z * bw + x * by - y * bx,
        w * bw - x * bx - y * by - z * bz,
    ]
}

/// The squared distance from a point to a segment, all VU0: the segment
/// `origin + t dir`, `point`. `vsub` point - origin, a = dir.dir and
/// b = (point - origin).dir (`vmul`, `vadday.x`, `vmaddz.x` by 1); b <= 0
/// (`c.le.s`) gives t = 0 and |point - origin|^2; otherwise VDIV b / a, and
/// b not below a (`c.lt.s`) gives t = 1 and |point - origin - dir|^2, else
/// t = Q (`vaddq.x` 0 + Q) and |ACC - dir Q|^2 (`vaddax`, `vmsubq`).
/// Returns (squared distance, t).
pub fn point_segment_squared_distance(
    origin: [f32; 3],
    dir: [f32; 3],
    point: [f32; 3],
) -> (f32, f32) {
    use crate::vu0;
    let lanes = |v: [f32; 3]| vu0::madd(vu0::add(v[0], v[1]), 1.0, v[2]);
    let product = |a: [f32; 3], b: [f32; 3]| {
        [
            vu0::mul(a[0], b[0]),
            vu0::mul(a[1], b[1]),
            vu0::mul(a[2], b[2]),
        ]
    };
    let delta = vu0::sub3(point, origin);
    let square = lanes(product(dir, dir));
    let along = lanes(product(delta, dir));
    if crate::fall_control::ee::le(along, 0.0) {
        return (lanes(product(delta, delta)), 0.0);
    }
    let quotient = vu0::div(along, square);
    if !crate::fall_control::ee::lt(along, square) {
        let rest = vu0::sub3(delta, dir);
        return (lanes(product(rest, rest)), 1.0);
    }
    let t = vu0::add(0.0, quotient);
    let rest: [f32; 3] =
        std::array::from_fn(|lane| vu0::msub(vu0::add(delta[lane], 0.0), dir[lane], quotient));
    (lanes(product(rest, rest)), t)
}

/// Sphere and capsule intersection for a link segment `p1 + t delta` against
/// a sphere centre or a capsule `origin + s axis`: the squared distance within
/// `reach`^2 (`mul.s`, `c.le.s`); the normal on VU0 (`vaddax` p1 + 0,
/// `vmaddax` + delta t, `vmsubw`/`vmsubaw` - origin, `vmsubx` - axis s), the
/// depth `sub.s` reach - `sqrt.s`(squared), and the unit by VRSQRT 1 /
/// |normal| (`vmulq`). Returns (unit, t, depth).
pub fn link_contact(
    origin: [f32; 3],
    axis: Option<[f32; 3]>,
    p1: [f32; 3],
    delta: [f32; 3],
    reach: f32,
) -> Option<([f32; 3], f32, f32)> {
    use crate::{fall_control::ee, vu0};
    let (squared, s, t) = match axis {
        Some(axis) => segment_squared_distance(origin, axis, p1, delta),
        None => {
            let (squared, t) = point_segment_squared_distance(p1, delta, origin);
            (squared, 0.0, t)
        }
    };
    if !ee::le(squared, ee::mul(reach, reach)) {
        return None;
    }
    let normal: [f32; 3] = std::array::from_fn(|lane| {
        let acc = vu0::msub(
            vu0::madd(vu0::add(p1[lane], 0.0), delta[lane], t),
            origin[lane],
            1.0,
        );
        match axis {
            Some(axis) => vu0::msub(acc, axis[lane], s),
            None => acc,
        }
    });
    let depth = ee::sub(reach, ee::sqrt(squared));
    let scale = vu0::rsqrt(1.0, vu0::length2(normal));
    Some((normal.map(|lane| vu0::mul(lane, scale)), t, depth))
}

/// The (s, t) of [`segment_squared_distance`].
pub fn segment_parameters(p0: [f32; 3], d0: [f32; 3], p1: [f32; 3], d1: [f32; 3]) -> (f32, f32) {
    let (_, s, t) = segment_squared_distance(p0, d0, p1, d1);
    (s, t)
}

/// The squared distance between two segments (`this` = p0 + s d0, the other
/// p1 + t d1, s and t in [0, 1]): returns (|squared distance|, s, t).
///
/// The setup is VU0 (`crate::vu0`): diff = p0 - p1, a00 = d0.d0,
/// a01 = -(d0.d1), a11 = d1.d1, b0 = diff.d0, c = diff.diff (each `vmul`,
/// `vadday.x`, `vmaddz.x` by 1), det = |a11 a00 - a01 a01| (`vmula`/`vmsub`,
/// `vabs`), b1 = diff.(-d1), s = b1 a01 - a11 b0, t = b0 a01 - a00 b1. The
/// regions after it are COP1 in the instruction order of each arm (`madd.s`
/// as ACC + product); det below 0x3727C5AC takes the parallel arms, where b1
/// is the COP1 -(diff.d1).
pub fn segment_squared_distance(
    p0: [f32; 3],
    d0: [f32; 3],
    p1: [f32; 3],
    d1: [f32; 3],
) -> (f32, f32, f32) {
    use crate::fall_control::ee::{add, div, le, lt, mul, neg};
    use crate::vu0;
    let lanes = |v: [f32; 3]| vu0::madd(vu0::add(v[0], v[1]), 1.0, v[2]);
    let product = |a: [f32; 3], b: [f32; 3]| {
        [
            vu0::mul(a[0], b[0]),
            vu0::mul(a[1], b[1]),
            vu0::mul(a[2], b[2]),
        ]
    };
    let diff = vu0::sub3(p0, p1);
    let a00 = lanes(product(d0, d0));
    let a01 = vu0::mul(lanes(product(d0, d1)), -1.0);
    let a11 = lanes(product(d1, d1));
    let b0 = lanes(product(diff, d0));
    let c = lanes(product(diff, diff));
    let det = vu0::msub(vu0::mul(a11, a00), a01, a01).abs();
    let madd = |acc: f32, a: f32, b: f32| add(acc, mul(a, b));
    // Shared arm tails (each written once per arm, same order).
    // t = 1, s = 0: c + (a11 + 2 b1).
    let s0_t1 = |b1: f32| add(c, add(a11, mul(2.0, b1)));
    // s = 1, t = 0: c + (a00 + 2 b0).
    let s1_t0 = || add(c, add(a00, mul(2.0, b0)));
    // s = t = 1 (ACC = c + (a00 + a11), + 2 * (b + tmp)).
    let s1_t1 = |b: f32, tmp: f32| madd(add(c, add(a00, a11)), 2.0, add(b, tmp));
    if lt(det, f32::from_bits(0x3727_c5ac)) {
        // Parallel segments.
        let dot_d1 = madd(
            add(mul(diff[0], d1[0]), mul(diff[1], d1[1])),
            diff[2],
            d1[2],
        );
        if !le(a01, 0.0) {
            if !lt(b0, 0.0) {
                return (c.abs(), 0.0, 0.0);
            }
            if le(neg(b0), a00) {
                let s = div(neg(b0), a00);
                return (add(c, mul(b0, s)).abs(), s, 0.0);
            }
            let tmp = add(a00, b0);
            let b1 = neg(dot_d1);
            if !lt(neg(tmp), a01) {
                return (s1_t1(b1, add(a01, b0)).abs(), 1.0, 1.0);
            }
            let t = div(neg(tmp), a01);
            let inner = madd(mul(a11, t), 2.0, add(a01, b1));
            let dist = add(add(c, add(a00, mul(2.0, b0))), mul(t, inner));
            return (dist.abs(), 1.0, t);
        }
        if !lt(neg(b0), a00) {
            return (s1_t0().abs(), 1.0, 0.0);
        }
        if le(b0, 0.0) {
            let s = div(neg(b0), a00);
            return (add(c, mul(b0, s)).abs(), s, 0.0);
        }
        let below = lt(b0, neg(a01));
        let b1 = neg(dot_d1);
        if !below {
            return (s0_t1(b1).abs(), 0.0, 1.0);
        }
        let t = div(neg(b0), a01);
        let dist = add(c, mul(t, madd(mul(2.0, b1), a11, t)));
        return (dist.abs(), 0.0, t);
    }
    let reversed = [
        vu0::mul(d1[0], -1.0),
        vu0::mul(d1[1], -1.0),
        vu0::mul(d1[2], -1.0),
    ];
    let b1 = lanes(product(diff, reversed));
    let s = vu0::msub(vu0::mul(b1, a01), a11, b0);
    let t = vu0::msub(vu0::mul(b0, a01), a00, b1);
    // Region "t = 1, s free".
    let t1_arm = |tmp: f32| {
        if !lt(tmp, 0.0) {
            (s0_t1(b1), 0.0, 1.0)
        } else if !lt(neg(tmp), a00) {
            (s1_t1(b1, tmp), 1.0, 1.0)
        } else {
            let s = div(neg(tmp), a00);
            (add(c, madd(add(a11, mul(tmp, s)), 2.0, b1)), s, 1.0)
        }
    };
    // Region "s = 1, t free".
    let s1_arm = |tmp: f32| {
        if !lt(tmp, 0.0) {
            (s1_t0(), 1.0, 0.0)
        } else if !lt(neg(tmp), a11) {
            (s1_t1(b0, tmp), 1.0, 1.0)
        } else {
            let t = div(neg(tmp), a11);
            (add(c, madd(add(a00, mul(tmp, t)), 2.0, b0)), 1.0, t)
        }
    };
    // Region "t = 0, s free".
    let t0_arm = || {
        if !lt(b0, 0.0) {
            (c, 0.0, 0.0)
        } else if !lt(neg(b0), a00) {
            (s1_t0(), 1.0, 0.0)
        } else {
            let s = div(neg(b0), a00);
            (add(c, mul(b0, s)), s, 0.0)
        }
    };
    // Region "s = 0, t free".
    let s0_arm = || {
        if !lt(b1, 0.0) {
            (c, 0.0, 0.0)
        } else if !lt(neg(b1), a11) {
            (s0_t1(b1), 0.0, 1.0)
        } else {
            let t = div(neg(b1), a11);
            (add(c, mul(b1, t)), 0.0, t)
        }
    };
    let (dist, s, t) = if lt(s, 0.0) {
        if lt(t, 0.0) {
            // Region 6.
            if lt(b0, 0.0) { t0_arm() } else { s0_arm() }
        } else if le(t, det) {
            // Region 5.
            s0_arm()
        } else {
            // Region 4.
            let tmp = add(a01, b0);
            if lt(tmp, 0.0) { t1_arm(tmp) } else { s0_arm() }
        }
    } else if le(s, det) {
        if lt(t, 0.0) {
            // Region 7.
            t0_arm()
        } else if le(t, det) {
            // Region 0, interior.
            let inverse = div(1.0, det);
            let t = mul(t, inverse);
            let s = mul(s, inverse);
            let first = madd(add(mul(a00, s), mul(a01, t)), 2.0, b0);
            let second = add(mul(2.0, b1), add(mul(a01, s), mul(a11, t)));
            (add(c, madd(mul(s, first), t, second)), s, t)
        } else {
            // Region 3.
            t1_arm(add(a01, b0))
        }
    } else if lt(t, 0.0) {
        // Region 8.
        if lt(neg(b0), a00) {
            t0_arm()
        } else {
            s1_arm(add(a01, b1))
        }
    } else if le(t, det) {
        // Region 1.
        s1_arm(add(a01, b1))
    } else {
        // Region 2. With -tmp <= a00 known there is no (1, 1) arm: s = 0 or
        // `div.s` -tmp / a00.
        let tmp = add(a01, b0);
        if !le(neg(tmp), a00) {
            s1_arm(add(a01, b1))
        } else if !lt(tmp, 0.0) {
            (s0_t1(b1), 0.0, 1.0)
        } else {
            let s = div(neg(tmp), a00);
            (add(c, madd(add(a11, mul(tmp, s)), 2.0, b1)), s, 1.0)
        }
    };
    // s and t stored, abs.s of the distance.
    (dist.abs(), s, t)
}

// ---------------------------------------------------------------------------
// The four per-branch primitives, each one engine routine
// ---------------------------------------------------------------------------

/// The external joint force, all VU0 (`crate::vu0`): ACC = position
/// (`vaddax` + vf0.x), gravity `vmaddax.y` ACC.y + gravity.y * dt^2 (`vmul.x` dt*dt),
/// force `vmaddax.xyz` ACC + force * dt, drag `vmul.x` drag * dt then
/// `vmsubax.xyz` ACC - velocity * that, and the result `vmaddx.xyz` ACC +
/// velocity * dt.
pub fn external_force(
    position: [f32; 3],
    velocity: [f32; 3],
    force: [f32; 3],
    drag: f32,
    dt: f32,
    flags: u8,
) -> [f32; 3] {
    use crate::vu0;
    let mut acc = position.map(|lane| vu0::add(lane, 0.0));
    if flags & joint_flags::GRAVITY != 0 {
        acc[1] = vu0::madd(acc[1], GRAVITY, vu0::mul(dt, dt));
    }
    if flags & joint_flags::FORCE != 0 {
        for (value, force) in acc.iter_mut().zip(force) {
            *value = vu0::madd(*value, force, dt);
        }
    }
    if flags & joint_flags::DRAG != 0 {
        let drag = vu0::mul(drag, dt);
        for (value, velocity) in acc.iter_mut().zip(velocity) {
            *value = vu0::msub(*value, velocity, drag);
        }
    }
    for (value, velocity) in acc.iter_mut().zip(velocity) {
        *value = vu0::madd(*value, velocity, dt);
    }
    acc
}

/// The string (`spring` None) and spring (`spring` = `mul.s` stiffness * dt)
/// internal forces. Both ends fixed returns at once. VU0: delta = target -
/// source (`vsub.xyz`), (x*x + y*y) + 1*z*z, VSQRT; a fixed source takes
/// masses (1, 0), else a fixed target (0, 1). error = `sub.s` distance - rest,
/// times the spring factor (`mul.s`); unit = delta * VDIV 1 / distance. Both
/// masses 0 (`c.eq.s`): each end moves by `mul.s` 0.5 * error; otherwise
/// share = `div.s` error / (`add.s` source + target mass), the source moving
/// by target mass * share and the target by source mass * share: `vmulaw`
/// position * 1, then `vmaddx` / `vmsubx` unit * that. A zero-length link is
/// not skipped: VDIV gives +Fmax and the zero delta keeps both ends where they
/// are.
pub fn internal_force(
    positions: ([f32; 3], [f32; 3]),
    fixed: (bool, bool),
    masses: (f32, f32),
    rest: f32,
    spring: Option<f32>,
) -> Option<([f32; 3], [f32; 3])> {
    use crate::{fall_control::ee, vu0};
    if fixed.0 && fixed.1 {
        return None;
    }
    let (source, target) = positions;
    let delta = vu0::sub3(target, source);
    let distance = vu0::length(delta);
    let (mut source_mass, mut target_mass) = masses;
    if fixed.0 {
        source_mass = 1.0;
        target_mass = 0.0;
    } else if fixed.1 {
        source_mass = 0.0;
        target_mass = 1.0;
    }
    let both_zero = ee::eq(0.0, source_mass) && ee::eq(0.0, target_mass);
    let reciprocal = vu0::div(1.0, distance);
    let mut error = ee::sub(distance, rest);
    if let Some(scale) = spring {
        error = ee::mul(error, scale);
    }
    let unit = delta.map(|lane| vu0::mul(lane, reciprocal));
    let (source_share, target_share) = if both_zero {
        let half = ee::mul(CONSTRAINT_HALF, error);
        (half, half)
    } else {
        let share = ee::div(error, ee::add(source_mass, target_mass));
        (ee::mul(target_mass, share), ee::mul(source_mass, share))
    };
    let source = std::array::from_fn(|lane| {
        vu0::madd(vu0::mul(source[lane], 1.0), unit[lane], source_share)
    });
    let target = std::array::from_fn(|lane| {
        vu0::msub(vu0::mul(target[lane], 1.0), unit[lane], target_share)
    });
    Some((source, target))
}

/// The constraint force, VU0: `vmulw.x` depth * 0.5, `vmulx` the normal by
/// it; both free: ACC = position + 0 then `vmaddw` / `vmaddx` force * (1 -
/// along) and force * along; one end fixed: ACC = position * 1 (`vmulaw`)
/// then `vmaddz` force * 100 past the limit (`c.lt.s` 0x3C23D70A for a fixed
/// source, not `c.le.s` 0x3F7D70A4 for a fixed target), else `vmaddq` force *
/// VDIV 1 / along.
pub fn constraint_force(
    positions: ([f32; 3], [f32; 3]),
    fixed: (bool, bool),
    normal: [f32; 3],
    along: f32,
    depth: f32,
) -> ([f32; 3], [f32; 3]) {
    use crate::vu0;
    let (mut source, mut target) = positions;
    if fixed.0 && fixed.1 {
        return (source, target);
    }
    let force = normal.map(|lane| vu0::mul(lane, vu0::mul(depth, CONSTRAINT_HALF)));
    if !fixed.0 && !fixed.1 {
        let rest = vu0::sub(1.0, along);
        for (lane, force) in force.into_iter().enumerate() {
            source[lane] = vu0::madd(vu0::add(source[lane], 0.0), force, rest);
            target[lane] = vu0::madd(vu0::add(target[lane], 0.0), force, along);
        }
    } else if fixed.0 {
        let share = if less(along, FIXED_SOURCE_LIMIT) {
            FIXED_END_LIMIT
        } else {
            vu0::div(1.0, along)
        };
        for (lane, force) in force.into_iter().enumerate() {
            target[lane] = vu0::madd(vu0::mul(target[lane], 1.0), force, share);
        }
    } else {
        let share = if !less_equal(along, FIXED_TARGET_LIMIT) {
            FIXED_END_LIMIT
        } else {
            vu0::div(1.0, along)
        };
        for (lane, force) in force.into_iter().enumerate() {
            source[lane] = vu0::madd(vu0::mul(source[lane], 1.0), force, share);
        }
    }
    (source, target)
}

/// The box constraint's per-lane part: `sub.s` l - r `c.lt.s` `neg.s` extent
/// gives `add.s` -extent + r; else `add.s` l + r not `c.le.s` extent gives
/// `sub.s` extent - r. `local` comes from the node's inverse world by
/// [`crate::vu0::transform_rows`]; a hit goes back through its world rotation
/// the same way.
pub fn box_constraint(local: [f32; 3], radius: f32, extents: [f32; 3]) -> Option<[f32; 3]> {
    use crate::fall_control::ee;
    let mut corrected = local;
    let mut changed = false;
    for (lane, extent) in extents.into_iter().enumerate() {
        let low = ee::neg(extent);
        if ee::lt(ee::sub(local[lane], radius), low) {
            corrected[lane] = ee::add(low, radius);
            changed = true;
        } else if !ee::le(ee::add(local[lane], radius), extent) {
            corrected[lane] = ee::sub(extent, radius);
            changed = true;
        }
    }
    if changed { Some(corrected) } else { None }
}

/// The plane constraint, VU0: `vsub.xyz` point - origin, `vmul.xyz` by the
/// normal, `vadday.x`/`vmaddz.x` by 1, `vsub.x` the radius; `c.le.s` 0, then
/// `vaddax` point + 0 and `vmsubx.xyz` ACC - normal * distance.
pub fn plane_constraint(
    point: [f32; 3],
    radius: f32,
    origin: [f32; 3],
    normal: [f32; 3],
) -> Option<[f32; 3]> {
    use crate::vu0;
    let delta = vu0::sub3(point, origin);
    let product: [f32; 3] = std::array::from_fn(|lane| vu0::mul(delta[lane], normal[lane]));
    let distance = vu0::sub(
        vu0::madd(vu0::add(product[0], product[1]), 1.0, product[2]),
        radius,
    );
    if !crate::fall_control::ee::le(distance, 0.0) {
        return None;
    }
    Some(std::array::from_fn(|lane| {
        vu0::msub(vu0::add(point[lane], 0.0), normal[lane], distance)
    }))
}

pub fn limited_plane_constraint(
    point: [f32; 3],
    radius: f32,
    origin: [f32; 3],
    normal: [f32; 3],
    local: [f32; 3],
    limit_x: f32,
    limit_z: f32,
) -> Option<[f32; 3]> {
    // The limited plane: the plane part as above, then local x against the
    // x limit and z against the z limit: `sub.s` l - r `c.lt.s` `neg.s`
    // limit, or `add.s` l + r not `c.le.s` limit, returns 0.
    use crate::fall_control::ee;
    let corrected = plane_constraint(point, radius, origin, normal)?;
    for (lane, limit) in [(0usize, limit_x), (2usize, limit_z)] {
        if ee::lt(ee::sub(local[lane], radius), ee::neg(limit)) {
            return None;
        }
        if !ee::le(ee::add(local[lane], radius), limit) {
            return None;
        }
    }
    Some(corrected)
}

/// The IK turn of the standard IK (and of the collision IK), all VU0: both
/// vectors scaled by VRSQRT 1 / sqrt((x*x + y*y) + 1*z*z) with no zero test (a
/// zero vector stays zero), dot = (cx dx + cy dy) + cz dz (`vmula.x`,
/// `vmadday.x`, `vmaddz.x` on the `vmr32` lanes), cross d x c (`vopmula` d, c;
/// `vopmsub` c, d), s = 2 + dot * 2 (`vaddaw.x` vf30.w = 2, `vmaddw.x`). Only
/// `c.lt.s` dot 0x3F7FFFFE turns: VSQRT s, w = 1 * Q, Q = VDIV 1 / w, w * 0.5
/// (`vmulx.w` by vf29 = 0.5), xyz = cross * Q.
#[must_use]
pub fn ik_turn(current: [f32; 3], desired: [f32; 3]) -> Option<[f32; 4]> {
    use crate::vu0;
    let c = current.map(|lane| vu0::mul(lane, vu0::rsqrt(1.0, vu0::length2(current))));
    let d = desired.map(|lane| vu0::mul(lane, vu0::rsqrt(1.0, vu0::length2(desired))));
    let dot = vu0::madd(vu0::madd(vu0::mul(c[0], d[0]), c[1], d[1]), c[2], d[2]);
    let cross = [
        vu0::msub(vu0::mul(d[1], c[2]), c[1], d[2]),
        vu0::msub(vu0::mul(d[2], c[0]), c[2], d[0]),
        vu0::msub(vu0::mul(d[0], c[1]), c[0], d[1]),
    ];
    let twice = vu0::madd(vu0::add(0.0, 2.0), dot, 2.0);
    if !crate::fall_control::ee::lt(dot, IK_DOT_LIMIT) {
        return None;
    }
    let w = vu0::mul(1.0, vu0::sqrt(twice));
    let q = vu0::div(1.0, w);
    Some([
        vu0::mul(cross[0], q),
        vu0::mul(cross[1], q),
        vu0::mul(cross[2], q),
        vu0::mul(w, CONSTRAINT_HALF),
    ])
}

// ---------------------------------------------------------------------------
// Skeleton: the mutable node state the solver reads and writes
// ---------------------------------------------------------------------------

/// One node's authored transform channels.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeChannels {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// The node's own pivot, already composed.
    pub pivot: Matrix,

    pub runtime_root: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Skeleton {
    parents: Vec<Option<u32>>,
    child_start: Vec<u32>,
    child_list: Vec<u32>,
    position: Vec<[f32; 3]>,
    rotation: Vec<[f32; 4]>,
    scale: Vec<[f32; 3]>,
    scale_from_pose: Vec<bool>,
    /// Per node, [`NodeChannels::runtime_root`] after
    /// [`runtime_root_rule_enabled`]. A `true` node's local is
    /// [`IDENTITY`] for the whole life of the skeleton, so its world is
    /// exactly [`Skeleton::begin_input`]'s matrix.
    runtime_root: Vec<bool>,
    local: Vec<Matrix>,
    pivot: Vec<Matrix>,
    world: Vec<Matrix>,
    valid: Vec<bool>,
    dirty: Vec<bool>,
    /// Per node, the exact position, rotation and scale bits its local was
    /// last composed from; `None` once anything else wrote that local.
    #[serde(skip)]
    composed: Vec<Option<[u32; 10]>>,
    root: Matrix,
    stack: Vec<u32>,
}

/// What [`Skeleton::same_hierarchy`] compares, kept apart from any skeleton:
/// a root, parents, locals and pivots.
#[derive(Debug, Clone, Default)]
pub struct HierarchyCopy {
    parents: Vec<Option<u32>>,
    root: Matrix,
    local: Vec<Matrix>,
    pivot: Vec<Matrix>,
}

fn reserved<T: Clone>(value: T, count: usize) -> io::Result<Vec<T>> {
    let mut target = Vec::new();
    target.try_reserve_exact(count).map_err(io::Error::other)?;
    target.resize(count, value);
    Ok(target)
}

fn authored_scale(scale: [f32; 3], rule: bool) -> [f32; 3] {
    if rule && !scale.iter().any(|value| value.abs() > 1e-8) {
        return [1.; 3];
    }
    scale
}

/// The host ablation switch for the runtime-root rule:
/// `LYCORIS_DYNAMICS_ROOT=off` builds every [`Skeleton`] without it — the
/// authored category-3 block composed verbatim — so one build produces both
/// halves of a before/after pair, as `LYCORIS_PARTICLE_DRAW` and
/// `LYCORIS_ATTACH_FOLD` do.
///
/// It is read once per process and never enters a frame's state, a report or
/// a digest. Any value other than the literal `off` leaves the rule on, which
/// is the default and the only supported playback behaviour.
#[must_use]
pub fn runtime_root_rule_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !std::env::var_os("LYCORIS_DYNAMICS_ROOT").is_some_and(|v| v == "off"))
}

#[must_use]
pub fn pre_fold_override_rule_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !std::env::var_os("LYCORIS_DYNAMICS_LOOK").is_some_and(|v| v == "off"))
}

#[must_use]
pub fn scoped_diagnostic_rule_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !std::env::var_os("LYCORIS_DYNAMICS_SCOPE").is_some_and(|v| v == "off"))
}

impl Skeleton {
    pub fn new(nodes: &[NodeChannels], parents: &[Option<u32>], root: Matrix) -> io::Result<Self> {
        if nodes.len() != parents.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "dynamics skeleton node and parent counts differ",
            ));
        }
        let count = nodes.len();
        let mut normalised = reserved(None, count)?;
        for (index, parent) in parents.iter().enumerate() {
            normalised[index] = match parent {
                Some(p) if (*p as usize) < count && *p as usize != index => Some(*p),
                Some(p) if (*p as usize) >= count => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("dynamics parent {p} outside {count} nodes"),
                    ));
                }
                _ => None,
            };
        }
        // Reject a cycle before any chain is followed, as the parent check
        // does when the dynamics are created.
        for index in 0..count {
            let mut walker = normalised[index];
            for step in 0..=count {
                match walker {
                    None => break,
                    Some(_) if step == count => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "cycle in the dynamics parent graph",
                        ));
                    }
                    Some(p) => walker = normalised[p as usize],
                }
            }
        }
        let mut counts = reserved(0u32, count + 1)?;
        for parent in normalised.iter().flatten() {
            counts[*parent as usize + 1] += 1;
        }
        for index in 1..counts.len() {
            counts[index] += counts[index - 1];
        }
        let child_start = counts.clone();
        let mut cursor = counts;
        let mut child_list = reserved(0u32, child_start[count] as usize)?;
        for (index, parent) in normalised.iter().enumerate() {
            if let Some(parent) = parent {
                let slot = cursor[*parent as usize] as usize;
                child_list[slot] = index as u32;
                cursor[*parent as usize] += 1;
            }
        }
        let mut skeleton = Self {
            parents: normalised,
            child_start,
            child_list,
            position: reserved([0.; 3], count)?,
            rotation: reserved([0., 0., 0., 1.], count)?,
            scale: reserved([1.; 3], count)?,
            scale_from_pose: reserved(false, count)?,
            runtime_root: reserved(false, count)?,
            local: reserved(IDENTITY, count)?,
            pivot: reserved(IDENTITY, count)?,
            world: reserved(IDENTITY, count)?,
            valid: reserved(false, count)?,
            dirty: reserved(false, count)?,
            composed: reserved(None, count)?,
            root,
            stack: Vec::new(),
        };
        skeleton
            .stack
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        let rule = runtime_root_rule_enabled();
        for (index, channels) in nodes.iter().enumerate() {
            skeleton.position[index] = channels.position;
            skeleton.rotation[index] = channels.rotation;
            skeleton.scale[index] = channels.scale;
            if rule && channels.runtime_root {
                skeleton.runtime_root[index] = true;
                skeleton.pivot[index] = IDENTITY;
                skeleton.local[index] = IDENTITY;
                continue;
            }
            skeleton.pivot[index] = channels.pivot;
            skeleton.local[index] = compose(
                channels.position,
                channels.rotation,
                authored_scale(channels.scale, rule),
            );
        }
        Ok(skeleton)
    }

    /// Every buffer the skeleton holds, on top of `size_of::<Skeleton>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let matrices = (self.local.capacity() + self.pivot.capacity() + self.world.capacity())
            * std::mem::size_of::<Matrix>();
        matrices
            + self.parents.capacity() * std::mem::size_of::<Option<u32>>()
            + (self.child_start.capacity() + self.child_list.capacity() + self.stack.capacity())
                * std::mem::size_of::<u32>()
            + self.position.capacity() * std::mem::size_of::<[f32; 3]>()
            + self.rotation.capacity() * std::mem::size_of::<[f32; 4]>()
            + self.scale.capacity() * std::mem::size_of::<[f32; 3]>()
            + self.scale_from_pose.capacity()
            + self.runtime_root.capacity()
            + self.valid.capacity()
            + self.dirty.capacity()
            + self.composed.capacity() * std::mem::size_of::<Option<[u32; 10]>>()
    }

    pub fn nodes(&self) -> usize {
        self.parents.len()
    }

    pub fn parent(&self, index: usize) -> Option<u32> {
        self.parents.get(index).copied().flatten()
    }

    pub fn set_parents(&mut self, parents: &[Option<u32>]) -> io::Result<()> {
        if parents == self.parents {
            return Ok(());
        }
        let count = self.nodes();
        if parents.len() != count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "live skeleton parent count differs",
            ));
        }
        for parent in parents.iter().flatten() {
            if *parent as usize >= count {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "live skeleton parent outside node graph",
                ));
            }
        }
        for index in 0..count {
            let mut walker = parents[index];
            for step in 0..=count {
                match walker {
                    None => break,
                    Some(_) if step == count => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "cycle in the live skeleton parent graph",
                        ));
                    }
                    Some(parent) => walker = parents[parent as usize],
                }
            }
        }
        let mut child_start = reserved(0u32, count + 1)?;
        for parent in parents.iter().flatten() {
            child_start[*parent as usize + 1] += 1;
        }
        for index in 1..child_start.len() {
            child_start[index] += child_start[index - 1];
        }
        let mut cursor = child_start.clone();
        let mut child_list = reserved(0u32, child_start[count] as usize)?;
        for (index, parent) in parents.iter().enumerate() {
            if let Some(parent) = parent {
                child_list[cursor[*parent as usize] as usize] = index as u32;
                cursor[*parent as usize] += 1;
            }
        }
        self.parents.copy_from_slice(parents);
        self.child_start = child_start;
        self.child_list = child_list;
        self.valid.fill(false);
        Ok(())
    }

    #[must_use]
    pub fn is_runtime_root(&self, index: usize) -> bool {
        self.runtime_root.get(index).copied().unwrap_or(false)
    }

    pub fn node_position(&self, index: usize) -> [f32; 3] {
        self.position.get(index).copied().unwrap_or([0.; 3])
    }

    pub fn node_rotation(&self, index: usize) -> [f32; 4] {
        self.rotation
            .get(index)
            .copied()
            .unwrap_or([0., 0., 0., 1.])
    }

    /// Start a tick: install the character's root matrix and drop every cached
    /// world, exactly as `lycoris_dynamics_step` clears its `valid` array.
    pub fn begin_input(&mut self, root: Matrix) {
        self.root = root;
        self.valid.fill(false);
        self.dirty.fill(false);
        self.scale_from_pose.fill(false);
    }

    pub fn input_position(&mut self, index: usize, value: [f32; 3], locked: Option<u32>) {
        if locked == Some(index as u32) || self.is_runtime_root(index) {
            return;
        }
        if let Some(slot) = self.position.get_mut(index) {
            *slot = value;
            self.dirty[index] = true;
        }
    }

    pub fn input_position_axis(
        &mut self,
        index: usize,
        axis: usize,
        value: f32,
        locked: Option<u32>,
    ) {
        if locked == Some(index as u32) || axis >= 3 || self.is_runtime_root(index) {
            return;
        }
        if let Some(slot) = self.position.get_mut(index) {
            slot[axis] = value;
            self.dirty[index] = true;
        }
    }

    pub fn input_rotation(&mut self, index: usize, value: [f32; 4]) {
        if self.is_runtime_root(index) {
            return;
        }
        if let Some(slot) = self.rotation.get_mut(index) {
            *slot = value;
            self.dirty[index] = true;
        }
    }

    pub fn input_scale(&mut self, index: usize, value: [f32; 3]) {
        if self.is_runtime_root(index) {
            return;
        }
        if let Some(slot) = self.scale.get_mut(index) {
            *slot = value;
            self.scale_from_pose[index] = true;
            self.dirty[index] = true;
        }
    }

    /// Recompose the locals of every node the tick's input touched.
    pub fn commit_input(&mut self) {
        if self.composed.len() != self.local.len() {
            self.composed.clear();
            self.composed.resize(self.local.len(), None);
        }
        for index in 0..self.local.len() {
            // A runtime-root node's local stays IDENTITY: its pose is the
            // matrix `begin_input` installed. Nothing can dirty it, because
            // every `input_*` refuses it; the test is restated here so the
            // law holds however the buffers were reached.
            if !self.dirty[index] || self.runtime_root[index] {
                continue;
            }
            let scale = if self.scale_from_pose[index] {
                // A zero that arrived on a channel is a real zero.
                self.scale[index]
            } else {
                // A zeroed AUTHORED scale block means "unset", not "collapse
                // the subtree" — [`authored_scale`], the rule `Skeleton::new`
                // composes with.
                authored_scale(self.scale[index], true)
            };
            // A local already composed from these exact inputs is kept.
            let key = compose_key(self.position[index], self.rotation[index], scale);
            if self.composed[index] == Some(key) {
                continue;
            }
            self.local[index] = compose(self.position[index], self.rotation[index], scale);
            self.composed[index] = Some(key);
        }
        self.valid.fill(false);
    }

    pub fn set_rotation(&mut self, index: usize, value: [f32; 4]) {
        let Some(slot) = self.rotation.get_mut(index) else {
            return;
        };
        *slot = value;
        let mut scale = self.scale[index];
        if scale == [0.; 3] {
            scale = [1.; 3];
        }
        let rows = quaternion_rows(value, self.position[index]);
        let local = &mut self.local[index];
        for (row, source) in local.iter_mut().take(3).zip(rows.iter()) {
            for (column, value) in row.iter_mut().take(3).enumerate() {
                *value = source[column] * scale[column];
            }
        }
        if let Some(composed) = self.composed.get_mut(index) {
            *composed = None;
        }
        self.invalidate(index);
    }

    pub fn set_position(&mut self, index: usize, value: [f32; 3]) {
        let Some(slot) = self.position.get_mut(index) else {
            return;
        };
        *slot = value;
        for (row, value) in self.local[index].iter_mut().take(3).zip(value) {
            row[3] = value;
        }
        if let Some(composed) = self.composed.get_mut(index) {
            *composed = None;
        }
        self.invalidate(index);
    }

    /// Puts a node's local channels back exactly as recorded.
    fn restore_local(
        &mut self,
        index: usize,
        position: [f32; 3],
        rotation: [f32; 4],
        local: Matrix,
    ) {
        if index >= self.local.len() {
            return;
        }
        self.position[index] = position;
        self.rotation[index] = rotation;
        self.local[index] = local;
        if let Some(composed) = self.composed.get_mut(index) {
            *composed = None;
        }
        self.invalidate(index);
    }

    fn invalidate(&mut self, index: usize) {
        self.stack.clear();
        self.stack.push(index as u32);
        while let Some(node) = self.stack.pop() {
            let node = node as usize;
            self.valid[node] = false;
            let (start, end) = (
                self.child_start[node] as usize,
                self.child_start[node + 1] as usize,
            );
            for slot in start..end {
                self.stack.push(self.child_list[slot]);
            }
        }
    }

    /// The node's unpivoted world matrix, rebuilt from the highest invalid
    /// ancestor down. Iterative, so a deep rig cannot exhaust the host stack.
    pub fn world(&mut self, index: usize) -> Matrix {
        if index >= self.local.len() {
            return self.root;
        }
        self.stack.clear();
        let mut node = index;
        loop {
            if self.valid[node] {
                break;
            }
            self.stack.push(node as u32);
            match self.parents[node] {
                Some(parent) => node = parent as usize,
                None => break,
            }
        }
        while let Some(node) = self.stack.pop() {
            let node = node as usize;
            let parent = match self.parents[node] {
                Some(parent) => self.world[parent as usize],
                None => self.root,
            };
            self.world[node] = multiply(&parent, &self.local[node]);
            self.valid[node] = true;
        }
        self.world[index]
    }

    /// `world * pivot`, the matrix a collider's volume is expressed in.
    pub fn render_world(&mut self, index: usize) -> Matrix {
        let world = self.world(index);
        multiply(&world, &self.pivot[index])
    }

    /// Copy what [`Skeleton::same_hierarchy`] compares into `copy`, reusing
    /// its buffers.
    pub fn copy_hierarchy(&self, copy: &mut HierarchyCopy) {
        copy.parents.clone_from(&self.parents);
        copy.root = self.root;
        copy.local.clone_from(&self.local);
        copy.pivot.clone_from(&self.pivot);
    }

    /// Whether every [`Skeleton::world`] and [`Skeleton::render_world`]
    /// answer equals the copied one's bit for bit: the same root, parents,
    /// locals and pivots.
    #[must_use]
    pub fn same_hierarchy(&self, other: &HierarchyCopy) -> bool {
        fn same(left: &[Matrix], right: &[Matrix]) -> bool {
            left.len() == right.len()
                && left
                    .iter()
                    .flatten()
                    .flatten()
                    .zip(right.iter().flatten().flatten())
                    .fold(0, |differ, (a, b)| differ | (a.to_bits() ^ b.to_bits()))
                    == 0
        }
        self.parents == other.parents
            && same(&[self.root], &[other.root])
            && same(&self.local, &other.local)
            && same(&self.pivot, &other.pivot)
    }

    fn world_translation(&mut self, index: usize) -> [f32; 3] {
        let world = self.world(index);
        [world[0][3], world[1][3], world[2][3]]
    }
}

fn compose_key(position: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> [u32; 10] {
    let mut key = [0; 10];
    for (slot, value) in key
        .iter_mut()
        .zip(position.into_iter().chain(rotation).chain(scale))
    {
        *slot = value.to_bits();
    }
    key
}

fn compose(position: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> Matrix {
    let mut rows = quaternion_rows(rotation, position);
    for row in rows.iter_mut().take(3) {
        for (value, scale) in row.iter_mut().take(3).zip(scale) {
            *value *= scale;
        }
    }
    rows
}

// ---------------------------------------------------------------------------
// Joint storage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Range {
    start: usize,
    len: usize,
}

impl Range {
    fn iter(self) -> impl Iterator<Item = usize> {
        self.start..self.start + self.len
    }
}

/// Every active manager's joints and links in one contiguous store, the same
/// ownership rule the ctypes bridge's 22-float slab enforced: one buffer, views
/// into it, never two copies that can drift.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct JointStore {
    node: Vec<u32>,
    fixed: Vec<bool>,
    group: Vec<u8>,
    is_target: Vec<bool>,
    position: Vec<[f32; 3]>,
    previous: Vec<[f32; 3]>,
    velocity: Vec<[f32; 3]>,
    last: Vec<[f32; 4]>,
    rest: Vec<[f32; 4]>,
    motion: Vec<[f32; 4]>,
    friction: Vec<f32>,
    link_rest: Vec<f32>,
    group_hit: Vec<bool>,
}

impl JointStore {
    /// Contiguous per-joint storage, sized once at `Rig::new`.
    fn retained_bytes(&self) -> usize {
        self.node.capacity() * std::mem::size_of::<u32>()
            + self.fixed.capacity()
            + self.group.capacity()
            + self.is_target.capacity()
            + (self.position.capacity() + self.previous.capacity() + self.velocity.capacity())
                * std::mem::size_of::<[f32; 3]>()
            + (self.last.capacity() + self.rest.capacity() + self.motion.capacity())
                * std::mem::size_of::<[f32; 4]>()
            + (self.friction.capacity() + self.link_rest.capacity()) * std::mem::size_of::<f32>()
            + self.group_hit.capacity()
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct ManagerState {
    halt_flags_54: u8,
    halt_flags_55: u8,
    spec: usize,
    node: u32,
    joints: Range,
    links: Range,
    groups: Range,
    blend: f32,
    timer: f32,
    ik_after_collision: bool,
    /// Whether this manager's collision and constraint passes also walk the
    /// world lists.
    #[serde(default)]
    world: bool,
}

/// Distinct diagnostics one rig retains.
///
/// `Run` executes every tick and two of the arms below - the degenerate link
/// and the degenerate contact - are raised from inside the solver, so the
/// channel is de-duplicated and capped: a diagnostic is a statement about the
/// model, and repeating it once a tick would grow the rig for the life of the
/// session and ride into every checkpoint.
pub const MAX_DIAGNOSTICS: usize = 64;

/// Record one diagnostic, once, into a rig's bounded channel.
///
/// Takes the two fields rather than `&mut self` so a caller already holding a
/// borrow of `specs` can report without releasing it.
fn note_diagnostic(list: &mut Vec<Diagnostic>, dropped: &mut u64, diagnostic: Diagnostic) {
    if list.contains(&diagnostic) {
        return;
    }
    if list.len() >= MAX_DIAGNOSTICS {
        *dropped = dropped.saturating_add(1);
        return;
    }
    list.push(diagnostic);
}

/// One node the solver overrode this tick, in the manager's joint order.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeOverride {
    pub node: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 4],

    pub base: Matrix,

    pub world: Matrix,
}

/// What the session hands the solver for one tick.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Tick {
    /// Monotonic tick index. Presenting the same tick twice must not step.
    pub tick: u64,
    /// Frames advanced this tick; the frame time is `sync / 60`.
    pub sync: f32,
    /// The character's placed root matrix.
    pub root: Matrix,

    pub command_serial: u32,
    /// The frame count that timer is loaded with.
    pub strong_frames: f32,
    /// Bit i: manager i's owning object has `flags & 0x59`, so its Run snaps
    /// the joints and returns.
    pub hidden_managers: u64,
}

impl Default for Tick {
    fn default() -> Self {
        Self {
            tick: 0,
            sync: 1.0,
            root: IDENTITY,
            command_serial: 0,
            strong_frames: 0.0,
            hidden_managers: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Rig
// ---------------------------------------------------------------------------

/// One joint node's local channels as a tick's input left them.
#[derive(Debug, Clone, Copy)]
struct PreStepNode {
    position: [f32; 3],
    rotation: [f32; 4],
    local: Matrix,
}

/// One character's connect-dynamics state: the immutable tables, the skeleton
/// it drives, and the reusable per-joint store.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Rig {
    specs: Vec<ManagerSpec>,
    managers: Vec<ManagerState>,
    store: JointStore,
    skeleton: Skeleton,
    diagnostics: Vec<Diagnostic>,
    outputs: Vec<NodeOverride>,
    last_tick: Option<u64>,
    command_serial: u32,
    locked_root: Option<u32>,
    diagnostics_dropped: u64,

    initialized_from_input: bool,
    /// A successful SAF323 store has changed a live collider object word.
    friction_written: bool,
    /// Every joint node as the last stepped tick's input left it, before any
    /// manager moved it; a clone made later in that tick starts from these.
    #[serde(skip)]
    pre_step: Vec<PreStepNode>,
}

impl Rig {
    /// Bind parsed tables to a skeleton. Managers whose tables reach behaviour
    /// that is not reproduced are diagnosed and left unsimulated: their nodes
    /// keep whatever the animation produced.
    pub fn new(
        specs: Vec<ManagerSpec>,
        skeleton: Skeleton,
        locked_root: Option<u32>,
    ) -> io::Result<Self> {
        let mut rig = Self {
            specs,
            managers: Vec::new(),
            store: JointStore::default(),
            skeleton,
            diagnostics: Vec::new(),
            outputs: Vec::new(),
            last_tick: None,
            command_serial: 0,
            locked_root,
            diagnostics_dropped: 0,
            initialized_from_input: true,
            friction_written: false,
            pre_step: Vec::new(),
        };
        note_diagnostic(
            &mut rig.diagnostics,
            &mut rig.diagnostics_dropped,
            Diagnostic::TimestepSubdivisionAbsent,
        );
        for index in 0..rig.specs.len() {
            rig.admit(index)?;
        }
        let outputs = rig.store.node.len();
        rig.outputs
            .try_reserve_exact(outputs)
            .map_err(io::Error::other)?;
        rig.pre_step
            .try_reserve_exact(outputs)
            .map_err(io::Error::other)?;
        Ok(rig)
    }

    pub fn defer_initialization_until_first_input(&mut self) {
        self.initialized_from_input = false;
    }

    /// Moves every manager's joints with the character: each joint's current and
    /// previous point get the character's position change, so a teleport carries
    /// the chains instead of flinging them.
    pub fn move_all_joints(&mut self, delta: [f32; 3]) {
        for state in &self.managers {
            for joint in state.joints.iter() {
                // One add.s per lane.
                for lane in 0..3 {
                    let position = &mut self.store.position[joint][lane];
                    *position = crate::fall_control::ee::add(*position, delta[lane]);
                    let previous = &mut self.store.previous[joint][lane];
                    *previous = crate::fall_control::ee::add(*previous, delta[lane]);
                }
            }
        }
    }

    pub(crate) fn fresh_clone_at_root(&self, root: Matrix, tick: u64) -> io::Result<Self> {
        let mut skeleton = self.skeleton.clone();
        // After this tick's step, a clone starts from the joints as the
        // tick's input left them, not from the step's output.
        if self.last_tick == Some(tick) {
            for (saved, node) in self.pre_step.iter().zip(&self.store.node) {
                skeleton.restore_local(*node as usize, saved.position, saved.rotation, saved.local);
            }
        }
        skeleton.root = root;
        skeleton.valid.fill(false);
        let mut cloned = Self::new(self.specs.clone(), skeleton, self.locked_root)?;
        cloned.friction_written = self.friction_written;
        cloned.outputs.reserve(cloned.store.node.len());
        for state in &cloned.managers {
            for joint in state.joints.iter() {
                let node = cloned.store.node[joint];
                let node_index = node as usize;
                let base = cloned.skeleton.world(node_index);
                let world = multiply(&base, &cloned.skeleton.pivot[node_index]);
                cloned.outputs.push(NodeOverride {
                    node,
                    position: cloned.skeleton.node_position(node_index),
                    rotation: cloned.skeleton.node_rotation(node_index),
                    base,
                    world,
                });
            }
        }
        Ok(cloned)
    }

    fn admit(&mut self, index: usize) -> io::Result<()> {
        let spec = &self.specs[index];
        let node = spec.node;
        let before = self.diagnostics.len();
        let scoped = scoped_diagnostic_rule_enabled();
        let unported_links = if scoped {
            link_flags::UNPORTED
        } else {
            link_flags::TRIMMED | link_flags::OFFSET | link_flags::LOCAL_SPACE
        };
        for (link, entry) in spec.links.iter().enumerate() {
            if entry.flags & unported_links != 0 {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::UnportedLinkCollision {
                        manager: node,
                        link: link as u32,
                        flags: entry.flags,
                    },
                );
            }
            if entry.kind > 1 {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::UnknownLinkKind {
                        manager: node,
                        link: link as u32,
                        kind: entry.kind,
                    },
                );
            }
        }
        for collider in &spec.collisions {
            if !matches!(
                collider.kind,
                ColliderKind::Capsule { .. } | ColliderKind::Sphere { .. }
            ) {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::UnsupportedCollider {
                        manager: node,
                        node: collider.node,
                        node_type: collider_node_type(collider),
                    },
                );
            }
        }
        for collider in &spec.constraints {
            let supported = if scoped {
                matches!(
                    collider.kind,
                    ColliderKind::Box { .. }
                        | ColliderKind::Plane
                        | ColliderKind::LimitedPlane { .. }
                )
            } else {
                matches!(collider.kind, ColliderKind::Box { .. })
            };
            if !supported {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::UnsupportedPointConstraint {
                        manager: node,
                        node: collider.node,
                        node_type: collider_node_type(collider),
                    },
                );
            }
        }
        if !scoped
            && self.diagnostics[before..]
                .iter()
                .any(|entry| entry.is_authored())
        {
            return Ok(());
        }
        // Reported for every simulated manager until a force-emitter list is
        // handed to the run.
        self.diagnostics
            .push(Diagnostic::WindEmittersAbsent { manager: node });

        let start = self.store.node.len();
        let link_start = self.store.link_rest.len();
        let spec = &self.specs[index];
        for entry in &spec.joints {
            let node_index = entry.node as usize;
            if node_index >= self.skeleton.nodes() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "dynamics joint names a node outside the skeleton",
                ));
            }
            let position = self.skeleton.world_translation(node_index);
            let rotation = self.skeleton.node_rotation(node_index);
            self.store.node.push(entry.node);
            self.store.fixed.push(entry.fixed);
            self.store.group.push(NO_GROUP);
            self.store.is_target.push(false);
            self.store.position.push(position);
            self.store.previous.push(position);
            self.store.velocity.push([0.; 3]);
            self.store.last.push(rotation);
            self.store.rest.push(rotation);
            self.store.motion.push(rotation);
            self.store.friction.push(0.);
        }
        let spec = &self.specs[index];
        for link in &spec.links {
            let source = start + link.source as usize;
            let target = start + link.target as usize;
            let delta = sub3(self.store.position[target], self.store.position[source]);
            self.store.link_rest.push(square_length(delta).sqrt());
        }
        let joints = Range {
            start,
            len: self.specs[index].joints.len(),
        };
        let links = Range {
            start: link_start,
            len: self.specs[index].links.len(),
        };
        let groups = self.assign_groups(index, joints)?;
        self.managers.push(ManagerState {
            halt_flags_54: 0,
            halt_flags_55: 0,
            spec: index,
            node: self.specs[index].node,
            joints,
            links,
            groups,
            blend: self.specs[index].blend,
            timer: 0.,
            ik_after_collision: self.specs[index].ik_after_collision,
            world: DEFAULT_ENABLE_WORLD,
        });
        Ok(())
    }

    fn assign_groups(&mut self, index: usize, joints: Range) -> io::Result<Range> {
        let mut next = 0u8;
        for joint in 0..joints.len {
            if self.check_group_link(index, joints, joint, next) {
                next = next.checked_add(1).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "dynamics group budget exceeded")
                })?;
            }
        }
        for joint in joints.iter() {
            if self.store.group[joint] == NO_GROUP {
                self.store.group[joint] = 0;
            }
        }
        let start = self.store.group_hit.len();
        let len = usize::from(next.max(1));
        for _ in 0..len {
            self.store
                .group_hit
                .try_reserve(1)
                .map_err(io::Error::other)?;
            self.store.group_hit.push(false);
        }
        Ok(Range { start, len })
    }

    fn check_group_link(&mut self, index: usize, joints: Range, joint: usize, group: u8) -> bool {
        let mut assigned = false;
        let spec = &self.specs[index];
        let source_node = spec.joints[joint].node;
        let mut pending = Vec::new();
        for link in &spec.links {
            if link.source as usize != joint {
                continue;
            }
            pending.push((link.target as usize, link.kind));
        }
        for (target, kind) in pending {
            if self.store.group[joints.start + joint] != NO_GROUP
                && self.store.group[joints.start + target] != NO_GROUP
            {
                return assigned;
            }
            let target_node = self.specs[index].joints[target].node as usize;
            if self.skeleton.parent(target_node) != Some(source_node) || kind != 0 {
                continue;
            }
            self.store.group[joints.start + joint] = group;
            self.store.group[joints.start + target] = group;
            self.check_group_link(index, joints, target, group);
            assigned = true;
        }
        assigned
    }

    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    pub fn skeleton_mut(&mut self) -> &mut Skeleton {
        &mut self.skeleton
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// How many managers are simulated. A manager that only carries an
    /// unported feature is absent here and keeps its animation.
    pub fn active_managers(&self) -> usize {
        self.managers.len()
    }

    /// Whether any manager's world-list switch is on.
    #[must_use]
    pub fn uses_world_lists(&self) -> bool {
        self.managers.iter().any(|state| state.world)
    }

    /// Each running manager's owning object, in run order: the node its
    /// header names, when the header has one.
    pub fn manager_owners(&self) -> impl Iterator<Item = Option<u32>> + '_ {
        self.managers
            .iter()
            .map(|state| self.specs.get(state.spec).and_then(|spec| spec.root))
    }

    /// The parsed tables, in tree order, including unsimulated managers.
    pub fn specs(&self) -> &[ManagerSpec] {
        &self.specs
    }

    /// The root-motion node whose pose translation is refused.
    pub fn locked_root(&self) -> Option<u32> {
        self.locked_root
    }

    /// Read a joint's live state, in the manager's own joint order.
    pub fn joint_position(&self, manager: usize, joint: usize) -> Option<[f32; 3]> {
        let state = self.managers.get(manager)?;
        self.store.position.get(state.joints.start + joint).copied()
    }

    pub fn joint_velocity(&self, manager: usize, joint: usize) -> Option<[f32; 3]> {
        self.store
            .velocity
            .get(self.managers.get(manager)?.joints.start + joint)
            .copied()
    }

    pub fn joint_friction(&self, manager: usize, joint: usize) -> Option<f32> {
        self.store
            .friction
            .get(self.managers.get(manager)?.joints.start + joint)
            .copied()
    }

    pub fn joint_group(&self, manager: usize, joint: usize) -> Option<u8> {
        self.store
            .group
            .get(self.managers.get(manager)?.joints.start + joint)
            .copied()
    }

    /// Restore one joint's simulated position, for checkpoint seeking. The
    /// solver owns this buffer; nothing else may keep a second copy.
    pub fn set_joint_position(&mut self, manager: usize, joint: usize, value: [f32; 3]) -> bool {
        let Some(state) = self.managers.get(manager) else {
            return false;
        };
        match self.store.position.get_mut(state.joints.start + joint) {
            Some(slot) if joint < state.joints.len => {
                *slot = value;
                true
            }
            _ => false,
        }
    }

    /// Restore one joint's velocity, for the same reason.
    pub fn set_joint_velocity(&mut self, manager: usize, joint: usize, value: [f32; 3]) -> bool {
        let Some(state) = self.managers.get(manager) else {
            return false;
        };
        match self.store.velocity.get_mut(state.joints.start + joint) {
            Some(slot) if joint < state.joints.len => {
                *slot = value;
                true
            }
            _ => false,
        }
    }

    pub fn joint_is_link_target(&self, manager: usize, joint: usize) -> Option<bool> {
        self.store
            .is_target
            .get(self.managers.get(manager)?.joints.start + joint)
            .copied()
    }

    pub fn manager_node(&self, manager: usize) -> Option<u32> {
        self.managers.get(manager).map(|state| state.node)
    }

    /// How many joints one simulated manager integrates.
    pub fn manager_joint_count(&self, manager: usize) -> Option<usize> {
        self.managers.get(manager).map(|state| state.joints.len)
    }

    /// The skeleton node one joint drives, in the manager's joint order.
    pub fn joint_node(&self, manager: usize, joint: usize) -> Option<u32> {
        let state = self.managers.get(manager)?;
        (joint < state.joints.len)
            .then(|| self.store.node.get(state.joints.start + joint).copied())
            .flatten()
    }

    pub fn joint_fixed(&self, manager: usize, joint: usize) -> Option<bool> {
        let state = self.managers.get(manager)?;
        (joint < state.joints.len)
            .then(|| self.store.fixed.get(state.joints.start + joint).copied())
            .flatten()
    }

    pub fn manager_groups(&self, manager: usize) -> Option<usize> {
        self.managers.get(manager).map(|state| state.groups.len)
    }

    /// The manager's live blend, after any dynamics-channel override.
    pub fn manager_blend(&self, manager: usize) -> Option<f32> {
        self.managers.get(manager).map(|state| state.blend)
    }

    /// The remaining strong-blend frames.
    pub fn manager_timer(&self, manager: usize) -> Option<f32> {
        self.managers.get(manager).map(|state| state.timer)
    }

    pub fn set_manager_blend(&mut self, node: u32, blend: f32) {
        for state in &mut self.managers {
            if state.node == node {
                state.blend = blend;
            }
        }
    }

    /// Apply SAF id 323's scalar to the live friction word of the named
    /// collision object. Both manager collision lists and joint point
    /// constraints can reference that same object, so every table reference
    /// is updated before `Run` accumulates contact friction.
    pub fn set_collider_friction(&mut self, node: u32, friction: f32) -> usize {
        let mut writes = 0;
        for manager in &mut self.specs {
            for collider in manager
                .collisions
                .iter_mut()
                .chain(manager.constraints.iter_mut())
            {
                if collider.node == node {
                    collider.friction = friction;
                    writes += 1;
                }
            }
        }
        self.friction_written |= writes != 0;
        writes
    }

    /// Whether any SAF323 store reached a bound collision object. The
    /// checkpoint digest includes the resulting live object words even after
    /// a later clip stops driving the channel.
    pub fn friction_written(&self) -> bool {
        self.friction_written
    }

    /// The named dynamics halt writes the next frame's pending halt byte; the
    /// manager's run copies it to the live byte after processing.
    pub fn set_native_halt(&mut self, value: u8, mask: u8) {
        for manager in &mut self.managers {
            manager.halt_flags_55 = (manager.halt_flags_55 & !mask) | (value & mask);
        }
    }

    pub fn fold_native_halt_digest(&self, fold: &mut dyn FnMut(u32)) {
        if !self
            .managers
            .iter()
            .any(|state| state.halt_flags_54 != 0 || state.halt_flags_55 != 0)
        {
            return;
        }
        fold(0xd1a0_0054);
        for state in &self.managers {
            fold(u32::from(state.halt_flags_54));
            fold(u32::from(state.halt_flags_55));
        }
    }

    pub fn fold_friction_digest(&self, mut fold: impl FnMut(u32)) {
        fold(self.specs.len() as u32);
        for manager in &self.specs {
            fold(manager.node);
            for rows in [&manager.collisions, &manager.constraints] {
                fold(rows.len() as u32);
                for row in rows {
                    fold(row.node);
                    fold(row.friction.to_bits());
                }
            }
        }
    }

    /// Step every simulated manager once and return the nodes it overrode.
    ///
    /// Calling this twice for the same tick returns the previous result and
    /// does not step: presenting a picture must never advance the solver.
    /// No landscape is attached: landscape-constrained joints find no ground.
    pub fn advance(&mut self, tick: Tick) -> &[NodeOverride] {
        self.advance_with_force(
            tick,
            &mut |position, _, _| position,
            &mut |_| None,
            WorldInputs::default(),
        )
    }

    pub fn advance_with_world_wind(
        &mut self,
        tick: Tick,
        winds: &[crate::world::world_wind::WorldWind],
        random: &mut crate::particles::random::ParticleRandom<impl Sized>,
    ) -> &[NodeOverride] {
        self.diagnostics
            .retain(|entry| !matches!(entry, Diagnostic::WindEmittersAbsent { .. }));
        self.advance_with_force(
            tick,
            &mut |mut position, mass, dt| {
                for wind in winds {
                    // Object creation copies the default dynamics id (zero); no
                    // authored id exists in NDNC.
                    let force = wind.force(0, random);

                    let scale = if mass <= 0. { dt } else { dt / mass };
                    for axis in 0..3 {
                        position[axis] += force[axis] * scale;
                    }
                }
                position
            },
            &mut |_| None,
            WorldInputs::default(),
        )
    }

    /// The force pass: for every joint, every force emitter in list order adds
    /// its emitted force (at the joint position) times `dt / mass` (`dt` for a
    /// mass `<= 0`). World, circle and omni winds share it.
    /// `landscape` answers each landscape-constrained joint's lowest point.
    pub fn advance_with_force_emitters(
        &mut self,
        tick: Tick,
        emitters: &[crate::world::world_wind::ForceEmitter],
        random: &mut crate::particles::random::ParticleRandom<impl Sized>,
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
    ) -> &[NodeOverride] {
        self.advance_with_world_lists(tick, emitters, random, landscape, WorldInputs::default())
    }

    /// [`Rig::advance_with_force_emitters`] with the world lists, which a
    /// manager walks only while its world-list switch is on.
    pub fn advance_with_world_lists(
        &mut self,
        tick: Tick,
        emitters: &[crate::world::world_wind::ForceEmitter],
        random: &mut crate::particles::random::ParticleRandom<impl Sized>,
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
        world: WorldInputs<'_>,
    ) -> &[NodeOverride] {
        self.diagnostics
            .retain(|entry| !matches!(entry, Diagnostic::WindEmittersAbsent { .. }));
        self.advance_with_force(
            tick,
            &mut |mut position, mass, dt| {
                for emitter in emitters {
                    // Object creation's default dynamics id is 0.
                    let force = emitter.force(position, 0, random);
                    let scale = if mass <= 0. { dt } else { dt / mass };
                    for axis in 0..3 {
                        position[axis] += force[axis] * scale;
                    }
                }
                position
            },
            landscape,
            world,
        )
    }

    fn advance_with_force(
        &mut self,
        tick: Tick,
        force: &mut dyn FnMut([f32; 3], f32, f32) -> [f32; 3],
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
        world: WorldInputs<'_>,
    ) -> &[NodeOverride] {
        if self.last_tick == Some(tick.tick) {
            return &self.outputs;
        }
        self.skeleton.root = tick.root;
        // `lycoris_dynamics_step` clears every cached world before a batch;
        // the root may have moved since the last one.
        self.skeleton.valid.fill(false);
        if !self.initialized_from_input {
            self.initialize_from_input();
            self.initialized_from_input = true;
        }
        // A clone made later this tick copies the joints as the input left
        // them, before any manager moves them.
        self.pre_step.clear();
        for &node in &self.store.node {
            let node = node as usize;
            self.pre_step.push(PreStepNode {
                position: self.skeleton.node_position(node),
                rotation: self.skeleton.node_rotation(node),
                local: self.skeleton.local[node],
            });
        }
        if self.command_serial != tick.command_serial {
            for state in &mut self.managers {
                state.timer = tick.strong_frames;
            }
            self.command_serial = tick.command_serial;
        }
        let dt = tick.sync / 60.0;
        for index in 0..self.managers.len() {
            let state = self.managers[index];
            let blend = if state.timer != 0.0 {
                STRONG_BLEND
            } else {
                state.blend
            };
            if state.halt_flags_54 == 0 {
                let hidden = index < 64 && (tick.hidden_managers >> index) & 1 != 0;
                self.run(index, dt, blend, hidden, force, landscape, world);
                if state.timer != 0.0 {
                    self.managers[index].timer = (state.timer - tick.sync).max(0.0);
                }
            }
            self.managers[index].halt_flags_54 = state.halt_flags_55;
        }
        self.outputs.clear();

        for state_index in 0..self.managers.len() {
            let joints = self.managers[state_index].joints;
            for joint in joints.iter() {
                let node = self.store.node[joint];
                let node_index = node as usize;
                let base = self.skeleton.world(node_index);
                let world = multiply(&base, &self.skeleton.pivot[node_index]);
                self.outputs.push(NodeOverride {
                    node,
                    position: self.skeleton.node_position(node_index),
                    rotation: self.skeleton.node_rotation(node_index),
                    base,
                    world,
                });
            }
        }
        self.last_tick = Some(tick.tick);
        &self.outputs
    }

    fn initialize_from_input(&mut self) {
        for state_index in 0..self.managers.len() {
            let state = self.managers[state_index];
            for joint in state.joints.iter() {
                let node = self.store.node[joint] as usize;
                let position = self.skeleton.world_translation(node);
                let rotation = self.skeleton.node_rotation(node);
                self.store.position[joint] = position;
                self.store.previous[joint] = position;
                self.store.velocity[joint] = [0.; 3];
                self.store.last[joint] = rotation;
                self.store.rest[joint] = rotation;
                self.store.motion[joint] = rotation;
                self.store.friction[joint] = 0.;
            }
            let spec = &self.specs[state.spec];
            for (offset, link) in spec.links.iter().enumerate() {
                let source = state.joints.start + link.source as usize;
                let target = state.joints.start + link.target as usize;
                let delta = sub3(self.store.position[target], self.store.position[source]);
                self.store.link_rest[state.links.start + offset] = square_length(delta).sqrt();
            }
        }
    }

    /// Distinct diagnostics [`MAX_DIAGNOSTICS`] refused, so a report is never
    /// silently short.
    #[must_use]
    pub fn diagnostics_dropped(&self) -> u64 {
        self.diagnostics_dropped
    }

    /// The last tick's overrides, without stepping.
    pub fn outputs(&self) -> &[NodeOverride] {
        &self.outputs
    }

    /// Joints across every admitted manager — the count a report means by
    /// "joints integrated" when a tick stepped.
    #[must_use]
    pub fn joints(&self) -> usize {
        self.store.node.len()
    }

    /// The tick [`Rig::advance`] last stepped, or `None` before the first.
    #[must_use]
    pub fn last_tick(&self) -> Option<u64> {
        self.last_tick
    }

    /// Every heap buffer this rig owns, **on top of** `size_of::<Rig>()`, the
    /// convention `Actor::retained_bytes` and `WorldState::retained_bytes`
    /// share: capacity-based, because a `clear()` releases nothing.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let specs: usize = self
            .specs
            .iter()
            .map(|spec| {
                spec.joints.capacity() * std::mem::size_of::<tables::JointSpec>()
                    + spec.links.capacity() * std::mem::size_of::<tables::LinkSpec>()
                    + spec.collisions.capacity() * std::mem::size_of::<tables::ColliderSpec>()
                    + spec.constraints.capacity() * std::mem::size_of::<tables::ColliderSpec>()
            })
            .sum();
        self.specs.capacity() * std::mem::size_of::<ManagerSpec>()
            + specs
            + self.managers.capacity() * std::mem::size_of::<ManagerState>()
            + self.store.retained_bytes()
            + self.skeleton.retained_bytes()
            + self.diagnostics.capacity() * std::mem::size_of::<Diagnostic>()
            + self.outputs.capacity() * std::mem::size_of::<NodeOverride>()
            + self.pre_step.capacity() * std::mem::size_of::<PreStepNode>()
    }

    // -- the solver -------------------------------------------------------

    fn snap(&mut self, state: ManagerState, inverse_dt: Option<f32>) {
        for joint in state.joints.iter() {
            let node = self.store.node[joint] as usize;
            self.store.position[joint] = self.skeleton.world_translation(node);
            if let Some(inverse_dt) = inverse_dt {
                let (position, previous) = (self.store.position[joint], self.store.previous[joint]);

                // `mul.s` 1/dt * (`sub.s` position - previous).
                use crate::fall_control::ee;
                self.store.velocity[joint] = std::array::from_fn(|lane| {
                    ee::mul(inverse_dt, ee::sub(position[lane], previous[lane]))
                });
            }
            self.store.last[joint] = self.skeleton.node_rotation(node);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The run keeps the frame step, the halt, the force pass, the landscape and the world lists separate."
    )]
    fn run(
        &mut self,
        index: usize,
        dt: f32,
        blend: f32,
        halted: bool,
        force: &mut dyn FnMut([f32; 3], f32, f32) -> [f32; 3],
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
        world: WorldInputs<'_>,
    ) {
        let state = self.managers[index];
        if dt == 0.0 {
            return;
        }
        // `c.eq.s` 0 returns; `div.s` 1 / dt.
        let inverse_dt = crate::fall_control::ee::div(1.0, dt);
        if halted {
            self.snap(state, None);
            return;
        }
        if !less(blend, SNAP_BLEND) {
            self.snap(state, Some(inverse_dt));
            return;
        }
        self.latch_motion(state, blend);
        self.external_force(state, dt, force);
        self.internal_force(state, dt);
        if !state.ik_after_collision {
            self.standard_ik(state, dt, blend, None);
        }
        for slot in state.groups.iter() {
            self.store.group_hit[slot] = false;
        }
        let mut hit = self.link_collision(state, world);
        hit |= self.point_constraints(state, landscape, world);
        if state.ik_after_collision {
            self.standard_ik(state, dt, blend, None);
        } else if hit {
            self.standard_ik(state, dt, blend, Some(state.groups));
        }
        self.integrate_velocity(state, inverse_dt);
    }

    /// Step 5. The engine compares the quaternion lane by lane with `c.eq.s`
    /// in the order w, y, z, x — a float compare, so `+0.0` and `-0.0` are the
    /// same value here. `lycoris_dynamics` compared the raw `u4` view instead,
    /// which is the one place the legacy latch can differ.
    fn latch_motion(&mut self, state: ManagerState, blend: f32) {
        if less_equal(blend, 0.0) {
            return;
        }
        let spec = &self.specs[state.spec];
        for (offset, joint) in state.joints.iter().enumerate() {
            if less_equal(spec.joints[offset].motion_rate, RATE_EPSILON) {
                continue;
            }
            let node = self.store.node[joint] as usize;
            let incoming = self.skeleton.node_rotation(node);
            let last = self.store.last[joint];
            let same = incoming[3] == last[3]
                && incoming[1] == last[1]
                && incoming[2] == last[2]
                && incoming[0] == last[0];
            if !same {
                self.store.motion[joint] = incoming;
            }
        }
    }

    fn external_force(
        &mut self,
        state: ManagerState,
        dt: f32,
        wind: &mut dyn FnMut([f32; 3], f32, f32) -> [f32; 3],
    ) {
        let force = self.specs[state.spec].force;
        for joint in state.joints.iter() {
            self.store.is_target[joint] = false;
        }
        for (offset, joint) in state.joints.iter().enumerate() {
            let spec = self.specs[state.spec].joints[offset];
            let node = self.store.node[joint] as usize;
            self.store.previous[joint] = self.store.position[joint];
            let last = self.store.last[joint];
            self.skeleton.set_rotation(node, last);
            if spec.fixed {
                self.store.position[joint] = self.skeleton.world_translation(node);
            } else {
                self.store.position[joint] = external_force(
                    self.store.position[joint],
                    self.store.velocity[joint],
                    force,
                    spec.drag,
                    dt,
                    spec.flags,
                );
            }

            self.store.position[joint] = wind(self.store.position[joint], spec.mass, dt);
        }
    }

    fn internal_force(&mut self, state: ManagerState, dt: f32) {
        let spec = &self.specs[state.spec];
        // Joint by joint in table order, then that joint's own links in table
        // order.
        for source_joint in 0..spec.joints.len() {
            for (offset, link) in spec.links.iter().enumerate() {
                if link.source as usize != source_joint {
                    continue;
                }
                let target = state.joints.start + link.target as usize;
                self.store.is_target[target] = true;
                if link.kind > 1 {
                    continue;
                }
                let source = state.joints.start + link.source as usize;
                let rest = self.store.link_rest[state.links.start + offset];
                let (fixed_source, fixed_target) =
                    (self.store.fixed[source], self.store.fixed[target]);
                if fixed_source && fixed_target {
                    continue;
                }
                let masses = (
                    spec.joints[link.source as usize].mass,
                    spec.joints[link.target as usize].mass,
                );
                let spring = if link.kind == 1 {
                    // The spring factor: `mul.s` stiffness * dt.
                    Some(crate::fall_control::ee::mul(link.stiffness, dt))
                } else {
                    None
                };
                let moved = internal_force(
                    (self.store.position[source], self.store.position[target]),
                    (fixed_source, fixed_target),
                    masses,
                    rest,
                    spring,
                );
                match moved {
                    Some((source_position, target_position)) => {
                        self.store.position[source] = source_position;
                        self.store.position[target] = target_position;
                    }
                    None => note_diagnostic(
                        &mut self.diagnostics,
                        &mut self.diagnostics_dropped,
                        Diagnostic::DegenerateLink {
                            manager: state.node,
                            link: offset as u32,
                        },
                    ),
                }
            }
        }
    }

    fn link_collision(&mut self, state: ManagerState, lists: WorldInputs<'_>) -> bool {
        let mut hit = false;
        // Joint by joint in table order, then that joint's own links in table
        // order.
        for source_joint in 0..self.specs[state.spec].joints.len() {
            for offset in 0..self.specs[state.spec].links.len() {
                let link = self.specs[state.spec].links[offset];
                if link.source as usize != source_joint || link.flags & link_flags::COLLISION == 0 {
                    continue;
                }
                if link.flags & link_flags::LOCAL_SPACE != 0 {
                    hit |= self.local_link_collision(state, offset, link, lists);
                    continue;
                }
                let source = state.joints.start + link.source as usize;
                let target = state.joints.start + link.target as usize;
                let source_node = self.store.node[source] as usize;
                use crate::{fall_control::ee, vu0};
                // The source node's world rotation is refreshed from its world
                // without the pivot; the offset quad turns by that rotation (`vmulax`,
                // `vmadday`, `vmaddz`).
                let shift = if link.flags & link_flags::OFFSET != 0 {
                    let matrix = self.skeleton.world(source_node);
                    vu0::transform_rows(
                        &matrix,
                        [link.offset[0], link.offset[1], link.offset[2], 0.0],
                    )
                } else {
                    [0.; 3]
                };
                let trimmed = link.flags & link_flags::TRIMMED != 0;
                // span = `add.s` trim start + trim end.
                let span = ee::add(link.trim_start, link.trim_end);
                for collider_index in 0..self.link_colliders(state, lists) {
                    let Some((collider, matrix)) = self.link_collider(state, collider_index, lists)
                    else {
                        continue;
                    };
                    // Each collider tests the segment the previous contact left.
                    let (p1, delta) = link_segment(
                        self.store.position[source],
                        self.store.position[target],
                        shift,
                        &link,
                        span,
                    );
                    let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
                    let axis = match collider.kind {
                        ColliderKind::Capsule { length, .. } => {
                            scale3(transform_direction(&matrix, CAPSULE_AXIS), length)
                        }
                        _ => [0.; 3],
                    };
                    let radius = match collider.kind {
                        ColliderKind::Capsule { radius, .. } | ColliderKind::Sphere { radius } => {
                            radius
                        }
                        _ => continue,
                    };
                    // `add.s` collider + link radius.
                    let radius = ee::add(radius, link.radius);
                    let capsule = matches!(collider.kind, ColliderKind::Capsule { .. });
                    let Some((unit, t, depth)) =
                        link_contact(origin, capsule.then_some(axis), p1, delta, radius)
                    else {
                        continue;
                    };
                    if unit == [0.0; 3] {
                        note_diagnostic(
                            &mut self.diagnostics,
                            &mut self.diagnostics_dropped,
                            Diagnostic::DegenerateContact {
                                manager: state.node,
                                link: offset as u32,
                            },
                        );
                    }
                    // `add.s` trim start + t * (`sub.s` 1 - span).
                    let along = if trimmed {
                        ee::add(link.trim_start, ee::mul(t, ee::sub(1.0, span)))
                    } else {
                        t
                    };
                    self.apply_contact(source, target, unit, along, depth);
                    self.add_contact_friction(state, source, target, collider.friction);
                    hit = true;
                }
            }
        }
        hit
    }

    /// The local-collision arm of the manager run (link flag 8). The source
    /// joint's node supplies its world rotation and its inverse world. The link
    /// segment is built in that local frame from the origin, not from the source
    /// joint, and each collider runs its local intersection test, which scales the
    /// collider's position per axis by the link's scale quad.
    fn local_link_collision(
        &mut self,
        state: ManagerState,
        offset: usize,
        link: tables::LinkSpec,
        lists: WorldInputs<'_>,
    ) -> bool {
        use crate::{fall_control::ee, vu0};
        let source = state.joints.start + link.source as usize;
        let target = state.joints.start + link.target as usize;
        let source_node = self.store.node[source] as usize;
        // The world rotation is refreshed from the world without the pivot,
        // then inverted; the orthonormal test reads the world-with-pivot
        // matrix (micro 0xFE lengths, then a transposed or a low-error
        // inverse); it never refuses.
        let world = self.skeleton.world(source_node);
        let to_local = crate::world::battle_geometry::hierarchical_inverse(
            &self.skeleton.render_world(source_node),
            &world,
        );
        let shift = if link.flags & link_flags::OFFSET != 0 {
            link.offset
        } else {
            [0.; 3]
        };
        let trimmed = link.flags & link_flags::TRIMMED != 0;
        // rest = `sub.s` 1 - (`add.s` trim start + trim end).
        let rest = ee::sub(1.0, ee::add(link.trim_start, link.trim_end));
        let mut hit = false;
        for collider_index in 0..self.link_colliders(state, lists) {
            let Some((collider, matrix)) = self.link_collider(state, collider_index, lists) else {
                continue;
            };
            let (collider_radius, length) = match collider.kind {
                ColliderKind::Capsule { radius, length } => (radius, Some(length)),
                ColliderKind::Sphere { radius } => (radius, None),
                _ => continue,
            };
            // Each collider tests the segment the previous contact left.
            let (start, delta) =
                local_link_segment(self.store.position[target], &to_local, shift, &link, rest);
            let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
            // The local sphere/capsule test: the collider centre through the
            // inverse (`vmaddw` by 1), a capsule axis through its rotation
            // (`vmaddz`); numerator = `vadd.x` link + collider radius; divisor
            // lane = ACC (0 + the collider radius, broadcast by `vaddax`) + scale
            // lane * link radius (`vmaddx`); each centre lane times VDIV
            // numerator / divisor.
            let numerator = vu0::add(link.radius, collider_radius);
            let centre = vu0::transform_rows(&to_local, [origin[0], origin[1], origin[2], 1.0]);
            let centre: [f32; 3] = std::array::from_fn(|lane| {
                let divisor = vu0::madd(
                    vu0::add(0.0, collider_radius),
                    link.scale[lane],
                    link.radius,
                );
                vu0::mul(centre[lane], vu0::div(numerator, divisor))
            });
            let axis = length.map(|length| {
                let axis = scale3(transform_direction(&matrix, CAPSULE_AXIS), length);
                vu0::transform_rows(&to_local, [axis[0], axis[1], axis[2], 0.0])
            });
            // The rest is the ordinary intersection tail: the squared distance,
            // `add.s` collider + link radius squared `c.le.s`, the VU0 normal,
            // depth `sub.s` reach - `sqrt.s`, VRSQRT unit (no zero test).
            let reach = ee::add(collider_radius, link.radius);
            let Some((unit, t, depth)) = link_contact(centre, axis, start, delta, reach) else {
                continue;
            };
            if unit == [0.0; 3] {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::DegenerateContact {
                        manager: state.node,
                        link: offset as u32,
                    },
                );
            }
            // `add.s` trim start + t * (`sub.s` 1 - rest).
            let along = if trimmed {
                ee::add(link.trim_start, ee::mul(t, ee::sub(1.0, rest)))
            } else {
                t
            };
            // The local normal turns back by the world rotation (`vmulax`,
            // `vmadday`, `vmaddz`).
            let world_normal = vu0::transform_rows(&world, [unit[0], unit[1], unit[2], 0.0]);
            self.apply_contact(source, target, world_normal, along, depth);
            self.add_contact_friction(state, source, target, collider.friction);
            hit = true;
        }
        hit
    }

    /// half = `mul.s` 0.5 * friction, `add.s` into both joints' friction, then
    /// both groups.
    fn add_contact_friction(
        &mut self,
        state: ManagerState,
        source: usize,
        target: usize,
        friction: f32,
    ) {
        use crate::fall_control::ee;
        let half = ee::mul(CONSTRAINT_HALF, friction);
        self.store.friction[source] = ee::add(self.store.friction[source], half);
        self.store.friction[target] = ee::add(self.store.friction[target], half);
        self.mark_group(state, source);
        self.mark_group(state, target);
    }

    /// [`constraint_force`] applied to two joints of the store.
    fn apply_contact(
        &mut self,
        source: usize,
        target: usize,
        normal: [f32; 3],
        along: f32,
        depth: f32,
    ) {
        let (moved_source, moved_target) = constraint_force(
            (self.store.position[source], self.store.position[target]),
            (self.store.fixed[source], self.store.fixed[target]),
            normal,
            along,
            depth,
        );
        self.store.position[source] = moved_source;
        self.store.position[target] = moved_target;
    }

    fn mark_group(&mut self, state: ManagerState, joint: usize) {
        let group = self.store.group[joint];
        if group == NO_GROUP {
            return;
        }
        if let Some(slot) = self
            .store
            .group_hit
            .get_mut(state.groups.start + group as usize)
        {
            *slot = true;
        }
    }

    fn point_constraints(
        &mut self,
        state: ManagerState,
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
        lists: WorldInputs<'_>,
    ) -> bool {
        let mut hit = false;
        for (offset, joint) in state.joints.iter().enumerate() {
            let spec = self.specs[state.spec].joints[offset];
            if spec.fixed {
                continue;
            }
            hit |= self.point_constraint(state, joint, spec);
            if state.world {
                hit |= self.world_constraints(state, joint, spec.radius, lists.constraints);
            }
            // The landscape test sees the position the point constraints left.
            if spec.flags & joint_flags::LANDSCAPE != 0 {
                hit |= self.landscape_constraint(state, joint, spec.radius, landscape);
            }
        }
        hit
    }

    /// A joint's own box or plane constraint.
    fn point_constraint(
        &mut self,
        state: ManagerState,
        joint: usize,
        spec: tables::JointSpec,
    ) -> bool {
        let Some(node) = spec.constraint else {
            return false;
        };
        let Some(collider) = self.specs[state.spec]
            .constraints
            .iter()
            .find(|entry| entry.node == node)
            .copied()
        else {
            return false;
        };
        let matrix = self.skeleton.render_world(node as usize);
        let position = self.store.position[joint];
        let Some(corrected) = constraint_correction(collider.kind, &matrix, position, spec.radius)
        else {
            return false;
        };
        self.store.position[joint] = corrected;
        // `add.s` joint friction + the constraint's friction.
        self.store.friction[joint] =
            crate::fall_control::ee::add(self.store.friction[joint], collider.friction);
        self.mark_group(state, joint);
        true
    }

    /// The world constraint list against one joint, in list order. Each entry
    /// that moves the joint stores the corrected position and adds the whole
    /// of its friction.
    fn world_constraints(
        &mut self,
        state: ManagerState,
        joint: usize,
        radius: f32,
        constraints: &[Option<WorldCollider>],
    ) -> bool {
        let mut hit = false;
        for entry in constraints.iter().flatten() {
            let (spec, position) = (entry.spec, self.store.position[joint]);
            let Some(corrected) = constraint_correction(spec.kind, &entry.matrix, position, radius)
            else {
                continue;
            };
            self.store.position[joint] = corrected;
            // `add.s` joint friction + the entry's friction.
            self.store.friction[joint] =
                crate::fall_control::ee::add(self.store.friction[joint], spec.friction);
            self.mark_group(state, joint);
            hit = true;
        }
        hit
    }

    /// How many colliders a link tests: the manager's own collision list, then
    /// the world collision list while the manager's world switch is on.
    fn link_colliders(&self, state: ManagerState, lists: WorldInputs<'_>) -> usize {
        let own = self.specs[state.spec].collisions.len();
        if state.world {
            own + lists.collisions.len()
        } else {
            own
        }
    }

    /// The collider at `index` of [`Rig::link_colliders`] with its node's
    /// world-with-pivot matrix. `None` is a world-list hole.
    fn link_collider(
        &mut self,
        state: ManagerState,
        index: usize,
        lists: WorldInputs<'_>,
    ) -> Option<(ColliderSpec, Matrix)> {
        let own = self.specs[state.spec].collisions.len();
        if index < own {
            let collider = self.specs[state.spec].collisions[index];
            let matrix = self.skeleton.render_world(collider.node as usize);
            return Some((collider, matrix));
        }
        let entry = lists.collisions.get(index - own).copied().flatten()?;
        Some((entry.spec, entry.matrix))
    }

    /// The landscape arm: the joint's lowest point (y + radius) is tested and,
    /// on a hit, the joint is lifted to rest one radius above the surface.
    fn landscape_constraint(
        &mut self,
        state: ManagerState,
        joint: usize,
        radius: f32,
        landscape: &mut dyn FnMut([f32; 3]) -> Option<LandscapeHit>,
    ) -> bool {
        use crate::fall_control::ee;
        let [x, y, z] = self.store.position[joint];
        let Some(contact) = landscape([x, ee::add(y, radius), z]) else {
            return false;
        };
        self.store.position[joint][1] = ee::sub(contact.height, radius);
        self.store.friction[joint] = ee::add(self.store.friction[joint], contact.friction);
        self.mark_group(state, joint);
        true
    }

    fn standard_ik(&mut self, state: ManagerState, dt: f32, blend: f32, groups: Option<Range>) {
        let collision = groups.is_some();
        // Joint by joint in table order, then that joint's own links in table
        // order: a joint with two links settles before the chains under it turn.
        for source_joint in 0..self.specs[state.spec].joints.len() {
            for offset in 0..self.specs[state.spec].links.len() {
                let link = self.specs[state.spec].links[offset];
                if link.kind != 0 || link.source as usize != source_joint {
                    continue;
                }
                let source = state.joints.start + link.source as usize;
                let target = state.joints.start + link.target as usize;
                let source_node = self.store.node[source] as usize;
                let target_node = self.store.node[target] as usize;
                if self.skeleton.parent(target_node) != Some(source_node as u32) {
                    continue;
                }
                if let Some(groups) = groups {
                    let source_hit = self.group_hit(groups, source);
                    let target_hit = self.group_hit(groups, target);
                    if !source_hit && !target_hit {
                        continue;
                    }
                }
                let spec = self.specs[state.spec].joints[link.source as usize];
                if !collision && spec.flags & joint_flags::RESET_TO_REST != 0 {
                    let rest = self.store.rest[source];
                    self.skeleton.set_rotation(source_node, rest);
                }
                // The inverse rotation of the parent's world, transposed
                // (pextlw/pcpyld) and applied by `vmulax` .. `vmaddw` (x vf0.w = 1) to
                // the tip's world translation and to the joint position.
                let parent = self.skeleton.world(source_node);
                let inverse = crate::vu0::inverse_rotate(&parent);
                let tip = self.skeleton.world_translation(target_node);
                let desired = self.store.position[target];
                let current = crate::vu0::transform_rows(&inverse, [tip[0], tip[1], tip[2], 1.0]);
                let desired =
                    crate::vu0::transform_rows(&inverse, [desired[0], desired[1], desired[2], 1.0]);
                if let Some(turn) = ik_turn(current, desired) {
                    // The VU0 product turn (x) posture, then a plain posture
                    // store.
                    let rotation = self.skeleton.node_rotation(source_node);
                    self.skeleton
                        .set_rotation(source_node, crate::vu0::quaternion_product(turn, rotation));
                }
                if collision {
                    continue;
                }
                use crate::fall_control::ee;
                if spec.flags & joint_flags::REST_BLEND != 0 {
                    // `mul.s` rate * dt, `min.s` 1, fast slerp.
                    let from = self.skeleton.node_rotation(source_node);
                    let to = self.store.rest[source];
                    let amount = ee::mul(spec.rest_rate, dt).min(1.0);
                    self.skeleton
                        .set_rotation(source_node, fast_slerp(from, to, amount));
                }
                // blend `c.le.s` eps, `mul.s` blend * motion rate `c.le.s` eps,
                // `mul.s` that * dt, `min.s` 1, fast slerp.
                let rate = ee::mul(blend, spec.motion_rate);
                if !ee::le(blend, RATE_EPSILON) && !ee::le(rate, RATE_EPSILON) {
                    let from = self.skeleton.node_rotation(source_node);
                    let to = self.store.motion[source];
                    let amount = ee::mul(rate, dt).min(1.0);
                    self.skeleton
                        .set_rotation(source_node, fast_slerp(from, to, amount));
                }
            }
        }
        for joint in state.joints.iter() {
            if self.store.fixed[joint] || self.store.is_target[joint] {
                continue;
            }
            let node = self.store.node[joint] as usize;
            // With a parent, the inverse rotation of its matrix and the
            // lane-ordered row dot with the position (w = the stored 1.0); without
            // one the position is set as it is.
            let local = match self.skeleton.parent(node) {
                Some(parent) => {
                    let inverse = crate::vu0::inverse_rotate(&self.skeleton.world(parent as usize));
                    let p = self.store.position[joint];
                    crate::vu0::row_dot_point(&inverse, [p[0], p[1], p[2], 1.0])
                }
                None => transform_point(
                    &inverse_rotate(&self.skeleton.root),
                    self.store.position[joint],
                ),
            };
            self.skeleton.set_position(node, local);
        }
        for joint in state.joints.iter() {
            if !self.store.fixed[joint] {
                let node = self.store.node[joint] as usize;
                self.store.position[joint] = self.skeleton.world_translation(node);
            }
            if !collision {
                self.store.friction[joint] = 0.0;
            }
        }
    }

    fn group_hit(&self, groups: Range, joint: usize) -> bool {
        let group = self.store.group[joint];
        if group == NO_GROUP {
            return false;
        }
        self.store
            .group_hit
            .get(groups.start + group as usize)
            .copied()
            .unwrap_or(false)
    }

    fn integrate_velocity(&mut self, state: ManagerState, inverse_dt: f32) {
        for joint in state.joints.iter() {
            let (position, previous) = (self.store.position[joint], self.store.previous[joint]);
            // VU0: ACC = position * 1/dt (`vmulax`), velocity = ACC - previous *
            // 1/dt (`vmsubx`); a friction not `c.le.s` 0 scales it by `sub.s` 1 -
            // `min.s`(1.9, friction) (`vmulx`).
            use crate::{fall_control::ee, vu0};
            let mut velocity: [f32; 3] = std::array::from_fn(|lane| {
                vu0::msub(
                    vu0::mul(position[lane], inverse_dt),
                    previous[lane],
                    inverse_dt,
                )
            });
            let friction = self.store.friction[joint];
            if !ee::le(friction, 0.0) {
                let scale = ee::sub(1.0, FRICTION_LIMIT.min(friction));
                velocity = velocity.map(|lane| vu0::mul(lane, scale));
            }
            self.store.velocity[joint] = velocity;
            let node = self.store.node[joint] as usize;
            self.store.last[joint] = self.skeleton.node_rotation(node);
        }
    }
}

/// A link's world segment from its joints' positions, each moved by the
/// offset `shift` (`vadd.xyz`); delta = `vsub.xyz`. A trimmed link: ACC = p1 +
/// 0, p1 + delta * trim start (`vmaddx`); ACC = delta + 0, delta - delta *
/// span (`vmsubx`).
fn link_segment(
    source: [f32; 3],
    target: [f32; 3],
    shift: [f32; 3],
    link: &tables::LinkSpec,
    span: f32,
) -> ([f32; 3], [f32; 3]) {
    use crate::vu0;
    let source_point: [f32; 3] = std::array::from_fn(|lane| vu0::add(source[lane], shift[lane]));
    let target_point: [f32; 3] = std::array::from_fn(|lane| vu0::add(target[lane], shift[lane]));
    let mut p1 = source_point;
    let mut delta = vu0::sub3(target_point, source_point);
    if link.flags & link_flags::TRIMMED != 0 {
        let whole = delta;
        p1 = std::array::from_fn(|lane| {
            vu0::madd(vu0::add(p1[lane], 0.0), whole[lane], link.trim_start)
        });
        delta =
            std::array::from_fn(|lane| vu0::msub(vu0::add(whole[lane], 0.0), whole[lane], span));
    }
    (p1, delta)
}

/// A local-space link's segment: the target joint through the source node's
/// inverse (`vmulax` .. `vmaddw` by 1), plus the link quad (`vadd.xyz`) when
/// the offset bit is set; the start is that quad, or vf0. A trimmed link
/// starts at local * trim start with delta = local * rest (`vmulx`).
fn local_link_segment(
    target: [f32; 3],
    to_local: &Matrix,
    shift: [f32; 3],
    link: &tables::LinkSpec,
    rest: f32,
) -> ([f32; 3], [f32; 3]) {
    use crate::vu0;
    let local = vu0::transform_rows(to_local, [target[0], target[1], target[2], 1.0]);
    let local: [f32; 3] = std::array::from_fn(|lane| vu0::add(local[lane], shift[lane]));
    if link.flags & link_flags::TRIMMED != 0 {
        (
            local.map(|lane| vu0::mul(lane, link.trim_start)),
            local.map(|lane| vu0::mul(lane, rest)),
        )
    } else {
        (shift, local)
    }
}

/// A box, plane or limited-plane constraint's correction of a joint of
/// `radius` at `position`, in the constraint node's world-with-pivot
/// `matrix`. The box and limited plane read the node's inverse world
/// (`battle_geometry::native_inverse`), the position's w lane the 1.0 the
/// standard IK stores. `None` leaves the joint where it is.
fn constraint_correction(
    kind: ColliderKind,
    matrix: &Matrix,
    position: [f32; 3],
    radius: f32,
) -> Option<[f32; 3]> {
    match kind {
        ColliderKind::Box { extents } => {
            let inverse = crate::world::battle_geometry::native_inverse(matrix);
            let local =
                crate::vu0::transform_rows(&inverse, [position[0], position[1], position[2], 1.0]);
            let corrected = box_constraint(local, radius, extents)?;
            Some(crate::vu0::transform_rows(
                matrix,
                [corrected[0], corrected[1], corrected[2], 1.0],
            ))
        }
        ColliderKind::Plane => {
            let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
            let normal = transform_direction(matrix, CAPSULE_AXIS);
            plane_constraint(position, radius, origin, normal)
        }
        ColliderKind::LimitedPlane { limit_x, limit_z } => {
            let inverse = crate::world::battle_geometry::native_inverse(matrix);
            let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
            let normal = transform_direction(matrix, CAPSULE_AXIS);
            let local =
                crate::vu0::transform_rows(&inverse, [position[0], position[1], position[2], 1.0]);
            limited_plane_constraint(position, radius, origin, normal, local, limit_x, limit_z)
        }
        ColliderKind::Capsule { .. }
        | ColliderKind::Sphere { .. }
        | ColliderKind::Unsupported { .. } => None,
    }
}

fn collider_node_type(collider: &ColliderSpec) -> u8 {
    match collider.kind {
        ColliderKind::Capsule { .. } => tables::CAPSULE_NODE_TYPE,
        ColliderKind::Sphere { .. } => tables::SPHERE_NODE_TYPE,
        ColliderKind::Box { .. } => tables::BOX_NODE_TYPE,
        ColliderKind::Plane => tables::PLANE_NODE_TYPE,
        ColliderKind::LimitedPlane { .. } => tables::LIMITED_PLANE_NODE_TYPE,
        ColliderKind::Unsupported { node_type } => node_type,
    }
}

/// Build a rig straight from an FSS tree and its chain segments.
pub fn rig_from_tree<'a>(
    tree: &lycoris_formats::ssf::Tree<'a>,
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: Matrix,
    locked_root: Option<u32>,
    limits: tables::Limits,
) -> io::Result<Rig> {
    let hierarchy = tree.hierarchy()?;
    let mut channels = Vec::new();
    channels
        .try_reserve_exact(tree.nodes.len())
        .map_err(io::Error::other)?;
    for node in &tree.nodes {
        let local = node.local_transform()?;
        let pivot = node.pivot_transform()?;
        channels.push(NodeChannels {
            position: local.position,
            rotation: local.rotation,
            scale: local.scale,
            pivot: compose(pivot.position, pivot.rotation, pivot.scale),

            runtime_root: node.category() == 3,
        });
    }
    let parents: Vec<Option<u32>> = hierarchy
        .parents
        .iter()
        .map(|parent| parent.map(|value| value as u32))
        .collect();
    let skeleton = Skeleton::new(&channels, &parents, root)?;
    let specs = tables::parse(tree, segments, limits)?;
    Rig::new(specs, skeleton, locked_root)
}

#[cfg(test)]
#[path = "../tests/unit/dynamics/fresh_clone_tests.rs"]
mod fresh_clone_tests;

#[cfg(test)]
#[path = "../tests/unit/dynamics/owner_halt_tests.rs"]
mod owner_halt_tests;

#[cfg(test)]
#[path = "../tests/unit/dynamics/root_quaternion_memo_tests.rs"]
mod root_quaternion_memo_tests;
