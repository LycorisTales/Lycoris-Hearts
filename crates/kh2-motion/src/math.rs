//! Four-lane vector and matrix helpers with the game's VU0 semantics (row vectors, p' = p * M).

pub type Vec4 = [f32; 4];
pub type Matrix = [[f32; 4]; 4];

pub const IDENTITY: Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

use std::f32::consts::{PI, TAU as TWO_PI};

pub fn add(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

pub fn sub(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

pub fn scale(a: Vec4, k: f32) -> Vec4 {
    [a[0] * k, a[1] * k, a[2] * k, a[3] * k]
}

pub fn mul_elem(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

pub fn dot3(a: Vec4, b: Vec4) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn length(a: Vec4) -> f32 {
    dot3(a, a).sqrt()
}

/// Normalizes xyz in place (w kept) and returns the old length.
pub fn normalize(a: &mut Vec4) -> f32 {
    let len = length(*a);
    let inv = 1.0 / len;
    a[0] *= inv;
    a[1] *= inv;
    a[2] *= inv;
    len
}

/// a x b, w = 0.
pub fn cross(a: Vec4, b: Vec4) -> Vec4 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
        0.0,
    ]
}

/// b * t + a * (1 - t).
pub fn lerp(a: Vec4, b: Vec4, t: f32) -> Vec4 {
    let u = 1.0 - t;
    [
        b[0] * t + a[0] * u,
        b[1] * t + a[1] * u,
        b[2] * t + a[2] * u,
        b[3] * t + a[3] * u,
    ]
}

/// The game's `m * v`: v.x*m0 + v.y*m1 + v.z*m2 + v.w*m3, all four lanes.
pub fn xform(m: &Matrix, v: Vec4) -> Vec4 {
    let mut r = [0.0; 4];
    for (i, out) in r.iter_mut().enumerate() {
        *out = m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2] + m[3][i] * v[3];
    }
    r
}

/// Point transform with v.w taken as 1; result w = 1.
pub fn xform_point(m: &Matrix, v: Vec4) -> Vec4 {
    let mut r = xform_point_keep_w(m, v);
    r[3] = 1.0;
    r
}

/// Point transform with v.w taken as 1; result w = v.w.
pub fn xform_point_keep_w(m: &Matrix, v: Vec4) -> Vec4 {
    let mut r = v;
    for (i, out) in r.iter_mut().take(3).enumerate() {
        *out = m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2] + m[3][i];
    }
    r
}

/// Rotation part only on xyz; w = v.w.
pub fn rotate3(m: &Matrix, v: Vec4) -> Vec4 {
    let mut r = v;
    for (i, out) in r.iter_mut().take(3).enumerate() {
        *out = m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2];
    }
    r
}

/// The game's `a * b`: every row of b transformed by a (b·a in row-vector algebra).
pub fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    [
        xform(a, b[0]),
        xform(a, b[1]),
        xform(a, b[2]),
        xform(a, b[3]),
    ]
}

/// Rows 0..2 scaled by s.x, s.y, s.z (all four lanes).
pub fn scale_rows(m: &mut Matrix, s: Vec4) {
    for (row, k) in m.iter_mut().zip(s).take(3) {
        *row = scale(*row, k);
    }
}

/// Affine inverse; rows 0..2 get w = 0, row 3 keeps its w.
pub fn inverse(m: &Matrix) -> Matrix {
    let c0 = cross(m[1], m[2]);
    let c1 = cross(m[2], m[0]);
    let c2 = cross(m[0], m[1]);
    let det = dot3(m[0], c0);
    let q = 1.0 / det;
    let t = m[3];
    [
        [c0[0] * q, c1[0] * q, c2[0] * q, 0.0],
        [c0[1] * q, c1[1] * q, c2[1] * q, 0.0],
        [c0[2] * q, c1[2] * q, c2[2] * q, 0.0],
        [-dot3(t, c0) * q, -dot3(t, c1) * q, -dot3(t, c2) * q, t[3]],
    ]
}

/// Rigid inverse: transposed rotation, translation -(t * R^T); row 3 keeps its w.
pub fn inverse_ortho(m: &Matrix) -> Matrix {
    let r = [
        [m[0][0], m[1][0], m[2][0], 0.0],
        [m[0][1], m[1][1], m[2][1], 0.0],
        [m[0][2], m[1][2], m[2][2], 0.0],
    ];
    let t = m[3];
    let mut out = [r[0], r[1], r[2], [0.0; 4]];
    for i in 0..3 {
        out[3][i] = -(r[0][i] * t[0] + r[1][i] * t[1] + r[2][i] * t[2]);
    }
    out[3][3] = t[3];
    out
}

/// Wraps an angle into [-pi, pi].
pub fn wrap(mut x: f32) -> f32 {
    if x > 0.0 {
        while x > PI {
            x -= TWO_PI;
        }
    } else {
        while x < -PI {
            x += TWO_PI;
        }
    }
    x
}

/// m = m * Rx(a); a zero angle leaves m untouched.
pub fn rotate_x(m: &mut Matrix, a: f32) {
    if a == 0.0 {
        return;
    }
    let (s, c) = wrap(a).sin_cos();
    for r in m.iter_mut() {
        *r = [r[0], r[1] * c - r[2] * s, r[1] * s + r[2] * c, r[3]];
    }
}

pub fn rotate_y(m: &mut Matrix, a: f32) {
    if a == 0.0 {
        return;
    }
    let (s, c) = wrap(a).sin_cos();
    for r in m.iter_mut() {
        *r = [r[0] * c + r[2] * s, r[1], r[2] * c - r[0] * s, r[3]];
    }
}

pub fn rotate_z(m: &mut Matrix, a: f32) {
    if a == 0.0 {
        return;
    }
    let (s, c) = wrap(a).sin_cos();
    for r in m.iter_mut() {
        *r = [r[0] * c - r[1] * s, r[0] * s + r[1] * c, r[2], r[3]];
    }
}

/// m = m * Rx * Ry * Rz.
pub fn rotate_xyz(m: &mut Matrix, r: Vec4) {
    rotate_x(m, r[0]);
    rotate_y(m, r[1]);
    rotate_z(m, r[2]);
}

/// Euler angles of m's rotation rows, picking the solution nearest `prev`, written into prev.xyz.
pub fn euler_from_matrix(m: &Matrix, prev: &mut Vec4) {
    let mut s = m[0][2];
    s = s.clamp(-1.0, 1.0);
    let mut a = [0.0f32; 3];
    if (m[0][0] * m[0][0] + m[0][1] * m[0][1]).sqrt() > 1.907_348_6e-6 {
        a[2] = m[0][1].atan2(m[0][0]);
        a[1] = (-s).asin();
        a[0] = m[1][2].atan2(m[2][2]);
    } else {
        if s > 0.0 {
            a[0] = (-m[1][0]).atan2(m[1][1]) * 0.5;
        } else {
            a[0] = m[1][0].atan2(m[1][1]) * 0.5;
        }
        a[1] = (-s).asin();
        a[2] = if s >= 0.0 { a[0] } else { -a[0] };
    }
    let d0 = [
        wrap(a[0] - prev[0]),
        wrap(a[1] - prev[1]),
        wrap(a[2] - prev[2]),
        0.0,
    ];
    a[0] += PI;
    a[2] += PI;
    a[1] = PI - a[1];
    let d1 = [
        wrap(a[0] - prev[0]),
        wrap(a[1] - prev[1]),
        wrap(a[2] - prev[2]),
        0.0,
    ];
    let d = if dot3(d0, d0) <= dot3(d1, d1) { d0 } else { d1 };
    prev[0] += d[0];
    prev[1] += d[1];
    prev[2] += d[2];
}

/// Aim basis: row 0 along `fwd`, row 1 from `up`, row 2 = row 0 x row 1; row 3 untouched.
pub fn aim(fwd: Vec4, up: Vec4, out: &mut Matrix) {
    let mut r0 = fwd;
    normalize(&mut r0);
    let s = cross(fwd, up);
    let mut r1 = cross(s, fwd);
    normalize(&mut r1);
    let mut r2 = cross(fwd, r1);
    normalize(&mut r2);
    r0[3] = 0.0;
    r1[3] = 0.0;
    r2[3] = 0.0;
    out[0] = r0;
    out[1] = r1;
    out[2] = r2;
}

/// The game's IK frame builder: a look-at frame from `eye` to `tgt` (optional up point and roll);
/// with `second`, also the two-bone triangle (lengths a, b) and the second bone's local rotation.
#[allow(clippy::too_many_arguments)]
pub fn ik_frame(
    eye: Vec4,
    tgt: Vec4,
    flip: bool,
    out: &mut Matrix,
    second: Option<&mut Matrix>,
    upv: Option<Vec4>,
    a: f32,
    b: f32,
    roll: f32,
    roll2: f32,
) {
    let mut fwd = sub(tgt, eye);
    let len = normalize(&mut fwd);
    let mut up;
    let mut side;
    if let Some(upv) = upv {
        up = sub(upv, eye);
        normalize(&mut up);
        side = cross(fwd, up);
        normalize(&mut side);
        up = cross(side, fwd);
        normalize(&mut up);
    } else {
        up = [-fwd[1], fwd[0], 0.0, 0.0];
        normalize(&mut up);
        side = cross(fwd, up);
        normalize(&mut side);
    }
    let mut view = [fwd, up, side, [0.0, 0.0, 0.0, 1.0]];
    if roll != 0.0 {
        let mut rot = IDENTITY;
        rotate_x(&mut rot, roll);
        view = mul(&view, &rot);
    }
    let Some(proj) = second else {
        *out = view;
        return;
    };
    let c = ((len * len - a * a - b * b) / (2.0 * a * b)).clamp(-1.0, 1.0);
    let mut s = 1.0 - c * c;
    if s < 0.0 {
        s = 0.0;
    }
    s = if flip { -s.sqrt() } else { s.sqrt() };
    *proj = [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    if roll2 != 0.0 {
        let mut rot = IDENTITY;
        rotate_x(&mut rot, roll2);
        *proj = mul(proj, &rot);
    }
    let mut x = (a + b * c) * len;
    let mut y = -(b * s) * len;
    let n = (x * x + y * y).sqrt();
    x /= n;
    y /= n;
    let m2 = [
        [x, y, 0.0, 0.0],
        [-y, x, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    *out = mul(&view, &m2);
}
