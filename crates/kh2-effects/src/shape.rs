//! The shape renderer and the DrawShapeX program.
//!
//! A shape frame is a list of sprites: two corners for screen-aligned
//! sprites, four for rotated quads (frame flag 8), each with a texture
//! window, a colour and its own ALPHA setting. The draw matrix takes the
//! corners (12.4 fixed point, z 0) to view space; an optional second matrix
//! gives the depth instead.
//!
//! Output is in view space (x right, y down, z forward, the scene's
//! projection left to the renderer). A screen-aligned sprite becomes the
//! view-space rectangle at its depth that projects onto the same screen box.

use crate::Error;
use crate::dpd::{Shape, ShapeFrame, Tex0};
use crate::math::{self, Mat4, Vec4};
use crate::programs::{Ctx, monochrome};
use crate::render::AlphaMode;
use crate::vm::DrawRequest;

/// Shape draw flag: the frame's sprites join the sorted transparent list.
pub const SHAPE_SORTED: u16 = 0x80;
/// Shape draw flag: drawn without a depth test.
pub const SHAPE_NO_DEPTH_TEST: u16 = 0x10;
/// Shape draw flag: depth writes on.
pub const SHAPE_DEPTH_WRITE: u16 = 0x100;
/// Shape draw flag: fogged.
pub const SHAPE_FOG: u16 = 0x800;
/// Shape draw flags of the draw paths that are not ported.
pub const SHAPE_UNPORTED: u16 = 0xc00;
/// Frame flag: four corners per sprite.
pub const FRAME_ROTATED: i16 = 8;

/// No shape: the record turns the program off.
pub const NO_SHAPE: i32 = 0xffff;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeVertex {
    /// View-space position.
    pub position: [f32; 3],
    /// Normalised texture coordinates.
    pub uv: [f32; 2],
}

/// One sprite as four corners drawn as the strip (0, 1, 2), (1, 2, 3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeQuad {
    pub vertices: [ShapeVertex; 4],
    /// R G B A, 0x80 = 1.0; the texel is modulated by it.
    pub rgba: [u8; 4],
    pub alpha: AlphaMode,
    /// TEX0 the sprite samples (texture coordinates clamp).
    pub tex0: Tex0,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeDraw {
    /// Index of the shape in its DPD and the frame drawn.
    pub shape: usize,
    pub frame: usize,
    pub quads: Vec<ShapeQuad>,
    /// Depth test on (greater passes); writes only when `depth_write`.
    pub depth_test: bool,
    pub depth_write: bool,
    pub fog: bool,
    /// Alpha test: texels with alpha 0 are dropped.
    pub alpha_test: bool,
    /// Depth bias: the clip-space depth moves by `-bias · 1e7 / w` before
    /// the divide (`w` the clip w of the draw's origin); negative values
    /// pull the draw toward the eye.
    pub depth_bias: f32,
    /// View depth of the draw's origin (the `w` the bias divides by).
    pub origin_depth: f32,
}

/// The game's screen depth is this over the view depth, plus a constant.
fn depth_term() -> f32 {
    let (near, far, front, back) = (1.0f32, 4_000_000.0f32, 1.0f32, 16_770_000.0f32);
    near * far * (back - front) / (far - near)
}

impl ShapeDraw {
    /// The factor that slides the draw's view-space corners along their
    /// sight lines to the depth the bias gives them. `unit` is the scene's
    /// units per effect unit. `None` when the bias puts the draw past the
    /// far end of the depth range.
    pub fn bias_factor(&self, unit: f32) -> Option<f32> {
        bias_factor(self.depth_bias, self.origin_depth, unit)
    }
}

/// The factor that slides view-space positions along their sight lines to
/// the depth a bias gives them, for a draw whose origin is at view depth
/// `origin_depth`. `None` when the bias puts the draw past the far end of
/// the depth range.
pub fn bias_factor(bias: f32, origin_depth: f32, unit: f32) -> Option<f32> {
    if bias == 0.0 {
        return Some(1.0);
    }
    let k = bias * 1e7 / depth_term();
    let d = 1.0 - k * unit / origin_depth;
    (d > 0.0).then(|| 1.0 / d)
}

/// What a shape draw program hands the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeParams {
    pub flags: u16,
    /// Colour the sprite colours are scaled by (0x80 = 1.0).
    pub colour: [u8; 4],
    /// Corner to view space.
    pub matrix: Mat4,
    /// Corner to view space for the depth only.
    pub depth: Option<Mat4>,
    /// Added to the frame TEX0's TBP and CBP.
    pub tex_offset: [u16; 2],
}

fn corner(matrix: &Mat4, c: [i16; 2]) -> Vec4 {
    math::apply(matrix, &[c[0] as f32 / 16.0, c[1] as f32 / 16.0, 0.0, 1.0])
}

/// The point on `p`'s line of sight at view depth `z`.
fn at_depth(p: Vec4, z: f32) -> [f32; 3] {
    let k = z / p[2];
    [p[0] * k, p[1] * k, z]
}

fn xyz(p: Vec4) -> [f32; 3] {
    [p[0], p[1], p[2]]
}

/// Channel times the scale, truncated; the GS keeps the low byte.
fn modulate(c: [u8; 4], scale: [f32; 4]) -> [u8; 4] {
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = (c[i] as f32 * scale[i]) as i32 as u8;
    }
    out
}

/// Draws one frame. `None` when the flags ask for a path that is not ported.
pub fn draw_frame(frame: &ShapeFrame, p: &ShapeParams, grey: bool) -> Option<Vec<ShapeQuad>> {
    if p.flags & SHAPE_UNPORTED != 0 {
        return None;
    }
    let mut colour = p.colour;
    if grey {
        colour = monochrome(colour);
    }
    let scale = colour.map(|x| x as f32 * (1.0 / 128.0));
    let base = frame
        .tex0
        .raw
        .wrapping_add((p.tex_offset[1] as u64) << 37 | p.tex_offset[0] as u64);
    let rotated = frame.flag & FRAME_ROTATED != 0;
    let mut out = Vec::with_capacity(frame.sprites.len());
    for s in &frame.sprites {
        let u0 = s.s as f32 / 4096.0;
        let v0 = s.t as f32 / 4096.0;
        let u1 = u0 + s.w as f32 / 4096.0;
        let v1 = v0 + s.h as f32 / 4096.0;
        let uvs = [[u0, v0], [u1, v0], [u0, v1], [u1, v1]];
        let positions: [[f32; 3]; 4] = if rotated {
            let Some(c) = s.corners.get(..4) else {
                continue;
            };
            let v: Vec<Vec4> = c.iter().map(|&c| corner(&p.matrix, c)).collect();
            // A corner behind the eye drops the sprite.
            if v.iter().any(|q| q[2] <= 0.0) {
                continue;
            }
            match &p.depth {
                None => [xyz(v[0]), xyz(v[1]), xyz(v[2]), xyz(v[3])],
                Some(d) => {
                    let z: Vec<f32> = c.iter().map(|&c| corner(d, c)[2]).collect();
                    if z.iter().any(|&z| z <= 0.0) {
                        continue;
                    }
                    [
                        at_depth(v[0], z[0]),
                        at_depth(v[1], z[1]),
                        at_depth(v[2], z[2]),
                        at_depth(v[3], z[3]),
                    ]
                }
            }
        } else {
            let (Some(&c0), Some(&c3)) = (s.corners.first(), s.corners.get(1)) else {
                continue;
            };
            let a = corner(&p.matrix, c0);
            let b = corner(&p.matrix, c3);
            if a[2] <= 0.0 || b[2] <= 0.0 {
                continue;
            }
            // The sprite's depth: the second corner's, or the first
            // corner's through the depth matrix.
            let z = match &p.depth {
                None => b[2],
                Some(d) => corner(d, c0)[2],
            };
            if z <= 0.0 {
                continue;
            }
            let a = at_depth(a, z);
            let b = at_depth(b, z);
            [a, [b[0], a[1], z], [a[0], b[1], z], b]
        };
        let mut vertices = [ShapeVertex {
            position: [0.0; 3],
            uv: [0.0; 2],
        }; 4];
        for (k, v) in vertices.iter_mut().enumerate() {
            *v = ShapeVertex {
                position: positions[k],
                uv: uvs[k],
            };
        }
        out.push(ShapeQuad {
            vertices,
            rgba: modulate(s.colour, scale),
            alpha: AlphaMode::from_bytes(s.alpha, s.alpha_fix),
            tex0: Tex0::new(base.wrapping_add((s.pad as u64) << 37)),
        });
    }
    Some(out)
}

/// The shape a record names: by slot number, else by list position.
pub(crate) fn shape_index(shapes: &[Shape], id: i32) -> Option<usize> {
    shapes
        .iter()
        .position(|s| s.number as i32 == id)
        .or_else(|| usize::try_from(id).ok().filter(|&i| i < shapes.len()))
}

/// Animation state (variable 0): tick counter, frame, frame drawn.
pub(crate) fn construct(cx: &mut Ctx) -> Result<(), Error> {
    cx.zero(0, 6)
}

/// Steps the animation by the record's speed against each frame's wait;
/// the last frame loops when its head says so, else holds.
pub(crate) fn calc(cx: &mut Ctx) -> Result<(), Error> {
    if cx.halted {
        return Ok(());
    }
    let id = cx.rec_i32(4)?;
    if id == NO_SHAPE {
        return Ok(());
    }
    let Some(si) = shape_index(cx.shapes, id) else {
        return Err(Error::new(format!("shape {id} missing")));
    };
    let v = cx.var(0)?;
    let speed = cx.rec_u16(8)?;
    let count = cx.shapes[si].seq_count as i32;
    let frame = cx.get_u16(v + 2)?;
    let shown = cx.get_u16(v + 4)? as usize;
    let (wait, flag) = cx.shapes[si]
        .frames
        .get(shown)
        .map(|f| (f.wait, f.seq_flag))
        .ok_or_else(|| Error::new(format!("shape {id} has no frame {shown}")))?;
    cx.set_u16(v + 4, frame)?;
    let mut cnt = cx.get_u16(v)?.wrapping_add(speed);
    let mut next = frame;
    if cnt as i32 >= wait as i32 {
        cnt = cnt.wrapping_sub(wait as u16);
        next = frame.wrapping_add(1);
        if next as i32 >= count {
            cnt = 0;
            next = if flag & 0x80 != 0 { 0 } else { frame };
        }
    }
    cx.set_u16(v, cnt)?;
    cx.set_u16(v + 2, next)
}

/// The draw slot: the frame the animation shows, through the part's draw
/// matrix (and the depth matrix in variable 3 when the record asks).
pub(crate) fn draw(cx: &mut Ctx) -> Result<bool, Error> {
    let id = cx.rec_i32(4)?;
    if id == NO_SHAPE {
        return Ok(true);
    }
    let Some(si) = shape_index(cx.shapes, id) else {
        return Err(Error::new(format!("shape {id} missing")));
    };
    let mut flags = 0u16;
    if cx.rec_u8(0xf)? == 0 {
        flags = SHAPE_SORTED;
    }
    if cx.rec_u8(0x10)? == 1 {
        flags |= SHAPE_NO_DEPTH_TEST;
    }
    if cx.rec_u8(0xc)? != 0 {
        flags |= SHAPE_FOG;
    }
    if cx.rec_u8(0xd)? != 0 {
        flags |= 0x400;
    }
    let depth = if cx.rec_u8(0xe)? != 0 {
        Some(cx.read_mat(cx.var(3)?)?)
    } else {
        None
    };
    let c = cx.var(1)? + 8;
    let s = cx.st(c, 4)?;
    let colour = [s[0], s[1], s[2], s[3]];
    let shown = cx.get_u16(cx.var(0)? + 4)? as usize;
    let Some(frame) = cx.shapes[si].frames.get(shown) else {
        return Err(Error::new(format!("shape {id} has no frame {shown}")));
    };
    let params = ShapeParams {
        flags,
        colour,
        matrix: cx.part.draw,
        depth,
        tex_offset: [0, 0],
    };
    let Some(quads) = draw_frame(frame, &params, cx.monochrome) else {
        return Ok(false);
    };
    cx.draws.push(DrawRequest::Shape(ShapeDraw {
        shape: si,
        frame: shown,
        quads,
        depth_test: flags & SHAPE_NO_DEPTH_TEST == 0,
        depth_write: flags & SHAPE_DEPTH_WRITE != 0,
        fog: flags & SHAPE_FOG != 0,
        alpha_test: true,
        depth_bias: 0.0,
        origin_depth: 0.0,
    }));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpd::Sprite;
    use crate::math::IDENTITY;

    #[test]
    fn bias_slides_to_the_biased_screen_depth() {
        let draw = |bias: f32, origin: f32| ShapeDraw {
            shape: 0,
            frame: 0,
            quads: Vec::new(),
            depth_test: true,
            depth_write: false,
            fog: false,
            alpha_test: true,
            depth_bias: bias,
            origin_depth: origin,
        };
        assert_eq!(draw(0.0, 50.0).bias_factor(2.0), Some(1.0));
        // A negative bias pulls toward the eye: the moved corner's screen
        // depth is the biased one.
        let (b, w) = (f64::from(depth_term()), 300.0f64);
        let f = f64::from(draw(-30.0, 300.0).bias_factor(1.0).unwrap());
        assert!(f < 1.0);
        let biased = b / w + 30.0 * 1e7 / (w * w);
        assert!((b / (w * f) - biased).abs() < 1e-3 * biased);
        // Scene units scale the origin depth and the bias together.
        let g = draw(-30.0, 600.0).bias_factor(2.0).unwrap();
        assert!((f64::from(g) - f).abs() < 1e-6);
        // Past the far end: no place.
        assert_eq!(draw(1e9, 1.0).bias_factor(1.0), None);
    }

    fn sprite(corners: Vec<[i16; 2]>) -> Sprite {
        Sprite {
            corners,
            s: 0,
            t: 2048,
            w: 4096,
            h: 1024,
            colour: [0x80, 0x40, 0xff, 0x80],
            alpha: 0x48,
            alpha_fix: 0,
            alpha_code: 0x43,
            pad: 2,
        }
    }

    fn frame(flag: i16, sprites: Vec<Sprite>) -> ShapeFrame {
        ShapeFrame {
            address: 0,
            wait: 512,
            seq_flag: 0,
            flag,
            vu_address: 0,
            tex0: Tex0::new(0x2a00 | (0x2e34u64 << 37)),
            sprites,
        }
    }

    /// Corners at 12.4 fixed point, the eye 100 units back along z.
    fn params(depth: Option<Mat4>) -> ShapeParams {
        let mut m = IDENTITY;
        m[3] = [0.0, 0.0, 100.0, 1.0];
        ShapeParams {
            flags: 0,
            colour: [0x80, 0x80, 0x40, 0],
            matrix: m,
            depth,
            tex_offset: [0, 0],
        }
    }

    #[test]
    fn sprite_becomes_a_rectangle_at_its_depth() {
        let f = frame(0, vec![sprite(vec![[-160, -320], [160, 320]])]);
        let q = draw_frame(&f, &params(None), false).unwrap();
        assert_eq!(q.len(), 1);
        let v = q[0].vertices;
        assert_eq!(v[0].position, [-10.0, -20.0, 100.0]);
        assert_eq!(v[1].position, [10.0, -20.0, 100.0]);
        assert_eq!(v[2].position, [-10.0, 20.0, 100.0]);
        assert_eq!(v[3].position, [10.0, 20.0, 100.0]);
        assert_eq!(v[0].uv, [0.0, 0.5]);
        assert_eq!(v[3].uv, [1.0, 0.75]);
        // 0x80 · 0x80/128, 0x40 · 0x80/128, 0xff · 0x40/128, 0x80 · 0/128.
        assert_eq!(q[0].rgba, [0x80, 0x40, 0x7f, 0]);
        assert_eq!(q[0].alpha.alpha, 0x48);
        // The sprite's pad byte moves the CLUT pointer.
        assert_eq!((q[0].tex0.tbp, q[0].tex0.cbp), (0x2a00, 0x2e36));
    }

    #[test]
    fn depth_matrix_slides_corners_along_their_sight_lines() {
        let mut d = IDENTITY;
        d[3] = [0.0, 0.0, 50.0, 1.0];
        let f = frame(0, vec![sprite(vec![[-160, -320], [160, 320]])]);
        let q = draw_frame(&f, &params(Some(d)), false).unwrap();
        let v = q[0].vertices;
        assert_eq!(v[0].position, [-5.0, -10.0, 50.0]);
        assert_eq!(v[3].position, [5.0, 10.0, 50.0]);
    }

    #[test]
    fn rotated_quads_keep_their_corners() {
        let s = Sprite {
            corners: vec![[0, 0], [160, 0], [0, 160], [160, 160]],
            ..sprite(vec![])
        };
        let f = frame(FRAME_ROTATED, vec![s]);
        let q = draw_frame(&f, &params(None), false).unwrap();
        let v = q[0].vertices;
        assert_eq!(v[1].position, [10.0, 0.0, 100.0]);
        assert_eq!(v[2].position, [0.0, 10.0, 100.0]);
        assert_eq!(v[1].uv, [1.0, 0.5]);
        assert_eq!(v[2].uv, [0.0, 0.75]);
        // Behind the eye: dropped.
        let mut p = params(None);
        p.matrix[3][2] = -1.0;
        assert!(draw_frame(&f, &p, false).unwrap().is_empty());
        p.flags = 0x400;
        assert!(draw_frame(&f, &p, false).is_none());
    }
}
