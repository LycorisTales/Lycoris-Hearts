//! Motion-compensated prediction (ITU-T H.262 §7.6): half-sample
//! interpolation, frame and field prediction in frame pictures, chroma
//! vector derivation and bidirectional averaging.

use crate::frames::Frame;

/// A reference plane, or one field of it.
#[derive(Debug, Clone, Copy)]
struct Source<'a> {
    data: &'a [u8],
    /// Index of the first sample.
    offset: usize,
    stride: usize,
    width: usize,
    height: usize,
}

impl<'a> Source<'a> {
    /// The whole plane (`parity` `None`) or the field of that parity.
    fn plane(data: &'a [u8], width: usize, height: usize, parity: Option<usize>) -> Self {
        match parity {
            None => Self {
                data,
                offset: 0,
                stride: width,
                width,
                height,
            },
            Some(parity) => Self {
                data,
                offset: parity * width,
                stride: width * 2,
                width,
                height: height / 2,
            },
        }
    }
}

/// `W` x `h` prediction from `src` rows starting at `s`, into `dst` rows
/// starting at `d`, with the half-sample averages of §7.6.4. `AVG`
/// averages with the prediction already in `dst` (the second direction of
/// a bidirectional prediction).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn kernel<const W: usize, const HX: bool, const HY: bool, const AVG: bool>(
    dst: &mut [u8],
    mut d: usize,
    dst_stride: usize,
    src: &[u8],
    mut s: usize,
    src_stride: usize,
    h: usize,
) {
    let span = W + usize::from(HX);
    for _ in 0..h {
        let (Some(out), Some(r0)) = (dst.get_mut(d..d + W), src.get(s..s + span)) else {
            return;
        };
        let r1 = if HY {
            match src.get(s + src_stride..s + src_stride + span) {
                Some(row) => row,
                None => return,
            }
        } else {
            r0
        };
        for (i, out) in out.iter_mut().enumerate() {
            let a = u16::from(r0[i]);
            let p = match (HX, HY) {
                (false, false) => a,
                (true, false) => (a + u16::from(r0[i + 1]) + 1) >> 1,
                (false, true) => (a + u16::from(r1[i]) + 1) >> 1,
                (true, true) => {
                    (a + u16::from(r0[i + 1]) + u16::from(r1[i]) + u16::from(r1[i + 1]) + 2) >> 2
                }
            };
            *out = if AVG {
                ((u16::from(*out) + p + 1) >> 1) as u8
            } else {
                p as u8
            };
        }
        d += dst_stride;
        s += src_stride;
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch<const W: usize>(
    half: (bool, bool),
    average: bool,
    dst: &mut [u8],
    d: usize,
    dst_stride: usize,
    src: &[u8],
    s: usize,
    src_stride: usize,
    h: usize,
) {
    let k = match (half, average) {
        ((false, false), false) => kernel::<W, false, false, false>,
        ((true, false), false) => kernel::<W, true, false, false>,
        ((false, true), false) => kernel::<W, false, true, false>,
        ((true, true), false) => kernel::<W, true, true, false>,
        ((false, false), true) => kernel::<W, false, false, true>,
        ((true, false), true) => kernel::<W, true, false, true>,
        ((false, true), true) => kernel::<W, false, true, true>,
        ((true, true), true) => kernel::<W, true, true, true>,
    };
    k(dst, d, dst_stride, src, s, src_stride, h);
}

/// One `w` x `h` block (`w` 16 or 8) predicted with half-sample vector
/// `(vx, vy)` relative to sample `(x, y)` of `src`.
#[allow(clippy::too_many_arguments)]
fn predict_block(
    dst: &mut [u8],
    d: usize,
    dst_stride: usize,
    src: Source<'_>,
    x: i32,
    y: i32,
    (vx, vy): (i32, i32),
    w: usize,
    h: usize,
    average: bool,
) {
    let half = (vx & 1 != 0, vy & 1 != 0);
    let x = x + (vx >> 1);
    let y = y + (vy >> 1);
    let span_x = w + usize::from(half.0);
    let span_y = h + usize::from(half.1);
    let inside =
        x >= 0 && y >= 0 && x as usize + span_x <= src.width && y as usize + span_y <= src.height;
    if inside {
        let s = src.offset + y as usize * src.stride + x as usize;
        if w == 16 {
            dispatch::<16>(
                half, average, dst, d, dst_stride, src.data, s, src.stride, h,
            );
        } else {
            dispatch::<8>(
                half, average, dst, d, dst_stride, src.data, s, src.stride, h,
            );
        }
        return;
    }
    // Vectors may not leave the reference picture (§7.6.3.8), but a
    // damaged stream must not read out of bounds: replicate the edges.
    const PAD: usize = 17;
    let mut edge = [0_u8; PAD * PAD];
    let clamp = |value: i32, limit: usize| value.clamp(0, limit as i32 - 1) as usize;
    for j in 0..span_y {
        let row = src.offset + clamp(y + j as i32, src.height) * src.stride;
        for i in 0..span_x {
            edge[j * PAD + i] = src
                .data
                .get(row + clamp(x + i as i32, src.width))
                .copied()
                .unwrap_or(128);
        }
    }
    if w == 16 {
        dispatch::<16>(half, average, dst, d, dst_stride, &edge, 0, PAD, h);
    } else {
        dispatch::<8>(half, average, dst, d, dst_stride, &edge, 0, PAD, h);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionType {
    /// One vector for the whole macroblock (frame units).
    Frame,
    /// One vector per field of the macroblock, each from a selected
    /// reference field (field units vertically).
    Field,
}

/// The prediction of one direction for one macroblock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Motion {
    pub motion_type: MotionType,
    /// `vector[r]` as (horizontal, vertical) in half samples; `r` 1 is used
    /// only for field prediction.
    pub vectors: [(i32, i32); 2],
    /// `motion_vertical_field_select[r]`: true selects the bottom field.
    pub field_select: [bool; 2],
}

impl Motion {
    pub const ZERO: Self = Self {
        motion_type: MotionType::Frame,
        vectors: [(0, 0); 2],
        field_select: [false; 2],
    };
}

/// Chroma vector for 4:2:0 (§7.6.3.7): both components halved, rounding
/// toward zero.
const fn chroma((vx, vy): (i32, i32)) -> (i32, i32) {
    (vx / 2, vy / 2)
}

/// Predicts macroblock (`mbx`, `mby`) of a frame picture into `current`
/// from `reference`; `average` adds it as the second direction.
pub fn predict_macroblock(
    current: &mut [&mut [u8]; 3],
    reference: &Frame,
    mbx: usize,
    mby: usize,
    motion: &Motion,
    average: bool,
) {
    let width = reference.width();
    let height = reference.height();
    let (cw, ch) = (width / 2, height / 2);
    let planes = reference.planes();
    let (x, y) = ((mbx * 16) as i32, (mby * 16) as i32);
    let (cx, cy) = ((mbx * 8) as i32, (mby * 8) as i32);
    match motion.motion_type {
        MotionType::Frame => {
            let vector = motion.vectors[0];
            let d = mby * 16 * width + mbx * 16;
            let luma = Source::plane(planes[0], width, height, None);
            predict_block(current[0], d, width, luma, x, y, vector, 16, 16, average);
            let d = mby * 8 * cw + mbx * 8;
            for plane in 1..3 {
                let src = Source::plane(planes[plane], cw, ch, None);
                predict_block(
                    current[plane],
                    d,
                    cw,
                    src,
                    cx,
                    cy,
                    chroma(vector),
                    8,
                    8,
                    average,
                );
            }
        }
        MotionType::Field => {
            for r in 0..2 {
                let vector = motion.vectors[r];
                let parity = Some(usize::from(motion.field_select[r]));
                let d = (mby * 16 + r) * width + mbx * 16;
                let luma = Source::plane(planes[0], width, height, parity);
                predict_block(
                    current[0],
                    d,
                    width * 2,
                    luma,
                    x,
                    y / 2,
                    vector,
                    16,
                    8,
                    average,
                );
                let d = (mby * 8 + r) * cw + mbx * 8;
                for plane in 1..3 {
                    let src = Source::plane(planes[plane], cw, ch, parity);
                    let vector = chroma(vector);
                    predict_block(
                        current[plane],
                        d,
                        cw * 2,
                        src,
                        cx,
                        cy / 2,
                        vector,
                        8,
                        4,
                        average,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/motion/tests.rs"]
mod tests;
