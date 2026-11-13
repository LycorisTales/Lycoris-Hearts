use lycoris_formats::fas::{
    Animation, Channel, ControllerClass, FloatKey, Keys, LookAtBlock, QuaternionKey, SquadKey,
    VectorKey,
};
use std::io;

pub const FAST_SLERP_ANGLE_EPSILON: f32 = f32::from_bits(0x3C23_D70A);

pub const SQUAD_SLERP_DOT_LIMIT: f32 = f32::from_bits(0x3F73_3333);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapMode {
    Clamp,

    Repeat(u8),

    Cycle,

    PingPong,

    ExtendSegment,

    Offset,

    Complement,
}
impl WrapMode {
    pub fn from_nibble(nibble: u8) -> Self {
        match nibble & 0xf {
            0 => Self::Clamp,
            2 => Self::Cycle,
            3 => Self::PingPong,
            4 => Self::ExtendSegment,
            5 => Self::Offset,
            6 => Self::Complement,
            other => Self::Repeat(other),
        }
    }
    pub fn nibble(self) -> u8 {
        match self {
            Self::Clamp => 0,
            Self::Repeat(raw) => raw,
            Self::Cycle => 2,
            Self::PingPong => 3,
            Self::ExtendSegment => 4,
            Self::Offset => 5,
            Self::Complement => 6,
        }
    }
}

/// Why a channel was not sampled. Each variant names engine behaviour that is
/// not reproduced here; none of them is a parse failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Out-of-range nibble 6 with a frame before the first key, and no runtime
    /// complement point supplied. `complement.rs` is the path that has one.
    ComplementPoint,
    /// A Hermite-class channel in the complement segment whose key 0 carries no
    /// in-tangent, so the segment's `M1` does not exist.
    ComplementTangent,

    ComplementSquadZeroTangent,
    /// Reserved for a low-compressed rotation complement refusal from a
    /// provider that cannot evaluate its native signed-24 segment.
    ComplementLowCompRot,

    ComplementEulerStamp,

    ComplementFloatStamp,
    /// `L`, `A`, `-`, or any channel the reader left `Keys::Undecoded`.
    NonNumeric,
    /// The reader attached no control points.
    NoKeys,
    /// The exact day-fog path is intentionally bounded to the finite numeric
    /// envelope carried by shipped `FogColor` controllers.
    FogProfileDomain,
}
impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::ComplementPoint => {
                "out-of-range nibble 6 needs the controller's runtime complement point; \
                 sample through lycoris_assets::complement with one"
            }
            Self::ComplementTangent => {
                "a Hermite-class channel's key 0 carries no in-tangent, so the complement \
                 segment has no M1"
            }
            Self::ComplementSquadZeroTangent => {
                "the zero complement tangent leaves squad slerp normalising a zero-length quaternion; the VU0 vrsqrt(0) result is not settled"
            }
            Self::ComplementLowCompRot => {
                "a low-compressed rotation complement could not be evaluated"
            }
            Self::ComplementEulerStamp => {
                "to max euler's quaternion or trigonometric input is outside the finite supported domain"
            }
            Self::ComplementFloatStamp => {
                "set auto complement stamps a float for this type id, but which object field it reads is not transcribed"
            }
            Self::NonNumeric => "channel has no numeric value (link, look-at or undecoded)",
            Self::NoKeys => "channel has no control points",
            Self::FogProfileDomain => {
                "vector lies outside the finite 0..120 sample, 0..512 key-time and +/-4 day-fog arithmetic domain"
            }
        }
    }
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        io::Error::new(io::ErrorKind::Unsupported, refusal.message())
    }
}

/// Why one channel produced no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleError {
    /// Engine behaviour this module refuses to guess at.
    Refused(Refusal),
    /// The compressed-rotation scratch could not be grown for this channel.
    Storage,
}
impl From<Refusal> for SampleError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
impl From<SampleError> for io::Error {
    fn from(error: SampleError) -> Self {
        match error {
            SampleError::Refused(refusal) => refusal.into(),
            SampleError::Storage => io::Error::new(
                io::ErrorKind::OutOfMemory,
                "animation sampler scratch could not be grown",
            ),
        }
    }
}

/// One sampled channel value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sample<'a> {
    Scalar(f32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),

    Name(&'a [u8]),
    /// `A`: the block passed through unevaluated.
    LookAt(&'a LookAtBlock<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseKind {
    Position,

    Rotation,

    Scale,

    PositionAxis(u8),

    RotationAxis(u8),

    AmbientColour,

    AmbientLane(u8),

    EmitRate,

    EmitRandom,

    RgbaColour,

    RgbaLane(u8),

    RgbaAlpha,

    UvShift(u8),
    /// A float channel whose handler is not transcribed: the value is real, its
    /// destination is not claimed.
    Scalar,
    /// A vector or quaternion channel whose handler is not transcribed.
    Raw,
}

pub fn max_euler_quaternion(euler: [f32; 3]) -> io::Result<[f32; 4]> {
    fn normalize(q: [f32; 4]) -> io::Result<[f32; 4]> {
        let square = ((q[0] * q[0] + q[1] * q[1]) + q[2] * q[2]) + q[3] * q[3];
        if !square.is_finite() || square <= 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "singular MaxEuler quaternion normalization",
            ));
        }
        let inverse = 1. / square.sqrt();
        Ok(q.map(|value| value * inverse))
    }
    let mut axes = [[0.; 4]; 3];
    for (index, angle) in euler.into_iter().enumerate() {
        let [cosine, sine] = crate::trig::precious_sincos(angle * 0.5)?;
        let mut quaternion = [0. * sine, 0. * sine, 0. * sine, cosine];

        quaternion[index] = -sine;
        axes[index] = normalize(quaternion)?;
    }
    let multiply = |a: [f32; 4], b: [f32; 4]| {
        [
            (a[1] * b[2] + (a[3] * b[0] + b[3] * a[0])) - a[2] * b[1],
            (a[2] * b[0] + (a[3] * b[1] + b[3] * a[1])) - a[0] * b[2],
            (a[0] * b[1] + (a[3] * b[2] + b[3] * a[2])) - a[1] * b[0],
            ((a[3] * b[3] - a[0] * b[0]) - a[1] * b[1]) - a[2] * b[2],
        ]
    };
    normalize(multiply(multiply(axes[1], axes[2]), axes[0]))
}

pub fn rotation_axis_quaternion(lanes: [Option<f32>; 3]) -> io::Result<Option<[f32; 4]>> {
    let Some(_) = lanes[2] else {
        return Ok(None);
    };
    let triple = [
        lanes[0].unwrap_or(0.0),
        lanes[1].unwrap_or(0.0),
        lanes[2].unwrap_or(0.0),
    ];
    max_euler_quaternion(triple).map(Some)
}

/// Whether a channel's controller is one of the two float classes.
fn float_class(channel: &Channel<'_>) -> bool {
    matches!(
        channel.class,
        Some(ControllerClass::FloatLinear | ControllerClass::FloatHermite)
    )
}

fn vector_class(channel: &Channel<'_>) -> bool {
    matches!(
        channel.class,
        Some(ControllerClass::VectorLinear | ControllerClass::VectorHermite)
    )
}

/// The pose store for one channel, from the handler table.
pub fn pose_kind(channel: &Channel<'_>) -> PoseKind {
    let lane = channel.axis & 0xf;
    match channel.type_id {
        0..=2 => PoseKind::Position,

        3..=6 | 309 | 336 => PoseKind::Rotation,
        7..=9 => PoseKind::Scale,
        10 | 11 => PoseKind::PositionAxis(lane),
        12 | 13 => PoseKind::RotationAxis(lane),
        79 => PoseKind::AmbientColour,
        80 | 81 => PoseKind::AmbientLane(lane),

        91 | 92 if float_class(channel) => PoseKind::EmitRate,
        93 | 94 if float_class(channel) => PoseKind::EmitRandom,

        68..=70 if vector_class(channel) => PoseKind::RgbaColour,
        71 | 72 if float_class(channel) => PoseKind::RgbaLane(lane),
        73..=75 if float_class(channel) => PoseKind::RgbaAlpha,

        249..=260 if float_class(channel) => {
            PoseKind::UvShift(((channel.type_id - 249) / 3).clamp(0, 3) as u8)
        }
        _ => match channel.class {
            Some(ControllerClass::FloatLinear | ControllerClass::FloatHermite) => PoseKind::Scalar,
            _ => PoseKind::Raw,
        },
    }
}

// ---------------------------------------------------------------------------
// Key access
// ---------------------------------------------------------------------------

fn key_time(keys: &Keys<'_>, index: usize) -> f32 {
    match keys {
        Keys::Vector(k) => k.get(index).map_or(0.0, |k| k.time),
        Keys::Float(k) => k.get(index).map_or(0.0, |k| k.time),
        Keys::Quaternion(k) => k.get(index).map_or(0.0, |k| k.time),
        Keys::Squad(k) => k.get(index).map_or(0.0, |k| k.time),
        Keys::CompRot(k) => k.get(index).map_or(0.0, |k| k.time_frames()),
        Keys::LowCompRot(k) => k.get(index).map_or(0.0, |k| k.time_frames()),
        Keys::Named(k) => k.get(index).map_or(0.0, |k| k.time),
        Keys::LookAt(_) => index as f32,
        Keys::Undecoded => 0.0,
    }
}

fn key_span(keys: &Keys<'_>) -> f32 {
    let count = keys.len();
    if count < 2 {
        0.0
    } else {
        key_time(keys, count - 1) - key_time(keys, 0)
    }
}

// ---------------------------------------------------------------------------
// Frame normalisation and region selection
// ---------------------------------------------------------------------------

fn not_less(a: f32, b: f32) -> bool {
    !matches!(a.partial_cmp(&b), Some(std::cmp::Ordering::Less))
}

fn normalize_frame_number(
    keys: &Keys<'_>,
    before: WrapMode,
    after: WrapMode,
    t: f32,
) -> (f32, i32) {
    let count = keys.len();
    let span = key_span(keys);
    if count < 2 || not_less(0.0, span) {
        return (t, 0);
    }
    let first = key_time(keys, 0);
    let last = key_time(keys, count - 1);
    let mut quotient = (t - first) / span;
    if t < first {
        quotient -= 1.0;
    }
    if !quotient.is_finite() {
        return (t, 0);
    }
    let cycles = quotient as i32;
    if cycles == 0 {
        return (t, 0);
    }
    let mut remainder = t - (cycles as f32) * span;
    let reflect =
        (before == WrapMode::PingPong && cycles < 0) || (after == WrapMode::PingPong && cycles > 0);
    if reflect && cycles & 1 != 0 {
        remainder = first + (last - remainder);
    }
    (remainder, cycles)
}

/// CController::GetLoopCount (USA 1D5330) after GetValue at `frame`: the
/// cycle count NormalizeFrameNumber (1D8920) stores at +0x10. GetValue only
/// normalises with two or more control points, so a single point keeps 0.
pub fn loop_count(channel: &Channel<'_>, frame: f32) -> i32 {
    if channel.keys.len() < 2 {
        return 0;
    }
    let before = WrapMode::from_nibble(channel.out_of_range_before().nibble());
    let after = WrapMode::from_nibble(channel.out_of_range_after().nibble());
    normalize_frame_number(&channel.keys, before, after, frame).1
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Placement {
    /// Return that key's value verbatim: one control point, or a clamp.
    Key(usize),
    Segment {
        a: usize,
        b: usize,
        /// The frame the interpolator is handed. Under nibble 4 this is the
        /// caller's raw frame, not the normalised one.
        frame: f32,
        cycles: i32,
        /// Nibble 4 fired, and at which boundary. The direction cannot be
        /// recovered from the region alone: with two control points the first
        /// and last segments are the same pair.
        extend: Option<Boundary>,
        /// Nibble 2 fired: the far endpoint's value comes from key 0.
        cycle_endpoint: bool,
    },
}

/// Which end of the key span a nibble-4 extension runs off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Boundary {
    Before,
    After,
}

fn place(keys: &Keys<'_>, before: WrapMode, after: WrapMode, t: f32) -> Result<Placement, Refusal> {
    let count = keys.len();
    if count == 0 {
        return Err(Refusal::NoKeys);
    }
    let first = key_time(keys, 0);

    if t < first && before == WrapMode::Complement {
        return Err(Refusal::ComplementPoint);
    }
    if count == 1 {
        return Ok(Placement::Key(0));
    }
    let (normalised, cycles) = normalize_frame_number(keys, before, after, t);
    if cycles != 0 {
        if before == WrapMode::Clamp && cycles < 0 {
            return Ok(Placement::Key(0));
        }
        if after == WrapMode::Clamp && cycles > 0 {
            return Ok(Placement::Key(count - 1));
        }
    }
    let extend = if before == WrapMode::ExtendSegment && cycles < 0 {
        Some(Boundary::Before)
    } else if after == WrapMode::ExtendSegment && cycles > 0 {
        Some(Boundary::After)
    } else {
        None
    };
    let (a, b) = if let Some(boundary) = extend {
        if boundary == Boundary::Before {
            (0, 1)
        } else {
            (count - 2, count - 1)
        }
    } else {
        // The cached start index only changes where the walk begins; the two
        // loops converge on the same "last index whose time is <= frame".
        let mut index = 0usize;
        while index + 1 < count && normalised >= key_time(keys, index + 1) {
            index += 1;
        }
        if index < count - 1 {
            (index, index + 1)
        } else {
            (count - 2, count - 1)
        }
    };

    let cycle_endpoint = b == count - 1
        && if t < first {
            before == WrapMode::Cycle
        } else {
            after == WrapMode::Cycle
        };
    Ok(Placement::Segment {
        a,
        b,
        frame: if extend.is_some() { t } else { normalised },
        cycles,
        extend,
        cycle_endpoint,
    })
}

/// True when the trailing `value += cycles * (last - first)` applies.
fn offset_applies(before: WrapMode, after: WrapMode, cycles: i32) -> bool {
    (before == WrapMode::Offset && cycles < 0) || (after == WrapMode::Offset && cycles > 0)
}

fn linear_ratio(t0: f32, t1: f32, t: f32) -> f32 {
    let span = t1 - t0;
    if span == 0.0 { 0.0 } else { (t - t0) / span }
}

fn hermite_parameter(t0: f32, t1: f32, t: f32) -> f32 {
    let span = t1 - t0;
    (t - t0) / if span == 0.0 { 1.0 } else { span }
}

fn hermite_basis(s: f32) -> [f32; 4] {
    let two_s = 2.0 * s;
    let one_minus = 1.0 - s;
    let square = one_minus * one_minus;
    let s_squared = s * s;
    let minus_one = s - 1.0;
    let minus_square = minus_one * minus_one;
    [
        minus_square * (1.0 + two_s),
        s_squared * (3.0 - two_s),
        square * s,
        minus_one * s_squared,
    ]
}

// ---------------------------------------------------------------------------
// Quaternion maths
// ---------------------------------------------------------------------------

fn quaternion_dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    (((a[1] * b[1]) + (a[0] * b[0])) + (a[2] * b[2])) + (a[3] * b[3])
}

/// `((x*x + y*y) + z*z) + w*w` then one reciprocal square root, the `vrsqrt`
/// both slerps end on. A zero-length input is returned unchanged.
fn normalise(q: [f32; 4]) -> [f32; 4] {
    let square = (((q[0] * q[0]) + (q[1] * q[1])) + (q[2] * q[2])) + (q[3] * q[3]);
    if square <= 0.0 || !square.is_finite() {
        return q;
    }
    let scale = 1.0 / square.sqrt();
    [q[0] * scale, q[1] * scale, q[2] * scale, q[3] * scale]
}

/// Squarings [`quaternion_offset`] runs at most. A unit delta that is not a
/// whole number of turns leaves unit length within a few dozen squarings,
/// after which it settles on zero or leaves the finite range.
const QUATERNION_OFFSET_SQUARINGS: u32 = 4096;

/// CQuaternion::Inverse (USA 1EABD0): the conjugate over
/// `(z*z + (x*x + y*y)) + w*w`.
fn quaternion_inverse(q: [f32; 4]) -> [f32; 4] {
    let norm = ((q[2] * q[2]) + ((q[0] * q[0]) + (q[1] * q[1]))) + (q[3] * q[3]);
    let reciprocal = 1.0 / norm;
    [
        -q[0] * reciprocal,
        -q[1] * reciprocal,
        -q[2] * reciprocal,
        q[3] * reciprocal,
    ]
}

/// The COP1 quaternion product `a * b` (Hamilton) the quaternion controllers
/// inline: `mul`, `mula`, `madd`, `adda`, `msub` per lane.
fn quaternion_product_cop1(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        ((a[1] * b[2]) + ((a[3] * b[0]) + (b[3] * a[0]))) - (a[2] * b[1]),
        ((a[2] * b[0]) + ((a[3] * b[1]) + (b[3] * a[1]))) - (a[0] * b[2]),
        ((a[0] * b[1]) + ((a[3] * b[2]) + (b[3] * a[2]))) - (a[1] * b[0]),
        (((a[3] * b[3]) - (a[0] * b[0])) - (a[1] * b[1])) - (a[2] * b[2]),
    ]
}

/// The VU0 macro quaternion product `a * b` CQuaternionHermiteController
/// inlines: `vopmula`/`vopmsub` cross product, `vmulaw`/`vmaddaw` and
/// `vmaddw` for x, y, z; `vmul`, `vsubaz`, `vmsubay`, `vmsubx` for w.
fn quaternion_product_vu0(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let cross = [
        (a[1] * b[2]) - (b[1] * a[2]),
        (a[2] * b[0]) - (b[2] * a[0]),
        (a[0] * b[1]) - (b[0] * a[1]),
    ];
    let lane = |i: usize| ((b[i] * a[3]) + (a[i] * b[3])) + cross[i];
    [
        lane(0),
        lane(1),
        lane(2),
        (((a[3] * b[3]) - (a[2] * b[2])) - (a[1] * b[1])) - (a[0] * b[0]),
    ]
}

/// Out-of-range nibble 5 on a `Q` channel: CQuaternionLinearController::
/// GetValue (USA 21E820..21F23C) and CQuaternionHermiteController::GetValue
/// (21CD90..21D47C). The delta is the last key times the first key's
/// inverse, inverted for a negative cycle count; the loop then squares its
/// accumulator once per cycle (it multiplies the accumulator by itself, not
/// by the delta), and the sampled value is multiplied by the result and
/// normalised. A full turn (last = -first) makes the delta the identity, so
/// such a loop is seamless. The controller's cache (+0xA0/+0xB0, hermite
/// +0x70/+0x58) only resumes the same squarings, so a frame costs it one
/// squaring; this sampler keeps no state, so it stops once the accumulator
/// stops changing, and after [`QUATERNION_OFFSET_SQUARINGS`] at most. One
/// that leaves the finite range leaves the value unrotated rather than
/// drawing nothing.
fn quaternion_offset(
    value: [f32; 4],
    first: [f32; 4],
    last: [f32; 4],
    cycles: i32,
    hermite: bool,
) -> [f32; 4] {
    let product = if hermite {
        quaternion_product_vu0
    } else {
        quaternion_product_cop1
    };
    let mut power = quaternion_product_cop1(last, quaternion_inverse(first));
    if cycles < 0 {
        power = quaternion_inverse(power);
    }
    for _ in 0..cycles.unsigned_abs().min(QUATERNION_OFFSET_SQUARINGS) {
        let squared = product(power, power);
        if squared == power {
            break;
        }
        power = squared;
        if !power.iter().all(|lane| lane.is_finite()) {
            return value;
        }
    }
    normalise(product(value, power))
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

pub fn squad_slerp(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    let dot = quaternion_dot(a, b);
    let one_minus = 1.0 - s;
    let out = if dot <= -SQUAD_SLERP_DOT_LIMIT || not_less(dot, SQUAD_SLERP_DOT_LIMIT) {
        [
            b[0] * s + a[0] * one_minus,
            b[1] * s + a[1] * one_minus,
            b[2] * s + a[2] * one_minus,
            b[3] * s + a[3] * one_minus,
        ]
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sine = theta.sin();
        let wa = (one_minus * theta).sin();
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

pub fn squad(q0: [f32; 4], q1: [f32; 4], a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    let inner = squad_slerp(q0, q1, s);
    let tangent = squad_slerp(a, b, s);
    squad_slerp(inner, tangent, squad_inner_parameter(s))
}

fn squad_inner_parameter(s: f32) -> f32 {
    (2.0 * (1.0 - s)) * s
}

// ---------------------------------------------------------------------------
// Per-class evaluation
// ---------------------------------------------------------------------------

fn vector_of(key: &VectorKey) -> [f32; 3] {
    key.value
}
fn vector_tangent(tangent: Option<[f32; 4]>) -> [f32; 3] {
    let quad = tangent.unwrap_or([0.0; 4]);
    [quad[0], quad[1], quad[2]]
}

fn sample_vector_keys(
    keys: &[VectorKey],
    hermite: bool,
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> [f32; 3] {
    let count = keys.len();
    let (a, b, frame, cycles, extend, cycle_endpoint) = match placement {
        Placement::Key(index) => {
            return keys.get(index).map_or([0.0; 3], vector_of);
        }
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            extend,
            cycle_endpoint,
        } => (a, b, frame, cycles, extend, cycle_endpoint),
    };
    let (Some(ka), Some(kb)) = (keys.get(a), keys.get(b)) else {
        return [0.0; 3];
    };
    let mut value = if extend == Some(Boundary::Before) && hermite {
        let (base, tangent, segment, delta) = {
            let next = keys.get(1).map_or(ka.time, |k| k.time);
            (
                ka.value,
                vector_tangent(ka.tangent_out),
                next - ka.time,
                frame - ka.time,
            )
        };
        let scale = if segment == 0.0 { 0.0 } else { delta / segment };
        [
            base[0] + tangent[0] * scale,
            base[1] + tangent[1] * scale,
            base[2] + tangent[2] * scale,
        ]
    } else if extend == Some(Boundary::After) && hermite {
        let (base, tangent, segment, delta) = {
            (
                kb.value,
                vector_tangent(kb.tangent_in),
                kb.time - ka.time,
                frame - kb.time,
            )
        };
        let scale = if segment == 0.0 { 0.0 } else { delta / segment };
        [
            base[0] + tangent[0] * scale,
            base[1] + tangent[1] * scale,
            base[2] + tangent[2] * scale,
        ]
    } else {
        // Nibble 2 keeps the far endpoint's *time* and takes key 0's value.
        let far = if cycle_endpoint { &keys[0] } else { kb };
        if hermite {
            let s = hermite_parameter(ka.time, kb.time, frame);
            let h = hermite_basis(s);
            let ma = vector_tangent(ka.tangent_out);
            let mb = vector_tangent(far.tangent_in);
            std::array::from_fn(|lane| {
                (((h[0] * ka.value[lane]) + (h[1] * far.value[lane])) + (h[2] * ma[lane]))
                    + (h[3] * mb[lane])
            })
        } else {
            let s = linear_ratio(ka.time, kb.time, frame);
            std::array::from_fn(|lane| ka.value[lane] + s * (far.value[lane] - ka.value[lane]))
        }
    };
    if offset_applies(before, after, cycles) && count >= 2 {
        let scale = cycles as f32;
        for (lane, component) in value.iter_mut().enumerate() {
            *component += (keys[count - 1].value[lane] - keys[0].value[lane]) * scale;
        }
    }
    value
}

mod fog_profile {
    fn toward_zero(value: f32) -> f32 {
        let bits = value.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        if magnitude == 0 {
            return value;
        }
        f32::from_bits((bits & 0x8000_0000) | (magnitude - 1))
    }

    fn chop(exact: f64) -> f32 {
        let nearest = exact as f32;
        if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        }
    }

    /// `add.s`, mirroring `lycoris_engine::camera_runtime::r5900::add`: the
    /// operand with the smaller exponent keeps one guard bit (its `d - 1`
    /// lowest word bits cleared, a signed zero at `d >= 25`; PCSX2's
    /// `FPU_ADD_SUB`, which the dumps follow, ee-division-rounding.md "Screen
    /// matrix check"), then the sum, exact in `f64`, is chopped.
    pub(super) fn add(a: f32, b: f32) -> f32 {
        let (mut a_bits, mut b_bits) = (a.to_bits(), b.to_bits());
        let difference = ((a_bits >> 23) & 0xff) as i32 - ((b_bits >> 23) & 0xff) as i32;
        match difference {
            25.. => b_bits &= 0x8000_0000,
            1..=24 => b_bits &= u32::MAX << (difference - 1) as u32,
            -24..=-1 => a_bits &= u32::MAX << (-difference - 1) as u32,
            ..=-25 => a_bits &= 0x8000_0000,
            0 => {}
        }
        chop(f64::from(f32::from_bits(a_bits)) + f64::from(f32::from_bits(b_bits)))
    }

    pub(super) fn sub(a: f32, b: f32) -> f32 {
        add(a, -b)
    }

    pub(super) fn mul(a: f32, b: f32) -> f32 {
        chop(f64::from(a) * f64::from(b))
    }

    pub(super) fn div(a: f32, b: f32) -> f32 {
        a / b
    }
}

#[must_use]
pub fn fog_profile_day_frame(day_ticks: u32) -> f32 {
    const DAY_TICKS: u32 = 0x004f_1a00;
    const DAY_FRAME_DIVISOR: f32 = f32::from_bits(0x472a_2b00);
    fog_profile::div((day_ticks % DAY_TICKS) as f32, DAY_FRAME_DIVISOR)
}

fn fog_profile_vector_place(
    keys: &[VectorKey],
    before: WrapMode,
    after: WrapMode,
    t: f32,
) -> Result<Placement, Refusal> {
    use fog_profile::{add, div, mul, sub};

    let count = keys.len();
    if count == 0 {
        return Err(Refusal::NoKeys);
    }
    let first = keys[0].time;
    if t < first && before == WrapMode::Complement {
        return Err(Refusal::ComplementPoint);
    }
    if count == 1 {
        return Ok(Placement::Key(0));
    }
    let last = keys[count - 1].time;
    let span = sub(last, first);
    let (normalised, cycles) = if span.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        (t, 0)
    } else {
        let mut quotient = div(sub(t, first), span);
        if t < first {
            quotient = sub(quotient, 1.0);
        }
        if quotient.is_finite() {
            let cycles = quotient as i32;
            if cycles == 0 {
                (t, 0)
            } else {
                let mut remainder = sub(t, mul(cycles as f32, span));
                let reflect = (before == WrapMode::PingPong && cycles < 0)
                    || (after == WrapMode::PingPong && cycles > 0);
                if reflect && cycles & 1 != 0 {
                    remainder = add(first, sub(last, remainder));
                }
                (remainder, cycles)
            }
        } else {
            (t, 0)
        }
    };
    if cycles != 0 {
        if before == WrapMode::Clamp && cycles < 0 {
            return Ok(Placement::Key(0));
        }
        if after == WrapMode::Clamp && cycles > 0 {
            return Ok(Placement::Key(count - 1));
        }
    }
    let extend = if before == WrapMode::ExtendSegment && cycles < 0 {
        Some(Boundary::Before)
    } else if after == WrapMode::ExtendSegment && cycles > 0 {
        Some(Boundary::After)
    } else {
        None
    };
    let (a, b) = if let Some(boundary) = extend {
        if boundary == Boundary::Before {
            (0, 1)
        } else {
            (count - 2, count - 1)
        }
    } else {
        let mut index = 0usize;
        while index + 1 < count && normalised >= keys[index + 1].time {
            index += 1;
        }
        if index < count - 1 {
            (index, index + 1)
        } else {
            (count - 2, count - 1)
        }
    };
    let cycle_endpoint = b == count - 1
        && if t < first {
            before == WrapMode::Cycle
        } else {
            after == WrapMode::Cycle
        };
    Ok(Placement::Segment {
        a,
        b,
        frame: if extend.is_some() { t } else { normalised },
        cycles,
        extend,
        cycle_endpoint,
    })
}

/// Sample one finite FAS vector controller with the instruction rounding in
/// the supplied PCSX2 day-driven `FogColor` evidence.
///
/// This is deliberately finite in scope: only `v` and `V` controllers are
/// accepted. All supported wrap modes use the same native arithmetic through
/// normalisation, interpolation and offset application. A complement request
/// still returns the established runtime-point refusal; there is no host
/// arithmetic fallback.
pub fn sample_vector_channel_fog_profile(
    channel: &Channel<'_>,
    frame: f32,
) -> Result<[f32; 3], SampleError> {
    use fog_profile::{add, div, mul, sub};

    let Keys::Vector(keys) = &channel.keys else {
        return Err(Refusal::NonNumeric.into());
    };
    let hermite = match channel.class {
        Some(ControllerClass::VectorLinear) => false,
        Some(ControllerClass::VectorHermite) => true,
        _ => return Err(Refusal::NonNumeric.into()),
    };

    let in_domain = |value: f32, limit: f32| {
        value.is_finite() && value.abs() <= limit && (value == 0.0 || value.is_normal())
    };
    if frame < 0.0
        || !in_domain(frame, 120.0)
        || keys.iter().any(|key| {
            key.time < 0.0
                || !in_domain(key.time, 512.0)
                || key.value.iter().any(|&value| !in_domain(value, 4.0))
                || key
                    .tangent_in
                    .into_iter()
                    .chain(key.tangent_out)
                    .flatten()
                    .any(|value| !in_domain(value, 4.0))
        })
        || keys.windows(2).any(|pair| {
            let span = pair[1].time - pair[0].time;
            span < 0.0 || (span != 0.0 && !span.is_normal())
        })
    {
        return Err(Refusal::FogProfileDomain.into());
    }
    let before = WrapMode::from_nibble(channel.out_of_range_before().nibble());
    let after = WrapMode::from_nibble(channel.out_of_range_after().nibble());
    let placement = fog_profile_vector_place(keys, before, after, frame)?;
    let count = keys.len();
    let (a, b, frame, cycles, extend, cycle_endpoint) = match placement {
        Placement::Key(index) => {
            return keys
                .get(index)
                .map(vector_of)
                .ok_or_else(|| SampleError::from(Refusal::NoKeys));
        }
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            extend,
            cycle_endpoint,
        } => (a, b, frame, cycles, extend, cycle_endpoint),
    };
    let (Some(ka), Some(kb)) = (keys.get(a), keys.get(b)) else {
        return Err(Refusal::NoKeys.into());
    };
    let mut value = if extend == Some(Boundary::Before) && hermite {
        let next = keys.get(1).map_or(ka.time, |key| key.time);
        let segment = sub(next, ka.time);
        let delta = sub(frame, ka.time);
        let tangent = vector_tangent(ka.tangent_out);
        std::array::from_fn(|lane| {
            let slope = if segment == 0.0 {
                0.0
            } else {
                div(tangent[lane], segment)
            };
            add(ka.value[lane], mul(slope, delta))
        })
    } else if extend == Some(Boundary::After) && hermite {
        let segment = sub(kb.time, ka.time);
        let delta = sub(frame, kb.time);
        let tangent = vector_tangent(kb.tangent_in);
        std::array::from_fn(|lane| {
            let slope = if segment == 0.0 {
                0.0
            } else {
                div(tangent[lane], segment)
            };
            add(kb.value[lane], mul(slope, delta))
        })
    } else {
        let far = if cycle_endpoint { &keys[0] } else { kb };
        let span = sub(kb.time, ka.time);
        let s = if span == 0.0 {
            if hermite { sub(frame, ka.time) } else { 0.0 }
        } else {
            div(sub(frame, ka.time), span)
        };
        if hermite {
            let two_s = mul(2.0, s);
            let one_minus = sub(1.0, s);
            let square = mul(one_minus, one_minus);
            let s_squared = mul(s, s);
            let minus_one = sub(s, 1.0);
            let minus_square = mul(minus_one, minus_one);
            let basis = [
                mul(minus_square, add(1.0, two_s)),
                mul(s_squared, sub(3.0, two_s)),
                mul(square, s),
                mul(minus_one, s_squared),
            ];
            let ma = vector_tangent(ka.tangent_out);
            let mb = vector_tangent(far.tangent_in);
            std::array::from_fn(|lane| {
                let endpoints = add(
                    mul(basis[0], ka.value[lane]),
                    mul(basis[1], far.value[lane]),
                );
                let with_a = add(endpoints, mul(basis[2], ma[lane]));
                add(with_a, mul(basis[3], mb[lane]))
            })
        } else {
            std::array::from_fn(|lane| {
                add(ka.value[lane], mul(s, sub(far.value[lane], ka.value[lane])))
            })
        }
    };
    if offset_applies(before, after, cycles) && count >= 2 {
        let scale = cycles as f32;
        for (lane, component) in value.iter_mut().enumerate() {
            let delta = sub(keys[count - 1].value[lane], keys[0].value[lane]);
            *component = add(*component, mul(delta, scale));
        }
    }
    Ok(value)
}

/// Full native quad for the finite day-driven vector-Hermite ambient reader
/// with clamp or cycle out-of-range modes. GetValueDirect21E4B8..21E4C4
/// operates on XYZW: the key's W is its time and each tangent contributes its
/// authored fourth lane. A clamped side returns its boundary key's whole quad
/// (CHermiteController::GetValue 1D2368/1D23B0 `lq 0(key)`), so W is that
/// key's time; inside the keys clamp takes the same AdjustNowRegion segment,
/// and only a cycle side substitutes key 0 at the far end (1D2450..1D24C8).
/// RGB follows the existing source-qualified fog arithmetic profile. Other
/// controller/wrap/domain combinations remain explicitly unqualified here.
pub fn sample_vector_channel_ambient_quad_profile(
    channel: &Channel<'_>,
    frame: f32,
) -> Result<[f32; 4], SampleError> {
    let before = WrapMode::from_nibble(channel.out_of_range_before().nibble());
    let after = WrapMode::from_nibble(channel.out_of_range_after().nibble());
    let admitted = |mode: WrapMode| matches!(mode, WrapMode::Clamp | WrapMode::Cycle);
    if channel.class != Some(ControllerClass::VectorHermite)
        || !admitted(before)
        || !admitted(after)
    {
        return Err(Refusal::FogProfileDomain.into());
    }
    let rgb = sample_vector_channel_fog_profile(channel, frame)?;
    let Keys::Vector(keys) = &channel.keys else {
        return Err(Refusal::NonNumeric.into());
    };
    let w = match fog_profile_vector_place(keys, before, after, frame)? {
        Placement::Key(index) => keys[index].time,
        Placement::Segment {
            a,
            b,
            frame,
            cycle_endpoint,
            ..
        } => {
            use fog_profile::{add, div, mul, sub};
            let ka = &keys[a];
            let kb = &keys[b];
            // Cycle substitutes the first complete quad at the far end,
            // while the segment duration still uses the last key's time.
            let far = if cycle_endpoint { &keys[0] } else { kb };
            let span = sub(kb.time, ka.time);
            let s = if span == 0.0 {
                sub(frame, ka.time)
            } else {
                div(sub(frame, ka.time), span)
            };
            let two_s = mul(2.0, s);
            let one_minus = sub(1.0, s);
            let s_squared = mul(s, s);
            let minus_one = sub(s, 1.0);
            let basis = [
                mul(mul(minus_one, minus_one), add(1.0, two_s)),
                mul(s_squared, sub(3.0, two_s)),
                mul(mul(one_minus, one_minus), s),
                mul(minus_one, s_squared),
            ];
            let ma = ka.tangent_out.ok_or(Refusal::NonNumeric)?[3];
            let mb = far.tangent_in.ok_or(Refusal::NonNumeric)?[3];
            let endpoints = add(mul(basis[0], ka.time), mul(basis[1], far.time));
            add(add(endpoints, mul(basis[2], ma)), mul(basis[3], mb))
        }
    };
    Ok([rgb[0], rgb[1], rgb[2], w])
}

#[cfg(test)]
#[path = "../tests/unit/animation/fog_profile_tests.rs"]
mod fog_profile_tests;

fn sample_float_keys(
    keys: &[FloatKey],
    hermite: bool,
    ee_rgba_profile: bool,
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> f32 {
    let count = keys.len();
    let (a, b, frame, cycles, extend, cycle_endpoint) = match placement {
        Placement::Key(index) => return keys.get(index).map_or(0.0, |k| k.value),
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            extend,
            cycle_endpoint,
        } => (a, b, frame, cycles, extend, cycle_endpoint),
    };
    let (Some(ka), Some(kb)) = (keys.get(a), keys.get(b)) else {
        return 0.0;
    };
    let mut value = if extend == Some(Boundary::Before) && hermite {
        let (base, tangent, segment, delta) = {
            let next = keys.get(1).map_or(ka.time, |k| k.time);
            (
                ka.value,
                ka.tangent_out.unwrap_or(0.0),
                next - ka.time,
                frame - ka.time,
            )
        };
        let scale = if segment == 0.0 { 0.0 } else { delta / segment };
        base + tangent * scale
    } else if extend == Some(Boundary::After) && hermite {
        let (base, tangent, segment, delta) = {
            (
                kb.value,
                kb.tangent_in.unwrap_or(0.0),
                kb.time - ka.time,
                frame - kb.time,
            )
        };
        let scale = if segment == 0.0 { 0.0 } else { delta / segment };
        base + tangent * scale
    } else {
        let far = if cycle_endpoint { &keys[0] } else { kb };
        if hermite {
            let profiled = if ee_rgba_profile {
                rgba_scalar_profile::hermite(ka, far, kb.time, frame)
            } else {
                None
            };
            profiled.unwrap_or_else(|| {
                let s = hermite_parameter(ka.time, kb.time, frame);
                let h = hermite_basis(s);
                (((h[0] * ka.value) + (h[1] * far.value)) + (h[2] * ka.tangent_out.unwrap_or(0.0)))
                    + (h[3] * far.tangent_in.unwrap_or(0.0))
            })
        } else {
            let s = linear_ratio(ka.time, kb.time, frame);
            ka.value + s * (far.value - ka.value)
        }
    };
    if offset_applies(before, after, cycles) && count >= 2 {
        value += (keys[count - 1].value - keys[0].value) * cycles as f32;
    }
    value
}

mod rgba_scalar_profile {
    use lycoris_formats::fas::FloatKey;

    fn ordinary(value: f32) -> bool {
        value == 0.0 || value.is_normal()
    }

    fn toward_zero(value: f32) -> f32 {
        let bits = value.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        if magnitude == 0 {
            value
        } else {
            f32::from_bits((bits & 0x8000_0000) | (magnitude - 1))
        }
    }

    fn chop(exact: f64) -> Option<f32> {
        if !exact.is_finite() {
            return None;
        }
        let nearest = exact as f32;
        if !nearest.is_finite() {
            return None;
        }
        let rounded = if f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        };
        ordinary(rounded).then_some(rounded)
    }

    fn mul(a: f32, b: f32) -> Option<f32> {
        ordinary(a)
            .then_some(())
            .filter(|_| ordinary(b))
            .and_then(|()| chop(f64::from(a) * f64::from(b)))
    }

    /// PCSX2's `FPU_ADD_SUB`: retain one guard bit by clearing the low bits of
    /// the smaller operand according to the exponent difference, then add in
    /// the configured chop mode. The same model as `fog_profile::add` and
    /// `lycoris_engine::camera_runtime::r5900::add`, with this profile's
    /// refusal of non-ordinary operands.
    fn add(a: f32, b: f32) -> Option<f32> {
        if !ordinary(a) || !ordinary(b) {
            return None;
        }
        let (mut a_bits, mut b_bits) = (a.to_bits(), b.to_bits());
        let a_exponent = ((a_bits >> 23) & 0xff) as i16;
        let b_exponent = ((b_bits >> 23) & 0xff) as i16;
        let difference = a_exponent - b_exponent;
        match difference {
            25.. => b_bits &= 0x8000_0000,
            1..=24 => b_bits &= u32::MAX << u32::from((difference - 1) as u16),
            -24..=-1 => {
                a_bits &= u32::MAX << u32::from((-difference - 1) as u16);
            }
            ..=-25 => a_bits &= 0x8000_0000,
            0 => {}
        }
        chop(f64::from(f32::from_bits(a_bits)) + f64::from(f32::from_bits(b_bits)))
    }

    fn sub(a: f32, b: f32) -> Option<f32> {
        add(a, f32::from_bits(b.to_bits() ^ 0x8000_0000))
    }

    /// `div.s` uses the supplied profile's independent round-to-nearest mode.
    fn div(a: f32, b: f32) -> Option<f32> {
        if !ordinary(a) || !ordinary(b) || b == 0.0 {
            return None;
        }
        let value = a / b;
        ordinary(value).then_some(value)
    }

    pub(super) fn hermite(
        near: &FloatKey,
        far: &FloatKey,
        far_time: f32,
        frame: f32,
    ) -> Option<f32> {
        let delta = sub(frame, near.time)?;
        let span = sub(far_time, near.time)?;
        let s = if span == 0.0 {
            delta
        } else {
            div(delta, span)?
        };

        let two_s = mul(2.0, s)?;
        let one_plus_two_s = add(1.0, two_s)?;
        let three_minus_two_s = sub(3.0, two_s)?;
        let one_minus_s = sub(1.0, s)?;
        let one_minus_squared = mul(one_minus_s, one_minus_s)?;
        let h10 = mul(one_minus_squared, s)?;
        let s_minus_one = sub(s, 1.0)?;
        let s_squared = mul(s, s)?;
        let s_minus_one_squared = mul(s_minus_one, s_minus_one)?;
        let h01 = mul(s_squared, three_minus_two_s)?;
        let h00 = mul(s_minus_one_squared, one_plus_two_s)?;
        let h11 = mul(s_minus_one, s_squared)?;

        // `mula`, `mul`, `madd`, `adda`, `madd`: every product is rounded
        // before the EE add. Tangents are stored on the near/far keys.
        let mut accumulator = mul(h00, near.value)?;
        let far_term = mul(h01, far.value)?;
        let with_endpoints = add(far_term, accumulator)?;
        let near_tangent = mul(h10, near.tangent_out.unwrap_or(0.0))?;
        accumulator = add(near_tangent, with_endpoints)?;
        let far_tangent = mul(h11, far.tangent_in.unwrap_or(0.0))?;
        add(far_tangent, accumulator)
    }
}

pub fn rotation_blend(s: f32, ease_out_a: f32, ease_in_b: f32) -> f32 {
    let one_minus = 1.0 - s;
    (((s * s) * (3.0 - 2.0 * s)) + (((one_minus * one_minus) * s) * ease_out_a))
        + ((((s - 1.0) * s) * s) * ease_in_b)
}

fn sample_quaternion_keys(
    keys: &[QuaternionKey],
    hermite: bool,
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> Result<[f32; 4], Refusal> {
    let count = keys.len();
    let (a, b, frame, cycles, extend, cycle_endpoint) = match placement {
        Placement::Key(index) => return Ok(keys.get(index).map_or([0.0; 4], |k| k.value)),
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            extend,
            cycle_endpoint,
        } => (a, b, frame, cycles, extend, cycle_endpoint),
    };
    let (Some(ka), Some(kb)) = (keys.get(a), keys.get(b)) else {
        return Ok([0.0; 4]);
    };
    if let Some(boundary) = extend {
        return Ok(if boundary == Boundary::Before {
            let Some(next) = keys.get(1) else {
                return Ok(ka.value);
            };
            let segment = next.time - ka.time;
            let slope = if segment == 0.0 {
                0.0
            } else {
                ka.tangent_out / segment
            };
            fast_slerp(next.value, ka.value, 1.0 + slope * (ka.time - frame))
        } else {
            let segment = kb.time - ka.time;
            let slope = if segment == 0.0 {
                0.0
            } else {
                kb.tangent_in / segment
            };
            fast_slerp(ka.value, kb.value, 1.0 + slope * (frame - kb.time))
        });
    }

    let far = if cycle_endpoint { &keys[0] } else { kb };
    let far_time = if hermite { far.time } else { kb.time };
    let s = linear_ratio(ka.time, far_time, frame);
    let parameter = if hermite {
        rotation_blend(s, ka.tangent_out, far.tangent_in)
    } else {
        s
    };
    let value = fast_slerp(ka.value, far.value, parameter);
    if offset_applies(before, after, cycles) && count >= 2 {
        return Ok(quaternion_offset(
            value,
            keys[0].value,
            keys[count - 1].value,
            cycles,
            hermite,
        ));
    }
    Ok(value)
}

fn sample_squad_keys(
    keys: &[SquadKey],
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> [f32; 4] {
    let count = keys.len();
    let (a, b, frame, cycles, cycle_endpoint) = match placement {
        Placement::Key(index) => return keys.get(index).map_or([0.0; 4], |k| k.value),
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            cycle_endpoint,
            ..
        } => (a, b, frame, cycles, cycle_endpoint),
    };
    let (Some(ka), Some(kb)) = (keys.get(a), keys.get(b)) else {
        return [0.0; 4];
    };
    let far = if cycle_endpoint { &keys[0] } else { kb };
    let s = linear_ratio(ka.time, far.time, frame);
    let inner = squad_slerp(ka.value, far.value, s);
    let tangent = squad_slerp(ka.auxiliary, far.auxiliary, s);
    let mut value = squad_slerp(inner, tangent, squad_inner_parameter(s));
    if offset_applies(before, after, cycles) && count >= 2 {
        let scale = cycles as f32;
        for (lane, component) in value.iter_mut().enumerate() {
            *component += (keys[count - 1].value[lane] - keys[0].value[lane]) * scale;
        }
    }
    value
}

/// Read only values the original interpolation consumes. Key conversion and
/// floating-point operand order are unchanged; unused keys have no side effects.
fn sample_compressed_endpoints(
    keys: &Keys<'_>,
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> [f32; 4] {
    let value_at = |index: usize| match keys {
        Keys::CompRot(keys) => keys.get(index).copied().map(|key| key.quaternion()),
        Keys::LowCompRot(keys) => keys.get(index).copied().map(|key| key.quaternion()),
        _ => None,
    };
    let count = keys.len();
    let (a, b, frame, cycles, cycle_endpoint) = match placement {
        Placement::Key(index) => return value_at(index).unwrap_or([0.0; 4]),
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            cycle_endpoint,
            ..
        } => (a, b, frame, cycles, cycle_endpoint),
    };
    if a >= count || b >= count {
        return [0.0; 4];
    }
    let ta = key_time(keys, a);
    let tb = key_time(keys, b);
    let far = if cycle_endpoint { 0 } else { b };
    let far_time = if cycle_endpoint {
        key_time(keys, 0)
    } else {
        tb
    };
    let s = linear_ratio(ta, far_time, frame);
    let (Some(qa), Some(qb)) = (value_at(a), value_at(far)) else {
        return [0.0; 4];
    };
    let mut value = fast_slerp(qa, qb, s);
    if offset_applies(before, after, cycles) && count >= 2 {
        let (Some(last), Some(first)) = (value_at(count - 1), value_at(0)) else {
            return [0.0; 4];
        };
        let scale = cycles as f32;
        for (lane, component) in value.iter_mut().enumerate() {
            *component += (last[lane] - first[lane]) * scale;
        }
    }
    value
}

/// Reusable sampling storage retained for API compatibility. Preparation sizes
/// it from the widest compressed channel; endpoint sampling no longer fills it.
#[derive(Debug, Default)]
pub struct Scratch {
    times: Vec<f32>,
    values: Vec<[f32; 4]>,
}
impl Scratch {
    /// Allocation ownership for bounded provider caches.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.times.capacity() * std::mem::size_of::<f32>()
            + self.values.capacity() * std::mem::size_of::<[f32; 4]>()
    }
    pub fn new() -> Self {
        Self::default()
    }
    /// Reserve for the widest compressed channel of `animation`, once.
    pub fn prepare(&mut self, animation: &Animation<'_>) -> io::Result<()> {
        let widest = animation
            .tracks
            .iter()
            .flat_map(|track| track.channels.iter())
            .filter(|channel| matches!(channel.keys, Keys::CompRot(_) | Keys::LowCompRot(_)))
            .map(|channel| channel.keys.len())
            .max()
            .unwrap_or(0);
        self.times.clear();
        self.values.clear();
        self.times
            .try_reserve(widest.saturating_sub(self.times.capacity()))
            .map_err(io::Error::other)?;
        self.values
            .try_reserve(widest.saturating_sub(self.values.capacity()))
            .map_err(io::Error::other)?;
        Ok(())
    }
}

/// Sample one channel at `frame`; compressed rotations convert only the
/// interpolation's selected endpoints. The scratch argument remains compatible
/// with callers that prepare reusable package sampling storage.
pub fn sample_channel<'a>(
    channel: &'a Channel<'_>,
    frame: f32,
    scratch: &mut Scratch,
) -> io::Result<Sample<'a>> {
    try_sample_channel(channel, frame, scratch).map_err(io::Error::from)
}

/// The typed form, so a pose can record a refusal without allocating an error.
pub fn try_sample_channel<'a>(
    channel: &'a Channel<'_>,
    frame: f32,
    _scratch: &mut Scratch,
) -> Result<Sample<'a>, SampleError> {
    if matches!(channel.keys, Keys::Undecoded) {
        // `L`, `A`, type id 84, or a key count the reader refused: the engine
        // attaches no control points at all, so there is nothing to evaluate.
        return Err(Refusal::NonNumeric.into());
    }
    let before = WrapMode::from_nibble(channel.out_of_range_before().nibble());
    let after = WrapMode::from_nibble(channel.out_of_range_after().nibble());
    let placement = place(&channel.keys, before, after, frame)?;
    Ok(match &channel.keys {
        Keys::Vector(keys) => Sample::Vector(sample_vector_keys(
            keys,
            channel.class == Some(ControllerClass::VectorHermite),
            before,
            after,
            placement,
        )),
        Keys::Float(keys) => Sample::Scalar(sample_float_keys(
            keys,
            channel.class == Some(ControllerClass::FloatHermite),
            channel.class == Some(ControllerClass::FloatHermite)
                && matches!(channel.type_id, 71..=75),
            before,
            after,
            placement,
        )),
        Keys::Quaternion(keys) => Sample::Quaternion(sample_quaternion_keys(
            keys,
            channel.class == Some(ControllerClass::QuaternionHermite),
            before,
            after,
            placement,
        )?),
        Keys::Squad(keys) => Sample::Quaternion(sample_squad_keys(keys, before, after, placement)),
        Keys::CompRot(_) | Keys::LowCompRot(_) => Sample::Quaternion(sample_compressed_endpoints(
            &channel.keys,
            before,
            after,
            placement,
        )),
        Keys::Named(keys) => {
            let index = match placement {
                Placement::Key(index) => index,
                Placement::Segment { a, .. } => a,
            };
            match keys.get(index) {
                Some(key) => Sample::Name(&key.name),
                None => return Err(Refusal::NoKeys.into()),
            }
        }
        Keys::LookAt(block) => Sample::LookAt(block),
        Keys::Undecoded => return Err(Refusal::NonNumeric.into()),
    })
}

// ---------------------------------------------------------------------------
// Pose
// ---------------------------------------------------------------------------

/// One channel that could not be sampled, kept so a refusal is visible instead
/// of silently absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub reason: Refusal,
}

/// A float channel whose handler is not transcribed: the value with its type id,
/// never a claimed destination.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScalarValue {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub value: f32,
}

/// The wide half of a sample that does not fit one float.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RawSample {
    Vector([f32; 3]),
    Quaternion([f32; 4]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawValue {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub value: RawSample,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedValue {
    pub track: usize,
    pub channel: usize,
    pub name: [u8; 16],
}

/// Numeric output of a collision-target entry, retained outside TrackPose
/// because F0..F3 point at RTA volume bytes rather than an FSS node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollisionSample {
    Scalar(f32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionValue {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub value: CollisionSample,
}

/// Reusable per-frame pose storage, owned by the caller and written in place.
///
/// Positions, rotations and scales are one contiguous slot per track. Per-axis
/// positions are kept **separately**, because types 10/11 patch one lane of the
/// node's current position and leave the rest authored — folding them into
/// `position` would discard those partial updates.
#[derive(Debug, Default)]
pub struct Pose {
    tracks: usize,
    positions: Vec<Option<[f32; 3]>>,
    rotations: Vec<Option<[f32; 4]>>,
    scales: Vec<Option<[f32; 3]>>,
    position_axis: Vec<[Option<f32>; 3]>,
    rotation_axis: Vec<[Option<f32>; 3]>,
    scalars: Vec<ScalarValue>,
    raw_values: Vec<RawValue>,
    named_values: Vec<NamedValue>,
    collision_values: Vec<CollisionValue>,
    refusals: Vec<Refused>,
    ambient_colour: Option<[f32; 3]>,
    ambient_lanes: [Option<f32>; 3],
}
impl Pose {
    /// Allocation ownership for bounded provider caches; vector capacities,
    /// not the number of currently sampled channels, determine retention.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.positions.capacity() * std::mem::size_of::<Option<[f32; 3]>>()
            + self.rotations.capacity() * std::mem::size_of::<Option<[f32; 4]>>()
            + self.scales.capacity() * std::mem::size_of::<Option<[f32; 3]>>()
            + self.position_axis.capacity() * std::mem::size_of::<[Option<f32>; 3]>()
            + self.rotation_axis.capacity() * std::mem::size_of::<[Option<f32>; 3]>()
            + self.scalars.capacity() * std::mem::size_of::<ScalarValue>()
            + self.raw_values.capacity() * std::mem::size_of::<RawValue>()
            + self.named_values.capacity() * std::mem::size_of::<NamedValue>()
            + self.collision_values.capacity() * std::mem::size_of::<CollisionValue>()
            + self.refusals.capacity() * std::mem::size_of::<Refused>()
    }
    /// Size the buffers once for a package. `sample_into` never grows them.
    pub fn prepare(animation: &Animation<'_>) -> io::Result<Self> {
        let tracks = animation.tracks.len();
        let channels = animation.channel_count();
        let mut pose = Self {
            tracks,
            ..Self::default()
        };
        fn fill<T: Clone>(target: &mut Vec<T>, value: T, count: usize) -> io::Result<()> {
            target.try_reserve_exact(count).map_err(io::Error::other)?;
            target.resize(count, value);
            Ok(())
        }
        fill(&mut pose.positions, None, tracks)?;
        fill(&mut pose.rotations, None, tracks)?;
        fill(&mut pose.scales, None, tracks)?;
        fill(&mut pose.position_axis, [None; 3], tracks)?;
        fill(&mut pose.rotation_axis, [None; 3], tracks)?;
        pose.scalars
            .try_reserve_exact(channels)
            .map_err(io::Error::other)?;
        pose.raw_values
            .try_reserve_exact(channels)
            .map_err(io::Error::other)?;
        pose.named_values
            .try_reserve_exact(channels)
            .map_err(io::Error::other)?;
        pose.collision_values
            .try_reserve_exact(channels)
            .map_err(io::Error::other)?;
        pose.refusals
            .try_reserve_exact(channels)
            .map_err(io::Error::other)?;
        Ok(pose)
    }
    pub fn clear(&mut self) {
        self.positions.fill(None);
        self.rotations.fill(None);
        self.scales.fill(None);
        self.position_axis.fill([None; 3]);
        self.rotation_axis.fill([None; 3]);
        self.scalars.clear();
        self.raw_values.clear();
        self.named_values.clear();
        self.collision_values.clear();
        self.refusals.clear();
        self.ambient_colour = None;
        self.ambient_lanes = [None; 3];
    }
    pub fn tracks(&self) -> usize {
        self.tracks
    }
    pub fn position(&self, track: usize) -> Option<[f32; 3]> {
        self.positions.get(track).copied().flatten()
    }
    pub fn rotation(&self, track: usize) -> Option<[f32; 4]> {
        self.rotations.get(track).copied().flatten()
    }
    pub fn scale(&self, track: usize) -> Option<[f32; 3]> {
        self.scales.get(track).copied().flatten()
    }
    /// Per-axis position overrides, deliberately partial and deliberately not
    /// merged into [`Pose::position`].
    pub fn position_axis(&self, track: usize) -> [Option<f32>; 3] {
        self.position_axis.get(track).copied().unwrap_or([None; 3])
    }
    pub fn rotation_axis(&self, track: usize) -> [Option<f32>; 3] {
        self.rotation_axis.get(track).copied().unwrap_or([None; 3])
    }
    pub fn scalars(&self) -> &[ScalarValue] {
        &self.scalars
    }
    /// Wide samples whose handler is not transcribed, in control-list order.
    pub fn raw_values(&self) -> &[RawValue] {
        &self.raw_values
    }
    pub fn named_values(&self) -> &[NamedValue] {
        &self.named_values
    }
    pub fn collision_values(&self) -> &[CollisionValue] {
        &self.collision_values
    }
    pub fn refusals(&self) -> &[Refused] {
        &self.refusals
    }
    pub fn ambient_colour(&self) -> Option<[f32; 3]> {
        self.ambient_colour
    }
    pub fn ambient_lanes(&self) -> [Option<f32>; 3] {
        self.ambient_lanes
    }
    /// Record one refusal, so a channel that produced no value stays visible.
    ///
    /// Capacity is the package's channel count and each channel contributes at
    /// most one row, so this never reallocates after [`Pose::prepare`].
    pub fn push_refusal(&mut self, refused: Refused) {
        self.refusals.push(refused);
    }

    pub fn replace_with_complement(
        &mut self,
        track: usize,
        channel_index: usize,
        channel: &Channel<'_>,
        sample: Sample<'_>,
    ) -> bool {
        match sample {
            Sample::Scalar(value) => {
                if let Some(row) = self
                    .scalars
                    .iter_mut()
                    .find(|row| row.track == track && row.channel == channel_index)
                {
                    row.value = value;
                    return true;
                }
            }
            Sample::Vector(value)
                if matches!(
                    pose_kind(channel),
                    PoseKind::Raw | PoseKind::RgbaColour | PoseKind::Scale
                ) =>
            {
                if let Some(row) = self
                    .raw_values
                    .iter_mut()
                    .find(|row| row.track == track && row.channel == channel_index)
                {
                    row.value = RawSample::Vector(value);
                    if matches!(pose_kind(channel), PoseKind::Scale) {
                        self.scales[track] = Some(value);
                    }
                    return true;
                }
            }
            _ => {}
        }
        self.write_sample(track, channel_index, channel, sample)
    }

    /// Route one sampled value into the store its handler names.
    ///
    /// The single place the handler table's grouping is applied, shared by
    /// [`sample_into`] and by the complement path so a blended channel lands in
    /// exactly the slot the ordinary sample would have. Returns whether the
    /// value was stored: a mapped kind whose class disagrees with its store is
    /// dropped, as it always has been.
    pub fn write_sample(
        &mut self,
        track: usize,
        channel_index: usize,
        channel: &Channel<'_>,
        sample: Sample<'_>,
    ) -> bool {
        let index = track;
        if index >= self.tracks {
            return false;
        }
        if channel.parameter_kind != 2 && (0xf0..=0xf3).contains(&channel.slot) {
            let value = match sample {
                Sample::Scalar(value) => CollisionSample::Scalar(value),
                Sample::Vector(value) => CollisionSample::Vector(value),
                Sample::Quaternion(value) => CollisionSample::Quaternion(value),
                Sample::Name(_) | Sample::LookAt(_) => return false,
            };
            self.collision_values.push(CollisionValue {
                track,
                channel: channel_index,
                type_id: channel.type_id,
                value,
            });
            return true;
        }
        match (pose_kind(channel), sample) {
            (PoseKind::Raw, Sample::Name(name)) if channel.type_id == 26 => {
                let Ok(name) = <[u8; 16]>::try_from(name) else {
                    return false;
                };
                self.named_values.push(NamedValue {
                    track,
                    channel: channel_index,
                    name,
                });
                true
            }
            (PoseKind::Position, Sample::Vector(v)) => {
                self.positions[index] = Some(v);
                true
            }
            (PoseKind::Scale, Sample::Vector(v)) => {
                self.scales[index] = Some(v);

                self.raw_values.push(RawValue {
                    track: index,
                    channel: channel_index,
                    type_id: channel.type_id,
                    value: RawSample::Vector(v),
                });
                true
            }
            (PoseKind::Rotation, Sample::Quaternion(q)) => {
                self.rotations[index] = Some(q);
                true
            }
            (PoseKind::PositionAxis(lane), Sample::Scalar(value)) if lane < 3 => {
                self.position_axis[index][usize::from(lane)] = Some(value);
                true
            }
            (PoseKind::RotationAxis(lane), Sample::Scalar(value)) if lane < 3 => {
                self.rotation_axis[index][usize::from(lane)] = Some(value);
                true
            }
            (PoseKind::AmbientColour, Sample::Vector(v)) => {
                self.ambient_colour = Some(clamp_ambient(v));
                true
            }
            (PoseKind::AmbientLane(lane), Sample::Scalar(value)) if lane < 3 => {
                self.ambient_lanes[usize::from(lane)] = Some(value.max(0.0));
                true
            }
            (_, Sample::Scalar(value)) => {
                // Capacity is the package's channel count and every channel
                // contributes at most one row, so this never reallocates.
                self.scalars.push(ScalarValue {
                    track: index,
                    channel: channel_index,
                    type_id: channel.type_id,
                    value,
                });
                true
            }
            // Same rule for the wide classes, and for the same reason: the value
            // is real, its destination is not claimed here. [`PoseKind::Raw`] —
            // an unmapped handler — reaches this, and so does
            // [`PoseKind::RgbaColour`], which is a *named* destination that is
            // still a vector: it travels in [`Pose::raw_values`] with its own
            // type id exactly as every named-but-scalar destination travels in
            // [`Pose::scalars`], and naming it is what lets
            // `lycoris_session_assets::copy_pose` route it into
            // `lycoris_engine::animation_driver::TrackPose::rgba`.
            (PoseKind::Raw | PoseKind::RgbaColour, Sample::Vector(value)) => {
                self.raw_values.push(RawValue {
                    track: index,
                    channel: channel_index,
                    type_id: channel.type_id,
                    value: RawSample::Vector(value),
                });
                true
            }
            (PoseKind::Raw, Sample::Quaternion(value)) => {
                self.raw_values.push(RawValue {
                    track: index,
                    channel: channel_index,
                    type_id: channel.type_id,
                    value: RawSample::Quaternion(value),
                });
                true
            }
            _ => false,
        }
    }
}

pub fn sample_into(
    animation: &Animation<'_>,
    frame: f32,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
) -> io::Result<()> {
    sample_into_with(animation, include_script_only, pose, scratch, |_, _| {
        Some(frame)
    })
}

pub fn sample_into_with<F>(
    animation: &Animation<'_>,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    mut frame_for_track: F,
) -> io::Result<()>
where
    F: FnMut(usize, &lycoris_formats::fas::Track<'_>) -> Option<f32>,
{
    let mut selected_track = None;
    let mut selected_frame = None;
    sample_into_with_entry_frames(animation, include_script_only, pose, scratch, |track, _| {
        if selected_track != Some(track) {
            selected_track = Some(track);
            selected_frame = frame_for_track(track, &animation.tracks[track]);
        }
        selected_frame
    })
}

pub fn sample_into_with_entry_frames(
    animation: &Animation<'_>,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    mut frame_for_entry: impl FnMut(usize, usize) -> Option<f32>,
) -> io::Result<()> {
    if pose.tracks != animation.tracks.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pose was prepared for a different package",
        ));
    }
    pose.clear();
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if track.script_only() && !include_script_only {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            let Some(frame) = frame_for_entry(track_index, channel_index) else {
                continue;
            };

            if channel.type_id == 36 {
                pose.write_sample(track_index, channel_index, channel, Sample::Scalar(frame));
                continue;
            }
            let sample = match try_sample_channel(channel, frame, scratch) {
                Ok(sample) => sample,
                Err(SampleError::Storage) => return Err(SampleError::Storage.into()),
                Err(SampleError::Refused(reason)) => {
                    pose.push_refusal(Refused {
                        track: track_index,
                        channel: channel_index,
                        type_id: channel.type_id,
                        reason,
                    });
                    continue;
                }
            };
            pose.write_sample(track_index, channel_index, channel, sample);
        }
    }
    Ok(())
}

fn clamp_ambient(value: [f32; 3]) -> [f32; 3] {
    [value[0].max(0.0), value[1].max(0.0), value[2].max(0.0)]
}

// ---------------------------------------------------------------------------
// The lighting stage's entry point
// ---------------------------------------------------------------------------

/// What a map's slot-4 ambient channels say at one frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AmbientSample {
    /// Type 0x4F: all three lanes of `gpLightManager+0x310`, clamped at zero.
    pub colour: Option<[f32; 3]>,
    /// Types 0x50/0x51: one lane each, clamped at zero. A lane the package does
    /// not drive stays `None` — the engine patches the manager's current value,
    /// which a stateless sample cannot invent.
    pub lanes: [Option<f32>; 3],
    /// The index of the track carrying the type-0x4F channel, if any.
    pub colour_track: Option<usize>,
}
impl AmbientSample {
    /// True when nothing in the package drives the ambient at all.
    pub fn is_empty(&self) -> bool {
        self.colour.is_none() && self.lanes.iter().all(Option::is_none)
    }
}

pub fn sample_ambient(
    animation: &Animation<'_>,
    frame: f32,
    scratch: &mut Scratch,
) -> io::Result<AmbientSample> {
    let mut out = AmbientSample::default();
    for (index, track) in animation.tracks.iter().enumerate() {
        for channel in &track.channels {
            match pose_kind(channel) {
                PoseKind::AmbientColour => {
                    if let Sample::Vector(value) = sample_channel(channel, frame, scratch)? {
                        out.colour = Some(clamp_ambient(value));
                        out.colour_track = Some(index);
                    }
                }
                PoseKind::AmbientLane(lane) if lane < 3 => {
                    if let Sample::Scalar(value) = sample_channel(channel, frame, scratch)? {
                        out.lanes[usize::from(lane)] = Some(value.max(0.0));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// True when the package carries any slot-4 ambient channel.
pub fn has_ambient_channel(animation: &Animation<'_>) -> bool {
    animation.tracks.iter().any(|track| {
        track.channels.iter().any(|channel| {
            matches!(
                pose_kind(channel),
                PoseKind::AmbientColour | PoseKind::AmbientLane(_)
            )
        })
    })
}

// ---------------------------------------------------------------------------
// Play length
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayLength {
    pub duration: f32,
    pub last_key_frame: f32,
    pub tracks: usize,
    pub channels: usize,
}
pub fn play_length(animation: &Animation<'_>) -> PlayLength {
    PlayLength {
        duration: animation.duration,
        last_key_frame: animation.last_key_frame(),
        tracks: animation.tracks.len(),
        channels: animation.channel_count(),
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation/rgba_scalar_profile_tests.rs"]
mod rgba_scalar_profile_tests;

#[cfg(test)]
#[path = "../tests/unit/animation/compressed_endpoint_tests.rs"]
mod compressed_endpoint_tests;

#[cfg(test)]
#[path = "../tests/unit/animation/rotation_cycle_tests.rs"]
mod rotation_cycle_tests;
