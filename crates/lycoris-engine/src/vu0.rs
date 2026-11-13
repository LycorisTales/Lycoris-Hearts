//! VU0 macro-mode float operations as the port models them, in one place.
//!
//! Many vector steps run on VU0 in macro mode (`vsub`, `vmul`,
//! `vmula`/`vmadd`/`vmsub` accumulator chains, `vadday`/`vmaddz` lane sums,
//! VDIV, VSQRT, VRSQRT). VU0 float arithmetic is not IEEE and no separate VU0
//! rounding model is claimed: the lane operations use the COP1 register
//! arithmetic (`r5900::add_register`/`mul_register`: truncated, the add with
//! one guard bit, no Inf/NaN, +/-Fmax clamps; `r5900::add_register_unaligned`
//! is the exact-sum alternative) and VDIV/VSQRT truncate. Every VU0 site
//! calls these functions in instruction and operand order, so a different
//! VU0 model is one edit to this module.

use crate::camera_runtime::r5900;

/// VU `vadd` lane (and the ACC sum of `vadda`/`vmadd`).
#[must_use]
pub fn add(a: f32, b: f32) -> f32 {
    r5900::add_register(a, b)
}

/// VU `vsub` lane: `a - b`.
#[must_use]
pub fn sub(a: f32, b: f32) -> f32 {
    r5900::add_register(a, f32::from_bits(b.to_bits() ^ 0x8000_0000))
}

/// VU `vmul` lane.
#[must_use]
pub fn mul(a: f32, b: f32) -> f32 {
    r5900::mul_register(a, b)
}

/// VU `vmadd`: ACC + a * b, the product and the sum each rounded.
#[must_use]
pub fn madd(acc: f32, a: f32, b: f32) -> f32 {
    add(acc, mul(a, b))
}

/// VU `vmsub`: ACC - a * b.
#[must_use]
pub fn msub(acc: f32, a: f32, b: f32) -> f32 {
    sub(acc, mul(a, b))
}

/// VU `vmax` lane: the larger by value (`c.lt.s` order of the EE model).
#[must_use]
pub fn max(a: f32, b: f32) -> f32 {
    if crate::fall_control::ee::lt(a, b) {
        b
    } else {
        a
    }
}

/// VU0 VDIV Q = a / b: a zero divisor gives +/-Fmax.
#[must_use]
pub fn div(a: f32, b: f32) -> f32 {
    r5900::div_register_truncated(a, b)
}

/// VU0 VSQRT Q = sqrt(|a|).
#[must_use]
pub fn sqrt(a: f32) -> f32 {
    r5900::sqrt_register_truncated(a)
}

/// VU0 VRSQRT Q = a / sqrt(|b|).
#[must_use]
pub fn rsqrt(a: f32, b: f32) -> f32 {
    div(a, sqrt(b))
}

/// `vsub.xyz` of two vectors, lane by lane `a - b`.
#[must_use]
pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [sub(a[0], b[0]), sub(a[1], b[1]), sub(a[2], b[2])]
}

/// The squared length an inline VU0 vector length forms: `vmul.xyz` of the
/// vector by itself, then `vadday.x` (x*x + y*y into ACC) and `vmaddz.x`
/// (ACC + z*z): (x*x + y*y) + z*z.
#[must_use]
pub fn length2(v: [f32; 3]) -> f32 {
    madd(add(mul(v[0], v[0]), mul(v[1], v[1])), v[2], v[2])
}

/// [`length2`] then VSQRT.
#[must_use]
pub fn length(v: [f32; 3]) -> f32 {
    sqrt(length2(v))
}

/// The VU0 length of `a - b` (`vsub.xyz`, then [`length`]).
#[must_use]
pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    length(sub3(a, b))
}

/// VU `vmini` lane: the smaller by value.
#[must_use]
pub fn min(a: f32, b: f32) -> f32 {
    if crate::fall_control::ee::lt(b, a) {
        b
    } else {
        a
    }
}

/// The lane-ordered row dot several battle and dynamics sites (IK, battle
/// effect placement) form after a `vmul.xyzw` of each matrix row by the
/// point: x = `vadday.x` (x + y), `vmaddaz.x` + z, `vmaddw.x` + w;
/// y = `vaddax.y` (y + x), + z, + w; z = `vadday.z` (z + y), `vmaddax.z` + x,
/// + w. Each `vmadd*` multiplies by a 1.0 lane (`vaddw.xyz vf31`), exact.
#[must_use]
pub fn row_dot_point(rows: &[[f32; 4]; 4], point: [f32; 4]) -> [f32; 3] {
    let p: [[f32; 4]; 3] =
        std::array::from_fn(|r| std::array::from_fn(|c| mul(rows[r][c], point[c])));
    [
        madd(madd(add(p[0][0], p[0][1]), 1.0, p[0][2]), 1.0, p[0][3]),
        madd(madd(add(p[1][1], p[1][0]), 1.0, p[1][2]), 1.0, p[1][3]),
        madd(madd(add(p[2][2], p[2][1]), 1.0, p[2][0]), 1.0, p[2][3]),
    ]
}

/// The `vmulax`/`vmadday`/`vmaddaz`/`vmaddw` transform of a point by a
/// row-vector matrix in memory, written for the port's (transposed) matrix
/// `m`: lane r = ((m[r][0] x + m[r][1] y) + m[r][2] z) + m[r][3] w, as the
/// box and limited-plane constraints use it.
#[must_use]
pub fn transform_rows(m: &[[f32; 4]; 4], point: [f32; 4]) -> [f32; 3] {
    std::array::from_fn(|r| {
        madd(
            madd(
                madd(mul(m[r][0], point[0]), m[r][1], point[1]),
                m[r][2],
                point[2],
            ),
            m[r][3],
            point[3],
        )
    })
}

/// The macro-mode quaternion product a (x) b (Hamilton, `a` first) that the
/// IK, the collision IK and the battle world-transform helper run:
/// `vopmula`/`vopmsub` cross a x b, `vmul.xyzw` lane products, ACC =
/// b * a.w (`vmulaw.xyz`), + a * b.w (`vmaddaw.xyz`), + cross * 1
/// (`vmaddw.xyz`); w = ((aw bw - az bz) - 1 * ay by) - 1 * ax bx (`vsubaz.w`,
/// `vmsubay.w`, `vmsubx.w`).
#[must_use]
pub fn quaternion_product(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let cross = [
        msub(mul(a[1], b[2]), b[1], a[2]),
        msub(mul(a[2], b[0]), b[2], a[0]),
        msub(mul(a[0], b[1]), b[0], a[1]),
    ];
    let lanes: [f32; 4] = std::array::from_fn(|i| mul(a[i], b[i]));
    let xyz: [f32; 3] =
        std::array::from_fn(|i| madd(madd(mul(b[i], a[3]), a[i], b[3]), cross[i], 1.0));
    let w = msub(msub(sub(lanes[3], lanes[2]), 1.0, lanes[1]), 1.0, lanes[0]);
    [xyz[0], xyz[1], xyz[2], w]
}

/// The inverse of a rotation-and-translation matrix in the port convention:
/// the 3x3 transposed, and lane c of the translation `-(((m0c t0) + m1c t1) +
/// m2c t2)` (`vmulax.xyz`, `vmadday.xyz`, `vmaddz.xyz`, then a negation by
/// -1, exact). Row 3 is (0, 0, 0, 1); what the source leaves there is never
/// read by an xyz lane.
#[must_use]
pub fn inverse_rotate(m: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for (c, row) in out.iter_mut().take(3).enumerate() {
        for (r, value) in row.iter_mut().take(3).enumerate() {
            *value = m[r][c];
        }
        let t = madd(
            madd(mul(m[0][c], m[0][3]), m[1][c], m[1][3]),
            m[2][c],
            m[2][3],
        );
        row[3] = -t;
    }
    out[3][3] = 1.0;
    out
}

// ---------------------------------------------------------------------------
// VU0 micro programs.
//
// Program 0 is resident except during the modifier pass. Its micro data
// qword 0 is (0xB727C5AC, 0x3727C5AC, 0, 0) = (-1e-5, 1e-5, 0, 0). Q is read
// after the FDIV unit finishes (a following DIV/SQRT/RSQRT or WAITQ stalls
// until then); an I-bit immediate is used by the next instruction.
// ---------------------------------------------------------------------------

/// Quaternion normalise: `mul.xyzw` squares, `addw.x`
/// vf31 = 1, ACC = x2 + y2 (`adday.x`), + 1 * z2 (`maddaz.x`), + 1 * w2
/// (`maddw.x`), RSQRT 1 / sqrt, `mulq.xyzw`. A zero quaternion stays zero
/// (VRSQRT of 0 is +Fmax, times 0).
#[must_use]
pub fn micro_normalize4(v: [f32; 4]) -> [f32; 4] {
    let s = v.map(|lane| mul(lane, lane));
    let total = madd(madd(add(s[0], s[1]), 1.0, s[2]), 1.0, s[3]);
    let q = rsqrt(1.0, total);
    v.map(|lane| mul(lane, q))
}

/// Quaternion to matrix: quaternion vf5 to the rows vf8..vf11. The unit form
/// first sets vf16 = (0, 0, 0, 1); the other keeps the caller's vf16 (an
/// object's position), whose x/y/z land in the w lanes (`mulx.w` by vf0.w).
/// vf6 = q*q doubled (`add`), vf7 = q + q,
/// vf12/13/14/15 = q times 2x / 2w / 2y / 2z; diagonals 1 - a - b (`subx`
/// etc. from `addw` 1).
#[must_use]
pub fn micro_quaternion_matrix(q: [f32; 4], translation: [f32; 3]) -> [[f32; 4]; 4] {
    let sq: [f32; 4] = std::array::from_fn(|i| {
        let s = mul(q[i], q[i]);
        add(s, s)
    });
    let twice: [f32; 4] = std::array::from_fn(|i| add(q[i], q[i]));
    let x2 = q.map(|lane| mul(lane, twice[0]));
    let w2 = q.map(|lane| mul(lane, twice[3]));
    let y2 = q.map(|lane| mul(lane, twice[1]));
    let z2 = q.map(|lane| mul(lane, twice[2]));
    [
        [
            sub(sub(1.0, sq[1]), sq[2]),
            add(x2[1], w2[2]),
            sub(x2[2], w2[1]),
            mul(1.0, translation[0]),
        ],
        [
            sub(y2[0], w2[2]),
            sub(sub(1.0, sq[0]), sq[2]),
            add(y2[2], x2[3]),
            mul(1.0, translation[1]),
        ],
        [
            add(z2[0], w2[1]),
            sub(z2[1], x2[3]),
            sub(sub(1.0, sq[0]), sq[1]),
            mul(1.0, translation[2]),
        ],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// The lane sums of squares of three rows (`mula`, `madda`, `madd`).
fn column_squares(rows: &[[f32; 4]; 4]) -> [f32; 3] {
    std::array::from_fn(|c| {
        madd(
            madd(mul(rows[0][c], rows[0][c]), rows[1][c], rows[1][c]),
            rows[2][c],
            rows[2][c],
        )
    })
}

/// Column lengths (object inverse, collision, battle effect placement): rows
/// vf12..vf14 (the object's matrix, port convention), ACC = r0*r0
/// (`mula.xyz`), + r1*r1 (`madda.xyz`), vf8 = ACC +
/// r2*r2 (`madd.xyz`), then SQRT of x, y, z into vf6.xyz: the length of
/// each port column (basis vector).
#[must_use]
pub fn micro_column_lengths(rows: &[[f32; 4]; 4]) -> [f32; 3] {
    column_squares(rows).map(sqrt)
}

/// Column normalise (Euler extraction, object matrices, sound positions):
/// rows vf1..vf3; vf5 = r0*r0 + r1*r1 + r2*r2
/// lane by lane (`mula`, `madda`, `madd`), RSQRT 1 / sqrt of x, y, z, and
/// each row's x, y, z lane times its column's Q (`mulq.x`/`.y`/`.z`): every
/// port column normalised. The w lanes and row 3 are untouched.
#[must_use]
pub fn micro_normalize_columns(rows: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let scale = column_squares(rows).map(|square| rsqrt(1.0, square));
    let mut out = *rows;
    for row in out.iter_mut().take(3) {
        for (c, value) in row.iter_mut().take(3).enumerate() {
            *value = mul(*value, scale[c]);
        }
    }
    out
}

/// Three sines at once, in three micro steps with the EE between them.
/// Step 1: vf14 = x * 1/pi (`muli`, I = 0x3EA2F983), vf21 = 1, vf17 =
/// `ftoi0` vf14, vf15 = `itof0` vf17, ACC = 0 + x (`adda`); the EE builds the
/// sign lanes vf19 = -1 for an odd quotient, else 1. Step 2: r = ACC - n * pi
/// (`msubi`, I = 0x40490FDB), vf15 = r*r, then Horner from `mulai ACC, vf14`
/// (vf14 still holds x/pi there, not r*r) * 0x2F2EC9D3 + 0xB2D72F34, then
/// `mula vf14 * vf15` and `maddi` with 0x3638EF1B, 0xB9500D01, 0x3C088889,
/// 0xBE2AAAAB. Step 3: vf16 = r * sign, vf14 = p * r2 + 1 * 1, vf13 = vf14 *
/// vf16.
#[must_use]
pub fn micro_fast_sin3(x: [f32; 3]) -> [f32; 3] {
    use crate::fall_control::ee;
    let inverse_pi = f32::from_bits(0x3EA2_F983);
    let pi = f32::from_bits(0x4049_0FDB);
    let terms = [0x3638_EF1Bu32, 0xB950_0D01, 0x3C08_8889, 0xBE2A_AAAB].map(f32::from_bits);
    std::array::from_fn(|lane| {
        let scaled = mul(x[lane], inverse_pi);
        let quotient = ee::cvt_w_s(scaled);
        let reduced = msub(add(0.0, x[lane]), ee::cvt_s_w(quotient), pi);
        let square = mul(reduced, reduced);
        let mut p = madd(
            mul(scaled, f32::from_bits(0x2F2E_C9D3)),
            1.0,
            f32::from_bits(0xB2D7_2F34),
        );
        for term in terms {
            p = madd(mul(p, square), 1.0, term);
        }
        let sign = if quotient & 1 != 0 { -1.0 } else { 1.0 };
        let signed = mul(reduced, sign);
        mul(madd(mul(p, square), 1.0, 1.0), signed)
    })
}

/// General matrix inverse (also the battle world-transform sites): in-place
/// Gauss-Jordan of the rows vf1..vf4 without row exchange. Round k (x, y, z,
/// w): the pivot row k lane k, `clipw` against 0 then `minix` with -1e-5 when
/// negative else `maxy` with 1e-5 (micro data qword 0); the other rows' lane k
/// negated (`sub` from vf0), Q = 1 / pivot (DIV), row k *= Q then its lane k =
/// Q, every other row's other lanes += row k * that row's negated lane (`mul`
/// then `add`) and its lane k = negated * Q. In round w the negative arm is
/// `minix.w vf31, vf31, vf29`: vf29.x there is still round x's 0 - (row 1 lane
/// x), not -1e-5.
#[must_use]
pub fn micro_inverse(rows: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    use crate::fall_control::ee;
    let low = f32::from_bits(0xB727_C5AC);
    let high = f32::from_bits(0x3727_C5AC);
    let mut m = rows;
    let mut round_x_vf29 = 0.0f32;
    for k in 0..4 {
        let raw = m[k][k];
        let pivot = if ee::lt(raw, 0.0) {
            min(raw, if k == 3 { round_x_vf29 } else { low })
        } else {
            max(raw, high)
        };
        let negated: [f32; 4] = std::array::from_fn(|j| sub(0.0, m[j][k]));
        if k == 0 {
            round_x_vf29 = negated[1];
        }
        let q = div(1.0, pivot);
        for c in 0..4 {
            m[k][c] = mul(m[k][c], q);
        }
        m[k][k] = add(0.0, q);
        for j in (0..4).filter(|&j| j != k) {
            for c in (0..4).filter(|&c| c != k) {
                m[j][c] = add(m[j][c], mul(m[k][c], negated[j]));
            }
            m[j][k] = mul(negated[j], q);
        }
    }
    m
}

#[cfg(test)]
#[path = "../tests/unit/vu0/tests.rs"]
mod tests;
