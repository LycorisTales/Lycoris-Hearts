//! Register arithmetic shared by simulation and asset sampling.
/// The next `f32` toward zero — one ulp of magnitude removed, sign kept.
fn toward_zero(value: f32) -> f32 {
    let bits = value.to_bits();
    let magnitude = bits & 0x7fff_ffff;
    if magnitude == 0 {
        return value;
    }
    f32::from_bits((bits & 0x8000_0000) | (magnitude - 1))
}

/// `mul.s`: the exact product truncated toward zero.
///
/// `f32 * f32` needs 48 significand bits, so `f64` holds the product
/// **exactly** and the only question is which way the narrowing goes.
#[must_use]
pub fn mul(a: f32, b: f32) -> f32 {
    let exact = f64::from(a) * f64::from(b);
    let nearest = exact as f32;
    if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
        toward_zero(nearest)
    } else {
        nearest
    }
}

/// `div.s`: the exact quotient rounded to nearest, ties to even. The
/// host's `f32` division is exactly that rounding.
#[must_use]
pub fn div(a: f32, b: f32) -> f32 {
    a / b
}

/// The exact quotient truncated toward zero: VU0 VDIV as modelled here,
/// and the divide inside `rsqrt.s`.
///
/// The `f64` quotient is itself rounded, so the narrowing is corrected
/// against the residual `a - q * b`, which is exact in `f64` (the product
/// needs 48 bits and the subtraction cancels).
#[must_use]
pub fn div_truncated(a: f32, b: f32) -> f32 {
    let (a64, b64) = (f64::from(a), f64::from(b));
    let nearest = (a64 / b64) as f32;
    if !nearest.is_finite() || nearest == 0.0 {
        return nearest;
    }
    let residual = a64 - f64::from(nearest) * b64;
    // `nearest` overshot when the residual points against `a`: the product
    // passed `a` in `a`'s own direction.
    if residual != 0.0 && (residual < 0.0) != (a64 < 0.0) {
        toward_zero(nearest)
    } else {
        nearest
    }
}

/// The adder's operand alignment.
/// The operand with the smaller exponent is shifted right by the exponent
/// difference `d` keeping one guard bit: its `d - 1` lowest word bits are
/// cleared; at `d >= 25` even the hidden bit falls below the guard and the
/// operand is a signed zero. The sum of the aligned operands is then
/// chopped. Equal exponents align nothing.
fn guard_align(a: u32, b: u32) -> (u32, u32) {
    let difference = ((a >> 23) & 0xff) as i32 - ((b >> 23) & 0xff) as i32;
    match difference {
        25.. => (a, b & 0x8000_0000),
        1..=24 => (a, b & (u32::MAX << (difference - 1) as u32)),
        -24..=-1 => (a & (u32::MAX << (-difference - 1) as u32), b),
        ..=-25 => (a & 0x8000_0000, b),
        0 => (a, b),
    }
}

/// `add.s` (and the add of `adda.s`/`madd.s`/`msub.s`, whose product is
/// rounded first): the operands aligned with one guard bit
/// ([`guard_align`]), then their sum, exact in `f64` (it spans at most
/// 26 bits), truncated toward zero. 16770000 - 50.000004 is 16769950 here,
/// where the exact difference chops to 16769949.
#[must_use]
pub fn add(a: f32, b: f32) -> f32 {
    let (a, b) = guard_align(a.to_bits(), b.to_bits());
    chop(f64::from(f32::from_bits(a)) + f64::from(f32::from_bits(b)))
}

/// The exact sum truncated toward zero, with no operand alignment, for a
/// VU0 lane model that wants it. Knuth's 2Sum holds the exact
/// sum as `hi + lo`; `lo` matters only when `hi` lands on an `f32`.
#[must_use]
pub fn add_unaligned(a: f32, b: f32) -> f32 {
    let (a64, b64) = (f64::from(a), f64::from(b));
    let hi = a64 + b64;
    let bb = hi - a64;
    let lo = (a64 - (hi - bb)) + (b64 - bb);
    let mut out = chop(hi);
    if f64::from(out) == hi && lo != 0.0 && (lo < 0.0) == (hi > 0.0) {
        out = toward_zero(out);
    }
    out
}

/// `sub.s`: `add(a, -b)`, which is what the R5900's subtract is.
#[must_use]
pub fn sub(a: f32, b: f32) -> f32 {
    add(a, -b)
}

/// `cvt.s.w`: the word, exact in `f64`, narrowed toward zero.
#[must_use]
pub fn cvt_s_w(value: i32) -> f32 {
    chop(f64::from(value))
}

/// One exact `f64` narrowed to `f32` toward zero.
fn chop(exact: f64) -> f32 {
    let nearest = exact as f32;
    if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
        toward_zero(nearest)
    } else {
        nearest
    }
}

// The whole register domain (EE Core Users Manual, FPU chapter: number
// formats and the O/U/D flags). The FPU has no Inf, NaN or denormal: an
// exponent-0 pattern reads as signed zero, an exponent-255 pattern is the
// ordinary magnitude 1.f x 2^128, a result past Fmax (0x7FFFFFFF) clamps
// to +/-Fmax and one below 2^-126 flushes to signed zero. The helpers
// above take IEEE-normal operands; the `*_register` ones take any pattern.

/// An operand as the FPU reads it: an exponent-0 pattern is signed zero.
#[must_use]
pub fn operand(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 == 0 {
        f32::from_bits(value.to_bits() & 0x8000_0000)
    } else {
        value
    }
}

/// The exact value of a register pattern (`f64` holds 1.f x 2^128).
fn register_value(value: f32) -> f64 {
    pattern_value(operand(value).to_bits())
}

/// The exact value of an operand pattern whose exponent-0 words are
/// already signed zero; exponent 255 is 2^128 times 1.mantissa. Built
/// from the bits, as `pow` is far too slow for every float operation.
#[must_use]
pub fn pattern_value(bits: u32) -> f64 {
    let sign = u64::from(bits & 0x8000_0000) << 32;
    let exponent = u64::from((bits >> 23) & 0xff);
    if exponent == 0 {
        return f64::from_bits(sign);
    }
    f64::from_bits(sign | (exponent + 896) << 52 | u64::from(bits & 0x7f_ffff) << 29)
}

/// An exact value as a register pattern: truncated toward zero, +/-Fmax
/// past exponent 255, signed zero below 2^-126.
fn register_pattern(exact: f64) -> f32 {
    let sign = if exact.is_sign_negative() {
        0x8000_0000
    } else {
        0
    };
    let bits = exact.abs().to_bits();
    let exponent = (bits >> 52) as i64 - 1023 + 127;
    if exponent < 1 {
        return f32::from_bits(sign);
    }
    if exponent > 255 {
        return f32::from_bits(sign | 0x7fff_ffff);
    }
    f32::from_bits(sign | ((exponent as u32) << 23) | (((bits >> 29) as u32) & 0x7f_ffff))
}

/// `add.s` on register patterns: exponent-0 operands read as signed zero,
/// then the guard-bit alignment of [`add`]; the aligned sum is exact in
/// `f64` and stored as a pattern (chopped, +/-Fmax past exponent 255,
/// flushed below 2^-126).
#[must_use]
pub fn add_register(a: f32, b: f32) -> f32 {
    let (a, b) = guard_align(operand(a).to_bits(), operand(b).to_bits());
    register_pattern(register_value(f32::from_bits(a)) + register_value(f32::from_bits(b)))
}

/// [`add_register`] without the operand alignment (exact sum, chopped),
/// for VU0 lanes (see [`add_unaligned`]).
#[must_use]
pub fn add_register_unaligned(a: f32, b: f32) -> f32 {
    let (a, b) = (register_value(a), register_value(b));
    let hi = a + b;
    let bb = hi - a;
    let lo = (a - (hi - bb)) + (b - bb);
    let out = register_pattern(hi);
    if register_value(out) == hi && lo != 0.0 && (lo < 0.0) == (hi > 0.0) {
        operand(toward_zero(out))
    } else {
        out
    }
}

/// `mul.s` on register patterns: the product is exact in `f64`.
#[must_use]
pub fn mul_register(a: f32, b: f32) -> f32 {
    register_pattern(register_value(a) * register_value(b))
}

/// `div.s` on register patterns: the exact quotient rounded to nearest,
/// ties to even. A zero divisor gives +/-Fmax by the sign product (D
/// flag); a quotient past Fmax clamps to +/-Fmax and one below 2^-126
/// flushes to signed zero.
///
/// The truncated quotient `t` is exact (see [`div_register_truncated`]);
/// the nearest one is `t` or the next pattern up, decided by the exact
/// residual at their midpoint `m`: `|a| - m * |b|` is exact in `f64`
/// (`m` has 25 bits, `b` 24, and the subtraction cancels).
#[must_use]
pub fn div_register(a: f32, b: f32) -> f32 {
    let truncated = div_register_truncated(a, b);
    if register_value(b) == 0.0 {
        return truncated;
    }
    let (a64, b64) = (register_value(a).abs(), register_value(b).abs());
    round_up_past_midpoint(truncated, |midpoint| a64 - midpoint * b64)
}

/// The exact quotient of register patterns truncated toward zero, the
/// residual-corrected narrowing of [`div_truncated`]: VU0 VDIV as the
/// port models it, and the divide inside `rsqrt.s` ([`rsqrt_register`]).
/// A zero divisor gives +/-Fmax by the sign product.
#[must_use]
pub fn div_register_truncated(a: f32, b: f32) -> f32 {
    let (a64, b64) = (register_value(a), register_value(b));
    if b64 == 0.0 {
        return f32::from_bits(((a.to_bits() ^ b.to_bits()) & 0x8000_0000) | 0x7fff_ffff);
    }
    let out = register_pattern(a64 / b64);
    let quotient = register_value(out);
    let residual = a64 - quotient * b64;
    if quotient != 0.0
        && out.to_bits() & 0x7fff_ffff != 0x7fff_ffff
        && residual != 0.0
        && (residual < 0.0) != (a64 < 0.0)
    {
        operand(toward_zero(out))
    } else {
        out
    }
}

/// `sqrt.s`: the root of |x| (the EE takes the magnitude of a negative
/// operand) rounded to nearest, ties to even: 8099.998 roots to
/// 0x42B3FFFF, where the truncated root is 0x42B3FFFE.
/// A register root lies between 2^-63 and 2^65, so it is a normal word.
#[must_use]
pub fn sqrt_register(value: f32) -> f32 {
    let square = register_value(value).abs();
    let truncated = sqrt_register_truncated(value);
    // `m * m` is exact in `f64` (25-bit midpoint).
    round_up_past_midpoint(truncated, |midpoint| square - midpoint * midpoint)
}

/// The root of |x| truncated toward zero: VU0 VSQRT as modelled here, and
/// the root inside `rsqrt.s`.
#[must_use]
pub fn sqrt_register_truncated(value: f32) -> f32 {
    let root = register_value(value).abs().sqrt();
    let nearest = root as f32;
    // The f64 root is far finer than an f32 step: it lands on an f32
    // only when that f32 is the exact root.
    if f64::from(nearest) > root {
        f32::from_bits(nearest.to_bits() - 1)
    } else {
        nearest
    }
}

/// `rsqrt.s fd, fs, ft`: `fs / sqrt(ft)` with both steps truncated. Its
/// divide does not follow the `div.s` mode: `rsqrt.s(1, 8100)` gives the
/// truncated quotient 0x3C360B60. A zero root gives +/-Fmax.
#[must_use]
pub fn rsqrt_register(a: f32, b: f32) -> f32 {
    div_register_truncated(a, sqrt_register_truncated(b))
}

/// Round-to-nearest from a truncated register result: `residual(m)` is
/// the exact magnitude minus the midpoint `m` between `truncated` and the
/// next pattern away from zero (positive when the exact value is past
/// it). Zero (a flushed result) and +/-Fmax stay as they are.
fn round_up_past_midpoint(truncated: f32, residual: impl Fn(f64) -> f64) -> f32 {
    let bits = truncated.to_bits();
    let magnitude = bits & 0x7fff_ffff;
    if magnitude == 0 || magnitude == 0x7fff_ffff {
        return truncated;
    }
    let low = register_value(f32::from_bits(magnitude));
    let high = register_value(f32::from_bits(magnitude + 1));
    let past = residual((low + high) * 0.5);
    if past > 0.0 || (past == 0.0 && magnitude & 1 == 1) {
        f32::from_bits((bits & 0x8000_0000) | (magnitude + 1))
    } else {
        truncated
    }
}

/// `cvt.w.s`: truncation toward zero. Past exponent 157 (|x| >= 2^31,
/// exponent-255 patterns included) the word saturates to 0x7FFFFFFF or
/// 0x80000000 by sign (EE Core Users Manual, CVT.W.S).
#[must_use]
pub fn cvt_w_s(value: f32) -> i32 {
    let bits = value.to_bits();
    if bits & 0x7f80_0000 <= 0x4e80_0000 {
        operand(value) as i32
    } else if bits & 0x8000_0000 == 0 {
        i32::MAX
    } else {
        i32::MIN
    }
}

/// Unsigned conversion uses a sticky low bit before doubling the high half.
pub fn cvt_s_u(word: u32) -> f32 {
    if word <= i32::MAX as u32 {
        cvt_s_w(word as i32)
    } else {
        let half = cvt_s_w(((word >> 1) | (word & 1)) as i32);
        add_register(half, half)
    }
}

/// Vector lanes retain the small operand through cancellation.
pub mod vector {
    fn madd(a: f32, b: f32, c: f32) -> f32 {
        add(a, mul(b, c))
    }
    fn msub(a: f32, b: f32, c: f32) -> f32 {
        sub(a, mul(b, c))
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

    pub use super::{
        add_register_unaligned as add, div_register_truncated as div, mul_register as mul,
        sqrt_register_truncated as sqrt,
    };

    pub fn sub(a: f32, b: f32) -> f32 {
        add(a, f32::from_bits(b.to_bits() ^ 0x8000_0000))
    }

    pub fn rsqrt(a: f32, b: f32) -> f32 {
        div(a, sqrt(b))
    }
}

/// The short and extended sine polynomials share reduction and parity.
/// Cosine uses the same lane after subtracting the angle from pi/2.
pub fn sine_lane(input: f32, extended: bool) -> Option<f32> {
    use vector::{add, mul, sub};
    if !input.is_finite() {
        return None;
    }
    let quotient = mul(input, f32::from_bits(0x3ea2_f983));
    if !(-2147483648.0..2147483648.0).contains(&quotient) {
        return None;
    }
    let integer = quotient as i32;
    let reduced = sub(input, mul(cvt_s_w(integer), std::f32::consts::PI));
    let square = mul(reduced, reduced);
    let coefficients = [
        0x2f2e_c9d3,
        0xb2d7_2f34,
        0x3638_ef1b,
        0xb950_0d01,
        0x3c08_8889,
        0xbe2a_aaab,
        0x3f80_0000,
    ];
    let start = if extended { 0 } else { 2 };
    let mut value = f32::from_bits(coefficients[start]);
    for &bits in &coefficients[start + 1..] {
        value = add(mul(value, square), f32::from_bits(bits));
    }
    Some(mul(
        value,
        if integer & 1 == 0 { reduced } else { -reduced },
    ))
}

pub fn sincos_lanes(angle: f32, extended: bool) -> Option<[f32; 2]> {
    let complement = vector::sub(std::f32::consts::FRAC_PI_2, angle);
    Some([
        sine_lane(complement, extended)?,
        sine_lane(angle, extended)?,
    ])
}

/// Scalar conjugate over the squared length. The reciprocal is rounded
/// once, before applying it to each component.
pub fn quaternion_inverse(q: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = q.map(|v| mul_register(v, v));
    let norm = add_register(add_register(z, add_register(x, y)), w);
    let inverse = div_register(1., norm);
    [-q[0], -q[1], -q[2], q[3]].map(|lane| mul_register(lane, inverse))
}

/// Scalar accumulator order for the differential posture and key controllers.
pub fn quaternion_product(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    use self::{add_register as plus, mul_register as times};
    let axis = |i: usize, j: usize, k: usize| {
        let linear = plus(times(a[3], b[i]), times(b[3], a[i]));
        plus(plus(times(a[j], b[k]), linear), -times(a[k], b[j]))
    };
    let w = plus(
        plus(
            plus(times(a[3], b[3]), -times(a[0], b[0])),
            -times(a[1], b[1]),
        ),
        -times(a[2], b[2]),
    );
    [axis(0, 1, 2), axis(1, 2, 0), axis(2, 0, 1), w]
}
