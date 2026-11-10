//! CParticleEmitter::Run's camera fields, before follow-engine copying and Emit.
//!
//! USA 1FED20..1FEE84 changes local fields; it does not replace the composed
//! world matrix with a camera billboard. Parent and pivot composition follow
//! the same MakeMatrix path as every other object.

use crate::camera_runtime::r5900::{add, div, div_truncated, mul, sub};
use crate::dynamics::Matrix;
use lycoris_formats::ssf::TransformChannels;
use std::io;

pub const POSITION_XZ: u16 = 0x004;
pub const PITCH: u16 = 0x080;
pub const YAW: u16 = 0x100;
pub const ROLL: u16 = 0x200;
pub const CAMERA_FIELDS: u16 = POSITION_XZ | PITCH | YAW | ROLL;
pub const PI: f32 = f32::from_bits(0x4049_0fdb);
const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
const PIO2_HI: f32 = f32::from_bits(0x3fc9_0fda);
const PIO2_LO: f32 = f32::from_bits(0x33a2_2168);

/// CCamera+570 is refreshed by MakeMatrix from its actual world basis.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraFrame {
    pub position: [f32; 3],
    pub euler: [f32; 3],
}

impl CameraFrame {
    #[must_use]
    pub fn from_world(world: &Matrix) -> Self {
        let mut basis = *world;
        for column in 0..3 {
            let square = add(
                add(
                    mul(basis[0][column], basis[0][column]),
                    mul(basis[1][column], basis[1][column]),
                ),
                mul(basis[2][column], basis[2][column]),
            );
            let reciprocal = normalization_reciprocal(square);
            for row in basis.iter_mut().take(3) {
                row[column] = mul(row[column], reciprocal);
            }
        }
        Self {
            position: [world[0][3], world[1][3], world[2][3]],
            euler: matrix_to_euler(&basis),
        }
    }
}

/// A qualified null current camera skips both native branches. No RNG or
/// elapsed-time input is involved; the writer runs even when emission is off.
pub fn apply(
    local: &mut TransformChannels,
    flags: u16,
    camera: Option<CameraFrame>,
) -> io::Result<()> {
    let Some(camera) = camera.filter(|_| flags & CAMERA_FIELDS != 0) else {
        return Ok(());
    };
    if !camera
        .position
        .iter()
        .chain(&camera.euler)
        .all(|value| value.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "particle camera frame is not finite",
        ));
    }
    if flags & POSITION_XZ != 0 {
        // 1FED84..98 loads world X/Z but emitter+24, its LOCAL Y.
        local.position[0] = camera.position[0];
        local.position[2] = camera.position[2];
    }
    if flags & (PITCH | YAW | ROLL) != 0 {
        local.rotation = camera_rotation(local.rotation, camera.euler, flags)?;
    }
    Ok(())
}

pub fn camera_rotation(current: [f32; 4], camera: [f32; 3], flags: u16) -> io::Result<[f32; 4]> {
    let mut euler = quaternion_to_euler(current);
    if flags & PITCH != 0 {
        euler[0] = -camera[0];
    }
    if flags & YAW != 0 {
        euler[1] = camera[1];
    }
    if flags & ROLL != 0 {
        euler[2] = -camera[2];
    }
    // 1FEE58..70 adds PI whenever any axis was selected, including when
    // the yaw is retained from the previous local quaternion.
    euler[1] = add(euler[1], PI);
    euler_quaternion(euler)
}

#[must_use]
pub fn quaternion_to_euler(q: [f32; 4]) -> [f32; 3] {
    // 1EA3A8 passes the original quaternion to MakeMatrixUnit, although the
    // preceding Normalize acts on a temporary copy.
    // Micro0xE4 is the unit Hamilton matrix; 0xE5 adds translation to it.
    let square = q.map(|value| mul(value, value));
    let twice_square = square.map(|value| add(value, value));
    let twice = q.map(|value| add(value, value));
    let x = q.map(|value| mul(value, twice[0]));
    let y = q.map(|value| mul(value, twice[1]));
    let z = q.map(|value| mul(value, twice[2]));
    let w = q.map(|value| mul(value, twice[3]));
    let matrix = [
        [
            sub(sub(1.0, twice_square[1]), twice_square[2]),
            add(x[1], w[2]),
            sub(x[2], w[1]),
            0.0,
        ],
        [
            sub(y[0], w[2]),
            sub(sub(1.0, twice_square[0]), twice_square[2]),
            add(y[2], x[3]),
            0.0,
        ],
        [
            add(z[0], w[1]),
            sub(z[1], x[3]),
            sub(sub(1.0, twice_square[0]), twice_square[1]),
            0.0,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ];
    matrix_to_euler(&matrix)
}

#[must_use]
pub fn matrix_to_euler(matrix: &Matrix) -> [f32; 3] {
    let pitch = -sdk_asin(matrix[1][2]);
    let cosine = precious_sine(sub(HALF_PI, pitch));
    if cosine == 0.0 {
        return [pitch, 0.0, 0.0];
    }
    let mut roll = fast_acos(div(matrix[1][1], cosine));
    if mul(-cosine, matrix[1][0]) < 0.0 {
        roll = -roll;
    }
    let mut yaw = fast_acos(div(matrix[2][2], cosine));
    if !matches!(
        mul(cosine, matrix[2][0]).partial_cmp(&0.0),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    ) {
        yaw = -yaw;
    }
    [pitch, yaw, roll]
}

/// CQuaternion::Euler1EA830: normalized axis quaternions Z * (X * Y).
pub fn euler_quaternion(euler: [f32; 3]) -> io::Result<[f32; 4]> {
    if !euler.iter().all(|value| value.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "particle Euler posture is not finite",
        ));
    }
    let unit = |axis: [f32; 3], angle: f32| {
        let [cosine, sine] = crate::head_look::precious_sincos(mul(0.5, angle))?;
        Ok::<_, io::Error>(normalize([
            mul(axis[0], sine),
            mul(axis[1], sine),
            mul(axis[2], sine),
            cosine,
        ]))
    };
    let x = unit([-1.0, 0.0, 0.0], euler[0])?;
    let y = unit([0.0, -1.0, 0.0], euler[1])?;
    let z = unit([0.0, 0.0, 1.0], euler[2])?;
    Ok(normalize(quaternion_multiply(z, quaternion_multiply(x, y))))
}

pub(crate) fn quaternion_multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        sub(
            add(mul(a[1], b[2]), add(mul(a[3], b[0]), mul(b[3], a[0]))),
            mul(a[2], b[1]),
        ),
        sub(
            add(mul(a[2], b[0]), add(mul(a[3], b[1]), mul(b[3], a[1]))),
            mul(a[0], b[2]),
        ),
        sub(
            add(mul(a[0], b[1]), add(mul(a[3], b[2]), mul(b[3], a[2]))),
            mul(a[1], b[0]),
        ),
        sub(
            sub(sub(mul(a[3], b[3]), mul(a[0], b[0])), mul(a[1], b[1])),
            mul(a[2], b[2]),
        ),
    ]
}

pub(crate) fn normalize(q: [f32; 4]) -> [f32; 4] {
    let squares = q.map(|value| mul(value, value));
    let square = add(add(add(squares[0], squares[1]), squares[2]), squares[3]);
    let reciprocal = normalization_reciprocal(square);
    q.map(|value| mul(value, reciprocal))
}

fn normalization_reciprocal(square: f32) -> f32 {
    // Vu0NormalizeMatrix0x106 and Normalize0xCE use RSQRT/MULq.
    // An exponent-zero denominator, including a squared length that
    // underflowed, saturates Q finitely. Use the established portable EE
    // maximum rather than IEEE infinity, which would invent 0*inf NaNs.
    // Both steps are VU0 (not covered by the dumps' div.s/sqrt.s evidence)
    // and keep the truncating model.
    if square.to_bits() & 0x7f80_0000 == 0 {
        f32::MAX
    } else {
        div_truncated(1.0, vu_sqrt(square))
    }
}

/// VU0 VSQRT / the micro RSQRT's root as the port models them:
/// `crate::vu0::sqrt`, the root truncated toward zero.
fn vu_sqrt(value: f32) -> f32 {
    crate::vu0::sqrt(value)
}

fn precious_sine(input: f32) -> f32 {
    let integer = mul(input, f32::from_bits(0x3ea2_f983)) as i32;
    let reduced = sub(input, mul(integer as f32, PI));
    let square = mul(reduced, reduced);
    let mut polynomial = f32::from_bits(0x2f2e_c9d3);
    for bits in [
        0xb2d7_2f34,
        0x3638_ef1b,
        0xb950_0d01,
        0x3c08_8889,
        0xbe2a_aaab,
        0x3f80_0000,
    ] {
        polynomial = add(mul(polynomial, square), f32::from_bits(bits));
    }
    mul(
        polynomial,
        if integer & 1 == 0 { reduced } else { -reduced },
    )
}

fn rational(t: f32, sdk: bool) -> f32 {
    // SDK asin coefficients differ by one ulp from avFirstAcosTbl in five
    // places. USA11EDF0..EEBC and initializer373650..373850 qualify both.
    let numerator = if sdk {
        [
            0x3811_ef08,
            0x3a4f_7f04,
            0xbd24_1146,
            0x3e4e_0aa8,
            0xbea6_b08f,
            0x3e2a_aaaa,
        ]
    } else {
        [
            0x3811_ef08,
            0x3a4f_7f04,
            0xbd24_1146,
            0x3e4e_0aa8,
            0xbea6_b090,
            0x3e2a_aaab,
        ]
    };
    let denominator = if sdk {
        [0x3d9d_c62d, 0xbf30_3360, 0x4001_572c, 0xc019_d138]
    } else {
        [0x3d9d_c62e, 0xbf30_3361, 0x4001_572d, 0xc019_d139]
    };
    let mut p = f32::from_bits(numerator[0]);
    for bits in numerator.into_iter().skip(1) {
        p = add(mul(t, p), f32::from_bits(bits));
    }
    let mut q = f32::from_bits(denominator[0]);
    for bits in denominator.into_iter().skip(1) {
        q = add(mul(t, q), f32::from_bits(bits));
    }
    // asinf divides with div.s (11EEC4, 11EFE0/11F058), rounded to nearest;
    // fast_acosf with VU0 VDIV (1E9C60, 1E9CFC, 1E9DC4), kept truncating.
    if sdk {
        div(mul(t, p), add(mul(t, q), 1.0))
    } else {
        div_truncated(mul(t, p), add(mul(t, q), 1.0))
    }
}

/// fast_acosf1E9B60, including saturation and its truncated-sqrt correction.
/// Its roots (VSQRT 1E9CB4/1E9D38) and divides (VDIV) are VU0 macro ops and
/// keep the truncating model.
#[must_use]
pub fn fast_acos(value: f32) -> f32 {
    let magnitude = value.to_bits() & 0x7fff_ffff;
    if magnitude >= 0x3f80_0000 {
        return if value.to_bits() as i32 > 0 { 0.0 } else { PI };
    }
    if magnitude < 0x3f00_0000 {
        if magnitude < 0x2300_0001 {
            return HALF_PI;
        }
        let ratio = rational(mul(value, value), false);
        return sub(PIO2_HI, sub(value, sub(PIO2_LO, mul(value, ratio))));
    }
    if value < 0.0 {
        let t = mul(add(1.0, value), 0.5);
        let s = vu_sqrt(t);
        let w = add(s, sub(mul(rational(t, false), s), PIO2_LO));
        return sub(f32::from_bits(0x4049_0fda), add(w, w));
    }
    let t = mul(sub(1.0, value), 0.5);
    let s = vu_sqrt(t);
    let truncated = f32::from_bits(s.to_bits() & 0xffff_f000);
    let correction = div_truncated(sub(t, mul(truncated, truncated)), add(s, truncated));
    let w = add(mul(rational(t, false), s), correction);
    add(add(truncated, w), add(truncated, w))
}

/// Retail SDK __ieee754_asinf11ED18, called through wrapper121660.
pub(crate) fn sdk_asin(value: f32) -> f32 {
    let magnitude = value.to_bits() & 0x7fff_ffff;
    if magnitude == 0x3f80_0000 {
        return add(mul(value, PIO2_HI), mul(value, PIO2_LO));
    }
    if magnitude > 0x3f80_0000 {
        // 11ED78..11ED90: (x-x)/(x-x), `div.s` 0/0 = the +Fmax word 0x7FFFFFFF.
        let zero = crate::fall_control::ee::sub(value, value);
        return crate::fall_control::ee::div(zero, zero);
    }
    if magnitude < 0x3f00_0000 {
        if magnitude < 0x3200_0000 {
            return value;
        }
        return add(value, mul(value, rational(mul(value, value), true)));
    }
    let t = mul(sub(1.0, value.abs()), 0.5);
    // 11EFBC: jal __ieee754_sqrtf 120250, the integer root (not sqrt.s).
    let s = crate::camera_runtime::libm::sqrtf(t);
    let ratio = rational(t, true);
    let out = if magnitude > 0x3f79_9999 {
        sub(
            PIO2_HI,
            sub(add(add(s, mul(s, ratio)), add(s, mul(s, ratio))), PIO2_LO),
        )
    } else {
        let w = f32::from_bits(s.to_bits() & 0xffff_f000);
        let c = div(sub(t, mul(w, w)), add(s, w));
        let p = sub(mul(add(s, s), ratio), sub(PIO2_LO, add(c, c)));
        let q = sub(f32::from_bits(0x3f49_0fda), add(w, w));
        sub(f32::from_bits(0x3f49_0fda), sub(p, q))
    };
    if value.to_bits() as i32 > 0 {
        out
    } else {
        -out
    }
}

#[cfg(test)]
#[path = "../../tests/unit/particles/frame.rs"]
mod tests;
