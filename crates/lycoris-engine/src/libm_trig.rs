//! LIBM.A single-precision trigonometry as the USA build links it: `sinf`
//! 1214D0, `cosf` 1212F8, their kernels `__kernel_sinf` 120CD8 and
//! `__kernel_cosf` 120320, the argument reduction `__ieee754_rem_pio2f`
//! 11FEA0 with `__kernel_rem_pio2f` 120470, `floorf` 1213F8 and `scalbnf`
//! 108770, transcribed from the disassembly on EE COP1 arithmetic
//! (`fall_control::ee`). None of these routines divides or takes a root, so
//! their words do not depend on the `div.s` rounding model.
//!
//! Differences from the fdlibm source, all read in the USA build: no Inf/NaN
//! arms (an exponent-255 word is reduced like any other large argument), and
//! the constants are the words the build carries (for example `__kernel_sinf`
//! S6 0x2F2EC9D2 and the `PIo2` table 0x37D9FFFF..., chopped, not rounded).
//!
//! `asinf` is the libm `asinf` wrapper 121660 (a jump to `__ieee754_asinf`
//! 11ED18), with the |x| > 1 arm retail runs.

use crate::fall_control::ee;

const fn word(bits: u32) -> f32 {
    f32::from_bits(bits)
}

const HALF: f32 = 0.5;
const ONE: f32 = 1.0;
/// 0x14DAD0 / 0x14DB34: 256.0 and 0x14DB38: 2^-8.
const TWO8: f32 = word(0x4380_0000);
const TWON8: f32 = word(0x3b80_0000);
/// The `huge` word floorf and scalbnf load (0x7149F2C9) and scalbnf's `tiny`.
const HUGE: f32 = word(0x7149_f2c9);
const TINY: f32 = word(0x0da2_425f);

/// `two_over_pi` 14D730 (198 words, 8 bits each), the `ipio2` table
/// `__ieee754_rem_pio2f` hands to `__kernel_rem_pio2f` (12013C: 0x14D730).
const IPIO2: [i32; 198] = [
    0xA2, 0xF9, 0x83, 0x6E, 0x4E, 0x44, 0x15, 0x29, 0xFC, 0x27, 0x57, 0xD1, 0xF5, 0x34, 0xDD, 0xC0,
    0xDB, 0x62, 0x95, 0x99, 0x3C, 0x43, 0x90, 0x41, 0xFE, 0x51, 0x63, 0xAB, 0xDE, 0xBB, 0xC5, 0x61,
    0xB7, 0x24, 0x6E, 0x3A, 0x42, 0x4D, 0xD2, 0xE0, 0x06, 0x49, 0x2E, 0xEA, 0x09, 0xD1, 0x92, 0x1C,
    0xFE, 0x1D, 0xEB, 0x1C, 0xB1, 0x29, 0xA7, 0x3E, 0xE8, 0x82, 0x35, 0xF5, 0x2E, 0xBB, 0x44, 0x84,
    0xE9, 0x9C, 0x70, 0x26, 0xB4, 0x5F, 0x7E, 0x41, 0x39, 0x91, 0xD6, 0x39, 0x83, 0x53, 0x39, 0xF4,
    0x9C, 0x84, 0x5F, 0x8B, 0xBD, 0xF9, 0x28, 0x3B, 0x1F, 0xF8, 0x97, 0xFF, 0xDE, 0x05, 0x98, 0x0F,
    0xEF, 0x2F, 0x11, 0x8B, 0x5A, 0x0A, 0x6D, 0x1F, 0x6D, 0x36, 0x7E, 0xCF, 0x27, 0xCB, 0x09, 0xB7,
    0x4F, 0x46, 0x3F, 0x66, 0x9E, 0x5F, 0xEA, 0x2D, 0x75, 0x27, 0xBA, 0xC7, 0xEB, 0xE5, 0xF1, 0x7B,
    0x3D, 0x07, 0x39, 0xF7, 0x8A, 0x52, 0x92, 0xEA, 0x6B, 0xFB, 0x5F, 0xB1, 0x1F, 0x8D, 0x5D, 0x08,
    0x56, 0x03, 0x30, 0x46, 0xFC, 0x7B, 0x6B, 0xAB, 0xF0, 0xCF, 0xBC, 0x20, 0x9A, 0xF4, 0x36, 0x1D,
    0xA9, 0xE3, 0x91, 0x61, 0x5E, 0xE6, 0x1B, 0x08, 0x65, 0x99, 0x85, 0x5F, 0x14, 0xA0, 0x68, 0x40,
    0x8D, 0xFF, 0xD8, 0x80, 0x4D, 0x73, 0x27, 0x31, 0x06, 0x06, 0x15, 0x56, 0xCA, 0x73, 0xA8, 0xC9,
    0x60, 0xE2, 0x7B, 0xC0, 0x8C, 0x6B,
];

/// The word `__ieee754_rem_pio2f` compares against for quotient n
/// (12005C..12006C: `lw` at 0x14DA44 + 4n): `npio2_hw[n - 1]` (14DA48) for
/// n >= 1, and for n = 0 the last `two_over_pi` word 0x6B, which no masked
/// argument equals.
const NPIO2_HW_FROM_14DA44: [u32; 32] = [
    0x0000_006B,
    0x3FC9_0F00,
    0x4049_0F00,
    0x4096_CB00,
    0x40C9_0F00,
    0x40FB_5300,
    0x4116_CB00,
    0x412F_ED00,
    0x4149_0F00,
    0x4162_3100,
    0x417B_5300,
    0x418A_3A00,
    0x4196_CB00,
    0x41A3_5C00,
    0x41AF_ED00,
    0x41BC_7E00,
    0x41C9_0F00,
    0x41D5_A000,
    0x41E2_3100,
    0x41EE_C200,
    0x41FB_5300,
    0x4203_F200,
    0x420A_3A00,
    0x4210_8300,
    0x4216_CB00,
    0x421D_1400,
    0x4223_5C00,
    0x4229_A500,
    0x422F_ED00,
    0x4236_3600,
    0x423C_7E00,
    0x4242_C700,
];

/// `PIo2` 14DB00 as the build stores it.
const PIO2: [u32; 11] = [
    0x3FC9_0000,
    0x39F0_0000,
    0x37D9_FFFF,
    0x33A2_0000,
    0x2E83_FFFF,
    0x2B4F_FFFF,
    0x27C1_FFFF,
    0x22CF_FFFF,
    0x1FC4_0000,
    0x1BC5_FFFF,
    0x1744_0000,
];

/// The rem_pio2f split constants (14DAD4..14DAEC).
const INVPIO2: f32 = word(0x3F22_F984);
const PIO2_1: f32 = word(0x3FC9_0F80);
const PIO2_1T: f32 = word(0x3735_4442);
const PIO2_2: f32 = word(0x3735_43FF);
const PIO2_2T: f32 = word(0x2E85_A308);
const PIO2_3: f32 = word(0x2E85_A300);
const PIO2_3T: f32 = word(0x248D_3131);

/// copysignf 108730: `magnitude` with the sign bit of `sign`.
fn copysignf(magnitude: f32, sign: f32) -> f32 {
    f32::from_bits((magnitude.to_bits() & 0x7fff_ffff) | (sign.to_bits() & 0x8000_0000))
}

/// scalbnf 108770 (libg.a): a zero or denormal word is returned, an exponent
/// past 254 is copysign(huge, x) * huge, a non-positive one is that overflow
/// when n > 50000 and copysign(tiny, x) * tiny otherwise.
fn scalbnf(x: f32, n: i32) -> f32 {
    let hx = x.to_bits();
    let ix = hx & 0x7fff_ffff;
    if ix <= 0x7f_ffff {
        return x;
    }
    let k = (ix >> 23) as i32 + n;
    if k >= 0x100 {
        return ee::mul(copysignf(HUGE, x), HUGE);
    }
    if k > 0 {
        return f32::from_bits((hx & 0x807f_ffff) | ((k as u32) << 23));
    }
    if n > 50_000 {
        ee::mul(copysignf(HUGE, x), HUGE)
    } else {
        ee::mul(copysignf(TINY, x), TINY)
    }
}

/// floorf 1213F8: no Inf/NaN arm (an exponent of 23 or more returns x), the
/// `huge + x > 0` inexact tests as `add.s`/`c.lt.s`.
fn floorf(x: f32) -> f32 {
    let mut i0 = x.to_bits() as i32;
    let ix = x.to_bits() & 0x7fff_ffff;
    let j0 = (ix >> 23) as i32 - 0x7f;
    if j0 >= 23 {
        return x;
    }
    if j0 < 0 {
        // 121428..121468.
        if ee::lt(0.0, ee::add(x, HUGE)) {
            if i0 >= 0 {
                i0 = 0;
            } else if ix > 0x7f_ffff {
                i0 = 0xbf80_0000_u32 as i32;
            }
        }
        return f32::from_bits(i0 as u32);
    }
    // 121470..1214BC.
    let i = 0x7f_ffff_i32 >> j0;
    if i0 & i == 0 {
        return x;
    }
    if ee::lt(0.0, ee::add(x, HUGE)) {
        if i0 < 0 {
            i0 = i0.wrapping_add(0x80_0000 >> j0);
        }
        i0 &= !i;
    }
    f32::from_bits(i0 as u32)
}

/// __kernel_sinf 120CD8: sin(x + y) for |x| <= pi/4, `iy` 0 when y is zero.
fn kernel_sinf(x: f32, y: f32, iy: i32) -> f32 {
    let ix = x.to_bits() & 0x7fff_ffff;
    // 120CEC..120D14: |x| < 2^-27 and (int)x == 0 returns x.
    if ix <= 0x31ff_ffff && ee::cvt_w_s(x) == 0 {
        return x;
    }
    let z = ee::mul(x, x);
    // 120D1C..120D7C: r = S2 + z*(S3 + z*(S4 + z*(S5 + z*S6))).
    let mut r = ee::add(ee::mul(z, word(0x2F2E_C9D2)), word(0xB2D7_2F34));
    r = ee::add(ee::mul(z, r), word(0x3638_EF1A));
    r = ee::add(ee::mul(z, r), word(0xB950_0D01));
    r = ee::add(ee::mul(z, r), word(0x3C08_8889));
    let v = ee::mul(z, x);
    const S1: f32 = word(0xBE2A_AAAA);
    if iy == 0 {
        // 120D80..120D9C: x + v*(S1 + z*r).
        return ee::add(x, ee::mul(v, ee::add(ee::mul(z, r), S1)));
    }
    // 120DA0..120DD0: x - ((z*(half*y - v*r) - y) - v*S1).
    let inner = ee::sub(ee::mul(y, HALF), ee::mul(v, r));
    ee::sub(x, ee::sub(ee::sub(ee::mul(z, inner), y), ee::mul(v, S1)))
}

/// __kernel_cosf 120320: cos(x + y) for |x| <= pi/4.
fn kernel_cosf(x: f32, y: f32) -> f32 {
    let ix = x.to_bits() & 0x7fff_ffff;
    // 120334..120368: |x| < 2^-27 and (int)x == 0 returns 1.
    if ix <= 0x31ff_ffff && ee::cvt_w_s(x) == 0 {
        return ONE;
    }
    let z = ee::mul(x, x);
    // 120370..1203E8: r = z*(C1 + z*(C2 + z*(C3 + z*(C4 + z*(C5 + z*C6))))).
    let mut r = ee::add(ee::mul(z, word(0xAD47_D74E)), word(0x310F_74F5));
    for bits in [0xB493_F27B, 0x37D0_0D00, 0xBAB6_0B60, 0x3D2A_AAAA] {
        r = ee::add(ee::mul(z, r), word(bits));
    }
    let r = ee::mul(z, r);
    if ix <= 0x3e99_9999 {
        // 1203EC..120414: 1 - (z*half - (z*r - x*y)).
        return ee::sub(
            ONE,
            ee::sub(ee::mul(z, HALF), ee::sub(ee::mul(z, r), ee::mul(x, y))),
        );
    }
    // 120418..120464: qx is 0.28125 past 0x3F480000, else x/4 by exponent.
    let qx = if ix > 0x3f48_0000 {
        word(0x3E90_0000)
    } else {
        f32::from_bits(ix - 0x0100_0000)
    };
    let hz = ee::sub(ee::mul(z, HALF), qx);
    let a = ee::sub(ONE, qx);
    ee::sub(a, ee::sub(hz, ee::sub(ee::mul(z, r), ee::mul(x, y))))
}

/// __kernel_rem_pio2f 120470 with prec 2 (`jk` = init_jk[2] = 9, 14DAF8):
/// returns (n & 7, y0, y1) for the 8-bit chunks `x` and exponent `e0`.
fn kernel_rem_pio2f(x: &[f32], e0: i32) -> (i32, f32, f32) {
    const JK: usize = 9;
    const JP: usize = JK;
    let jx = x.len() - 1;
    // 120470..120498: jv = (e0 - 3) / 8 toward zero, at least 0.
    let jv = ((e0 - 3) / 8).max(0);
    let mut q0 = e0 - 8 * (jv + 1);
    let jv = jv as usize;
    let mut f = [0f32; 20];
    let mut q = [0f32; 20];
    let mut fq = [0f32; 20];
    let mut iq = [0i32; 20];
    let ipio2 = |index: usize| ee::cvt_s_w(IPIO2[index]);
    // 1204F0..12052C: f[i] = ipio2[jv - jx + i] (0 below the table).
    for (i, slot) in f.iter_mut().enumerate().take(jx + JK + 1) {
        let j = jv as i32 - jx as i32 + i as i32;
        *slot = if j < 0 { 0.0 } else { ipio2(j as usize) };
    }
    let dot = |f: &[f32; 20], i: usize| {
        let mut fw = 0.0;
        for (j, xj) in x.iter().enumerate() {
            fw = ee::add(fw, ee::mul(*xj, f[jx + i - j]));
        }
        fw
    };
    // 120530..12059C.
    for (i, slot) in q.iter_mut().enumerate().take(JK + 1) {
        *slot = dot(&f, i);
    }
    let mut jz = JK;
    let (mut z, n, ih) = loop {
        // 1205A4..120610: distil q[] into iq[] in reverse.
        let mut z = q[jz];
        let mut i = 0;
        let mut j = jz;
        while j > 0 {
            let fw = ee::cvt_s_w(ee::cvt_w_s(ee::mul(z, TWON8)));
            iq[i] = ee::cvt_w_s(ee::sub(z, ee::mul(fw, TWO8)));
            z = ee::add(q[j - 1], fw);
            i += 1;
            j -= 1;
        }
        // 120614..12065C.
        z = scalbnf(z, q0);
        z = ee::sub(z, ee::mul(floorf(ee::mul(z, 0.125)), 8.0));
        let mut n = ee::cvt_w_s(z);
        z = ee::sub(z, ee::cvt_s_w(n));
        // 120658..1206C0.
        let mut ih = 0;
        if q0 > 0 {
            let i = iq[jz - 1] >> (8 - q0);
            n = n.wrapping_add(i);
            iq[jz - 1] -= i << (8 - q0);
            ih = iq[jz - 1] >> (7 - q0);
        } else if q0 == 0 {
            ih = iq[jz - 1] >> 8;
        } else if ee::le(HALF, z) {
            ih = 2;
        }
        // 1206C4..12078C.
        if ih > 0 {
            n = n.wrapping_add(1);
            let mut carry = 0;
            for slot in iq.iter_mut().take(jz) {
                let j = *slot;
                if carry == 0 {
                    if j != 0 {
                        carry = 1;
                        *slot = 0x100 - j;
                    }
                } else {
                    *slot = 0xff - j;
                }
            }
            match q0 {
                1 => iq[jz - 1] &= 0x7f,
                2 => iq[jz - 1] &= 0x3f,
                _ => {}
            }
            if ih == 2 {
                z = ee::sub(ONE, z);
                if carry != 0 {
                    z = ee::sub(z, scalbnf(ONE, q0));
                }
            }
        }
        // 120790..1208D0: recompute with more terms when every chunk is 0.
        if ee::eq(z, 0.0) {
            let mut j = 0;
            for slot in &iq[JK..jz] {
                j |= *slot;
            }
            if j == 0 {
                let mut k = 1;
                while iq[JK - k] == 0 {
                    k += 1;
                }
                for i in jz + 1..=jz + k {
                    f[jx + i] = ipio2(jv + i);
                    q[i] = dot(&f, i);
                }
                jz += k;
                continue;
            }
        }
        break (z, n, ih);
    };
    // 1208D8..1209A4: chop zero terms, or split z into 8-bit chunks.
    if ee::eq(z, 0.0) {
        jz -= 1;
        q0 -= 8;
        while iq[jz] == 0 {
            jz -= 1;
            q0 -= 8;
        }
    } else {
        z = scalbnf(z, -q0);
        if ee::le(TWO8, z) {
            let fw = ee::cvt_s_w(ee::cvt_w_s(ee::mul(z, TWON8)));
            iq[jz] = ee::cvt_w_s(ee::sub(z, ee::mul(fw, TWO8)));
            jz += 1;
            q0 += 8;
            iq[jz] = ee::cvt_w_s(fw);
        } else {
            iq[jz] = ee::cvt_w_s(z);
        }
    }
    // 1209A8..1209FC.
    let mut fw = scalbnf(ONE, q0);
    for i in (0..=jz).rev() {
        q[i] = ee::mul(fw, ee::cvt_s_w(iq[i]));
        fw = ee::mul(fw, TWON8);
    }
    // 120A04..120A94: fq[jz - i] = sum PIo2[k] * q[i + k].
    for i in (0..=jz).rev() {
        let mut fw = 0.0;
        let mut k = 0;
        while k <= JP && k <= jz - i {
            fw = ee::add(fw, ee::mul(word(PIO2[k]), q[i + k]));
            k += 1;
        }
        fq[jz - i] = fw;
    }
    // 120B20..120BA4 (prec 2).
    let mut fw = 0.0;
    for value in fq[..=jz].iter().rev() {
        fw = ee::add(fw, *value);
    }
    let y0 = if ih == 0 { fw } else { ee::neg(fw) };
    let mut fw = ee::sub(fq[0], fw);
    for value in &fq[1..=jz] {
        fw = ee::add(fw, *value);
    }
    let y1 = if ih == 0 { fw } else { ee::neg(fw) };
    (n & 7, y0, y1)
}

/// __ieee754_rem_pio2f 11FEA0: (n, y0, y1) with x = n*pi/2 + (y0 + y1).
fn rem_pio2f(x: f32) -> (i32, f32, f32) {
    let hx = x.to_bits() as i32;
    let ix = hx & 0x7fff_ffff;
    if ix <= 0x3f49_0fd8 {
        return (0, x, 0.0);
    }
    if ix <= 0x4016_cbe3 {
        // 11FF04..11FFE4: |x| < 3pi/4, one subtraction of pi/2.
        let near_pio2 = ix & !0xf == 0x3fc9_0fd0;
        if hx > 0 {
            let mut z = ee::sub(x, PIO2_1);
            let tail = if near_pio2 {
                z = ee::sub(z, PIO2_2);
                PIO2_2T
            } else {
                PIO2_1T
            };
            let y0 = ee::sub(z, tail);
            return (1, y0, ee::sub(ee::sub(z, y0), tail));
        }
        let mut z = ee::add(x, PIO2_1);
        let tail = if near_pio2 {
            z = ee::add(z, PIO2_2);
            PIO2_2T
        } else {
            PIO2_1T
        };
        let y0 = ee::add(z, tail);
        return (-1, y0, ee::add(ee::sub(z, y0), tail));
    }
    if ix <= 0x4349_0f80 {
        // 11FFF8..120174: |x| ~<= 2^7 pi/2, medium size.
        let t = f32::from_bits(ix as u32);
        let n = ee::cvt_w_s(ee::add(ee::mul(t, INVPIO2), HALF));
        let fn_ = ee::cvt_s_w(n);
        let mut r = ee::sub(t, ee::mul(fn_, PIO2_1));
        let mut w = ee::mul(fn_, PIO2_1T);
        let mut y0 = ee::sub(r, w);
        let quick = n < 32 && (ix as u32 & 0xffff_ff00) != NPIO2_HW_FROM_14DA44[n as usize];
        if !quick {
            let j = ix >> 23;
            let exponent = |value: f32| ((value.to_bits() >> 23) & 0xff) as i32;
            if j - exponent(y0) >= 9 {
                // 1200B4..1200EC: second iteration, 33+53 bit pi.
                let t = r;
                w = ee::mul(fn_, PIO2_2);
                r = ee::sub(t, w);
                w = ee::sub(ee::mul(fn_, PIO2_2T), ee::sub(ee::sub(t, r), w));
                y0 = ee::sub(r, w);
                if j - exponent(y0) >= 26 {
                    // 120110..120148: third iteration.
                    let t = r;
                    w = ee::mul(fn_, PIO2_3);
                    r = ee::sub(t, w);
                    w = ee::sub(ee::mul(fn_, PIO2_3T), ee::sub(ee::sub(t, r), w));
                    y0 = ee::sub(r, w);
                }
            }
        }
        let y1 = ee::sub(ee::sub(r, y0), w);
        if hx < 0 {
            return (n.wrapping_neg(), ee::neg(y0), ee::neg(y1));
        }
        return (n, y0, y1);
    }
    // 120178..120234: large argument (exponent-255 words included, no NaN
    // arm): three 8-bit chunks of x scaled by 2^-e0.
    let e0 = (ix >> 23) - 134;
    let mut z = f32::from_bits((ix - (e0 << 23)) as u32);
    let mut tx = [0f32; 3];
    for chunk in tx.iter_mut().take(2) {
        *chunk = ee::cvt_s_w(ee::cvt_w_s(z));
        z = ee::mul(ee::sub(z, *chunk), TWO8);
    }
    tx[2] = z;
    let mut nx = 3;
    while nx > 1 && ee::eq(tx[nx - 1], 0.0) {
        nx -= 1;
    }
    let (n, y0, y1) = kernel_rem_pio2f(&tx[..nx], e0);
    if hx < 0 {
        return (n.wrapping_neg(), ee::neg(y0), ee::neg(y1));
    }
    (n, y0, y1)
}

/// sinf 1214D0.
#[must_use]
pub fn sinf(x: f32) -> f32 {
    if x.to_bits() & 0x7fff_ffff <= 0x3f49_0fd8 {
        return kernel_sinf(x, 0.0, 0);
    }
    let (n, y0, y1) = rem_pio2f(x);
    match n & 3 {
        0 => kernel_sinf(y0, y1, 1),
        1 => kernel_cosf(y0, y1),
        2 => ee::neg(kernel_sinf(y0, y1, 1)),
        _ => ee::neg(kernel_cosf(y0, y1)),
    }
}

/// cosf 1212F8.
#[must_use]
pub fn cosf(x: f32) -> f32 {
    if x.to_bits() & 0x7fff_ffff <= 0x3f49_0fd8 {
        return kernel_cosf(x, 0.0);
    }
    let (n, y0, y1) = rem_pio2f(x);
    match n & 3 {
        0 => kernel_cosf(y0, y1),
        1 => ee::neg(kernel_sinf(y0, y1, 1)),
        2 => ee::neg(kernel_cosf(y0, y1)),
        _ => kernel_sinf(y0, y1, 1),
    }
}

/// The EE register word (x - x) / (x - x) of `__ieee754_asinf`'s |x| > 1 arm
/// (11ED84..11ED90): `sub.s` gives +0 and `div.s` 0 / 0 gives +Fmax,
/// 0x7FFFFFFF, an exponent-255 word.
pub const ASINF_OUT_OF_RANGE: u32 = 0x7fff_ffff;

/// asinf 121660 (`j __ieee754_asinf` 11ED18), unclamped: |x| <= 1 is
/// `particles::frame::sdk_asin` (the same routine); |x| > 1 returns
/// [`ASINF_OUT_OF_RANGE`] as the word the EE register holds. Callers that
/// continue in host arithmetic map it with [`held`].
#[must_use]
pub fn asinf(x: f32) -> f32 {
    if x.to_bits() & 0x7fff_ffff > 0x3f80_0000 {
        let zero = ee::sub(x, x);
        return ee::div(zero, zero);
    }
    crate::particles::frame::sdk_asin(x)
}

/// An EE register word the host continues with: an exponent-255 word
/// (1.f x 2^128) is held as the host's finite maximum of its sign, as the
/// port does wherever an EE Fmax result feeds host code.
#[must_use]
pub fn held(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 != 0x7f80_0000 {
        value
    } else if value.to_bits() & 0x8000_0000 == 0 {
        f32::MAX
    } else {
        -f32::MAX
    }
}

#[cfg(test)]
#[path = "../tests/unit/libm_trig/tests.rs"]
mod tests;
