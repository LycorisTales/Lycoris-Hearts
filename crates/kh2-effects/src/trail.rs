//! The weapon trail program: a model strip rebuilt on every draw from a short
//! history of the weapon's base and tip, fitted with a cubic spline.
//!
//! Item variables: 0 = the Color program's block (packed colour at +8),
//! 1 = the trail state (current sample u32, sample count u8, filling flag
//! u8, sample buffer word). The sample buffer itself lives in
//! [`Part::history`](crate::vm::Part::history).

use crate::Error;
use crate::math::{IDENTITY, Vec4};
use crate::model::Model;
use crate::programs::Ctx;
use crate::render::{self, DRAW_ALT, DRAW_CLIPPED, DRAW_CULL, DRAW_DEPTH_WRITE, DRAW_DIRECT};
use crate::render::{DrawHeader, ModelDraw};
use crate::vm::DrawRequest;

/// Base and tip of the weapon, as the engine samples them each frame.
pub type Locus = [Vec4; 2];

/// Record model value that turns the program off.
pub const NO_MODEL: i32 = 0xffff;

/// The trail item's record (offsets from the record start).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailRecord {
    /// +4: model slot id.
    pub model: i32,
    /// +8: bit 1 the direct draw, bit 0 the clipping draw.
    pub path: u8,
    /// +9 and +0xb: the second draw family.
    pub alt: [u8; 2],
    /// +0xa: view-space normal matrix (lit models only).
    pub view_normals: u8,
    /// +0xc and +0x13: extra GS state sent around the draw.
    pub gs_state: [u8; 2],
    /// +0xd: the samples stop advancing.
    pub hold: u8,
    /// +0xe: samples kept.
    pub samples: u8,
    /// +0xf: the base edge leans toward the tip along the trail.
    pub lean: u8,
    /// +0x10..=0x12: texture window width, height and start column codes.
    pub window: [u8; 3],
}

impl TrailRecord {
    fn read(cx: &Ctx) -> Result<Self, Error> {
        let b = |o: usize| cx.rec_u8(o);
        Ok(Self {
            model: cx.rec_i32(4)?,
            path: b(8)?,
            alt: [b(9)?, b(0xb)?],
            view_normals: b(0xa)?,
            gs_state: [b(0xc)?, b(0x13)?],
            hold: b(0xd)?,
            samples: b(0xe)?,
            lean: b(0xf)?,
            window: [b(0x10)?, b(0x11)?, b(0x12)?],
        })
    }
}

/// Texture window in 1/4096 units: first column, last column, top row,
/// bottom row, each kept 16 units inside the edge.
pub fn uv_window(codes: [u8; 3]) -> (i32, i32, i32, i32) {
    let mut x0 = 0;
    let mut w = 4096;
    let mut h = 4096;
    match codes[0] {
        1 => w = 2048,
        2 => w = 1024,
        _ => {}
    }
    match codes[1] {
        1 => h = 2048,
        2 => h = 1024,
        _ => {}
    }
    match codes[2] {
        1 => (x0, w) = (1024, w + 1024),
        2 => (x0, w) = (2048, w + 2048),
        3 => (x0, w) = (3072, w + 3072),
        _ => {}
    }
    (x0 + 16, w - 16, 16, h - 16)
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn mul(a: V3, b: V3) -> V3 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

fn scale(a: V3, s: f32) -> V3 {
    a.map(|x| x * s)
}

/// Second-derivative terms of a natural cubic spline through `p` (unit
/// spacing; ends zero), solved as the game's tridiagonal sweep. Needs at
/// least three points.
pub fn spline_terms(p: &[V3]) -> Vec<V3> {
    let n = p.len();
    assert!(n >= 3, "spline needs three points");
    let mut work = vec![[0.0; 3]; n];
    let mut out = vec![[0.0; 3]; n];
    for i in 0..n - 1 {
        work[i + 1] = sub(p[i + 1], p[i]);
    }
    out[1] = sub(sub(work[2], work[1]), out[0]);
    work[1] = [4.0; 3];
    for i in 1..n.saturating_sub(2) {
        let r = work[i].map(|x| 1.0 / x);
        out[i + 1] = sub(sub(work[i + 2], work[i + 1]), mul(out[i], r));
        work[i + 1] = scale(r, -1.0).map(|x| x + 4.0);
    }
    out[n - 2] = sub(out[n - 2], out[n - 1]);
    for i in (1..=n - 2).rev() {
        let d = sub(out[i], out[i + 1]);
        out[i] = [d[0] / work[i][0], d[1] / work[i][1], d[2] / work[i][2]];
    }
    out
}

/// The spline at `t` (0 = first point, len - 1 = last).
pub fn spline_at(p: &[V3], m: &[V3], t: f32) -> V3 {
    let i = t as i32;
    let f = t - i as f32;
    let at = |v: &[V3], k: i32| -> V3 {
        usize::try_from(k)
            .ok()
            .and_then(|k| v.get(k))
            .copied()
            .unwrap_or([0.0; 3])
    };
    let (p0, p1, m0, m1) = (at(p, i), at(p, i + 1), at(m, i), at(m, i + 1));
    let mut a = sub(m1, m0);
    let b = add(scale(m0, 2.0), m1);
    let c = scale(m0, 3.0);
    let d = sub(sub(p1, p0), b);
    a = scale(a, f);
    a = add(a, c);
    a = scale(a, f);
    a = add(a, d);
    a = scale(a, f);
    add(a, p0)
}

fn to_i16(x: f32) -> i16 {
    x as i32 as i16
}

fn xyz(v: &Vec4) -> V3 {
    [v[0], v[1], v[2]]
}

/// A locus point: the bone matrix applied to (length * ratio, 0, 0, 1),
/// plus the offset rotated by the bone (when the caster asks for one).
/// `length` is the bone length the skeleton reports.
pub fn locus_point(bone: &crate::math::Mat4, length: f32, ratio: f32, offset: Option<V3>) -> Vec4 {
    let mut p = crate::math::apply(bone, &[length * ratio, 0.0, 0.0, 1.0]);
    if let Some(o) = offset {
        let r = [0, 1, 2].map(|c| bone[0][c] * o[0] + bone[1][c] * o[1] + bone[2][c] * o[2]);
        p = [p[0] + r[0], p[1] + r[1], p[2] + r[2], p[3]];
    }
    p
}

fn model_index(cx: &Ctx, id: i32) -> Result<usize, Error> {
    cx.models
        .iter()
        .position(|m| m.id as i32 == id)
        .ok_or_else(|| Error::new(format!("trail: no model with slot {id}")))
}

pub(crate) fn construct(cx: &mut Ctx) -> Result<(), Error> {
    let s = cx.var(1)?;
    cx.set_u32(s, 0)?;
    cx.st(s + 4, 2)?.copy_from_slice(&[0, 1]);
    cx.set_u32(s + 8, 0)?;
    cx.part.history[cx.item_index] = None;
    Ok(())
}

pub(crate) fn destroy(cx: &mut Ctx) -> Result<(), Error> {
    let s = cx.var(1)?;
    cx.part.history[cx.item_index] = None;
    cx.st(s + 8, 4)?.fill(0);
    Ok(())
}

/// Numbers the strip quads and sets their colours to white; then rebuilds
/// the strip when the model has two vertices per segment edge.
fn setup(cx: &mut Ctx, rec: &TrailRecord) -> Result<(), Error> {
    if rec.model == NO_MODEL {
        return Ok(());
    }
    let Some(locus) = cx.locus else {
        return Ok(());
    };
    let s = cx.var(1)?;
    let k = cx.item_index;
    if cx.part.history[k].is_none() {
        cx.st(s + 4, 1)?[0] = rec.samples;
        cx.part.history[k] = Some(vec![locus; rec.samples as usize]);
    }
    let mi = model_index(cx, rec.model)?;
    let model = &mut cx.models[mi];
    let mut q = 0i32;
    for g in &mut model.groups {
        match g.kind {
            4 | 6 => {
                for p in &mut g.polys {
                    p.vertices = [0, 1, 2, 3].map(|c| (q * 2 + c) as i16 as u16);
                    for c in &mut p.colours {
                        c[0] = 0xff;
                        c[1] = 0xff;
                        c[2] = 0xff;
                    }
                    q += 1;
                }
            }
            // The game prints "no support poly-type!" and leaves the strip as is.
            _ => return Ok(()),
        }
    }
    if model.positions.len() as i32 == model.segments as i32 * 2 + 2 {
        update(cx, mi, rec, s, locus)?;
    }
    Ok(())
}

fn update(cx: &mut Ctx, mi: usize, rec: &TrailRecord, s: usize, locus: Locus) -> Result<(), Error> {
    let cur = cx.get_u32(s)? as i32;
    let cnt = cx.st(s + 4, 1)?[0] as usize;
    let on = cx.st(s + 5, 1)?[0] != 0;
    let halted = cx.halted;
    if !(3..=128).contains(&cnt) {
        return Err(Error::new(format!("trail: {cnt} samples (3..=128 work)")));
    }
    let k = cx.item_index;
    let hist = cx.part.history[k]
        .as_mut()
        .ok_or_else(|| Error::new("trail: no sample buffer"))?;
    let slot = usize::try_from(cur)
        .ok()
        .filter(|&c| c < hist.len() && c < cnt)
        .ok_or_else(|| Error::new(format!("trail: sample {cur} of {cnt}")))?;
    hist[slot] = locus;
    let hist = hist.clone();
    let model: &mut Model = &mut cx.models[mi];
    let n = model.segments as i32;
    let base = xyz(&locus[0]);
    for edge in 0..2 {
        let p: Vec<V3> = (0..cnt as i32)
            .map(|i| {
                let mut idx = cur - i;
                if idx < 0 {
                    idx += cnt as i32;
                }
                let sample: &Locus = &hist[idx as usize];
                sub(xyz(&sample[edge]), base)
            })
            .collect();
        let m = spline_terms(&p);
        for i in 0..=n {
            let t = i as f32 / n as f32 * (cnt - 1) as f32;
            let r = spline_at(&p, &m, t);
            model.positions[(2 * i) as usize + edge] = r.map(to_i16);
        }
    }

    let mut dup = 0;
    if on {
        for i in (1..=n).rev() {
            if model.positions[2 * i as usize] != model.positions[2 * (i - 1) as usize] {
                break;
            }
            dup += 1;
        }
    }

    if rec.lean != 0 {
        let mut a = 1.0f32;
        let mut da = a;
        if n - dup > 0 {
            da = a / (if dup > 0 { n - dup } else { n }) as f32;
        }
        for i in 0..=n as usize {
            let v0 = model.positions[2 * i].map(|x| x as f32);
            let v1 = model.positions[2 * i + 1].map(|x| x as f32);
            let r = [0, 1, 2].map(|c| v0[c] * a + v1[c] * (1.0 - a));
            a -= da;
            model.positions[2 * i] = r.map(to_i16);
            if a <= 0.0 {
                a = 0.0;
            }
        }
    }

    if on {
        fade(model, rec, n - dup)?;
    }

    if rec.hold == 0 {
        if !halted {
            let next = (cur as u32).wrapping_add(1);
            if next >= cnt as u32 {
                cx.set_u32(s, 0)?;
                cx.st(s + 5, 1)?[0] = 0;
            } else {
                cx.set_u32(s, next)?;
            }
        }
        *cx.anchor = Some(locus[0]);
    }
    Ok(())
}

/// Alpha from 0x80 at the newest sample down to zero over the `m` moving
/// segments (the rest transparent), and texture columns spread over them.
fn fade(model: &mut Model, rec: &TrailRecord, m: i32) -> Result<(), Error> {
    let (x, w, y, h) = uv_window(rec.window);
    let mut a = 128.0f32;
    let mut da = 0.0f32;
    let mut c = 0i32;
    let (mut pos, step);
    if m <= 0 {
        a = da;
        pos = 0;
        step = 0;
    } else {
        pos = x;
        step = (w - x).wrapping_div(m);
        da = a / m as f32;
    }
    for g in &mut model.groups {
        let textured = match g.kind {
            4 => false,
            6 => true,
            k => {
                return Err(Error::new(format!(
                    "trail: primitive kind {k} (the game stops here)"
                )));
            }
        };
        for p in &mut g.polys {
            if c >= m {
                for col in &mut p.colours {
                    col[3] = 0;
                }
            } else {
                let ai = a as i32;
                p.colours[1][3] = ai as u8;
                p.colours[0][3] = ai as u8;
                let next = ((ai as u8) as f32 - da) as i32 as u8;
                p.colours[2][3] = next;
                p.colours[3][3] = next;
            }
            if textured {
                let np = pos.wrapping_add(step);
                p.uvs[0][0] = pos as i16 as u16;
                p.uvs[1][0] = pos as i16 as u16;
                a -= da;
                for col in &mut p.colours {
                    col[0] = 0xff;
                    col[1] = 0xff;
                    col[2] = 0xff;
                }
                p.uvs[3][0] = (np - 1) as i16 as u16;
                p.uvs[2][0] = (np - 1) as i16 as u16;
                pos = np;
                p.uvs[0][1] = h as i16 as u16;
                p.uvs[2][1] = h as i16 as u16;
                p.uvs[1][1] = y as i16 as u16;
                p.uvs[3][1] = y as i16 as u16;
            } else {
                a -= da;
                pos = pos.wrapping_add(step);
            }
            if w < pos {
                pos = w;
            }
            if a < 0.0 {
                a = 0.0;
            }
            c += 1;
        }
    }
    Ok(())
}

/// The draw slot: rebuild, then draw the strip at the newest base sample.
/// `Ok(false)` when the record asks for a draw path that is not ported.
pub(crate) fn draw(cx: &mut Ctx) -> Result<bool, Error> {
    let rec = TrailRecord::read(cx)?;
    setup(cx, &rec)?;
    if rec.model == NO_MODEL {
        return Ok(true);
    }
    let Some(locus) = cx.locus else {
        return Ok(true);
    };
    let c = cx.var(0)? + 8;
    let colour: [u8; 4] = cx.st(c, 4)?.try_into().expect("4 bytes");
    if colour[3] == 0 {
        return Ok(true);
    }
    let mi = model_index(cx, rec.model)?;
    let model = &cx.models[mi];
    let flags = draw_flags(&rec, model.flags);
    if flags & DRAW_DIRECT == 0 || flags & DRAW_ALT != 0 || rec.gs_state != [0, 0] {
        return Ok(false);
    }
    let mut t = IDENTITY;
    t[3] = locus[0];
    let hdr = DrawHeader {
        flags,
        alpha: [model.alpha, model.alpha_fix],
        colour,
        ..DrawHeader::default()
    };
    let draw: Option<ModelDraw> = render::direct(
        model,
        mi,
        &hdr,
        &t,
        &cx.frames.view_proj,
        cx.own_textures,
        cx.monochrome,
    );
    match draw {
        Some(d) => {
            cx.draws.push(DrawRequest::Model(d));
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Packet flags from the record and the model's flags.
pub fn draw_flags(rec: &TrailRecord, model_flags: u32) -> u32 {
    let mut f = 0;
    if rec.path & 2 != 0 {
        f = DRAW_DIRECT;
    } else if rec.path & 1 != 0 {
        f = DRAW_CLIPPED;
    }
    if model_flags & crate::model::MODEL_NO_DEPTH_WRITE == 0 {
        f |= DRAW_DEPTH_WRITE;
    }
    if model_flags & crate::model::MODEL_TWO_SIDED == 0 {
        f |= DRAW_CULL;
    }
    if rec.alt[0] != 0 {
        f |= 0x200;
    }
    if rec.alt[1] != 0 {
        f |= 0x100;
    }
    if rec.view_normals != 0 {
        f |= 0x2000;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_codes() {
        assert_eq!(uv_window([0, 0, 0]), (16, 4080, 16, 4080));
        assert_eq!(uv_window([1, 2, 3]), (3088, 5104, 16, 1008));
    }

    #[test]
    fn spline_passes_through_its_points() {
        let p: Vec<V3> = (0..8)
            .map(|i| {
                let a = i as f32 * 0.4;
                [100.0 * a.cos(), 100.0 * a.sin(), i as f32 * 3.0]
            })
            .collect();
        let m = spline_terms(&p);
        assert_eq!(m[0], [0.0; 3]);
        assert_eq!(m[7], [0.0; 3]);
        for (i, q) in p.iter().enumerate() {
            let r = spline_at(&p, &m, i as f32);
            for c in 0..3 {
                assert!((r[c] - q[c]).abs() < 1e-3, "{i}: {r:?} vs {q:?}");
            }
        }
        // A straight line stays straight between its points.
        let l: Vec<V3> = (0..5).map(|i| [i as f32 * 10.0, 0.0, 0.0]).collect();
        let m = spline_terms(&l);
        assert!(m.iter().all(|v| v.iter().all(|x| x.abs() < 1e-6)));
        assert_eq!(spline_at(&l, &m, 2.5), [25.0, 0.0, 0.0]);
    }

    #[test]
    fn spline_matches_the_tridiagonal_system() {
        // Interior terms satisfy m[i-1] + 4 m[i] + m[i+1] = p[i+1] - 2 p[i] + p[i-1].
        let p: Vec<V3> = [0.0f32, 3.0, -1.0, 4.0, 4.0, -2.0]
            .iter()
            .map(|&x| [x, 2.0 * x, -x])
            .collect();
        let m = spline_terms(&p);
        for i in 1..p.len() - 1 {
            for c in 0..3 {
                let lhs = m[i - 1][c] + 4.0 * m[i][c] + m[i + 1][c];
                let rhs = p[i + 1][c] - 2.0 * p[i][c] + p[i - 1][c];
                assert!((lhs - rhs).abs() < 1e-4, "{i}/{c}: {lhs} vs {rhs}");
            }
        }
    }

    #[test]
    fn flags_for_the_direct_path() {
        let rec = TrailRecord {
            model: 4,
            path: 2,
            alt: [0, 0],
            view_normals: 0,
            gs_state: [0, 0],
            hold: 0,
            samples: 8,
            lean: 0,
            window: [0; 3],
        };
        assert_eq!(draw_flags(&rec, 7), DRAW_DIRECT);
        assert_eq!(
            draw_flags(&rec, 4),
            DRAW_DIRECT | DRAW_DEPTH_WRITE | DRAW_CULL
        );
        let clip = TrailRecord { path: 1, ..rec };
        assert_eq!(draw_flags(&clip, 7), DRAW_CLIPPED);
    }

    #[test]
    fn locus_point_runs_along_the_bone() {
        let mut bone = IDENTITY;
        bone[0] = [0.0, 1.0, 0.0, 0.0];
        bone[3] = [10.0, 20.0, 30.0, 1.0];
        assert_eq!(locus_point(&bone, 50.0, 0.5, None), [10.0, 45.0, 30.0, 1.0]);
        assert_eq!(
            locus_point(&bone, 50.0, 1.0, Some([2.0, 0.0, 1.0])),
            [10.0, 72.0, 31.0, 1.0]
        );
    }
}
