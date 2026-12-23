//! Vector-unit style matrix helpers. Matrices are four rows of four floats and
//! transform row vectors (`v * M`); row 3 holds the translation.

use std::sync::OnceLock;

pub type Vec4 = [f32; 4];
pub type Mat4 = [Vec4; 4];

pub const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// The VU0 sine/cosine: a degree-9 polynomial for the cosine, the sine
/// from it by square root with the angle's sign.
pub fn vu0_sin_cos(a: f32) -> (f32, f32) {
    const C: [f32; 4] = [
        f32::from_bits(0x362e_9c14),
        f32::from_bits(0xb94f_b21f),
        f32::from_bits(0x3c08_873e),
        f32::from_bits(0xbe2a_aaa4),
    ];
    let half_pi = f32::from_bits(0x3fc9_0fdb);
    let neg = a < 0.0;
    let t = if neg { half_pi + a } else { half_pi - a };
    let t2 = t * t;
    let mut k = C.map(|c| c * t);
    k = k.map(|v| v * t2);
    for v in k.iter_mut().take(3) {
        *v *= t2;
    }
    let mut cos = t + k[3];
    k[0] *= t2;
    k[1] *= t2;
    cos += k[2];
    k[0] *= t2;
    cos += k[1];
    cos += k[0];
    let s = (1.0 - cos * cos).abs().sqrt();
    (if neg { 0.0 - s } else { s }, cos)
}

/// `v * m`: m.r0 * v.x + m.r1 * v.y + m.r2 * v.z + m.r3 * v.w, accumulated in
/// that order.
pub fn apply(m: &Mat4, v: &Vec4) -> Vec4 {
    let mut out = [0.0; 4];
    for (c, o) in out.iter_mut().enumerate() {
        *o = m[0][c] * v[0] + m[1][c] * v[1] + m[2][c] * v[2] + m[3][c] * v[3];
    }
    out
}

/// The game's matrix product with its argument order: `mul(m1, m2)` is
/// `m2 · m1`, i.e. a row vector goes through `m2` first, then `m1`.
pub fn mul(m1: &Mat4, m2: &Mat4) -> Mat4 {
    [
        apply(m1, &m2[0]),
        apply(m1, &m2[1]),
        apply(m1, &m2[2]),
        apply(m1, &m2[3]),
    ]
}

pub fn scale4(v: &Vec4, s: f32) -> Vec4 {
    [v[0] * s, v[1] * s, v[2] * s, v[3] * s]
}

/// (x*x + y*y) + z*z.
pub fn len_sq3(v: &Vec4) -> f32 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

/// xyz scaled to unit length with w cleared.
pub fn normalize3(v: &Vec4) -> Vec4 {
    let q = 1.0 / len_sq3(v).sqrt();
    [v[0] * q, v[1] * q, v[2] * q, 0.0]
}

/// a × b with w cleared.
pub fn cross(a: &Vec4, b: &Vec4) -> Vec4 {
    [
        a[1] * b[2] - b[1] * a[2],
        a[2] * b[0] - b[2] * a[0],
        a[0] * b[1] - b[0] * a[1],
        0.0,
    ]
}

/// Inverse of a rigid matrix: transposed rotation, translation `-(t · Rᵀ)`,
/// w of row 3 kept.
pub fn rigid_inverse(m: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for (r, row) in out.iter_mut().enumerate().take(3) {
        *row = [m[0][r], m[1][r], m[2][r], 0.0];
    }
    let t = m[3];
    let r = [out[0], out[1], out[2]];
    for (c, o) in out[3].iter_mut().enumerate().take(3) {
        *o = 0.0 - (r[0][c] * t[0] + r[1][c] * t[1] + r[2][c] * t[2]);
    }
    out[3][3] = m[3][3];
    out
}

/// The game's 4096-entry sine table: each value is sin(2πi/4096) rounded
/// toward zero, with sin(π) stored as 0x250d3000.
pub fn sin_table() -> &'static [f32; 4096] {
    static T: OnceLock<[f32; 4096]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0.0f32; 4096];
        for (i, v) in t.iter_mut().enumerate() {
            let x = (i as f64 * 2.0 * std::f64::consts::PI / 4096.0).sin();
            let mut f = x as f32;
            if (f as f64).abs() > x.abs() {
                f = f32::from_bits(f.to_bits() - 1);
            }
            *v = f;
        }
        t[2048] = f32::from_bits(0x250d_3000);
        t
    })
}

/// Sine and cosine of an integer angle (0x10000 = full turn).
pub fn sin_cos(a: i32) -> (f32, f32) {
    let t = sin_table();
    let s = t[((a as u32 >> 4) & 0xfff) as usize];
    let c = t[((a.wrapping_add(0x4000) as u32 >> 4) & 0xfff) as usize];
    (s, c)
}

pub fn rot_x(a: i32) -> Mat4 {
    let (s, c) = sin_cos(a);
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, c, s, 0.0],
        [0.0, -s, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

pub fn rot_y(a: i32) -> Mat4 {
    let (s, c) = sin_cos(a);
    [
        [c, 0.0, -s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

pub fn rot_z(a: i32) -> Mat4 {
    let (s, c) = sin_cos(a);
    [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Rotation applying X, then Y, then Z.
pub fn rot_xyz(a: [i32; 3]) -> Mat4 {
    mul(&mul(&rot_z(a[2]), &rot_y(a[1])), &rot_x(a[0]))
}

/// Rotation applying Y, then X, then Z.
pub fn rot_yxz(a: [i32; 3]) -> Mat4 {
    mul(&mul(&rot_z(a[2]), &rot_x(a[0])), &rot_y(a[1]))
}

/// Rotation applying Z, then X, then Y.
pub fn rot_zxy(a: [i32; 3]) -> Mat4 {
    mul(&mul(&rot_y(a[1]), &rot_x(a[0])), &rot_z(a[2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fnv(t: &[f32; 4096]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for v in t {
            for b in v.to_bits().to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        h
    }

    #[test]
    fn sine_table_matches_the_game() {
        // FNV-1a of the table as stored in the executable.
        assert_eq!(fnv(sin_table()), 0x8acd_de2b_5a02_3147);
        assert_eq!(sin_table()[1].to_bits(), 0x3ac9_0fd5);
        assert_eq!(sin_table()[1024], 1.0);
    }

    #[test]
    fn product_order() {
        // Translate then rotate 90° about Z: (1,0,0) -> (1,0,0)+(0,1,0) -> (-1,1,0).
        let mut t = IDENTITY;
        t[3] = [0.0, 1.0, 0.0, 1.0];
        let m = mul(&rot_z(0x4000), &t);
        let p = apply(&m, &[1.0, 0.0, 0.0, 1.0]);
        assert!(
            (p[0] + 1.0).abs() < 1e-6 && (p[1] - 1.0).abs() < 1e-6,
            "{p:?}"
        );
    }

    #[test]
    fn rotation_orders() {
        let a = [0x1000, 0x2000, 0x3000];
        let x = rot_x(a[0]);
        let y = rot_y(a[1]);
        let z = rot_z(a[2]);
        let v = [0.3, -0.7, 1.1, 1.0];
        let seq = |ms: [&Mat4; 3]| apply(ms[2], &apply(ms[1], &apply(ms[0], &v)));
        let close = |p: Vec4, q: Vec4| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 1e-5);
        assert!(close(apply(&rot_xyz(a), &v), seq([&x, &y, &z])));
        assert!(close(apply(&rot_yxz(a), &v), seq([&y, &x, &z])));
        assert!(close(apply(&rot_zxy(a), &v), seq([&z, &x, &y])));
    }

    #[test]
    fn rigid_inverse_undoes() {
        let mut m = rot_xyz([0x1234, 0x2345, 0x3456]);
        m[3] = [3.0, -2.0, 5.0, 1.0];
        let p = [1.0, 2.0, 3.0, 1.0];
        let q = apply(&rigid_inverse(&m), &apply(&m, &p));
        assert!(p.iter().zip(q).all(|(a, b)| (a - b).abs() < 1e-4), "{q:?}");
    }
}
