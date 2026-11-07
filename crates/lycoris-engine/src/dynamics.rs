pub mod tables;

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
/// `Run`'s halt mask on the owning object's `+0x6C` (`andi 0x59`).
pub const HALT_MASK: u16 = 0x59;

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Engine behaviour this port does not reproduce, reported with context rather
/// than silently kept as an animation-only outfit (finding 5 of
/// `engine-dynamics-camera-text-audit.md`, defect D007).
///
/// Reporting is all a diagnostic does: the manager that carries it is still
/// simulated, and only the named branch is skipped. See the module header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Diagnostic {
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

    GlobalCollisionListAbsent {
        manager: u32,
    },

    GlobalConstraintListAbsent {
        manager: u32,
    },

    WindEmittersAbsent {
        manager: u32,
    },

    TimestepSubdivisionAbsent,
    /// A link whose endpoints coincide. The engine divides by zero here; this
    /// port skips the link and says so.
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
    /// collider node — rather than an engine-wide input this port has no
    /// producer for.
    ///
    /// It is **not** a refusal: nothing stops the manager. It exists so a
    /// report can separate "this model authored something the port skips" from
    /// "this port has no world wind list at all".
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

/// `Vu0MulMatrix`'s row product, matching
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

/// `Vu0QuatMakeMatrixWithTranslate` (micro slot `0xE5`): the transposed
/// Hamilton form the engine composes with, separate squares and doublings kept.
pub fn quaternion_rows(q: [f32; 4], position: [f32; 3]) -> Matrix {
    let square = q.map(|v| v * v);
    let twice_square = square.map(|v| v + v);
    let twice = q.map(|v| v + v);
    let x = q.map(|v| v * twice[0]);
    let w = q.map(|v| v * twice[3]);
    let y = q.map(|v| v * twice[1]);
    let z = q.map(|v| v * twice[2]);
    [
        [
            (1. - twice_square[1]) - twice_square[2],
            x[1] + w[2],
            x[2] - w[1],
            position[0],
        ],
        [
            y[0] - w[2],
            (1. - twice_square[0]) - twice_square[2],
            y[2] + x[3],
            position[1],
        ],
        [
            z[0] + w[1],
            z[1] - x[3],
            (1. - twice_square[0]) - twice_square[1],
            position[2],
        ],
        [0., 0., 0., 1.],
    ]
}

#[must_use]
pub fn root_quaternion(euler: [f32; 3]) -> [f32; 4] {
    let unit = |axis: [f32; 3], angle: f32| -> [f32; 4] {
        let half = 0.5 * angle;
        let (sine, cosine) = (half.sin(), half.cos());
        normalize([axis[0] * sine, axis[1] * sine, axis[2] * sine, cosine])
    };
    let x = unit([-1., 0., 0.], euler[0]);
    let y = unit([0., -1., 0.], euler[1]);
    let z = unit([0., 0., 1.], euler[2]);

    normalize(quaternion_multiply(z, quaternion_multiply(x, y)))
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

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// `vmul.xyz` then `vadday.x`/`vmaddz.x`: `(x*x + y*y) + z*z`, all f32.
fn square_length(a: [f32; 3]) -> f32 {
    ((a[0] * a[0]) + (a[1] * a[1])) + a[2] * a[2]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] * b[0]) + (a[1] * b[1])) + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn quaternion_dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    (((a[1] * b[1]) + (a[0] * b[0])) + (a[2] * b[2])) + (a[3] * b[3])
}

fn normalise(q: [f32; 4]) -> [f32; 4] {
    let square = (((q[0] * q[0]) + (q[1] * q[1])) + (q[2] * q[2])) + (q[3] * q[3]);
    if square <= 0.0 || !square.is_finite() {
        return q;
    }
    let scale = 1.0 / square.sqrt();
    q.map(|v| v * scale)
}

pub fn fast_slerp(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    let dot = quaternion_dot(a, b);
    let flip = dot < 0.0;
    let theta = if flip { -dot } else { dot }.clamp(-1.0, 1.0).acos();
    let sign = if flip { -1.0f32 } else { 1.0f32 };
    let out = if theta < FAST_SLERP_ANGLE_EPSILON {
        let wa = sign * (1.0 - s);
        [
            b[0] * s + a[0] * wa,
            b[1] * s + a[1] * wa,
            b[2] * s + a[2] * wa,
            b[3] * s + a[3] * wa,
        ]
    } else {
        let sine = theta.sin();
        let wa = sign * ((1.0 - s) * theta).sin();
        let wb = (s * theta).sin();
        [
            (b[0] * wb + a[0] * wa) / sine,
            (b[1] * wb + a[1] * wa) / sine,
            (b[2] * wb + a[2] * wa) / sine,
            (b[3] * wb + a[3] * wa) / sine,
        ]
    };
    normalise(out)
}

/// USA1E8720. In particular the source does not strip scale or route through
/// Euler angles before producing the quaternion used by PRS.
pub fn quaternion_from_matrix(matrix: &Matrix) -> [f32; 4] {
    let trace = ((matrix[0][0] + matrix[1][1]) + matrix[2][2]) + matrix[3][3];
    if trace >= 1.0 {
        let twice = 2.0 * trace.sqrt();
        let reciprocal = 1.0 / twice;
        [
            reciprocal * (matrix[1][2] - matrix[2][1]),
            reciprocal * (matrix[2][0] - matrix[0][2]),
            reciprocal * (matrix[0][1] - matrix[1][0]),
            0.25 * twice,
        ]
    } else {
        let mut i = if matrix[0][0] <= matrix[1][1] { 1 } else { 0 };
        if matrix[2][2] > matrix[i][i] {
            i = 2;
        }
        let j = (i + 1) % 3;
        let k = (j + 1) % 3;
        let twice = 2.0 * (1.0 + ((matrix[i][i] - matrix[j][j]) - matrix[k][k])).sqrt();
        let reciprocal = 1.0 / twice;
        let mut result = [0.0; 4];
        result[i] = 0.25 * twice;
        result[j] = reciprocal * (matrix[i][j] + matrix[j][i]);
        result[k] = reciprocal * (matrix[i][k] + matrix[k][i]);
        result[3] = reciprocal * (matrix[j][k] - matrix[k][j]);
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

pub fn segment_parameters(p0: [f32; 3], d0: [f32; 3], p1: [f32; 3], d1: [f32; 3]) -> (f32, f32) {
    let clamp = |x: f32| x.clamp(0., 1.);
    let r = sub3(p0, p1);
    let a = dot3(d0, d0);
    let b = -dot3(d0, d1);
    let c = dot3(d1, d1);
    let d = dot3(r, d0);
    let e = -dot3(r, d1);
    if a == 0. {
        return (0., if c != 0. { clamp(-e / c) } else { 0. });
    }
    if c == 0. {
        return (clamp(-d / a), 0.);
    }
    let det = a * c - b * b;
    if det < PARALLEL_EPSILON {
        if b > 0. {
            if d >= 0. {
                return (0., 0.);
            }
            if -d <= a {
                return (-d / a, 0.);
            }
            return (1., clamp(-(a + d) / b));
        }
        if -d >= a {
            return (1., 0.);
        }
        if d <= 0. {
            return (-d / a, 0.);
        }
        return (0., if b != 0. { clamp(-d / b) } else { 0. });
    }
    let s = (b * e - c * d) / det;
    let t = (b * d - a * e) / det;
    if (0. ..=1.).contains(&s) && (0. ..=1.).contains(&t) {
        return (s, t);
    }
    let candidates = [
        (0., clamp(-e / c)),
        (1., clamp(-(e + b) / c)),
        (clamp(-d / a), 0.),
        (clamp(-(d + b) / a), 1.),
    ];
    let mut best = candidates[0];
    let mut best_distance = f32::INFINITY;
    for (cs, ct) in candidates {
        let v = [
            r[0] + cs * d0[0] - ct * d1[0],
            r[1] + cs * d0[1] - ct * d1[1],
            r[2] + cs * d0[2] - ct * d1[2],
        ];
        let distance = dot3(v, v);
        if distance < best_distance {
            best_distance = distance;
            best = (cs, ct);
        }
    }
    best
}

// ---------------------------------------------------------------------------
// The four per-branch primitives, each one engine routine
// ---------------------------------------------------------------------------

pub fn external_force(
    position: [f32; 3],
    velocity: [f32; 3],
    force: [f32; 3],
    drag: f32,
    dt: f32,
    flags: u8,
) -> [f32; 3] {
    let mut position = position;
    if flags & joint_flags::GRAVITY != 0 {
        position[1] += GRAVITY * (dt * dt);
    }
    if flags & joint_flags::FORCE != 0 {
        for (value, force) in position.iter_mut().zip(force) {
            *value += force * dt;
        }
    }
    if flags & joint_flags::DRAG != 0 {
        let drag = drag * dt;
        for (value, velocity) in position.iter_mut().zip(velocity) {
            *value -= velocity * drag;
        }
    }
    for (value, velocity) in position.iter_mut().zip(velocity) {
        *value += velocity * dt;
    }
    position
}

pub fn internal_force(
    positions: ([f32; 3], [f32; 3]),
    fixed: (bool, bool),
    masses: (f32, f32),
    rest: f32,
    spring: Option<f32>,
) -> Option<([f32; 3], [f32; 3])> {
    if fixed.0 && fixed.1 {
        return None;
    }
    let (mut source, mut target) = positions;
    let delta = sub3(target, source);
    let distance = square_length(delta).sqrt();
    if distance == 0.0 || !distance.is_finite() {
        return None;
    }
    let mut error = distance - rest;
    if let Some(scale) = spring {
        error *= scale;
    }
    let (mut source_mass, mut target_mass) = masses;
    if fixed.0 {
        source_mass = 1.0;
        target_mass = 0.0;
    } else if fixed.1 {
        source_mass = 0.0;
        target_mass = 1.0;
    }
    let (source_share, target_share) = if source_mass == 0.0 && target_mass == 0.0 {
        let half = CONSTRAINT_HALF * error;
        (half, half)
    } else {
        let share = error / (source_mass + target_mass);
        (target_mass * share, source_mass * share)
    };
    let direction = scale3(delta, 1.0 / distance);
    for (lane, direction) in direction.into_iter().enumerate() {
        source[lane] += direction * source_share;
        target[lane] -= direction * target_share;
    }
    Some((source, target))
}

pub fn constraint_force(
    positions: ([f32; 3], [f32; 3]),
    fixed: (bool, bool),
    normal: [f32; 3],
    along: f32,
    depth: f32,
) -> ([f32; 3], [f32; 3]) {
    let (mut source, mut target) = positions;
    if fixed.0 && fixed.1 {
        return (source, target);
    }
    let force = scale3(normal, depth * CONSTRAINT_HALF);
    if !fixed.0 && !fixed.1 {
        for (lane, force) in force.into_iter().enumerate() {
            source[lane] += force * (1.0 - along);
            target[lane] += force * along;
        }
    } else if fixed.0 {
        let share = if less(along, FIXED_SOURCE_LIMIT) {
            FIXED_END_LIMIT
        } else {
            1.0 / along
        };
        for (lane, force) in force.into_iter().enumerate() {
            target[lane] += force * share;
        }
    } else {
        let share = if !less_equal(along, FIXED_TARGET_LIMIT) {
            FIXED_END_LIMIT
        } else {
            1.0 / along
        };
        for (lane, force) in force.into_iter().enumerate() {
            source[lane] += force * share;
        }
    }
    (source, target)
}

pub fn box_constraint(local: [f32; 3], radius: f32, extents: [f32; 3]) -> Option<[f32; 3]> {
    let mut corrected = local;
    let mut changed = false;
    for (lane, extent) in extents.into_iter().enumerate() {
        if less(local[lane] - radius, -extent) {
            corrected[lane] = -extent + radius;
            changed = true;
        } else if !less_equal(local[lane] + radius, extent) {
            corrected[lane] = extent - radius;
            changed = true;
        }
    }
    if changed { Some(corrected) } else { None }
}

pub fn plane_constraint(
    point: [f32; 3],
    radius: f32,
    origin: [f32; 3],
    normal: [f32; 3],
) -> Option<[f32; 3]> {
    let distance = dot3(sub3(point, origin), normal) - radius;
    if !less_equal(distance, 0.0) {
        return None;
    }
    Some(sub3(point, scale3(normal, distance)))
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
    let corrected = plane_constraint(point, radius, origin, normal)?;
    for (lane, limit) in [(0usize, limit_x), (2usize, limit_z)] {
        if less(local[lane] - radius, -limit) {
            return None;
        }
        if !less_equal(local[lane] + radius, limit) {
            return None;
        }
    }
    Some(corrected)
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
    root: Matrix,
    stack: Vec<u32>,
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
/// `LYCORIS_DYNAMICS_ROOT=off` builds every [`Skeleton`] the way this
/// workspace built them before the rule landed — the authored category-3 block
/// composed verbatim — so one build produces both halves of a before/after
/// pair, exactly the way `LYCORIS_PARTICLE_DRAW` and `LYCORIS_ATTACH_FOLD`
/// produce the previous waves'.
///
/// It is read once per process and never enters a Run's state, a report or a
/// digest. Any value other than the literal `off` leaves the law on, which is
/// the default and the only supported playback behaviour.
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
        // Reject a cycle before any chain is followed, the same ordering
        // `lycoris_dynamics_create` uses at native/dynamics.cpp's parent check.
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
            self.local[index] = compose(self.position[index], self.rotation[index], scale);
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

    fn world_translation(&mut self, index: usize) -> [f32; 3] {
        let world = self.world(index);
        [world[0][3], world[1][3], world[2][3]]
    }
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
    /// Frames advanced this tick; `gfDt` is `sync / 60`.
    pub sync: f32,
    /// The character's placed root matrix.
    pub root: Matrix,

    pub command_serial: u32,
    /// The frame count that timer is loaded with.
    pub strong_frames: f32,
    /// The owning object's `+0x6C & 0x59`: while set, `Run` snaps and returns.
    pub halted: bool,
}

impl Default for Tick {
    fn default() -> Self {
        Self {
            tick: 0,
            sync: 1.0,
            root: IDENTITY,
            command_serial: 0,
            strong_frames: 0.0,
            halted: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Rig
// ---------------------------------------------------------------------------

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
}

impl Rig {
    /// Bind parsed tables to a skeleton. Managers whose tables reach behaviour
    /// this port does not reproduce are diagnosed and left unsimulated: their
    /// nodes keep whatever the animation produced.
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
        Ok(rig)
    }

    pub fn defer_initialization_until_first_input(&mut self) {
        self.initialized_from_input = false;
    }

    /// CSsfHandler2::MoveAllJoints (USA 312FA0) over every manager node:
    /// CConnectDynamicsManager::MoveAllJoints (1BB2D0) adds the character's
    /// position change to each joint's current (+0x30) and previous (+0x40)
    /// point, so a teleport carries the chains instead of flinging them.
    pub fn move_all_joints(&mut self, delta: [f32; 3]) {
        for state in &self.managers {
            for joint in state.joints.iter() {
                for lane in 0..3 {
                    self.store.position[joint][lane] += delta[lane];
                    self.store.previous[joint][lane] += delta[lane];
                }
            }
        }
    }

    pub(crate) fn fresh_clone_at_root(&self, root: Matrix) -> io::Result<Self> {
        let mut skeleton = self.skeleton.clone();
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
        for (joint, entry) in spec.joints.iter().enumerate() {
            if entry.flags & joint_flags::LANDSCAPE != 0 {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::LandscapeConstraint {
                        manager: node,
                        joint: joint as u32,
                    },
                );
            }
        }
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
        // Reported for every simulated manager: these are engine inputs this
        // port has no producer for, not properties of the model's tables.
        self.diagnostics
            .push(Diagnostic::GlobalCollisionListAbsent { manager: node });
        self.diagnostics
            .push(Diagnostic::GlobalConstraintListAbsent { manager: node });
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

    /// Apply SAF id323's scalar to the live `+0x214` friction word of the
    /// named collision object. Both manager collision lists and joint point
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

    /// CSsfHandler2's named DynamicsHalt writes the next Run's +55 byte.
    /// CConnectDynamicsManager2::Run copies it to +54 after processing.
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
    pub fn advance(&mut self, tick: Tick) -> &[NodeOverride] {
        self.advance_with_force(tick, &mut |position, _, _| position)
    }

    pub fn advance_with_world_wind(
        &mut self,
        tick: Tick,
        winds: &[crate::world::world_wind::WorldWind],
        random: &mut crate::particles::random::ParticleRandom<impl Sized>,
    ) -> &[NodeOverride] {
        self.diagnostics
            .retain(|entry| !matches!(entry, Diagnostic::WindEmittersAbsent { .. }));
        self.advance_with_force(tick, &mut |mut position, mass, dt| {
            for wind in winds {
                // CreateObject0x0024CFC4..C8 copies default dynamicsID from
                // .bss0x003ABC90 (zero); no authored ID exists in NDNC.
                let force = wind.force(0, random);

                let scale = if mass <= 0. { dt } else { dt / mass };
                for axis in 0..3 {
                    position[axis] += force[axis] * scale;
                }
            }
            position
        })
    }

    fn advance_with_force(
        &mut self,
        tick: Tick,
        force: &mut dyn FnMut([f32; 3], f32, f32) -> [f32; 3],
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
                self.run(index, dt, blend, tick.halted, force);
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
    }

    // -- the solver -------------------------------------------------------

    fn snap(&mut self, state: ManagerState, inverse_dt: Option<f32>) {
        for joint in state.joints.iter() {
            let node = self.store.node[joint] as usize;
            self.store.position[joint] = self.skeleton.world_translation(node);
            if let Some(inverse_dt) = inverse_dt {
                let (position, previous) = (self.store.position[joint], self.store.previous[joint]);

                self.store.velocity[joint] = [
                    (position[0] - previous[0]) * inverse_dt,
                    (position[1] - previous[1]) * inverse_dt,
                    (position[2] - previous[2]) * inverse_dt,
                ];
            }
            self.store.last[joint] = self.skeleton.node_rotation(node);
        }
    }

    fn run(
        &mut self,
        index: usize,
        dt: f32,
        blend: f32,
        halted: bool,
        force: &mut dyn FnMut([f32; 3], f32, f32) -> [f32; 3],
    ) {
        let state = self.managers[index];
        if dt == 0.0 {
            return;
        }
        let inverse_dt = 1.0 / dt;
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
        let mut hit = self.link_collision(state);
        hit |= self.point_constraints(state);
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
        for (offset, link) in spec.links.iter().enumerate() {
            let target = state.joints.start + link.target as usize;
            self.store.is_target[target] = true;
            if link.kind > 1 {
                continue;
            }
            let source = state.joints.start + link.source as usize;
            let rest = self.store.link_rest[state.links.start + offset];
            let (fixed_source, fixed_target) = (self.store.fixed[source], self.store.fixed[target]);
            if fixed_source && fixed_target {
                continue;
            }
            let masses = (
                spec.joints[link.source as usize].mass,
                spec.joints[link.target as usize].mass,
            );
            let spring = if link.kind == 1 {
                Some(link.stiffness * dt)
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

    fn link_collision(&mut self, state: ManagerState) -> bool {
        let mut hit = false;
        for offset in 0..self.specs[state.spec].links.len() {
            let link = self.specs[state.spec].links[offset];
            if link.flags & link_flags::COLLISION == 0 {
                continue;
            }
            if link.flags & link_flags::LOCAL_SPACE != 0 {
                hit |= self.local_link_collision(state, offset, link);
                continue;
            }
            let source = state.joints.start + link.source as usize;
            let target = state.joints.start + link.target as usize;
            let source_node = self.store.node[source] as usize;

            let shift = if link.flags & link_flags::OFFSET != 0 {
                let matrix = self.skeleton.render_world(source_node);
                transform_direction(&matrix, link.offset)
            } else {
                [0.; 3]
            };
            for collider_index in 0..self.specs[state.spec].collisions.len() {
                let collider = self.specs[state.spec].collisions[collider_index];
                let matrix = self.skeleton.render_world(collider.node as usize);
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
                } + link.radius;
                let mut p1 = add3(self.store.position[source], shift);
                let mut delta = sub3(add3(self.store.position[target], shift), p1);
                let trimmed = link.flags & link_flags::TRIMMED != 0;
                let span = link.trim_start + link.trim_end;
                if trimmed {
                    p1 = add3(p1, scale3(delta, link.trim_start));
                    delta = sub3(delta, scale3(delta, span));
                }
                let (s, t) = segment_parameters(origin, axis, p1, delta);
                let normal = sub3(
                    [
                        p1[0] + t * delta[0],
                        p1[1] + t * delta[1],
                        p1[2] + t * delta[2],
                    ],
                    [
                        origin[0] + s * axis[0],
                        origin[1] + s * axis[1],
                        origin[2] + s * axis[2],
                    ],
                );
                let squared = square_length(normal);
                if !less_equal(squared, radius * radius) {
                    continue;
                }
                if squared == 0.0 {
                    note_diagnostic(
                        &mut self.diagnostics,
                        &mut self.diagnostics_dropped,
                        Diagnostic::DegenerateContact {
                            manager: state.node,
                            link: offset as u32,
                        },
                    );
                    continue;
                }
                let distance = squared.sqrt();
                let unit = scale3(normal, 1.0 / distance);
                // USA1BC5BC..1BC5EC maps the trimmed segment's parameter back
                // onto the whole link before ConstraintForce shares the push.
                let along = if trimmed {
                    link.trim_start + t * (1.0 - span)
                } else {
                    t
                };
                self.apply_contact(source, target, unit, along, radius - distance);
                let half = collider.friction * CONSTRAINT_HALF;
                self.store.friction[source] += half;
                self.store.friction[target] += half;
                self.mark_group(state, source);
                self.mark_group(state, target);
                hit = true;
            }
        }
        hit
    }

    /// The `JOINT_CONNECTION+0x20 & 8` arm of `CConnectDynamicsManager::Run`
    /// (USA 1BBF9C..1BC388). The source joint's node supplies `+0x150`
    /// (its world rotation) and `+0x190` (`CHierarchicalObject::Inverse`
    /// 1CE6B0: the inverse world). The link segment is built in that local
    /// frame from the origin, not from the source joint, and each collider
    /// runs `TestIntersectionLocal` (sphere 1BA8E0, capsule 1BAA60), which
    /// scales the collider's position per axis by the link's `+0x10` quad.
    fn local_link_collision(
        &mut self,
        state: ManagerState,
        offset: usize,
        link: tables::LinkSpec,
    ) -> bool {
        let source = state.joints.start + link.source as usize;
        let target = state.joints.start + link.target as usize;
        let source_node = self.store.node[source] as usize;
        let world = self.skeleton.render_world(source_node);
        // Inverse 1CE6B0: an orthonormal frame (each axis length within
        // 1e-6 of 1) takes InverseRotateTransposedMatrix, else the general
        // InverseMatrixLowError.
        let orthonormal = (0..3).all(|column| {
            let length = world[0][column] * world[0][column]
                + world[1][column] * world[1][column]
                + world[2][column] * world[2][column];
            (length - 1.0).abs() < 1.0e-6
        });
        let to_local = if orthonormal {
            Some(inverse_rotate(&world))
        } else {
            inverse_affine(&world)
        };
        let Some(to_local) = to_local else {
            note_diagnostic(
                &mut self.diagnostics,
                &mut self.diagnostics_dropped,
                Diagnostic::DegenerateLink {
                    manager: state.node,
                    link: offset as u32,
                },
            );
            return false;
        };
        // 1BC090..1BC120: the target in the source node's frame, plus the
        // link quad when the offset bit is set; the start is that quad (or 0).
        let shift = if link.flags & link_flags::OFFSET != 0 {
            link.offset
        } else {
            [0.; 3]
        };
        let target_local = add3(
            transform_point(&to_local, self.store.position[target]),
            shift,
        );
        // Run's `lq v0, 0x220(sp)` (1BC11C) leaves this vector in the upper
        // half of v0; TestIntersectionLocal's `qmtc2 v0` after a 64-bit
        // `mfc1` then carries its z into the scale divisor's z lane, and the
        // sign-extension word (0 for a positive radius) into its y lane.
        let carried_z = target_local[2];
        let trimmed = link.flags & link_flags::TRIMMED != 0;
        let span = link.trim_start + link.trim_end;
        // 1BC138..1BC180: unlike the world arm, the trimmed start is
        // `delta * trim_start` with no start added.
        let (start, delta) = if trimmed {
            (
                scale3(target_local, link.trim_start),
                scale3(target_local, 1.0 - span),
            )
        } else {
            (shift, target_local)
        };
        let mut hit = false;
        for collider_index in 0..self.specs[state.spec].collisions.len() {
            let collider = self.specs[state.spec].collisions[collider_index];
            let (collider_radius, length) = match collider.kind {
                ColliderKind::Capsule { radius, length } => (radius, Some(length)),
                ColliderKind::Sphere { radius } => (radius, None),
                _ => continue,
            };
            let matrix = self.skeleton.render_world(collider.node as usize);
            let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
            let reach = link.radius + collider_radius;
            let divisor = [
                link.scale[0] * link.radius + collider_radius,
                link.scale[1] * link.radius,
                link.scale[2] * link.radius + carried_z,
            ];
            let mut centre = transform_point(&to_local, origin);
            for (lane, value) in centre.iter_mut().enumerate() {
                *value *= reach / divisor[lane];
            }
            // The capsule's direction is rotated into the frame, not scaled.
            let axis = length.map_or([0.; 3], |length| {
                transform_direction(
                    &to_local,
                    scale3(transform_direction(&matrix, CAPSULE_AXIS), length),
                )
            });
            let (s, t) = segment_parameters(centre, axis, start, delta);
            let normal = sub3(add3(start, scale3(delta, t)), add3(centre, scale3(axis, s)));
            let squared = square_length(normal);
            if !less_equal(squared, reach * reach) {
                continue;
            }
            if squared == 0.0 {
                note_diagnostic(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    Diagnostic::DegenerateContact {
                        manager: state.node,
                        link: offset as u32,
                    },
                );
                continue;
            }
            let distance = squared.sqrt();
            let unit = scale3(normal, 1.0 / distance);
            // 1BC1C4..1BC1D8: the trimmed parameter maps back as
            // `trim_start + t * (trim_start + trim_end)`.
            let along = if trimmed {
                link.trim_start + t * span
            } else {
                t
            };
            // 1BC1DC..1BC204: the local normal returns through +0x150.
            let world_normal = transform_direction(&world, unit);
            self.apply_contact(source, target, world_normal, along, reach - distance);
            let half = collider.friction * CONSTRAINT_HALF;
            self.store.friction[source] += half;
            self.store.friction[target] += half;
            self.mark_group(state, source);
            self.mark_group(state, target);
            hit = true;
        }
        hit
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

    fn point_constraints(&mut self, state: ManagerState) -> bool {
        let mut hit = false;
        for (offset, joint) in state.joints.iter().enumerate() {
            let spec = self.specs[state.spec].joints[offset];
            if spec.fixed {
                continue;
            }
            let Some(node) = spec.constraint else {
                continue;
            };
            let Some(collider) = self.specs[state.spec]
                .constraints
                .iter()
                .find(|entry| entry.node == node)
                .copied()
            else {
                continue;
            };
            let matrix = self.skeleton.render_world(node as usize);
            let position = self.store.position[joint];
            let corrected = match collider.kind {
                ColliderKind::Box { extents } => {
                    let Some(inverse) = inverse_affine(&matrix) else {
                        continue;
                    };
                    let local = transform_point(&inverse, position);
                    let Some(corrected) = box_constraint(local, spec.radius, extents) else {
                        continue;
                    };
                    transform_point(&matrix, corrected)
                }

                ColliderKind::Plane => {
                    let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
                    let normal = transform_direction(&matrix, CAPSULE_AXIS);
                    let Some(corrected) = plane_constraint(position, spec.radius, origin, normal)
                    else {
                        continue;
                    };
                    corrected
                }
                ColliderKind::LimitedPlane { limit_x, limit_z } => {
                    let Some(inverse) = inverse_affine(&matrix) else {
                        continue;
                    };
                    let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
                    let normal = transform_direction(&matrix, CAPSULE_AXIS);
                    let local = transform_point(&inverse, position);
                    let Some(corrected) = limited_plane_constraint(
                        position,
                        spec.radius,
                        origin,
                        normal,
                        local,
                        limit_x,
                        limit_z,
                    ) else {
                        continue;
                    };
                    corrected
                }

                ColliderKind::Capsule { .. }
                | ColliderKind::Sphere { .. }
                | ColliderKind::Unsupported { .. } => continue,
            };
            self.store.position[joint] = corrected;
            self.store.friction[joint] += collider.friction;
            self.mark_group(state, joint);
            hit = true;
        }
        hit
    }

    fn standard_ik(&mut self, state: ManagerState, dt: f32, blend: f32, groups: Option<Range>) {
        let collision = groups.is_some();
        for offset in 0..self.specs[state.spec].links.len() {
            let link = self.specs[state.spec].links[offset];
            if link.kind != 0 {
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
            let parent = self.skeleton.world(source_node);
            let inverse = inverse_rotate(&parent);
            let tip = self.skeleton.world_translation(target_node);
            let current = transform_point(&inverse, tip);
            let desired = transform_point(&inverse, self.store.position[target]);
            let (n0, n1) = (square_length(current).sqrt(), square_length(desired).sqrt());
            if n0 != 0.0 && n1 != 0.0 {
                let current = scale3(current, 1.0 / n0);
                let desired = scale3(desired, 1.0 / n1);
                let dot = dot3(current, desired);
                if less(dot, IK_DOT_LIMIT) {
                    let w2 = (2.0 * (1.0 + dot)).sqrt();
                    if w2 > 0.0 {
                        let cross = cross3(desired, current);
                        let inverse_w2 = 1.0 / w2;
                        let turn = [
                            cross[0] * inverse_w2,
                            cross[1] * inverse_w2,
                            cross[2] * inverse_w2,
                            w2 * CONSTRAINT_HALF,
                        ];
                        let rotation = self.skeleton.node_rotation(source_node);
                        self.skeleton
                            .set_rotation(source_node, quaternion_multiply(turn, rotation));
                    }
                }
            }
            if collision {
                continue;
            }
            if spec.flags & joint_flags::REST_BLEND != 0 {
                let from = self.skeleton.node_rotation(source_node);
                let to = self.store.rest[source];
                let amount = (spec.rest_rate * dt).min(1.0);
                self.skeleton
                    .set_rotation(source_node, fast_slerp(from, to, amount));
            }
            if !less_equal(blend, RATE_EPSILON)
                && !less_equal(blend * spec.motion_rate, RATE_EPSILON)
            {
                let from = self.skeleton.node_rotation(source_node);
                let to = self.store.motion[source];
                let amount = (blend * spec.motion_rate * dt).min(1.0);
                self.skeleton
                    .set_rotation(source_node, fast_slerp(from, to, amount));
            }
        }
        for joint in state.joints.iter() {
            if self.store.fixed[joint] || self.store.is_target[joint] {
                continue;
            }
            let node = self.store.node[joint] as usize;
            let matrix = match self.skeleton.parent(node) {
                Some(parent) => self.skeleton.world(parent as usize),
                None => self.skeleton.root,
            };
            let local = transform_point(&inverse_rotate(&matrix), self.store.position[joint]);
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
            let mut velocity = [0.0f32; 3];
            for lane in 0..3 {
                velocity[lane] = position[lane] * inverse_dt - previous[lane] * inverse_dt;
            }
            let friction = self.store.friction[joint];
            if !less_equal(friction, 0.0) {
                let scale = 1.0 - friction.min(FRICTION_LIMIT);
                velocity = scale3(velocity, scale);
            }
            self.store.velocity[joint] = velocity;
            let node = self.store.node[joint] as usize;
            self.store.last[joint] = self.skeleton.node_rotation(node);
        }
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

fn inverse_affine(m: &Matrix) -> Option<Matrix> {
    let (a, b, c) = (m[0][0], m[0][1], m[0][2]);
    let (d, e, f) = (m[1][0], m[1][1], m[1][2]);
    let (g, h, i) = (m[2][0], m[2][1], m[2][2]);
    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if determinant == 0.0 || !determinant.is_finite() {
        return None;
    }
    let inverse = 1.0 / determinant;
    let rows = [
        [
            (e * i - f * h) * inverse,
            (c * h - b * i) * inverse,
            (b * f - c * e) * inverse,
        ],
        [
            (f * g - d * i) * inverse,
            (a * i - c * g) * inverse,
            (c * d - a * f) * inverse,
        ],
        [
            (d * h - e * g) * inverse,
            (b * g - a * h) * inverse,
            (a * e - b * d) * inverse,
        ],
    ];
    let mut out = IDENTITY;
    for (row, source) in out.iter_mut().take(3).zip(rows) {
        row[..3].copy_from_slice(&source);
        let mut translation = source[0] * m[0][3] + source[1] * m[1][3];
        translation += source[2] * m[2][3];
        row[3] = -translation;
    }
    Some(out)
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
