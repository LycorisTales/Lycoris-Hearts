//! The shape tails: one shape drawn again and again along the part's recent
//! path, from the newest position back, each copy smaller, closer to the
//! next and fading toward a second colour.
//!
//! KeShpTail2X (variable 0): sample count, newest sample, the animation's
//! tick counter, frame and frame shown, then the samples from +0x10. Its two
//! colours come from the record.
//!
//! KeShpTail3X (variable 0): two colours with their rates and
//! accelerations (4.7 fixed), 28 samples from +0x30, a tick clock at
//! +0x1f0, a random seed at +0x1f8 and the newest sample at +0x1fa. Each
//! copy takes its size, frame and turn from a sequence the seed starts.
//!
//! Both read the Color block of variable 1 for the alpha scale and the
//! depth matrix of variable 3 when the record asks for it.

use crate::Error;
use crate::math::{self, IDENTITY, Mat4, Vec4};
use crate::programs::Ctx;
use crate::shape::{
    self, NO_SHAPE, SHAPE_DEPTH_WRITE, SHAPE_FOG, SHAPE_NO_DEPTH_TEST, SHAPE_SORTED, ShapeDraw,
    ShapeParams,
};
use crate::vm::DrawRequest;

const SAMPLES3: usize = 28;

fn get4(cx: &mut Ctx, at: usize) -> Result<Vec4, Error> {
    Ok([
        cx.get_f32(at)?,
        cx.get_f32(at + 4)?,
        cx.get_f32(at + 8)?,
        cx.get_f32(at + 12)?,
    ])
}

fn put4(cx: &mut Ctx, at: usize, v: Vec4) -> Result<(), Error> {
    for (k, x) in v.iter().enumerate() {
        cx.set_f32(at + 4 * k, *x)?;
    }
    Ok(())
}

fn sub4(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

/// (x*x + y*y) + z*z, square-rooted.
fn length(v: Vec4) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// The part's position, in world space when `world` is set.
fn position(cx: &Ctx, world: bool) -> Vec4 {
    if world {
        let mut p = math::apply(&cx.frames.world, &cx.part.local[3]);
        p[3] = 1.0;
        p
    } else {
        cx.part.local[3]
    }
}

fn shape_of(cx: &Ctx) -> Result<usize, Error> {
    let id = cx.rec_i32(4)?;
    shape::shape_index(cx.shapes, id).ok_or_else(|| Error::new(format!("shape {id} missing")))
}

/// Shape draw flags and the depth matrix from the record's switch bytes.
fn flags(cx: &mut Ctx, at: [usize; 5]) -> Result<(u16, Option<Mat4>), Error> {
    let [fog, unported, depth, unsorted, no_depth_test] = at;
    let mut f = if cx.rec_u8(unsorted)? == 0 {
        SHAPE_SORTED
    } else {
        0
    };
    if cx.rec_u8(no_depth_test)? == 1 {
        f |= SHAPE_NO_DEPTH_TEST;
    }
    if cx.rec_u8(fog)? != 0 {
        f |= SHAPE_FOG;
    }
    if cx.rec_u8(unported)? != 0 {
        f |= 0x400;
    }
    let depth = if cx.rec_u8(depth)? != 0 {
        Some(cx.read_mat(cx.var(3)?)?)
    } else {
        None
    };
    Ok((f, depth))
}

/// The alpha scale of the Color block in variable 1.
fn alpha_scale(cx: &mut Ctx) -> Result<f32, Error> {
    let o = cx.var(1)? + 0xb;
    Ok(cx.st(o, 1)?[0] as f32 * (1.0 / 128.0))
}

fn rgba(c: Vec4) -> [u8; 4] {
    c.map(|x| x as i32 as u8)
}

/// One copy of the shape through `matrix`. `Ok(false)` when its flags ask
/// for a draw path that is not ported.
fn draw_copy(cx: &mut Ctx, si: usize, frame: usize, params: &ShapeParams) -> Result<bool, Error> {
    let Some(f) = cx.shapes[si].frames.get(frame) else {
        return Err(Error::new(format!("shape {si} has no frame {frame}")));
    };
    let Some(quads) = shape::draw_frame(f, params, cx.monochrome) else {
        return Ok(false);
    };
    cx.draws.push(DrawRequest::Shape(ShapeDraw {
        shape: si,
        frame,
        quads,
        depth_test: params.flags & SHAPE_NO_DEPTH_TEST == 0,
        depth_write: params.flags & SHAPE_DEPTH_WRITE != 0,
        fog: params.flags & SHAPE_FOG != 0,
        alpha_test: true,
        depth_bias: 0.0,
        origin_depth: 0.0,
    }));
    Ok(true)
}

/// Where the next copy goes along the samples: walking from the newest
/// back, `gap` past the last copy.
struct Walk {
    /// Newest sample, where the walk gives up when it comes round again.
    start: usize,
    /// Sample count less one (the index that wraps to 0).
    last: usize,
    next: usize,
    seg_start: Vec4,
    seg_end: Vec4,
    dir: Vec4,
    seg_len: f32,
    /// Distance from the last copy to the segment's end.
    left: f32,
    /// Distance from the segment's start to the next copy.
    offset: f32,
}

impl Walk {
    /// `None` when the samples run out before the gap is covered.
    fn step(&mut self, cx: &mut Ctx, base: usize, gap: f32) -> Result<Option<Vec4>, Error> {
        while !(gap <= self.left) {
            self.next = if self.next == self.last {
                0
            } else {
                self.next + 1
            };
            if self.next == self.start {
                return Ok(None);
            }
            self.seg_start = self.seg_end;
            self.seg_end = get4(cx, base + 16 * self.next)?;
            self.dir = sub4(self.seg_end, self.seg_start);
            self.offset -= self.seg_len;
            self.seg_len = length(self.dir);
            self.left += self.seg_len;
        }
        let t = self.offset / self.seg_len;
        let d = math::scale4(&self.dir, t);
        let p = [
            self.seg_start[0] + d[0],
            self.seg_start[1] + d[1],
            self.seg_start[2] + d[2],
            self.seg_start[3] + d[3],
        ];
        self.offset += gap;
        self.left -= gap;
        Ok(Some(p))
    }
}

/// The first segment, from the newest sample `start` to the one after it.
fn first_segment(
    cx: &mut Ctx,
    base: usize,
    start: usize,
    last: usize,
    gap: f32,
) -> Result<(Vec4, Walk), Error> {
    let pos = get4(cx, base + 16 * start)?;
    let next = if start == last { 0 } else { start + 1 };
    let seg_end = get4(cx, base + 16 * next)?;
    let dir = sub4(seg_end, pos);
    let seg_len = length(dir);
    Ok((
        pos,
        Walk {
            start,
            last,
            next,
            seg_start: pos,
            seg_end,
            dir,
            seg_len,
            left: seg_len,
            offset: gap,
        },
    ))
}

pub(crate) fn construct2(cx: &mut Ctx) -> Result<(), Error> {
    let o = cx.var(0)?;
    let s = cx.st(o, 8)?;
    s[0] = 31;
    s[1..].fill(0);
    Ok(())
}

/// Records the position as the newest sample (all samples on the first
/// tick) and steps the shape animation.
pub(crate) fn calc2(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let o = cx.var(0)?;
    let world = cx.rec_u8(0x26)? != 0;
    if cx.part.frame == 0 && !cx.part.looped {
        let mut p = position(cx, world);
        p[3] = 1.0;
        let n = cx.st(o, 1)?[0] as usize;
        for k in 0..n {
            put4(cx, o + 0x10 + 16 * k, p)?;
        }
    }
    let mut idx = cx.st(o + 1, 1)?[0];
    if idx == 0 {
        idx = cx.st(o, 1)?[0];
    }
    let idx = idx.wrapping_sub(1);
    cx.st(o + 1, 1)?[0] = idx;
    let at = o + 0x10 + 16 * idx as usize;
    let p = position(cx, world);
    if world {
        put4(cx, at, p)?;
    } else {
        for k in 0..3 {
            cx.set_f32(at + 4 * k, p[k])?;
        }
    }

    let si = shape_of(cx)?;
    let frame = cx.get_u16(o + 4)?;
    let cnt = cx.get_u16(o + 2)?;
    cx.set_u16(o + 6, frame)?;
    let (wait, flag) = cx.shapes[si]
        .frames
        .get(frame as usize)
        .map(|f| (f.wait, f.seq_flag))
        .ok_or_else(|| Error::new(format!("shape {si} has no frame {frame}")))?;
    let cnt = cnt.wrapping_add(cx.rec_u16(8)?);
    cx.set_u16(o + 2, cnt)?;
    if (cnt as i32) < wait as i32 {
        return Ok(());
    }
    cx.set_u16(o + 2, cnt.wrapping_sub(wait as u16))?;
    let next = frame.wrapping_add(1);
    cx.set_u16(o + 4, next)?;
    if (next as i32) < cx.shapes[si].seq_count as i32 {
        return Ok(());
    }
    cx.set_u16(o + 2, 0)?;
    cx.set_u16(o + 4, if flag & 0x80 != 0 { 0 } else { frame })
}

pub(crate) fn draw2(cx: &mut Ctx) -> Result<bool, Error> {
    if cx.rec_i32(4)? == NO_SHAPE {
        return Ok(true);
    }
    let si = shape_of(cx)?;
    let o = cx.var(0)?;
    let a = alpha_scale(cx)?;
    let byte = |cx: &Ctx, k: usize| cx.rec_u8(k).map(|b| b as f32);
    let c0 = [
        byte(cx, 0x14)?,
        byte(cx, 0x15)?,
        byte(cx, 0x16)?,
        byte(cx, 0x17)? * a,
    ];
    let c1 = [
        byte(cx, 0x18)?,
        byte(cx, 0x19)?,
        byte(cx, 0x1a)?,
        byte(cx, 0x1b)? * a,
    ];
    let mut count = cx.rec_u16(0x20)? as i32 - 1;
    let steps = count as f32;
    let q = 1.0 / steps;
    let step = sub4(c0, c1).map(|x| x * q);
    let (flags, depth) = flags(cx, [0x23, 0x24, 0x25, 0x27, 0x28])?;
    let frame = cx.get_u16(o + 6)? as usize;
    let local = cx.part.local;
    let world = cx.rec_u8(0x26)? != 0;
    let view = if world {
        cx.frames.view
    } else {
        cx.frames.world_view
    };
    let proj = cx.frames.proj;
    let scale = cx.frames.scale;

    let mut size = cx.rec_f32(0xc)?;
    let shrink = (size - cx.rec_f32(0x10)?) / steps;
    let mut gap = cx.rec_f32(0x1c)?;
    let gap_shrink = gap * (shrink / size);
    if gap == 0.0 {
        count = -1;
    }
    let n = cx.st(o, 1)?[0] as usize;
    let start = cx.st(o + 1, 1)?[0] as usize;
    let base = o + 0x10;
    let (mut pos, mut walk) = first_segment(cx, base, start, n.wrapping_sub(1), gap)?;
    let mut colour = c0;
    // Rows the copies' matrix keeps from one copy to the next.
    let mut m = IDENTITY;
    let mut first = true;
    loop {
        if !first || cx.rec_u8(0x22)? != 0 {
            let ax = size * scale[0];
            let ay = size * scale[1];
            for c in 0..3 {
                m[0][c] = local[0][c] * ax;
                m[1][c] = local[1][c] * ay;
            }
            m[3] = math::apply(&view, &pos);
            for row in m.iter_mut() {
                *row = math::apply(&proj, row);
            }
            let params = ShapeParams {
                flags,
                colour: rgba(colour),
                matrix: m,
                depth,
                tex_offset: [0, 0],
            };
            if !draw_copy(cx, si, frame, &params)? {
                return Ok(false);
            }
        }
        first = false;
        if count == 0 {
            break;
        }
        colour = sub4(colour, step);
        gap -= gap_shrink;
        if gap <= 0.0 {
            break;
        }
        size -= shrink;
        match walk.step(cx, base, gap)? {
            Some(p) => pos = p,
            None => break,
        }
        count -= 1;
    }
    Ok(true)
}

pub(crate) fn construct3(cx: &mut Ctx) -> Result<(), Error> {
    let o = cx.var(0)?;
    cx.st(o + 0x1fa, 1)?[0] = 0;
    cx.set_u16(o + 0x1f4, 0)?;
    cx.set_u32(o + 0x1f0, 0)?;
    let seed = cx.crand() as u16;
    cx.set_u16(o + 0x1f8, seed)?;
    cx.st(o, 0x30)?.fill(0);
    Ok(())
}

pub(crate) fn reset3(cx: &mut Ctx) -> Result<(), Error> {
    let o = cx.var(0)?;
    cx.st(o, 0x30)?.fill(0);
    Ok(())
}

/// Records the position as the newest sample (all samples on the first
/// tick); each colour's rate steps by its acceleration, the colour by its
/// rate, and a due record adds to all of them.
pub(crate) fn calc3(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let o = cx.var(0)?;
    let world = cx.rec_u8(0x53)? != 0;
    if cx.part.frame == 0 && !cx.part.looped {
        let mut p = position(cx, world);
        p[3] = 1.0;
        for k in 0..SAMPLES3 {
            put4(cx, o + 0x30 + 16 * k, p)?;
        }
    }
    let mut idx = cx.st(o + 0x1fa, 1)?[0];
    if idx == 0 {
        idx = SAMPLES3 as u8;
    }
    let idx = idx - 1;
    cx.st(o + 0x1fa, 1)?[0] = idx;
    let at = o + 0x30 + 16 * idx as usize;
    let mut p = position(cx, world);
    if world {
        p[3] = 1.0;
    }
    put4(cx, at, p)?;

    let mut h = [0u16; 24];
    for (k, x) in h.iter_mut().enumerate() {
        *x = cx.get_u16(o + 2 * k)?;
    }
    for k in 0..8 {
        h[8 + k] = h[8 + k].wrapping_add(h[16 + k]);
        h[k] = h[k].wrapping_add(h[8 + k]);
    }
    if cx.due()? {
        for (k, x) in h.iter_mut().enumerate() {
            *x = x.wrapping_add(cx.rec_u16(0x20 + 2 * k)?);
        }
    }
    for (k, x) in h.iter().enumerate() {
        cx.set_u16(o + 2 * k, *x)?;
    }
    Ok(())
}

/// A colour of the block: 4.7 fixed channels, alpha times the scale.
fn colour3(cx: &mut Ctx, at: usize, a: f32) -> Result<Vec4, Error> {
    let mut c = [0f32; 4];
    for (k, x) in c.iter_mut().enumerate() {
        *x = (cx.get_u16(at + 2 * k)? as i16 >> 7) as f32;
    }
    c[3] *= a;
    Ok(c)
}

pub(crate) fn draw3(cx: &mut Ctx) -> Result<bool, Error> {
    if cx.rec_i32(4)? == NO_SHAPE {
        return Ok(true);
    }
    let si = shape_of(cx)?;
    let o = cx.var(0)?;
    let a = alpha_scale(cx)?;
    let c0 = colour3(cx, o, a)?;
    let c1 = colour3(cx, o + 8, a)?;
    let mut count = cx.rec_u8(0x1c)? as i32 - 1;
    let steps = count as f32;
    let q = 1.0 / steps;
    let step = sub4(c0, c1).map(|x| x * q);
    let (flags, depth) = flags(cx, [0x50, 0x51, 0x52, 0x54, 0x55])?;
    let local = cx.part.local;
    let world = cx.rec_u8(0x53)? != 0;
    let view = if world {
        cx.frames.view
    } else {
        cx.frames.world_view
    };
    let proj = cx.frames.proj;
    let scale = cx.frames.scale;
    let axis_x = [
        local[0][0] * scale[0],
        local[0][1] * scale[0],
        local[0][2] * scale[0],
    ];
    let axis_y = [
        local[1][0] * scale[1],
        local[1][1] * scale[1],
        local[1][2] * scale[1],
    ];

    let mut size = cx.rec_f32(0xc)?;
    let shrink = (size - cx.rec_f32(0x10)?) / steps;
    let jitter = cx.rec_f32(0x14)?;
    let mut gap = cx.rec_f32(0x18)?;
    let gap_shrink = gap * (shrink / size);
    if gap == 0.0 {
        count = -1;
    }
    let turn = cx.rec_u16(0x1e)? != 0;
    let clock = cx.get_u32(o + 0x1f0)?;
    let mut seed = cx.get_u16(o + 0x1f8)? as u32;
    let wait = cx.shapes[si].frames.first().map_or(0, |f| f.wait) as i32 as u32;
    let frames = cx.shapes[si].seq_count as i32 as u32;
    let start = cx.st(o + 0x1fa, 1)?[0] as usize;
    let base = o + 0x30;
    let (mut pos, mut walk) = first_segment(cx, base, start, SAMPLES3 - 1, gap)?;
    let mut colour = c0;
    let mut first = true;
    loop {
        if !first || cx.rec_u8(0x1d)? != 0 {
            seed = seed.wrapping_mul(0x80d).wrapping_add(7) & 0xffff;
            if wait == 0 || frames == 0 {
                return Err(Error::new(format!("shape {si}: frame wait or count is 0")));
            }
            let frame = (clock.wrapping_add(seed) / wait % frames) as usize;
            let r = seed as f32 / 65535.0;
            let s = size * (1.0 - r * jitter);
            let mut rx: Vec4 = [axis_x[0] * s, axis_x[1] * s, axis_x[2] * s, 0.0];
            let mut ry: Vec4 = [axis_y[0] * s, axis_y[1] * s, axis_y[2] * s, 0.0];
            if turn {
                let (sin, cos) = math::sin_cos(seed as i32);
                let ox = rx;
                for c in 0..4 {
                    rx[c] = rx[c] * cos + ry[c] * sin;
                    ry[c] = ry[c] * cos - ox[c] * sin;
                }
            }
            let p = [pos[0], pos[1], pos[2], 1.0];
            // The depth axis is never set: corners have no depth.
            let mut m = [rx, ry, [0.0; 4], math::apply(&view, &p)];
            for row in m.iter_mut() {
                *row = math::apply(&proj, row);
            }
            let params = ShapeParams {
                flags,
                colour: rgba(colour),
                matrix: m,
                depth,
                tex_offset: [0, 0],
            };
            if !draw_copy(cx, si, frame, &params)? {
                return Ok(false);
            }
        }
        first = false;
        if count == 0 {
            break;
        }
        colour = sub4(colour, step);
        gap -= gap_shrink;
        if gap <= 0.0 {
            break;
        }
        size -= shrink;
        match walk.step(cx, base, gap)? {
            Some(p) => pos = p,
            None => break,
        }
        count -= 1;
    }
    if !cx.halted {
        let t = clock.wrapping_add(cx.rec_i32(8)? as u32);
        cx.set_u32(o + 0x1f0, t)?;
    }
    Ok(true)
}
