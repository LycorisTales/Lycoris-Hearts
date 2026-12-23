//! SnoMdlDttNorm's draw: a lit model redrawn with a frame buffer as its
//! texture, each corner sampling the frame where a point pushed off the
//! corner along its normal lands on screen.
//!
//! The record's amount (variable 0: amount, rate, acceleration) steps every
//! drawn frame unless the effects are paused, and a due record adds to all
//! three. Variable 1 holds the Color block, variable 2 the model-to-view
//! matrix. Corners are drawn where they are; the texture coordinates come
//! from the pushed points, walked linearly across the screen (Q = 1).
//! TEX0 takes colour only (TCC 0), so the drawn alpha is the corner's.
//!
//! KeShpDtt's draw is the same kind of draw on a camera-facing octagon: a
//! fan round the matrix origin whose rim samples the frame pushed outward
//! (or inward) by the record's amount, the rim's alpha falling to zero.

use crate::Error;
use crate::math::{self, Mat4};
use crate::model::MODEL_TWO_SIDED;
use crate::model_draw::NO_MODEL;
use crate::pdt::Pdt;
use crate::programs::Ctx;
use crate::render::AlphaMode;
use crate::vm::DrawRequest;

/// The only primitive kind the draw sends: lit, untextured triangles.
const KIND_LIT_TRIANGLE: i8 = 1;
/// ALPHA when the record leaves it zero: (Cs − Cd)·As + Cd.
const DEFAULT_ALPHA: u8 = 0x44;
/// A corner at this clip w or nearer drops its triangle.
pub const NEAREST_W: f32 = 1.0;

/// Program id of the draw.
pub const PROGRAM: u32 = 238;
/// Program id of the octagon draw.
pub const SPRITE_PROGRAM: u32 = 160;
/// Record bytes of the octagon draw.
const SPRITE_RECORD: usize = 28;
/// The octagon's rim directions, from straight down round through +x.
const RIM: [[f32; 2]; 8] = {
    const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [
        [0.0, 1.0],
        [D, D],
        [1.0, 0.0],
        [D, -D],
        [0.0, -1.0],
        [-D, -D],
        [-1.0, 0.0],
        [-D, D],
    ]
};

/// Whether an effect runs a draw that samples the frame on display.
pub fn reads_frame(pdt: &Pdt) -> bool {
    pdt.entries.iter().flat_map(|e| &e.items).any(|i| {
        i.program == PROGRAM
            || (i.program == SPRITE_PROGRAM
                && (0..usize::from(i.count)).any(|k| {
                    let at = i.records as usize + k * usize::from(i.stride) + 24;
                    i.stride as usize >= SPRITE_RECORD && pdt.body.get(at).is_some_and(|&b| b != 0)
                }))
    })
}

/// Which frame buffer the draw samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameSource {
    /// The frame being drawn, as it stands when the draw runs.
    Drawing,
    /// The frame on display: the last finished frame, copied to the
    /// display buffer 448 lines tall (its 416 lines stretched to fill it).
    Displayed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenVertex {
    /// View-space position drawn.
    pub position: [f32; 3],
    /// View-space point whose screen position the corner samples.
    pub sample: [f32; 3],
    /// R G B A, 0x80 = 1.0: the sampled colour is modulated by RGB; A is
    /// the drawn alpha.
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenDraw {
    /// Index of the model in its DPD; `None` for the octagon.
    pub model: Option<usize>,
    pub source: FrameSource,
    /// Front-facing triangles (screen winding not negative), in draw order.
    pub triangles: Vec<[ScreenVertex; 3]>,
    pub alpha: AlphaMode,
    /// Depth test on (greater passes); depth is never written.
    pub depth_test: bool,
    /// Depth bias, as [`crate::shape::ShapeDraw::depth_bias`].
    pub depth_bias: f32,
    /// View depth of the matrix origin (the `w` the bias divides by).
    pub origin_depth: f32,
}

impl ScreenDraw {
    /// The triangles drawn: one with a corner at clip w `unit` (one effect
    /// unit in scene units) or nearer is dropped whole.
    pub fn drawn(&self, unit: f32) -> impl Iterator<Item = &[ScreenVertex; 3]> {
        let near = NEAREST_W * unit;
        self.triangles
            .iter()
            .filter(move |t| t.iter().all(|v| v.position[2] > near))
    }

    /// See [`crate::shape::bias_factor`].
    pub fn bias_factor(&self, unit: f32) -> Option<f32> {
        crate::shape::bias_factor(self.depth_bias, self.origin_depth, unit)
    }
}

fn xyz(v: math::Vec4) -> [f32; 3] {
    [v[0], v[1], v[2]]
}

/// Screen winding of three view-space points in front of the eye: the
/// sign of the projected triangle's cross product (screen y down).
fn winding(p: [[f32; 3]; 3]) -> f32 {
    let [a, b, c] = p;
    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// The point a corner samples: its normal through the matrix (or, with
/// `toward_vertex`, its own offset from the matrix origin, made unit
/// length), its x and y scaled by the unit direction's z with `flatten`,
/// times `amount`, from the corner's view position.
fn sample_point(
    m: &Mat4,
    view: [f32; 3],
    normal: [i16; 3],
    amount: f32,
    toward_vertex: bool,
    flatten: bool,
) -> [f32; 3] {
    let mut d = if toward_vertex {
        [view[0] - m[3][0], view[1] - m[3][1], view[2] - m[3][2]]
    } else {
        let n = normal.map(|x| x as f32 / 4096.0);
        xyz(math::apply(m, &[n[0], n[1], n[2], 0.0]))
    };
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let unit = d.map(|x| x * (1.0 / len));
    if toward_vertex {
        d = unit;
    }
    if flatten {
        d[0] *= unit[2];
        d[1] *= unit[2];
    }
    std::array::from_fn(|i| d[i] * amount + view[i])
}

/// The draw slot.
pub(crate) fn draw(cx: &mut Ctx) -> Result<bool, Error> {
    let p = cx.var(0)?;
    if !cx.paused {
        let mut v = [0f32; 3];
        for (i, x) in v.iter_mut().enumerate() {
            *x = cx.get_f32(p + 4 * i)?;
        }
        v[1] += v[2];
        v[0] += v[1];
        if cx.due()? {
            for (i, x) in v.iter_mut().enumerate() {
                *x += cx.rec_f32(8 + 4 * i)?;
            }
        }
        for (i, x) in v.iter().enumerate() {
            cx.set_f32(p + 4 * i, *x)?;
        }
    }
    let id = cx.rec_i32(4)?;
    if id == NO_MODEL {
        return Ok(true);
    }
    let c = cx.var(1)? + 8;
    let s = cx.st(c, 4)?;
    let colour = [s[0], s[1], s[2], s[3]];
    if colour[3] == 0 {
        return Ok(true);
    }
    let scale = colour.map(|x| x as f32 * 0.0078125);
    let m = cx.read_mat(cx.var(2)?)?;
    let toward_vertex = cx.rec_u8(0x16)? != 0;
    let mut amount = cx.get_f32(p)?;
    if toward_vertex {
        amount *= cx.frames.scale[0];
    }
    let flatten = cx.rec_u8(0x15)? != 0;
    let source = if cx.rec_u8(0x14)? == 0 {
        FrameSource::Drawing
    } else {
        FrameSource::Displayed
    };
    let depth_test = cx.rec_u8(0x17)? == 0;
    let depth_bias = cx.rec_f32(0x18)?;
    let alpha = match cx.rec_u8(0x1c)? {
        0 => DEFAULT_ALPHA,
        a => a,
    };
    let mi = cx
        .models
        .iter()
        .position(|m| m.id as i32 == id)
        .ok_or_else(|| Error::new(format!("SnoMdlDttNorm: no model {id}")))?;
    let model = &cx.models[mi];
    let cull = model.flags & MODEL_TWO_SIDED == 0;
    let positions = cx.part.vertices.as_deref().unwrap_or(&model.positions);
    let mut triangles = Vec::new();
    for g in &model.groups {
        if g.kind != KIND_LIT_TRIANGLE {
            break;
        }
        for poly in &g.polys {
            let mut corners = [ScreenVertex {
                position: [0.0; 3],
                sample: [0.0; 3],
                rgba: [0; 4],
            }; 3];
            for (k, corner) in corners.iter_mut().enumerate() {
                let at = |what: &str, list_len: usize, i: u16| {
                    Error::new(format!(
                        "SnoMdlDttNorm: model {id} {what} {i} past {list_len}"
                    ))
                };
                let vi = poly.vertices[k];
                let v = positions
                    .get(vi as usize)
                    .ok_or_else(|| at("vertex", positions.len(), vi))?;
                let ni = poly.normals[k];
                let n = *model
                    .normals
                    .get(ni as usize)
                    .ok_or_else(|| at("normal", model.normals.len(), ni))?;
                let view = xyz(math::apply(
                    &m,
                    &[v[0] as f32, v[1] as f32, v[2] as f32, 1.0],
                ));
                let c = poly.colours[k];
                *corner = ScreenVertex {
                    position: view,
                    sample: sample_point(&m, view, n, amount, toward_vertex, flatten),
                    rgba: std::array::from_fn(|i| (c[i] as f32 * scale[i]) as i32 as u8),
                };
            }
            let front = corners.iter().all(|v| v.position[2] > 0.0);
            if cull && front && winding(corners.map(|v| v.position)) < 0.0 {
                continue;
            }
            triangles.push(corners);
        }
    }
    cx.draws.push(DrawRequest::Screen(ScreenDraw {
        model: Some(mi),
        source,
        triangles,
        alpha: AlphaMode::from_bytes(alpha, 0),
        depth_test,
        depth_bias,
        origin_depth: m[3][2],
    }));
    Ok(true)
}

/// The octagon draw. Variable 0 holds the amount, rate and acceleration,
/// stepped here unless the effect is halted; 1 the Color block; 2 the
/// part's model-to-view matrix; 3 a fixed screen place.
pub(crate) fn sprite_draw(cx: &mut Ctx) -> Result<bool, Error> {
    let p = cx.var(0)?;
    if !cx.halted {
        let mut v = [0f32; 3];
        for (i, x) in v.iter_mut().enumerate() {
            *x = cx.get_f32(p + 4 * i)?;
        }
        v[1] += v[2];
        v[0] += v[1];
        if cx.due()? {
            for (i, x) in v.iter_mut().enumerate() {
                *x += cx.rec_f32(4 + 4 * i)?;
            }
        }
        for (i, x) in v.iter().enumerate() {
            cx.set_f32(p + 4 * i, *x)?;
        }
    }
    let c = cx.var(1)? + 8;
    let s = cx.st(c, 4)?;
    let colour = [s[0], s[1], s[2], s[3]];
    let m = cx.read_mat(cx.var(2)?)?;
    let flags = cx.rec_u8(25)?;
    let centre = if flags & 2 != 0 {
        let q = cx.var(3)?;
        [cx.get_f32(q)?, cx.get_f32(q + 4)?, 512.0]
    } else {
        [m[3][0], m[3][1], m[3][2]]
    };
    let width = cx.rec_f32(16)? * cx.frames.scale[0];
    let height = cx.rec_f32(20)? * cx.frames.scale[1];
    let amount = cx.get_f32(p)?;
    // The push: the matrix's own (0, -amount, 0); x and y shift every
    // sample, z pushes the rim's samples outward.
    let push = xyz(math::apply(&m, &[0.0, -amount, 0.0, 0.0]));
    let source = if cx.rec_u8(24)? == 0 {
        FrameSource::Drawing
    } else {
        FrameSource::Displayed
    };
    let rim_alpha = if flags & 1 != 0 { colour[3] } else { 0 };
    let middle = ScreenVertex {
        position: centre,
        sample: [centre[0] - push[0], centre[1] - push[1], centre[2]],
        rgba: colour,
    };
    let rim: Vec<ScreenVertex> = RIM
        .iter()
        .map(|d| {
            let position = [
                centre[0] + d[0] * width,
                centre[1] + d[1] * height,
                centre[2],
            ];
            ScreenVertex {
                position,
                sample: [
                    position[0] - push[0] + d[0] * push[2],
                    position[1] - push[1] + d[1] * push[2],
                    centre[2],
                ],
                rgba: [colour[0], colour[1], colour[2], rim_alpha],
            }
        })
        .collect();
    let triangles = (0..RIM.len())
        .map(|k| [middle, rim[k], rim[(k + 1) % RIM.len()]])
        .collect();
    cx.draws.push(DrawRequest::Screen(ScreenDraw {
        model: None,
        source,
        triangles,
        alpha: AlphaMode::from_bytes(DEFAULT_ALPHA, 0),
        depth_test: flags & 4 == 0,
        depth_bias: 0.0,
        origin_depth: centre[2],
    }));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winding_follows_the_screen() {
        // Screen y down: (0,0) → (1,0) → (0,1) turns clockwise on screen,
        // a positive cross product.
        let front = [[0.0, 0.0, 10.0], [1.0, 0.0, 10.0], [0.0, 1.0, 10.0]];
        assert!(winding(front) > 0.0);
        let back = [front[0], front[2], front[1]];
        assert!(winding(back) < 0.0);
    }

    #[test]
    fn samples_push_along_the_normal() {
        let mut m = math::IDENTITY;
        m[0][0] = 2.0;
        m[1][1] = 2.0;
        m[2][2] = 2.0;
        m[3] = [0.0, 0.0, 100.0, 1.0];
        let view = [10.0, 0.0, 100.0];
        // The normal goes through the matrix with its scale: 2 units per
        // amount unit.
        let s = sample_point(&m, view, [4096, 0, 0], -15.0, false, false);
        assert_eq!(s, [-20.0, 0.0, 100.0]);
        // Toward the vertex: unit length from the origin.
        let s = sample_point(&m, view, [0, 0, 0], 3.0, true, false);
        assert_eq!(s, [13.0, 0.0, 100.0]);
        // Flattened by the unit direction's z.
        let s = sample_point(&m, view, [0, 2048, 2048], 1.0, false, true);
        let k = 1.0 / 2f32.sqrt();
        assert!((s[1] - k).abs() < 1e-6 && (s[2] - 101.0).abs() < 1e-5);
    }
}
