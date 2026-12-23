//! The ribbon program: a strip drawn through a ring of position samples,
//! fitted with a cubic spline, either two edge points per sample or one
//! centre point widened across the screen.
//!
//! Item variables: 1 = a float the width is scaled by, 2 = the Color
//! program's block (packed colour at +8), 3 = the ribbon state:
//!
//! | offset | contents |
//! |---|---|
//! | +0 | u32 next sample slot |
//! | +4, +5 | u8 ring size, u8 set on construct |
//! | +6 | u16 samples filled |
//! | +8 | sample buffer word (the buffer lives in [`Part::ribbons`](crate::vm::Part::ribbons)) |
//! | +12..+24 | spread radius, its rate and acceleration |
//! | +24..+36 | scroll of the other strip draw (not ported) |
//! | +36, +40 | texture u and v offsets |
//! | +48..+112 | the part's local matrix at the last sample |
//! | +112, +128, +144 | drift offset, its rate and acceleration |
//! | +160, +176, +192 | attractor point, its rate and acceleration |
//! | +208..+220 | attractor strength, its rate and acceleration |
//! | +220 | body offset of the first record seen (reset reads it) |
//!
//! Record (offsets from the record start): +4 model slot (0xffff none; its
//! first group's TEX0 textures the strip), +8 other strip draw, +9 samples
//! are centre points (1 widened per segment, 2 by the sum of neighbouring
//! segments), +0xa no sampling, +0xb ring size, +0xc width, +0x10 tail
//! narrowing, +0x11 sample space, +0x12 segments, +0x13 sub-strips across
//! the width, +0x14 depth test off, +0x15 blend, +0x16 alpha peak across
//! the width, +0x17 fade in and out along the length, +0x18 fade-in share,
//! +0x1c spread, +0x1d drift, +0x1e attractor (2: point not through the
//! local matrix), +0x20..+0x2c other-draw scroll steps, +0x2c..+0x38
//! radius steps, +0x38..+0x5c drift steps, +0x5c..+0x8c attractor and
//! strength steps, +0x8c attractor falloff, +0x90 texture u per unit of
//! length, +0x94/+0x98 u/v offset per draw, +0x9c..=+0x9e texture window
//! codes, +0x9f random offsets (1 u, 2 v, 3 both), +0xa0 u direction (bit 0
//! reverses, 2 and up swap u and v), +0xa1 u spans only the filled part of
//! the ring.

use crate::Error;
use crate::dpd::Tex0;
use crate::math::{self, IDENTITY, Mat4, Vec4};
use crate::programs::Ctx;
use crate::read::f32_at;
use crate::render::{AlphaMode, DrawGroup, ModelDraw, TextureRef, Topology, Vertex};
use crate::trail::{spline_at, spline_terms};
use crate::vm::{DrawRequest, Slot};

/// Per-item sample ring the program allocates: one point per slot, or two
/// (edge 0 then edge 1) when the record samples edges.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    samples: Vec<Vec4>,
}

/// Record model value for no model.
const NO_MODEL: i32 = 0xffff;

// State offsets.
const NEXT: usize = 0;
const RING: usize = 4;
const FLAG: usize = 5;
const FILLED: usize = 6;
const BUFFER: usize = 8;
const RADIUS: usize = 12;
const SCROLL: usize = 24;
const UV_OFFSET: usize = 36;
const FRAME: usize = 48;
const DRIFT: usize = 112;
const ATTRACT: usize = 160;
const STRENGTH: usize = 208;
const FIRST_RECORD: usize = 220;
const STATE_SIZE: usize = 224;

/// Runs a slot; `Ok(false)` for the record paths that are not ported.
pub(crate) fn run(cx: &mut Ctx, slot: Slot) -> Result<bool, Error> {
    match slot {
        Slot::Construct => construct(cx)?,
        Slot::Reset => reset(cx)?,
        Slot::Destroy => destroy(cx)?,
        Slot::Calc => calc(cx)?,
        Slot::Draw => return draw(cx),
        _ => return Ok(false),
    }
    Ok(true)
}

fn add4(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

fn sub4(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

/// Point through a matrix with w taken as 1.
fn apply1(m: &Mat4, v: Vec4) -> Vec4 {
    math::apply(m, &[v[0], v[1], v[2], 1.0])
}

/// Length of xyz and the vector with xyz scaled to unit length (w kept). A
/// zero vector stays zero.
fn unit(d: Vec4) -> (f32, Vec4) {
    let len = math::len_sq3(&d).sqrt();
    if len == 0.0 {
        return (len, [0.0, 0.0, 0.0, d[3]]);
    }
    let q = 1.0 / len;
    (len, [d[0] * q, d[1] * q, d[2] * q, d[3]])
}

/// Wraps a value above 1 or below 0 back into 0..=1 by whole steps.
pub fn wrap_unit(mut v: f32) -> f32 {
    if 1.0 < v {
        v -= 1.0;
        while 1.0 < v {
            v -= 1.0;
        }
    }
    if v < 0.0 {
        v += 1.0;
        while v < 0.0 {
            v += 1.0;
        }
    }
    v
}

/// Texture window from the three codes: u start, u end, v top, v bottom,
/// each 0.01 inside the edge.
pub fn uv_window(codes: [u8; 3]) -> [f32; 4] {
    let mut x = 0.0f32;
    let mut z = 1.0f32;
    let mut y = z;
    match codes[0] {
        1 => y = 0.5,
        2 => y = 0.25,
        _ => {}
    }
    match codes[1] {
        1 => z = 0.5,
        2 => z = 0.25,
        _ => {}
    }
    match codes[2] {
        1 => {
            x = 0.5;
            y += 0.25;
        }
        2 => {
            x = 0.5;
            y += x;
        }
        3 => {
            x = 0.75;
            y += x;
        }
        _ => {}
    }
    let e = 0.01f32;
    [x + e, y - e, e, z - e]
}

/// Sample-space transform of a point the calc takes.
fn to_space(cx: &Ctx, mode: u8, v: Vec4) -> Result<Vec4, Error> {
    match mode {
        0 => Ok(v),
        1 => Ok(apply1(&cx.frames.world, v)),
        2 => Err(Error::new(
            "ribbon: sample space 2 needs the camera object's matrices",
        )),
        3 => Err(Error::new(
            "ribbon: sample space 3 needs the inverse view matrix",
        )),
        _ => Ok(v),
    }
}

/// Matrix the draw takes samples to view space with.
fn draw_matrix(cx: &Ctx, mode: u8) -> Result<Mat4, Error> {
    match mode {
        0 => Ok(cx.frames.world_view),
        1 => Ok(cx.frames.view),
        m => Err(Error::new(format!("ribbon: sample space {m} not ported"))),
    }
}

/// Ring slot `i` samples back from `from` (a slot index that may run below
/// zero once).
fn ring_slot(from: i64, i: i64, ring: u8) -> usize {
    let mut k = from - i;
    if k < 0 {
        k += ring as i64;
    }
    k.max(0) as usize
}

fn construct(cx: &mut Ctx) -> Result<(), Error> {
    let s = cx.var(3)?;
    cx.st(s, STATE_SIZE)?;
    cx.st(s, 44)?.fill(0);
    cx.st(s + DRIFT, STATE_SIZE - DRIFT)?.fill(0);
    cx.st(s + FLAG, 1)?[0] = 1;
    cx.part.ribbons[cx.item_index] = None;
    Ok(())
}

fn destroy(cx: &mut Ctx) -> Result<(), Error> {
    let s = cx.var(3)?;
    cx.part.ribbons[cx.item_index] = None;
    cx.set_u32(s + BUFFER, 0)
}

/// Takes the first record's start values back off the animated fields and
/// clears their rates.
fn reset(cx: &mut Ctx) -> Result<(), Error> {
    let s = cx.var(3)?;
    let r = cx.get_u32(s + FIRST_RECORD)? as usize;
    if r == 0 {
        return Err(Error::new("ribbon: reset before any record was seen"));
    }
    let body = cx.body;
    let rf = |o: usize| f32_at(body, r + o, "ribbon first record");
    let sub = |cx: &mut Ctx, at: usize, o: usize| -> Result<(), Error> {
        let v = cx.get_f32(at)? - rf(o)?;
        cx.set_f32(at, v)
    };
    for c in 0..3 {
        sub(cx, s + ATTRACT + 4 * c, 92 + 4 * c)?;
    }
    cx.st(s + ATTRACT + 16, 32)?.fill(0);
    sub(cx, s + STRENGTH, 128)?;
    cx.st(s + STRENGTH + 4, 8)?.fill(0);
    for c in 0..3 {
        sub(cx, s + DRIFT + 4 * c, 56 + 4 * c)?;
    }
    cx.st(s + DRIFT + 16, 32)?.fill(0);
    sub(cx, s + RADIUS, 44)?;
    cx.st(s + RADIUS + 4, 8)?.fill(0);
    sub(cx, s + SCROLL, 32)?;
    cx.st(s + SCROLL + 4, 8)?.fill(0);
    Ok(())
}

fn get4(cx: &mut Ctx, at: usize) -> Result<Vec4, Error> {
    Ok([
        cx.get_f32(at)?,
        cx.get_f32(at + 4)?,
        cx.get_f32(at + 8)?,
        cx.get_f32(at + 12)?,
    ])
}

fn put4(cx: &mut Ctx, at: usize, v: Vec4) -> Result<(), Error> {
    for (c, x) in v.iter().enumerate() {
        cx.set_f32(at + 4 * c, *x)?;
    }
    Ok(())
}

/// Adds the record's three floats at `rec` to xyz at `at`.
fn add_rec3(cx: &mut Ctx, at: usize, rec: usize) -> Result<(), Error> {
    for c in 0..3 {
        let v = cx.get_f32(at + 4 * c)? + cx.rec_f32(rec + 4 * c)?;
        cx.set_f32(at + 4 * c, v)?;
    }
    Ok(())
}

fn samples<'a>(cx: &'a mut Ctx) -> Result<&'a mut Vec<Vec4>, Error> {
    let k = cx.item_index;
    cx.part.ribbons[k]
        .as_mut()
        .map(|b| &mut b.samples)
        .ok_or_else(|| Error::new("ribbon: no sample buffer"))
}

fn sample_at<'a>(cx: &'a mut Ctx, i: usize) -> Result<&'a mut Vec4, Error> {
    let v = samples(cx)?;
    let n = v.len();
    v.get_mut(i)
        .ok_or_else(|| Error::new(format!("ribbon: sample {i} past the ring of {n}")))
}

/// Animated value at `at`: rate += acceleration, value += rate; on the
/// record's frame each takes its record step at `rec`.
fn step_scalar(cx: &mut Ctx, at: usize, rec: usize, due: bool) -> Result<(), Error> {
    let (v, r, a) = (cx.get_f32(at)?, cx.get_f32(at + 4)?, cx.get_f32(at + 8)?);
    let r2 = r + a;
    let v2 = v + r2;
    if due {
        cx.set_f32(at, v2 + cx.rec_f32(rec)?)?;
        cx.set_f32(at + 4, r2 + cx.rec_f32(rec + 4)?)?;
        cx.set_f32(at + 8, a + cx.rec_f32(rec + 8)?)?;
    } else {
        cx.set_f32(at, v2)?;
        cx.set_f32(at + 4, r2)?;
    }
    Ok(())
}

/// Animated vector at `at` (value, rate, acceleration 16 bytes apart).
fn step_vector(cx: &mut Ctx, at: usize, rec: usize, due: bool) -> Result<(), Error> {
    let r = add4(get4(cx, at + 16)?, get4(cx, at + 32)?);
    put4(cx, at + 16, r)?;
    let v = add4(get4(cx, at)?, r);
    put4(cx, at, v)?;
    if due {
        add_rec3(cx, at, rec)?;
        add_rec3(cx, at + 16, rec + 12)?;
        add_rec3(cx, at + 32, rec + 24)?;
    }
    Ok(())
}

fn calc(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let s = cx.var(3)?;
    let r8 = |cx: &Ctx, o: usize| cx.rec_u8(o);
    let centre = r8(cx, 9)?;
    let hold = r8(cx, 10)?;
    let mode = r8(cx, 0x11)?;
    if hold == 0 {
        let l = cx.part.local;
        cx.write_mat(s + FRAME, &l)?;
    }
    if cx.get_u32(s + FIRST_RECORD)? == 0 {
        let r = cx.rec;
        cx.set_u32(s + FIRST_RECORD, r)?;
    }
    let k = cx.item_index;
    if cx.part.ribbons[k].is_none() {
        let n = r8(cx, 0xb)?;
        let ring = if n < 4 {
            4
        } else if (n as i8) < 0 {
            0x80
        } else {
            n
        };
        cx.st(s + RING, 1)?[0] = ring;
        let len = if centre != 0 {
            ring as usize
        } else {
            2 * ring as usize
        };
        cx.part.ribbons[k] = Some(Box::new(State {
            samples: vec![[0.0; 4]; len],
        }));
        match r8(cx, 0x9f)? {
            1 => {
                let v = cx.rng.sample();
                cx.set_f32(s + UV_OFFSET, v)?;
            }
            2 => {
                let v = cx.rng.sample();
                cx.set_f32(s + UV_OFFSET + 4, v)?;
            }
            3 => {
                let u = cx.rng.sample();
                cx.set_f32(s + UV_OFFSET, u)?;
                let v = cx.rng.sample();
                cx.set_f32(s + UV_OFFSET + 4, v)?;
            }
            _ => {}
        }
    }
    let ring = cx.st(s + RING, 1)?[0];
    let next = cx.get_u32(s + NEXT)?;

    if hold == 0 {
        let m = cx.read_mat(s + FRAME)?;
        if centre != 0 {
            let p = to_space(cx, mode, m[3])?;
            let spread = r8(cx, 0x1c)? != 0;
            let radius = cx.get_f32(s + RADIUS)?;
            let slot = sample_at(cx, next as usize)?;
            *slot = p;
            if spread {
                slot[3] = radius;
            }
        } else {
            let h = cx.rec_f32(0xc)?;
            let a = to_space(cx, mode, apply1(&m, [0.0, h * 0.5, 0.0, 1.0]))?;
            let b = to_space(cx, mode, apply1(&m, [0.0, -h * 0.5, 0.0, 1.0]))?;
            *sample_at(cx, 2 * next as usize)? = a;
            *sample_at(cx, 2 * next as usize + 1)? = b;
        }
        let filled = cx.get_u16(s + FILLED)?.wrapping_add(1);
        cx.set_u16(s + FILLED, filled.min(ring as u16))?;
    }

    let due = cx.due()?;
    let filled = cx.get_u16(s + FILLED)? as i64;
    let from = next as i64;

    // Spread: each sample pushed away from the centroid by its own radius.
    if r8(cx, 0x1c)? != 0 && centre != 0 {
        let mut sum = [0.0f32; 4];
        for i in 0..filled {
            sum = add4(sum, *sample_at(cx, ring_slot(from, i, ring))?);
        }
        let q = 1.0 / filled as f32;
        let mean = [sum[0] * q, sum[1] * q, sum[2] * q, sum[3]];
        let mut i = 1;
        while i < filled - 2 {
            let p = sample_at(cx, ring_slot(from, i, ring))?;
            let r = p[3];
            let (_, n) = unit(sub4(*p, mean));
            let d = [n[0] * r, n[1] * r, n[2] * r, n[3]];
            *p = add4(*p, d);
            p[3] = r;
            i += 1;
        }
        step_scalar(cx, s + RADIUS, 0x2c, due)?;
    }

    // Drift: every sample but the newest moves by the drift offset.
    if r8(cx, 0x1d)? != 0 && centre != 0 {
        let d = get4(cx, s + DRIFT)?;
        for i in 1..filled {
            let p = sample_at(cx, ring_slot(from, i, ring))?;
            *p = add4(*p, d);
        }
        step_vector(cx, s + DRIFT, 0x38, due)?;
    }

    // Attractor: samples pulled toward a point, less with distance.
    let attract = r8(cx, 0x1e)?;
    if attract != 0 && centre != 0 {
        let point = get4(cx, s + ATTRACT)?;
        let m = cx.read_mat(s + FRAME)?;
        let falloff = cx.rec_f32(0x8c)?;
        let strength = cx.get_f32(s + STRENGTH)?;
        let target = if attract == 2 {
            point
        } else {
            apply1(&m, point)
        };
        for i in 1..filled {
            let p = sample_at(cx, ring_slot(from, i, ring))?;
            let (len, n) = unit(sub4(target, *p));
            let f = strength * (1.0 - (len / falloff).clamp(0.0, 1.0));
            *p = add4(*p, [n[0] * f, n[1] * f, n[2] * f, 0.0]);
        }
        step_vector(cx, s + ATTRACT, 0x5c, due)?;
        step_scalar(cx, s + STRENGTH, 0x80, due)?;
    }

    if hold == 0 {
        let n = next.wrapping_add(1);
        cx.set_u32(s + NEXT, if n < ring as u32 { n } else { 0 })?;
    }
    Ok(())
}

/// Edge points of a widened centre line: per segment direction (`mode` 1)
/// or the sum of this and the previous segment's (`mode` 2 and up), turned
/// a quarter in the screen plane; depth and w stay the centre point's.
/// Needs at least two points.
pub fn widen(p: &[Vec4], width: f32, mode: u8) -> [Vec<Vec4>; 2] {
    let n = p.len() - 1;
    let mut out = [Vec::with_capacity(n + 1), Vec::with_capacity(n + 1)];
    let mut prev = [0.0f32; 4];
    let mut cur = [0.0f32; 4];
    for j in 0..=n {
        let v = if mode == 1 {
            let d = if j == n {
                sub4(p[n - 1], p[n])
            } else {
                sub4(p[j], p[j + 1])
            };
            let (_, u) = unit(d);
            [-(u[1] * width), u[0] * width]
        } else {
            if j == n {
                // Only the previous direction's y is left at the last point.
                cur = [0.0, cur[1], 0.0, 0.0];
            } else {
                cur = sub4(p[j], p[j + 1]);
                cur[2] = 0.0;
                cur[3] = 0.0;
            }
            let (_, u) = unit(cur);
            cur = [u[0] * width, u[1] * width, u[2] * width, u[3]];
            let sum = add4(prev, cur);
            prev = cur;
            [-sum[1], sum[0]]
        };
        let c = p[j];
        out[0].push([c[0] + v[0], c[1] + v[1], c[2], c[3]]);
        out[1].push([c[0] - v[0], c[1] - v[1], c[2], c[3]]);
    }
    out
}

/// Pulls both edges toward their midpoint: not at all at the head, fully
/// at the tail.
pub fn narrow(edges: &mut [Vec<Vec4>; 2], segments: u8) {
    let mut a = 1.0f32;
    let da = a / segments as f32;
    for j in 0..edges[0].len() {
        let (e0, e1) = (edges[0][j], edges[1][j]);
        let mid = [0, 1, 2].map(|c| (e0[c] + e1[c]) * 0.5);
        let b = 1.0 - a;
        for e in edges.iter_mut() {
            let o = e[j];
            for c in 0..3 {
                e[j][c] = o[c] * a + mid[c] * b;
            }
        }
        a -= da;
        if a <= 0.0 {
            a = 0.0;
        }
    }
}

type Spline = (Vec<[f32; 3]>, Vec<[f32; 3]>);

fn spline3(p: &[Vec4]) -> Spline {
    let p3: Vec<[f32; 3]> = p.iter().map(|v| [v[0], v[1], v[2]]).collect();
    let m = spline_terms(&p3);
    (p3, m)
}

/// The draw slot: the edge lines from the samples, then the strip.
fn draw(cx: &mut Ctx) -> Result<bool, Error> {
    let r8 = |cx: &Ctx, o: usize| cx.rec_u8(o);
    // The other strip draw and blend codes 5 and up are not ported.
    if r8(cx, 8)? != 0 || r8(cx, 0x15)? >= 5 {
        return Ok(false);
    }
    let s = cx.var(3)?;
    let filled = cx.get_u16(s + FILLED)? as usize;
    if filled < 3 {
        return Ok(true);
    }
    let centre = r8(cx, 9)?;
    let n = r8(cx, 0x12)?;
    let m = draw_matrix(cx, r8(cx, 0x11)?)?;
    let ring = cx.st(s + RING, 1)?[0];
    let newest = cx.get_u32(s + NEXT)? as i64 - 1;
    let t_span = (filled - 1) as f32;

    let mut edges: [Vec<Vec4>; 2] = [Vec::new(), Vec::new()];
    if n > 0 {
        if centre == 0 {
            for (e, edge) in edges.iter_mut().enumerate() {
                let mut pts = Vec::with_capacity(filled);
                for i in 0..filled {
                    let at = 2 * ring_slot(newest, i as i64, ring) + e;
                    pts.push(apply1(&m, *sample_at(cx, at)?));
                }
                let (p3, terms) = spline3(&pts);
                let step = n as f32 / t_span;
                for j in 0..=n as usize {
                    let r = spline_at(&p3, &terms, j as f32 / step);
                    edge.push([r[0], r[1], r[2], 1.0]);
                }
            }
        } else {
            let mut pts = Vec::with_capacity(filled);
            for i in 0..filled {
                let v = *sample_at(cx, ring_slot(newest, i as i64, ring))?;
                pts.push([v[0], v[1], v[2], 1.0]);
            }
            let (p3, terms) = spline3(&pts);
            let mut p: Vec<Vec4> = (0..=n as usize)
                .map(|j| {
                    let t = j as f32 / n as f32 * t_span;
                    let r = spline_at(&p3, &terms, t);
                    apply1(&m, [r[0], r[1], r[2], 1.0])
                })
                .collect();
            if 0.0 < cx.rec_f32(0x90)? {
                for j in 0..n as usize {
                    let d = sub4(p[j + 1], p[j]);
                    p[j][3] = math::len_sq3(&d).sqrt();
                }
                p[n as usize][3] = 0.0;
            }
            let v1 = cx.var(1)?;
            let width = cx.rec_f32(0xc)? * cx.get_f32(v1)? * cx.frames.scale[0];
            edges = widen(&p, width, centre);
        }
        if r8(cx, 0x10)? != 0 {
            narrow(&mut edges, n);
        }
    }
    strip(cx, s, &edges, n, filled, ring)
}

/// The strip: one triangle strip per segment with `sub` steps across the
/// width, then the texture offsets advance.
fn strip(
    cx: &mut Ctx,
    s: usize,
    edges: &[Vec<Vec4>; 2],
    n: u8,
    filled: usize,
    ring: u8,
) -> Result<bool, Error> {
    let r8 = |cx: &Ctx, o: usize| cx.rec_u8(o);
    let model = cx.rec_i32(4)?;
    let (tex0, index) = if model == NO_MODEL {
        (Tex0::new(0), 0)
    } else {
        let i = cx
            .models
            .iter()
            .position(|m| m.id as i32 == model)
            .ok_or_else(|| Error::new(format!("ribbon: no model with slot {model}")))?;
        let g = cx.models[i]
            .groups
            .first()
            .ok_or_else(|| Error::new(format!("ribbon: model {model} has no groups")))?;
        (Tex0::new(g.tex0.raw), i)
    };
    let [u0, u1, v0, v1] = uv_window([r8(cx, 0x9c)?, r8(cx, 0x9d)?, r8(cx, 0x9e)?]);
    let dir = r8(cx, 0xa0)?;
    let n_f = n as f32;
    let span = if r8(cx, 0xa1)? != 0 {
        (u1 - u0) * (filled as f32 / ring as f32)
    } else {
        u1 - u0
    };
    let (mut u_cur, u_step) = match dir {
        0 | 2 => (u0, span / n_f),
        1 | 3 => (u1, -span / n_f),
        _ => (0.0, 0.0),
    };

    let fades = r8(cx, 0x17)? != 0;
    let mut fade = 1.0f32;
    let (mut up, mut down, mut falling) = (0.0f32, 0.0f32, false);
    if fades {
        let rise = ((n_f * cx.rec_f32(0x18)?) as i32) as f32;
        let fall = n_f - rise;
        if rise > 0.0 {
            fade = 0.0;
        }
        if 0.0 < rise {
            up = 1.0 / rise;
        }
        if 0.0 < fall {
            down = 1.0 / fall;
        }
    }
    let sub = r8(cx, 0x13)?;
    let peak = r8(cx, 0x16)? != 0;
    let per_length = cx.rec_f32(0x90)?;
    let c = cx.var(2)? + 8;
    let b = cx.st(c, 4)?;
    let colour = [b[0], b[1], b[2], b[3]];
    let u_off = cx.get_f32(s + UV_OFFSET)?;
    let v_off = cx.get_f32(s + UV_OFFSET + 4)?;

    let mut groups = Vec::new();
    for j in 0..n as usize {
        let a = colour[3] as f32;
        let (a_head, a_tail);
        if fades {
            a_head = a * fade;
            if 1.0 <= fade && !falling {
                falling = true;
            }
            fade = if falling { fade - down } else { fade + up }.clamp(0.0, 1.0);
            a_tail = a * fade;
        } else {
            a_head = a;
            a_tail = a;
        }
        // The end u is left unclamped; only the next segment's start wraps.
        let mut ua = u_cur;
        let mut ub;
        if per_length <= 0.0 {
            ub = ua + u_step;
            u_cur = if u1 < ub { u1 } else { ub };
        } else {
            ub = ua + (u1 - u0) * (edges[0][j][3] / per_length);
            u_cur = if u1 < ub { (ub - u1) + u0 } else { ub };
        }
        ub += u_off;
        ua += u_off;
        if sub == 0 {
            continue;
        }
        let mut tent = 0.0f32;
        let mut tent_step = 0.0f32;
        if peak {
            tent_step = 2.0 / sub as f32;
        }
        let mut pairs: Vec<[Vertex; 2]> = Vec::with_capacity(sub as usize + 1);
        for i in 0..=sub as usize {
            let t = i as f32 / sub as f32;
            let v = ((v1 - v0) * t + v0) + v_off;
            let (mut al, mut bl) = (a_head, a_tail);
            if peak {
                al = a_head * tent;
                bl = a_tail * tent;
                tent += tent_step;
                if 1.0 <= tent {
                    tent = 1.0;
                    tent_step = -tent_step;
                } else if tent <= 0.0 {
                    tent = 0.0;
                }
            }
            let lerp = |k: usize| -> [f32; 3] {
                let (e0, e1) = (edges[0][k], edges[1][k]);
                [0, 1, 2].map(|c| e1[c] * t + e0[c] * (1.0 - t))
            };
            let (uva, uvb) = if dir < 2 {
                ([ua, v], [ub, v])
            } else {
                ([v, ua], [v, ub])
            };
            let rgba = |x: f32| [colour[0], colour[1], colour[2], x as i32 as u8];
            pairs.push([
                Vertex {
                    position: lerp(j),
                    uv: uva,
                    rgba: rgba(al),
                },
                Vertex {
                    position: lerp(j + 1),
                    uv: uvb,
                    rgba: rgba(bl),
                },
            ]);
        }
        let mut vertices = Vec::with_capacity(4 * sub as usize);
        for w in pairs.windows(2) {
            vertices.extend([w[0][0], w[0][1], w[1][0], w[1][1]]);
        }
        groups.push(DrawGroup {
            topology: Topology::Quads,
            tex0: Some(tex0),
            texture: Some(TextureRef::resolve(tex0.tbp, cx.own_textures)),
            vertices,
        });
    }

    if !cx.halted {
        let v = cx.get_f32(s + UV_OFFSET + 4)? + cx.rec_f32(0x98)?;
        let u = cx.get_f32(s + UV_OFFSET)? + cx.rec_f32(0x94)?;
        cx.set_f32(s + UV_OFFSET + 4, wrap_unit(v))?;
        cx.set_f32(s + UV_OFFSET, wrap_unit(u))?;
    }

    if !groups.is_empty() {
        let low = match r8(cx, 0x15)? {
            0 => 0x44,
            1 => 0x48,
            2 => 0x42,
            3 => 0x41,
            _ => 0x46,
        };
        cx.draws.push(DrawRequest::Model(ModelDraw {
            model: index,
            model_matrix: IDENTITY,
            view_proj: IDENTITY,
            alpha: AlphaMode::from_bytes(low, 0x80),
            depth_test: r8(cx, 0x14)? == 0,
            depth_write: false,
            cull: false,
            repeat: true,
            view_space: true,
            groups,
        }));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use crate::{Instance, Scene};
    use std::sync::Arc;

    #[test]
    fn window_codes() {
        let e = 0.01f32;
        assert_eq!(uv_window([0, 0, 0]), [e, 1.0 - e, e, 1.0 - e]);
        assert_eq!(uv_window([1, 2, 3]), [0.75 + e, 1.25 - e, e, 0.25 - e]);
    }

    #[test]
    fn offsets_wrap_into_one() {
        assert_eq!(wrap_unit(0.5), 0.5);
        assert_eq!(wrap_unit(1.0), 1.0);
        assert_eq!(wrap_unit(2.25), 0.25);
        assert_eq!(wrap_unit(-0.25), 0.75);
        assert_eq!(wrap_unit(-2.5), 0.5);
    }

    #[test]
    fn widening_turns_the_segment_a_quarter() {
        let p = [
            [30.0, 0.0, 5.0, 1.0],
            [20.0, 0.0, 5.0, 1.0],
            [20.0, 10.0, 5.0, 2.0],
        ];
        let [a, b] = widen(&p, 2.0, 1);
        // Segment 0 runs along +x (p0 - p1), so the offset is (0, 2).
        assert_eq!(a[0], [30.0, 2.0, 5.0, 1.0]);
        assert_eq!(b[0], [30.0, -2.0, 5.0, 1.0]);
        // Segment 1 runs along -y: offset (2, 0); the last point reuses it.
        assert_eq!(a[1], [22.0, 0.0, 5.0, 1.0]);
        assert_eq!(a[2], [22.0, 10.0, 5.0, 2.0]);
        // Mode 2 sums with the previous segment; the last point turns the
        // previous direction's y alone, (0, -2), and adds it to itself.
        let [a, _] = widen(&p, 2.0, 2);
        assert_eq!(a[0], [30.0, 2.0, 5.0, 1.0]);
        assert_eq!(a[1], [22.0, 2.0, 5.0, 1.0]);
        assert_eq!(a[2], [24.0, 10.0, 5.0, 2.0]);
    }

    #[test]
    fn narrowing_reaches_the_midpoint_at_the_tail() {
        let mut e = [
            vec![
                [0.0, 4.0, 0.0, 1.0],
                [0.0, 4.0, 0.0, 1.0],
                [0.0, 4.0, 0.0, 1.0],
            ],
            vec![
                [0.0, -4.0, 0.0, 1.0],
                [0.0, -2.0, 0.0, 1.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        ];
        narrow(&mut e, 2);
        assert_eq!(e[0][0][1], 4.0);
        assert_eq!(e[0][1][1], 2.5);
        assert_eq!(e[1][1][1], -0.5);
        assert_eq!(e[0][2][1], 2.0);
        assert_eq!(e[1][2][1], 2.0);
    }

    fn rec(width: f32, segments: u8, sub: u8) -> Vec<u8> {
        let mut r = vec![0u8; 160];
        let mut put = |o: usize, v: &[u8]| r[o - 4..o - 4 + v.len()].copy_from_slice(v);
        put(4, &0xffffi32.to_le_bytes());
        put(9, &[1, 0, 4]);
        put(0xc, &width.to_le_bytes());
        put(0x12, &[segments, sub, 0, 1]);
        r
    }

    /// A point moving 10 units along x each frame: from the third sample on
    /// the ribbon runs back from the newest one, 2 × width wide.
    #[test]
    fn ribbon_behind_a_moving_point() {
        let items = vec![
            it(28, 16, vec![(0, f(&[10.0, 0.0, 0.0]))], &[0, 12]),
            it(96, 4, vec![(0, vec![])], &[0, 0, 24]),
            it(42, 16, vec![(0, f(&[1.0, 0.0, 0.0]))], &[48]),
            it(
                43,
                12,
                vec![(0, h(&[0x4000, 0x2000, 0x1000, 0x4000]))],
                &[36],
            ),
            it(241, 164, vec![(0, rec(5.0, 2, 1))], &[0, 48, 36, 64]),
        ];
        let mut fx = Instance::new(Arc::new(pdt(100, false, vec![ent(300, items)])));
        fx.set_scene(&Scene::default());
        for _ in 0..2 {
            fx.tick(true);
            assert!(fx.draws().is_empty());
        }
        fx.tick(true);
        assert!(fx.errors().is_empty(), "{:?}", fx.errors());
        let st = &fx.part(fx.part_ids()[0]).unwrap().state;
        let colour: [u8; 4] = st[44..48].try_into().unwrap();
        let [d] = fx.draws() else {
            panic!("{:?}", fx.draws());
        };
        let DrawRequest::Model(m) = d else {
            panic!("{d:?}");
        };
        assert!(m.view_space && m.repeat && !m.depth_write && !m.cull);
        assert_eq!(m.alpha.alpha, 0x48 | 0x80 << 32);
        assert_eq!(m.groups.len(), 2);
        let [u0, u1, v0, v1] = uv_window([0; 3]);
        let step = (u1 - u0) / 2.0;
        let mid = u0 + step;
        let v_end = (v1 - v0) * 1.0 + v0;
        let x = [30.0, 20.0, 10.0];
        for (j, g) in m.groups.iter().enumerate() {
            assert_eq!(g.topology, Topology::Quads);
            assert_eq!(g.texture, Some(TextureRef::Common { tbp: 0 }));
            let ua = if j == 0 { u0 } else { mid };
            let ub = if j == 0 { mid } else { mid + step };
            let pos: Vec<[f32; 3]> = g.vertices.iter().map(|v| v.position).collect();
            assert_eq!(
                pos,
                [
                    [x[j], 5.0, 0.0],
                    [x[j + 1], 5.0, 0.0],
                    [x[j], -5.0, 0.0],
                    [x[j + 1], -5.0, 0.0]
                ]
            );
            let uv: Vec<[f32; 2]> = g.vertices.iter().map(|v| v.uv).collect();
            assert_eq!(uv, [[ua, v0], [ub, v0], [ua, v_end], [ub, v_end]]);
            assert!(g.vertices.iter().all(|v| v.rgba == colour));
        }
    }
}
