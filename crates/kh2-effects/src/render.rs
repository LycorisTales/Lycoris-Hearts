//! The direct model draw in a renderer-neutral form: per-vertex colour and
//! texture coordinates, the texture and the blend state a model draw sets.

use crate::dpd::{Dpd, Tex0};
use crate::math::{self, Mat4};
use crate::model::{Model, PrimGroup};
use crate::programs::monochrome;

/// Draw flag: the direct (unclipped) draw.
pub const DRAW_DIRECT: u32 = 4;
/// Draw flag: depth writes on.
pub const DRAW_DEPTH_WRITE: u32 = 8;
/// Draw flag: back faces dropped.
pub const DRAW_CULL: u32 = 0x10;
/// Draw flag: positions are already transformed.
pub const DRAW_PRETRANSFORMED: u32 = 0x40;
/// Draw flag: the near-clipping draw.
pub const DRAW_CLIPPED: u32 = 0x80;
/// Draw flags selecting the second family of draws.
pub const DRAW_ALT: u32 = 0x300;
/// Draw flag: positions are four floats instead of three halves.
pub const DRAW_FLOAT_POSITIONS: u32 = 0x400;

/// GS ALPHA: `((A - B) * C >> 7) + D` with A, B, D picking source colour (0),
/// destination colour (1) or zero (2), and C picking source alpha (0),
/// destination alpha (1) or FIX (2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlphaMode {
    /// GS ALPHA register value (0x48 additive, 0x44 normal, ...).
    pub alpha: u64,
    pub fix: u8,
}

/// Common ALPHA settings by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// 0x48: Cs * As + Cd.
    Additive,
    /// 0x44: (Cs - Cd) * As + Cd.
    Normal,
    /// 0x88: Cs * As, the destination dropped.
    SourceOnly,
    /// Any other setting; read the fields.
    Other,
}

impl AlphaMode {
    /// From the low and FIX bytes models store.
    pub fn from_bytes(low: u8, fix: u8) -> Self {
        Self {
            alpha: low as u64 | (fix as u64) << 32,
            fix,
        }
    }

    pub fn a(&self) -> u8 {
        (self.alpha & 3) as u8
    }

    pub fn b(&self) -> u8 {
        (self.alpha >> 2 & 3) as u8
    }

    pub fn c(&self) -> u8 {
        (self.alpha >> 4 & 3) as u8
    }

    pub fn d(&self) -> u8 {
        (self.alpha >> 6 & 3) as u8
    }

    pub fn blend(&self) -> Blend {
        match self.alpha & 0xff {
            0x48 => Blend::Additive,
            0x44 => Blend::Normal,
            0x88 => Blend::SourceOnly,
            _ => Blend::Other,
        }
    }
}

/// GS alpha (0x80 = 1.0) as 0.0..=1.0 (values above 0x80 exceed 1.0).
pub fn alpha_unit(a: u8) -> f32 {
    a as f32 / 128.0
}

/// Where a TEX0 base pointer leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureRef {
    /// A texture of the effect's own DPD, by index.
    Own(usize),
    /// A shared texture below the per-DPD area (texcommon.dpd), by TBP.
    Common { tbp: u16 },
    /// A per-DPD address no texture of the DPD has.
    Missing { tbp: u16 },
}

/// First TBP of the per-DPD texture area; lower pointers are shared textures.
pub const OWN_TEXTURE_BASE: u16 = 0x3000;

impl TextureRef {
    /// Resolves a TBP against a DPD's own textures.
    pub fn resolve(tbp: u16, own: &[Tex0]) -> Self {
        if tbp < OWN_TEXTURE_BASE {
            return Self::Common { tbp };
        }
        match own.iter().position(|t| t.tbp == tbp) {
            Some(i) => Self::Own(i),
            None => Self::Missing { tbp },
        }
    }

    /// Index of a shared texture in texcommon.dpd.
    pub fn common_index(tbp: u16, common: &Dpd) -> Option<usize> {
        common.textures.iter().position(|t| t.tex0.tbp == tbp)
    }
}

/// How a group's vertices form primitives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    /// Three vertices per triangle.
    Triangles,
    /// Four vertices per quad, drawn as the strip (0, 1, 2), (1, 2, 3).
    Quads,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// World position (the model matrix applied).
    pub position: [f32; 3],
    /// Normalised texture coordinates (1.0 = the full texture).
    pub uv: [f32; 2],
    /// R G B A with 0x80 = 1.0; the texture is modulated by it (texel *
    /// colour / 128) when the group's TEX0 says so.
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawGroup {
    pub topology: Topology,
    /// TEX0 as sent, offsets applied; `None` for untextured groups.
    pub tex0: Option<Tex0>,
    pub texture: Option<TextureRef>,
    pub vertices: Vec<Vertex>,
}

/// One model draw, ready for a renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelDraw {
    /// Index of the model in its DPD.
    pub model: usize,
    /// Model to world; `Vertex::position` already has it applied.
    pub model_matrix: Mat4,
    /// World to clip (view then projection), as the game sends it.
    pub view_proj: Mat4,
    pub alpha: AlphaMode,
    /// Depth test on (greater passes) unless cleared; writes only when set.
    pub depth_test: bool,
    pub depth_write: bool,
    /// Drop quads and triangles whose screen-space corners 0, 1, 2 wind
    /// with a non-negative cross product (screen y down).
    pub cull: bool,
    /// Texture coordinates repeat; otherwise they clamp.
    pub repeat: bool,
    /// Positions are in view space (the draw matrix applied, projection
    /// left to the renderer) rather than world space.
    pub view_space: bool,
    pub groups: Vec<DrawGroup>,
}

/// The fields of the 0x50-byte packet header the draw programs fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawHeader {
    pub flags: u32,
    /// ALPHA low byte and FIX; zero takes the model's own.
    pub alpha: [u8; 2],
    /// Added to each group's TBP and CBP.
    pub tex_offset: [u16; 2],
    /// Texture scroll in texels, 16.16 fixed point.
    pub uv_offset: [i32; 2],
    /// Colour the vertex colours are scaled by (0x80 = 1.0).
    pub colour: [u8; 4],
    /// Colour added after scaling.
    pub colour_add: [u8; 4],
}

/// Texture scroll for one axis: the offset wraps at the texture size and
/// becomes a 1/4096 coordinate step.
fn uv_scroll(off: i32, size_log2: u8) -> i32 {
    let size = 1i32 << (size_log2 & 15);
    let rem = off.wrapping_rem(size.wrapping_shl(16));
    (rem >> 4).wrapping_div(size)
}

fn lanes(c: [u8; 4]) -> [f32; 4] {
    c.map(|x| x as f32)
}

/// Vertex colour: scaled, offset, held in 0..=255 with alpha at least 1,
/// truncated.
fn shade(v: [u8; 4], scale: [f32; 4], add: [f32; 4]) -> [u8; 4] {
    let mut out = [0u8; 4];
    for i in 0..4 {
        let lo = if i == 3 { 1.0 } else { 0.0 };
        let x = (v[i] as f32 * scale[i] + add[i]).min(255.0).max(lo);
        out[i] = x as i32 as u8;
    }
    out
}

/// The direct model draw. `None` when the model or header needs a path that
/// is not ported (lit or register-carrying groups, preset positions).
pub(crate) fn direct(
    model: &Model,
    index: usize,
    hdr: &DrawHeader,
    model_matrix: &Mat4,
    view_proj: &Mat4,
    own: &[Tex0],
    grey: bool,
) -> Option<ModelDraw> {
    if hdr.flags & (DRAW_PRETRANSFORMED | DRAW_FLOAT_POSITIONS) != 0 {
        return None;
    }
    let world: Vec<Option<[f32; 3]>> = model
        .positions
        .iter()
        .map(|p| {
            let v = math::apply(model_matrix, &[p[0] as f32, p[1] as f32, p[2] as f32, 1.0]);
            Some([v[0], v[1], v[2]])
        })
        .collect();
    finish(
        model,
        index,
        hdr,
        &world,
        model_matrix,
        view_proj,
        own,
        grey,
        false,
    )
}

/// The direct draw through a model-to-view matrix, with the depth of each
/// vertex taken from `depth` when given (the vertex slides along its line
/// of sight). Primitives with a vertex at or behind the eye are dropped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn direct_view(
    model: &Model,
    index: usize,
    hdr: &DrawHeader,
    draw: &Mat4,
    depth: Option<&Mat4>,
    own: &[Tex0],
    grey: bool,
    positions: Option<&[[i16; 3]]>,
) -> Option<ModelDraw> {
    if hdr.flags & (DRAW_PRETRANSFORMED | DRAW_FLOAT_POSITIONS) != 0 {
        return None;
    }
    let view: Vec<Option<[f32; 3]>> = positions
        .unwrap_or(&model.positions)
        .iter()
        .map(|p| {
            let p = [p[0] as f32, p[1] as f32, p[2] as f32, 1.0];
            let v = math::apply(draw, &p);
            if v[2] <= 0.0 {
                return None;
            }
            let z = match depth {
                None => v[2],
                Some(d) => math::apply(d, &p)[2],
            };
            if z <= 0.0 {
                return None;
            }
            let k = z / v[2];
            Some([v[0] * k, v[1] * k, z])
        })
        .collect();
    finish(
        model,
        index,
        hdr,
        &view,
        draw,
        &math::IDENTITY,
        own,
        grey,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish(
    model: &Model,
    index: usize,
    hdr: &DrawHeader,
    world: &[Option<[f32; 3]>],
    model_matrix: &Mat4,
    view_proj: &Mat4,
    own: &[Tex0],
    grey: bool,
    view_space: bool,
) -> Option<ModelDraw> {
    if model.groups.iter().any(|g| g.lit() || g.extra.is_some()) {
        return None;
    }
    let mut colour = hdr.colour;
    if grey {
        colour = monochrome(colour);
    }
    let scale = lanes(colour).map(|x| x * (1.0 / 128.0));
    let add = lanes(hdr.colour_add);
    let alpha = if hdr.alpha != [0, 0] {
        AlphaMode::from_bytes(hdr.alpha[0], hdr.alpha[1])
    } else {
        AlphaMode::from_bytes(model.alpha, model.alpha_fix)
    };
    let groups = model
        .groups
        .iter()
        .map(|g| group(g, hdr, world, scale, add, own))
        .collect::<Option<Vec<_>>>()?;
    Some(ModelDraw {
        model: index,
        model_matrix: *model_matrix,
        view_proj: *view_proj,
        alpha,
        depth_test: true,
        depth_write: hdr.flags & DRAW_DEPTH_WRITE != 0,
        cull: hdr.flags & DRAW_CULL != 0,
        repeat: model.flags & crate::model::MODEL_REPEAT != 0,
        view_space,
        groups,
    })
}

fn group(
    g: &PrimGroup,
    hdr: &DrawHeader,
    world: &[Option<[f32; 3]>],
    scale: [f32; 4],
    add: [f32; 4],
    own: &[Tex0],
) -> Option<DrawGroup> {
    let corners = g.corners();
    let (tex0, scroll) = if g.textured() {
        let lo = (g.tex0.raw as u32).wrapping_add(hdr.tex_offset[0] as u32);
        let hi = ((g.tex0.raw >> 32) as u32).wrapping_add((hdr.tex_offset[1] as u32) << 5);
        let t = Tex0::new(lo as u64 | (hi as u64) << 32);
        let scroll = [
            uv_scroll(hdr.uv_offset[0], t.tw),
            uv_scroll(hdr.uv_offset[1], t.th),
        ];
        (Some(t), scroll)
    } else {
        (None, [0, 0])
    };
    let mut vertices = Vec::with_capacity(g.polys.len() * corners);
    for p in &g.polys {
        let Some(at) = (0..corners)
            .map(|c| *world.get(p.vertices[c] as usize)?)
            .collect::<Option<Vec<[f32; 3]>>>()
        else {
            // A corner behind the eye drops the primitive; an index past
            // the vertex list fails the draw.
            if p.vertices[..corners]
                .iter()
                .any(|&v| v as usize >= world.len())
            {
                return None;
            }
            continue;
        };
        for (c, &position) in at.iter().enumerate() {
            let uv = if tex0.is_some() {
                let s = (p.uvs[c][0] as i32).wrapping_add(scroll[0]);
                let t = (p.uvs[c][1] as i32).wrapping_add(scroll[1]);
                [s as f32 / 4096.0, t as f32 / 4096.0]
            } else {
                [0.0; 2]
            };
            vertices.push(Vertex {
                position,
                uv,
                rgba: shade(p.colours[c], scale, add),
            });
        }
    }
    Some(DrawGroup {
        topology: if corners == 4 {
            Topology::Quads
        } else {
            Topology::Triangles
        },
        texture: tex0.map(|t| TextureRef::resolve(t.tbp, own)),
        tex0,
        vertices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_names() {
        assert_eq!(AlphaMode::from_bytes(0x48, 0).blend(), Blend::Additive);
        let n = AlphaMode::from_bytes(0x44, 0x80);
        assert_eq!(
            (n.blend(), n.a(), n.b(), n.c(), n.d()),
            (Blend::Normal, 0, 1, 0, 1)
        );
        assert_eq!(n.alpha, 0x80_0000_0044);
        assert_eq!(AlphaMode::from_bytes(0x88, 0).blend(), Blend::SourceOnly);
        assert_eq!(alpha_unit(0x80), 1.0);
    }

    #[test]
    fn shading_clamps_and_keeps_alpha_above_zero() {
        let s = [0x80, 0x40, 0xff, 0x80].map(|x: u8| x as f32 / 128.0);
        assert_eq!(shade([200, 200, 200, 0], s, [0.0; 4]), [200, 100, 255, 1]);
        assert_eq!(shade([255, 3, 0, 255], s, [0.0; 4]), [255, 1, 0, 255]);
    }

    #[test]
    fn scroll_wraps_at_the_texture_size() {
        // 128 wide (log2 7): one full width is 128 << 16 units.
        assert_eq!(uv_scroll(0, 7), 0);
        assert_eq!(uv_scroll(128 << 4, 7), 1);
        assert_eq!(uv_scroll((128 << 16) + (256 << 4), 7), 2);
        assert_eq!(uv_scroll(-(128 << 4), 7), -1);
    }

    #[test]
    fn texture_refs() {
        let own = [Tex0::new(0x3000), Tex0::new(0x3020)];
        assert_eq!(TextureRef::resolve(0x3020, &own), TextureRef::Own(1));
        assert_eq!(
            TextureRef::resolve(0x2d00, &own),
            TextureRef::Common { tbp: 0x2d00 }
        );
        assert_eq!(
            TextureRef::resolve(0x3040, &own),
            TextureRef::Missing { tbp: 0x3040 }
        );
    }
}
