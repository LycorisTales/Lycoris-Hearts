//! 8x8 inverse DCT (ITU-T H.262 §7.5 and Annex A), accurate to IEEE
//! 1180-1990.
//!
//! The transform is separable: rows, then columns, each an 8-point IDCT
//! split into its even and odd halves. Constants are `cos(kπ/16) / 2`
//! scaled by 2^16 and products are accumulated in 64 bits, so the only
//! rounding is the final one. That keeps the result within the standard's
//! error bounds with a wide margin.

/// `cos(k·π/16) / 2 · 2^16`, rounded, for k = 1..=7.
const C1: i64 = 32138;
const C2: i64 = 30274;
const C3: i64 = 27246;
const C4: i64 = 23170;
const C5: i64 = 18205;
const C6: i64 = 12540;
const C7: i64 = 6393;

/// Fractional bits after both passes.
const SHIFT: u32 = 32;

/// One 8-point IDCT of `x` (scaled by 2^16 per pass).
#[inline(always)]
fn idct8(x: [i64; 8]) -> [i64; 8] {
    let a0 = (x[0] + x[4]) * C4;
    let a1 = (x[0] - x[4]) * C4;
    let p = x[2] * C2 + x[6] * C6;
    let q = x[2] * C6 - x[6] * C2;
    let e = [a0 + p, a1 + q, a1 - q, a0 - p];
    let o = [
        x[1] * C1 + x[3] * C3 + x[5] * C5 + x[7] * C7,
        x[1] * C3 - x[3] * C7 - x[5] * C1 - x[7] * C5,
        x[1] * C5 - x[3] * C1 + x[5] * C7 + x[7] * C3,
        x[1] * C7 - x[3] * C5 + x[5] * C3 - x[7] * C1,
    ];
    [
        e[0] + o[0],
        e[1] + o[1],
        e[2] + o[2],
        e[3] + o[3],
        e[3] - o[3],
        e[2] - o[2],
        e[1] - o[1],
        e[0] - o[0],
    ]
}

/// Transforms `block` (coefficients `F[v][u]` in raster order, each within
/// the saturated range -2048..=2047) into samples `f[y][x]` in place,
/// rounded to the nearest integer.
pub fn idct(block: &mut [i32; 64]) {
    let mut rows = [[0_i64; 8]; 8];
    for (row, out) in block.as_chunks::<8>().0.iter().zip(&mut rows) {
        let x: [i64; 8] = std::array::from_fn(|u| i64::from(row[u]));
        if x[1..].iter().all(|&value| value == 0) {
            // Only the row's DC term: a constant row (often all zero).
            *out = [x[0] * C4; 8];
        } else {
            *out = idct8(x);
        }
    }
    let round = 1_i64 << (SHIFT - 1);
    for column in 0..8 {
        let y = idct8(std::array::from_fn(|v| rows[v][column]));
        for (v, value) in y.into_iter().enumerate() {
            block[v * 8 + column] = ((value + round) >> SHIFT) as i32;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/idct/tests.rs"]
mod tests;
