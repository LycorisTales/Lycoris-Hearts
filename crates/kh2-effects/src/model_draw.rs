//! The model draw programs: a DPD model through the part's draw matrix,
//! tinted by the Color block in variable 0.
//!
//! DrawMdl3 takes the model's own ALPHA; DrawMdlSemi3 takes it from the
//! record; DrawMdlTs3 also scrolls the texture by a position and rate it
//! integrates in variable 2. DrawMdlLoop and DrawMdlLoopZ scroll by two
//! wrapping positions in variable 2 and may take their ALPHA from the
//! record; only DrawMdlLoopZ has the depth matrix.

use crate::Error;
use crate::model::{MODEL_NO_DEPTH_WRITE, MODEL_TWO_SIDED};
use crate::programs::Ctx;
use crate::render::{self, DRAW_CLIPPED, DRAW_CULL, DRAW_DEPTH_WRITE, DRAW_DIRECT, DrawHeader};
use crate::vm::DrawRequest;

/// Record model value that turns the program off.
pub const NO_MODEL: i32 = 0xffff;

/// The record's flag bytes, in the order the draws read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawBytes {
    /// Bit 1 the direct draw, bit 0 the clipping draw.
    pub path: u8,
    pub alt: u8,
    /// View-space normals (lit models only).
    pub view_normals: u8,
    pub alt2: u8,
    /// Depth from the matrix in the depth variable.
    pub depth: u8,
    /// Extra GS state sent around the draw.
    pub gs_state: [u8; 2],
}

/// Packet flags from the record bytes and the model's flags.
pub fn flags(b: &DrawBytes, model_flags: u32) -> u32 {
    let mut f = 0;
    if b.path & 2 != 0 {
        f = DRAW_DIRECT;
    } else if b.path & 1 != 0 {
        f = DRAW_CLIPPED;
    }
    if model_flags & MODEL_NO_DEPTH_WRITE == 0 {
        f |= DRAW_DEPTH_WRITE;
    }
    if model_flags & MODEL_TWO_SIDED == 0 {
        f |= DRAW_CULL;
    }
    if b.alt != 0 {
        f |= 0x200;
    }
    if b.alt2 != 0 {
        f |= 0x100;
    }
    if b.view_normals != 0 {
        f |= 0x2000;
    }
    f
}

/// Which model program is drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Semi,
    Scroll,
    Loop,
    LoopZ,
}

fn bytes(cx: &Ctx, kind: Kind) -> Result<DrawBytes, Error> {
    let b = |o: usize| cx.rec_u8(o);
    Ok(match kind {
        Kind::Plain => DrawBytes {
            path: b(8)?,
            alt: b(9)?,
            view_normals: b(0xa)?,
            alt2: b(0xb)?,
            depth: b(0xc)?,
            gs_state: [b(0xd)?, b(0xe)?],
        },
        Kind::Semi => DrawBytes {
            path: b(0xa)?,
            alt: b(0xb)?,
            view_normals: b(0xc)?,
            alt2: b(0xd)?,
            depth: b(0xe)?,
            gs_state: [0, 0],
        },
        Kind::Loop | Kind::LoopZ => DrawBytes {
            path: b(0x22)?,
            alt: b(0x23)?,
            alt2: b(0x24)?,
            view_normals: b(0x25)?,
            depth: if kind == Kind::LoopZ { b(0x26)? } else { 0 },
            gs_state: [0, 0],
        },
        Kind::Scroll => DrawBytes {
            path: b(0x20)?,
            alt: b(0x21)?,
            view_normals: b(0x22)?,
            alt2: b(0x23)?,
            depth: b(0x24)?,
            gs_state: [0, b(0x25)?],
        },
    })
}

/// The draw slot. `Ok(false)` when the draw needs a path that is not ported.
pub(crate) fn draw(cx: &mut Ctx, kind: Kind) -> Result<bool, Error> {
    let id = cx.rec_i32(4)?;
    if id == NO_MODEL {
        return Ok(true);
    }
    let c = cx.var(0)? + 8;
    let s = cx.st(c, 4)?;
    let colour = [s[0], s[1], s[2], s[3]];
    if colour[3] == 0 {
        return Ok(true);
    }
    let mi = cx
        .models
        .iter()
        .position(|m| m.id as i32 == id)
        .ok_or_else(|| Error::new(format!("model draw: no model {id}")))?;
    let b = bytes(cx, kind)?;
    let model_flags = cx.models[mi].flags;
    let mut flags = flags(&b, model_flags);
    if matches!(kind, Kind::Loop | Kind::LoopZ) && b.view_normals != 0 {
        flags &= !DRAW_CULL;
    }
    // The clipping draw differs from the direct one only in its near-plane
    // clipping, which the renderer does itself; with neither path bit the
    // same draw goes to the depth-sorted list unclipped.
    if flags & 0x300 != 0 {
        return Ok(false);
    }
    // Only the direct draw sends the extra GS state: the first byte a
    // depth-only pass (not ported), the second the depth test off.
    let direct = flags & DRAW_DIRECT != 0;
    if direct && b.gs_state[0] != 0 {
        return Ok(false);
    }
    let depth_test = !(direct && b.gs_state[1] != 0);
    let alpha = match kind {
        Kind::Semi => [cx.rec_u8(8)?, cx.rec_u8(9)?],
        Kind::Loop | Kind::LoopZ if cx.rec_u8(0x20)? != 0xff => {
            [cx.rec_u8(0x20)?, cx.rec_u8(0x21)?]
        }
        _ => [cx.models[mi].alpha, cx.models[mi].alpha_fix],
    };
    let uv_offset = match kind {
        Kind::Scroll | Kind::Loop | Kind::LoopZ => {
            let p = cx.var(2)?;
            let (a, b) = if kind == Kind::Scroll {
                (0, 12)
            } else {
                (4, 16)
            };
            let x = cx.get_f32(p + a)?;
            let y = cx.get_f32(p + b)?;
            [(x * 65536.0) as i32, (y * 65536.0) as i32]
        }
        _ => [0, 0],
    };
    let depth_var = if matches!(kind, Kind::Scroll | Kind::LoopZ) {
        3
    } else {
        2
    };
    let depth = if b.depth != 0 {
        Some(cx.read_mat(cx.var(depth_var)?)?)
    } else {
        None
    };
    let hdr = DrawHeader {
        flags,
        alpha,
        uv_offset,
        colour,
        ..DrawHeader::default()
    };
    let draw = cx.part.draw;
    match render::direct_view(
        &cx.models[mi],
        mi,
        &hdr,
        &draw,
        depth.as_ref(),
        cx.own_textures,
        cx.monochrome,
        cx.part.vertices.as_deref(),
    ) {
        Some(mut d) => {
            d.depth_test = depth_test;
            cx.draws.push(DrawRequest::Model(d));
            Ok(true)
        }
        None => Ok(false),
    }
}

/// DrawMdlTs3's scroll block (variable 2): x, its rate and acceleration,
/// then the same for y.
pub(crate) fn scroll_construct(cx: &mut Ctx) -> Result<(), Error> {
    cx.zero(2, 24)
}

/// Rates step by their accelerations and positions by their rates; a due
/// record then adds its six values.
pub(crate) fn scroll_calc(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let p = cx.var(2)?;
    let mut v = [0f32; 6];
    for (i, x) in v.iter_mut().enumerate() {
        *x = cx.get_f32(p + 4 * i)?;
    }
    v[1] += v[2];
    v[0] += v[1];
    v[4] += v[5];
    v[3] += v[4];
    if cx.due()? {
        for (i, x) in v.iter_mut().enumerate() {
            *x += cx.rec_f32(8 + 4 * i)?;
        }
    }
    for (i, x) in v.iter().enumerate() {
        cx.set_f32(p + 4 * i, *x)?;
    }
    Ok(())
}

/// The morph program's blend (variable 0): factor, rate, acceleration.
/// The rate steps, then the factor; a due record adds to all three.
pub(crate) fn morph_calc(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let o = cx.var(0)?;
    let rate = cx.get_f32(o + 4)? + cx.get_f32(o + 8)?;
    cx.set_f32(o + 4, rate)?;
    let t = cx.get_f32(o)? + rate;
    cx.set_f32(o, t)?;
    if cx.due()? {
        for k in 0..3 {
            let v = cx.get_f32(o + 4 * k)? + cx.rec_f32(0xc + 4 * k)?;
            cx.set_f32(o + 4 * k, v)?;
        }
    }
    Ok(())
}

/// The morph draw: the record's two models' vertices blended by the
/// factor, left for the part's later draws and emitters.
pub(crate) fn morph_draw(cx: &mut Ctx) -> Result<(), Error> {
    let from = cx.rec_i32(4)?;
    let to = cx.rec_i32(8)?;
    if from == NO_MODEL && to == NO_MODEL {
        return Ok(());
    }
    let t = cx.get_f32(cx.var(0)?)?;
    let find = |id: i32| {
        cx.models
            .iter()
            .find(|m| m.id as i32 == id)
            .ok_or_else(|| Error::new(format!("morph: no model {id}")))
    };
    let a = &find(from)?.positions;
    let b = &find(to)?.positions;
    if b.len() < a.len() {
        return Err(Error::new(format!(
            "morph: model {to} has {} vertices, {from} has {}",
            b.len(),
            a.len()
        )));
    }
    let lerp = |a: i16, b: i16| ((b as i32 - a as i32) as f32 * t + a as f32) as i32 as i16;
    let out = a
        .iter()
        .zip(b)
        .map(|(a, b)| [lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2])])
        .collect();
    cx.part.vertices = Some(out);
    Ok(())
}

/// The looping draws' scroll (variable 2): a started flag, then position,
/// rate and acceleration for each of two axes.
pub(crate) fn loop_construct(cx: &mut Ctx) -> Result<(), Error> {
    cx.zero(2, 4)
}

pub(crate) fn loop_reset(cx: &mut Ctx) -> Result<(), Error> {
    let p = cx.var(2)?;
    for o in [8, 12, 20, 24] {
        cx.set_f32(p + o, 0.0)?;
    }
    Ok(())
}

/// The first tick starts both positions at the record's; a due record
/// adds to the rates and accelerations; then, unless a loop is replaying,
/// rates step, positions step and wrap at 32768.
pub(crate) fn loop_calc(cx: &mut Ctx) -> Result<(), Error> {
    let p = cx.var(2)?;
    if cx.get_u32(p)? == 0 {
        let a = cx.rec_f32(8)?;
        let b = cx.rec_f32(0x14)?;
        cx.set_u32(p, cx.rec.max(1))?;
        cx.set_f32(p + 4, a)?;
        cx.set_f32(p + 16, b)?;
        for o in [8, 12, 20, 24] {
            cx.set_f32(p + o, 0.0)?;
        }
    }
    if cx.halted {
        return Ok(());
    }
    let mut v = [0f32; 6];
    for (i, x) in v.iter_mut().enumerate() {
        *x = cx.get_f32(p + 4 + 4 * i)?;
    }
    if cx.due()? {
        v[1] += cx.rec_f32(0xc)?;
        v[2] += cx.rec_f32(0x10)?;
        v[4] += cx.rec_f32(0x18)?;
        v[5] += cx.rec_f32(0x1c)?;
    }
    if cx.fast_forward {
        for (i, x) in v.iter().enumerate() {
            cx.set_f32(p + 4 + 4 * i, *x)?;
        }
        return Ok(());
    }
    v[1] += v[2];
    v[0] += v[1];
    v[4] += v[5];
    v[3] += v[4];
    v[0] %= 32768.0;
    v[3] %= 32768.0;
    for (i, x) in v.iter().enumerate() {
        cx.set_f32(p + 4 + 4 * i, *x)?;
    }
    Ok(())
}
