use crate::{
    blend::{BlendMode, GsAlpha},
    paint::BoundingSphere,
    sprites::{self, SpriteQuad},
};
use lycoris_engine::{
    particles::{SpriteElement, parameters::Renderer},
    world::MapParticlePack,
};
use lycoris_formats::{chain, fisp, ssf};
use std::io;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub const EMPTY_RADIUS: f32 = 10000.0;

/// VU quadword 0, the `MINI` ceiling `_$Vu1ShaderColorRateEnter` clamps an
/// element colour against at VU slot `0x2B1` — the same 255 the vertex kernel
/// uses (`crate::lighting::VERTEX_COLOUR_MAXIMUM`), kept here so the particle
/// path states its own constant with its own instruction.
pub const ELEMENT_COLOUR_MAXIMUM: f32 = 255.0;

#[must_use]
pub fn line_tail_element_colour(mut historical: [f32; 4], alpha_step: f32) -> [f32; 4] {
    historical[3] = (historical[3] - alpha_step).max(0.0);
    historical
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineShading {
    /// `SSFPARTICLE+0x2E`: `engine+0xAEA`, VU 97 lane y.
    pub lit: bool,
    /// `SSFPARTICLE+0x58`: `engine+0xAE0`, VU 100 lane y.
    pub light_rate: f32,
    /// VU quadwords 5..8.
    pub colours: [[f32; 4]; 4],
    /// VU quadword 19.
    pub ambient: [f32; 4],
    /// VU quadword 13 before `RecalcColorRate` overwrites its `xyz`.
    pub base_colour: [f32; 4],
}

impl EngineShading {
    /// The identity: no light manager reached this engine, so nothing scales it.
    ///
    /// This is what a scene with no `LightBindings` produces, and it leaves
    /// every element colour exactly as the pool published it.
    #[must_use]
    pub fn unlit_white() -> Self {
        Self {
            lit: false,
            light_rate: 0.0,
            colours: [[0.0; 4]; 4],
            ambient: [0.0; 4],
            base_colour: [1.0; 4],
        }
    }
}

#[must_use]
pub fn colour_rate(shading: EngineShading) -> Option<[f32; 4]> {
    if shading.lit {
        let mut rate = [0f32; 4];
        for (channel, lane) in rate.iter_mut().enumerate().take(3) {
            let sum = ((shading.colours[0][channel] + shading.colours[1][channel])
                + shading.colours[2][channel])
                + shading.colours[3][channel];
            *lane = sum * shading.light_rate + shading.ambient[channel];
        }
        rate[3] = shading.base_colour[3];
        return Some(rate);
    }
    // VU 14 lane x: the packet's own equality test, lane for lane.
    if shading.base_colour.iter().all(|lane| *lane == 1.0) {
        return None;
    }
    Some(shading.base_colour)
}

#[must_use]
pub fn camera_billboard_axes(view: &[[f32; 4]; 4]) -> ([f32; 3], [f32; 3]) {
    (
        [view[0][0], view[0][1], view[0][2]],
        [view[1][0], view[1][1], view[1][2]],
    )
}

/// FNV-1a over everything one picture's particle draws put on screen.
///
/// This is the **identity** a consumer keys its uploaded particle content on.
/// It has to be derived from the drawn values themselves — an address is not an
/// identity, because a page freed by one tick can be handed back to the next,
/// and because a page that is still alive says nothing about whether the
/// picture that was uploaded from it is the picture this tick wants. Every
/// field [`crate::particle_draw::DrawElement`] contributes to a vertex is
/// folded, plus the per-engine state that selects the pipeline and the image,
/// plus each owner's package digest — so two ticks collide here only if their
/// pictures are the same picture.
///
/// Floats enter as **bit patterns**, the same rule `TickSnapshot::digest`
/// states: a particle that moved by a signed zero is a different particle.
///
/// `label` is deliberately absent: it is a diagnostic string built from the
/// source address and the node, and nothing in it reaches a pixel.
#[must_use]
pub fn draw_digest<'a, I>(sources: I) -> u64
where
    I: IntoIterator<Item = (&'a str, &'a [EngineDraw])>,
{
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    fn byte(hash: &mut u64, value: u8) {
        *hash ^= u64::from(value);
        *hash = hash.wrapping_mul(PRIME);
    }
    fn bytes(hash: &mut u64, values: &[u8]) {
        for value in values {
            byte(hash, *value);
        }
    }
    fn word(hash: &mut u64, value: u32) {
        bytes(hash, &value.to_le_bytes());
    }
    fn float(hash: &mut u64, value: f32) {
        word(hash, value.to_bits());
    }
    let mut hash = OFFSET;
    for (digest, draws) in sources {
        bytes(&mut hash, digest.as_bytes());
        word(&mut hash, u32::try_from(draws.len()).unwrap_or(u32::MAX));
        for draw in draws {
            word(&mut hash, draw.model_index);
            word(&mut hash, draw.node_index);
            word(&mut hash, u32::from(draw.bucket));
            bytes(&mut hash, draw.blend.name().as_bytes());
            word(
                &mut hash,
                match draw.zmsk {
                    None => 2,
                    Some(masked) => u32::from(masked),
                },
            );
            word(&mut hash, u32::from(draw.textured));
            match draw.shape {
                ElementShape::Point => word(&mut hash, 0),
                ElementShape::Sprite => word(&mut hash, 1),
                ElementShape::Sprite3D => word(&mut hash, 2),
                ElementShape::LineStrip => word(&mut hash, 5),
                ElementShape::FilterSprite {
                    uv_scale,
                    uv_offset,
                } => {
                    word(&mut hash, 6);
                    float(&mut hash, uv_scale);
                    float(&mut hash, uv_offset[0]);
                    float(&mut hash, uv_offset[1]);
                }
                ElementShape::BroadLine {
                    vertices,
                    extend_line,
                    width,
                    tail_alpha_step,
                }
                | ElementShape::Line {
                    vertices,
                    extend_line,
                    width,
                    tail_alpha_step,
                } => {
                    word(
                        &mut hash,
                        if matches!(draw.shape, ElementShape::BroadLine { .. }) {
                            3
                        } else {
                            4
                        },
                    );
                    word(&mut hash, u32::from(vertices));
                    float(&mut hash, extend_line);
                    float(&mut hash, width);
                    float(&mut hash, tail_alpha_step);
                }
            }
            for lane in draw.programmable_colour_rate {
                float(&mut hash, lane);
            }
            match draw.image {
                Some(image) => {
                    word(
                        &mut hash,
                        u32::try_from(image.fis_offset).unwrap_or(u32::MAX),
                    );
                    word(&mut hash, u32::from(image.csa));
                }
                None => word(&mut hash, u32::MAX),
            }
            for axis in draw.sphere.center {
                float(&mut hash, axis);
            }
            float(&mut hash, draw.sphere.radius);
            word(
                &mut hash,
                u32::try_from(draw.elements.len()).unwrap_or(u32::MAX),
            );
            for element in &draw.elements {
                for axis in element.centre {
                    float(&mut hash, axis);
                }
                for axis in element.tail.unwrap_or(element.centre) {
                    float(&mut hash, axis);
                }
                for lane in element.rotation {
                    float(&mut hash, lane);
                }
                for lane in element.colour {
                    float(&mut hash, lane);
                }
                if let Some(tail) = element.tail_colour {
                    word(&mut hash, 0x5441_494c);
                    for lane in tail {
                        float(&mut hash, lane);
                    }
                }
                for corner in element.corners.iter().chain(&element.uvs) {
                    for lane in corner {
                        float(&mut hash, *lane);
                    }
                }
            }
        }
    }
    hash
}

pub const CONSTRUCTOR_AA4: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundsInputs {
    pub width: Option<f32>,
    pub aa0: f32,
    pub aa4: f32,
    pub aa8: f32,
}

impl BoundsInputs {
    /// The inputs an engine has when only its authored terms are known.
    #[must_use]
    pub fn authored(aa0: f32, aa8: f32) -> Self {
        Self {
            width: None,
            aa0,
            aa4: CONSTRUCTOR_AA4,
            aa8,
        }
    }

    #[must_use]
    pub fn with_width(aa0: f32, aa8: f32, width: f32) -> Self {
        Self {
            width: Some(width),
            ..Self::authored(aa0, aa8)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ElementShape {
    /// Program 3 emits one GS POINT per published stream vertex. The scene
    /// shader expands its raster pixel after projection, with no texture.
    Point,
    /// Program 5 emits an untextured TRISTRIP on the stream's head and tail.
    BroadLine {
        vertices: u8,
        extend_line: f32,
        width: f32,
        tail_alpha_step: f32,
    },
    /// `vu1_spriteparticle_renderer`: the camera-facing quad
    /// `R(theta)·diag(Sx, Sy)` builds around the element's own point.
    Sprite,
    /// `vu1_3dspriteparticle_renderer`: program 9 expands the same texture
    /// quad through element-local axes derived from `(theta, Sx, Sy)`, without
    /// reading a camera basis. See [`crate::particle_sprite3d::quad_corners`].
    Sprite3D,

    Line {
        vertices: u8,

        extend_line: f32,

        width: f32,

        tail_alpha_step: f32,
    },
    /// `vu1_lineparticle_renderer` (program 4, `_$prnf_loop` DEBUG 392730):
    /// one GS LINESTRIP + IIP through every element's stream vertices, head
    /// first, each vertex its own `FTOI0` colour, no texture. The first vertex
    /// of each element is stored with ADC (`fcset 0xFFFFFF` before it), so
    /// elements never join. Each [`DrawElement`] is one segment: `centre` to
    /// `tail`, one native pixel wide.
    LineStrip,
    /// `vu1_filterspriteparticle_renderer` (program 8, `_$prnf_loop` DEBUG
    /// 386788): a camera-facing square of half size quad lane w, turned by
    /// `R(theta)` and scaled by `(Sx, Sy)`, textured with the FilterTexture
    /// capture at `ST/Q = m_vClipToUvScale * (uv_scale * Sx, uv_scale * Sy) *
    /// clip.xy / clip.w + m_vClipToUvOffset + uv_offset`.
    FilterSprite {
        /// Engine `+0xA70`/`+0xA74` (both `SSFPARTICLE+0x224`).
        uv_scale: f32,
        /// Engine `+0xA78`/`+0xA7C`.
        uv_offset: [f32; 2],
    },
}

impl ElementShape {
    pub fn classify(
        renderer: u8,
        connection: u8,
        extend_line: f32,
        width: f32,
        tail_alpha_step: f32,
    ) -> (Self, Option<String>) {
        match Renderer::from_byte(renderer) {
            Some(Renderer::Dot) => (Self::Point, None),
            Some(Renderer::Line) => (Self::LineStrip, None),
            Some(Renderer::BroadLine) => (
                Self::BroadLine {
                    vertices: connection,
                    extend_line,
                    width,
                    tail_alpha_step,
                },
                None,
            ),
            Some(Renderer::SpriteLine) if connection >= 2 => (
                Self::Line {
                    vertices: connection,
                    extend_line,
                    width,
                    tail_alpha_step,
                },
                None,
            ),
            Some(Renderer::SpriteLine) => (
                Self::Sprite,
                Some(format!(
                    "particles.line-without-tail: renderer 4 selects vu1_spritelineparticle_renderer (make tag jump table debug, program 7) but SSFPARTICLE+0x1C is {connection}; particle engine run skips preprocedure below 2 so the element publishes one stream vertex and there is no segment to stretch. Drawn as a sprite"
                )),
            ),
            Some(Renderer::Sprite3D) => (Self::Sprite3D, None),
            _ => (Self::Sprite, None),
        }
    }
}

#[must_use]
pub fn engine_sphere(
    minimum: [f32; 3],
    maximum: [f32; 3],
    live: usize,
    inputs: BoundsInputs,
) -> BoundingSphere {
    if live == 0 {
        return BoundingSphere {
            center: [0.0; 3],
            radius: EMPTY_RADIUS,
        };
    }
    let center: [f32; 3] = std::array::from_fn(|axis| (minimum[axis] + maximum[axis]) * 0.5);
    let splat = inputs.width.unwrap_or(0.0) + inputs.aa4;
    let mut squared = 0.0f32;
    for axis in 0..3 {
        let lane = maximum[axis] - center[axis] + splat;
        squared += lane * lane;
    }
    BoundingSphere {
        center,
        radius: (squared.sqrt() + inputs.aa0).max(inputs.aa8),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticleImage {
    pub fis_offset: usize,
    pub csa: u8,
}

/// One engine's whole submission, ready for the scene pass.
#[derive(Debug, Clone)]
pub struct EngineDraw {
    /// `<source address> node <n>`, for diagnostics and the capture report.
    pub label: String,
    /// The owning package's creation ordinal in the object array.
    pub model_index: u32,
    /// The engine's own FSS node, which is its ordinal among that package's
    /// objects and the paint order's second key.
    pub node_index: u32,
    /// Source-authored direct picture: zero is the ordinary scene.
    pub render_pass: u8,
    /// Runtime clone requests, where bit `(pass - 1)` names that pass.
    pub clone_passes: u32,
    /// The engine's node takes its owner's specified camera (FSS `+0x8C`
    /// bit 0). Only an actor owner has one; the caller clears it otherwise.
    pub screen_locked: bool,

    pub bucket: u8,
    pub blend: BlendMode,
    /// `ZBUF_1.ZMSK` as [`depth_write_masked`] reads it for this engine.
    /// `None` when the bytes that decide it did not resolve; the consumer then
    /// masks depth for every blended equation.
    pub zmsk: Option<bool>,
    /// `PRIM.TME`: false is the non-textured element renderer, which draws its
    /// element colour alone.
    pub textured: bool,
    /// How this engine's renderer expands one element.
    pub shape: ElementShape,
    pub image: Option<ParticleImage>,

    pub sphere: BoundingSphere,
    /// Whether [`BoundsInputs::width`] was available for that sphere.
    pub sphere_complete: bool,

    pub elements: Vec<DrawElement>,
    /// `SSFPARTICLE+0x2E`, this engine's lit flag, carried so the consumer that
    /// owns the light manager can build its LIGHTSTATE.
    pub lit: bool,
    /// `SSFPARTICLE+0x58`, the light rate.
    pub light_rate: f32,

    pub position: [f32; 3],

    pub light_mask: u32,
    /// The actor handler's programmable colour-rate product. Map emitters and
    /// standalone inspection draws keep the constructor identity.
    pub programmable_colour_rate: [f32; 4],
    /// The rate [`Self::apply_colour_rate`] last applied, for the report.
    pub colour_rate: Option<[f32; 4]>,
}

impl EngineDraw {
    pub fn set_programmable_colour_rate(&mut self, rate: [f32; 4]) {
        self.programmable_colour_rate = rate;
    }

    pub fn apply_colour_rate(&mut self, rate: Option<[f32; 4]>) {
        self.colour_rate = rate;
        let Some(rate) = rate else {
            return;
        };
        for element in &mut self.elements {
            element.colour = element.shaded(rate);
            if let Some(tail) = element.tail_element_colour {
                element.tail_colour = Some(DrawElement::shade(tail, element.record_rgba, rate));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawElement {
    /// The stored position carried through the live engine matrix `+0x90`.
    pub centre: [f32; 3],

    pub tail: Option<[f32; 3]>,
    /// `(theta, Sx, Sy)`.
    pub rotation: [f32; 3],

    pub colour: [f32; 4],
    /// Renderer 4's tail colour after its alpha decrement, the VU colour-rate
    /// stage and the record RGBA. `None` for a one-vertex sprite.
    pub tail_colour: Option<[f32; 4]>,
    /// The pool's own element colour, before the sprite record modulates it —
    /// the value `_$Vu1ShaderColorRateEnter` scales in place (VU slot `0x2AD`).
    /// Retained because the clamp at slot `0x2B1` sits **between** the two
    /// multiplies, so the product cannot be rescaled after the fact.
    pub element_colour: [f32; 4],

    pub tail_element_colour: Option<[f32; 4]>,

    pub record_rgba: [f32; 4],
    pub corners: [[f32; 2]; 4],
    pub uvs: [[f32; 2]; 4],
}

impl DrawElement {
    /// `min(255, record.rgba * clamp(element.colour * rate, 0, 255))` — the two
    /// VU multiplies with the colour-rate clamp between them.
    fn shaded(&self, rate: [f32; 4]) -> [f32; 4] {
        Self::shade(self.element_colour, self.record_rgba, rate)
    }

    fn shade(element: [f32; 4], record: [f32; 4], rate: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|lane| {
            let scaled = (element[lane] * rate[lane]).clamp(0.0, ELEMENT_COLOUR_MAXIMUM);
            (scaled * record[lane]).min(ELEMENT_COLOUR_MAXIMUM)
        })
    }
}

impl DrawElement {
    /// This element's quad on one camera's billboard basis, for the shape its
    /// engine's renderer selects.
    #[must_use]
    pub fn quad_for(&self, shape: ElementShape, right: [f32; 3], up: [f32; 3]) -> SpriteQuad {
        match (shape, self.tail) {
            (
                ElementShape::Line { width, .. } | ElementShape::BroadLine { width, .. },
                Some(tail),
            ) => self.line_quad(tail, width, right, up),
            (ElementShape::LineStrip, tail) => {
                // Both endpoints of the GS segment; the scene shader widens it
                // to one native pixel after projection, the side in `u`:
                // corners 0/1 sit on `centre`, 2/3 on `tail`, and `u` flips at
                // the far end because that vertex measures towards `centre`.
                let tail = tail.unwrap_or(self.centre);
                SpriteQuad {
                    corners: [self.centre, self.centre, tail, tail],
                    uvs: [[1.0, 0.0], [-1.0, 0.0], [-1.0, 0.0], [1.0, 0.0]],
                    colours: [
                        self.colour,
                        self.colour,
                        self.tail_colour.unwrap_or(self.colour),
                        self.tail_colour.unwrap_or(self.colour),
                    ],
                }
            }
            (ElementShape::Point, _) => SpriteQuad {
                corners: [self.centre; 4],
                uvs: [[0.0; 2]; 4],
                colours: [self.colour; 4],
            },
            (ElementShape::Sprite3D, _) => SpriteQuad {
                corners: crate::particle_sprite3d::quad_corners(
                    self.centre,
                    self.rotation,
                    self.corners,
                ),
                uvs: self.uvs,
                colours: [self.colour; 4],
            },
            _ => self.quad(right, up),
        }
    }

    /// This element's quad on one camera's billboard basis.
    #[must_use]
    pub fn quad(&self, right: [f32; 3], up: [f32; 3]) -> SpriteQuad {
        sprites::quad_from_record(
            self.centre,
            self.rotation,
            self.colour,
            self.corners,
            self.uvs,
            right,
            up,
        )
    }

    #[must_use]
    pub fn line_quad(
        &self,
        tail: [f32; 3],
        width: f32,
        right: [f32; 3],
        up: [f32; 3],
    ) -> SpriteQuad {
        let delta: [f32; 3] = std::array::from_fn(|lane| self.centre[lane] - tail[lane]);
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (tx, ty) = (dot(delta, right), dot(delta, up));
        // `ERLENG` over a vector whose z lane was zeroed: the reciprocal of the
        // in-plane length. A zero-length segment leaves the offset at zero,
        // which is a degenerate quad and draws nothing — the same thing the
        // microprogram's own `1/0` would leave on screen.
        let length = (tx * tx + ty * ty).sqrt();
        let half = if length > 0.0 { width / length } else { 0.0 };
        let (ox, oy) = (ty * half, -tx * half);
        let offset = |point: [f32; 3], sign: f32| -> [f32; 3] {
            std::array::from_fn(|lane| point[lane] + sign * (ox * right[lane] + oy * up[lane]))
        };
        SpriteQuad {
            corners: [
                offset(self.centre, 1.0),
                offset(self.centre, -1.0),
                offset(tail, 1.0),
                offset(tail, -1.0),
            ],
            uvs: self.uvs,
            colours: [
                self.colour,
                self.colour,
                self.tail_colour.unwrap_or(self.colour),
                self.tail_colour.unwrap_or(self.colour),
            ],
        }
    }
}

/// Everything one pack contributes that does not change per tick.
///
/// The FSS walk, the emitter texture chains and the FISP element headers are a
/// pure function of the package bytes, so they are resolved once per pack and
/// re-used for every picture that draws it.
#[derive(Debug, Clone)]
pub struct PackDraw {
    /// Parallel to [`lycoris_engine::world::MapParticlePack::tree`].
    pub entries: Vec<Option<PackEntry>>,
    pub notes: Vec<String>,
}

/// One non-together tree node's static draw facts.
#[derive(Debug, Clone)]
pub struct PackEntry {
    pub node_index: u32,
    pub bucket: u8,
    pub blend: BlendMode,
    pub textured: bool,
    pub image: Option<ParticleImage>,
    pub bounds: BoundsInputs,
    /// How `SSFPARTICLE+0x1D` expands this node's elements.
    pub shape: ElementShape,
    /// The `FISP` render passes the element authors. Only pass 0 is submitted;
    /// see [`prepare_pack`].
    pub passes: usize,
    /// `ZBUF_1.ZMSK` as [`depth_write_masked`] reads it from the package.
    /// `None` when the bytes that decide it did not resolve.
    pub zmsk: Option<bool>,
}

/// What `CParticleEngine::IsTransparent` (USA 202260..202328) reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransparencyInputs {
    /// Engine `+0x210` != 0, written by `SetExtendTransparent` (USA 1FF9F0).
    pub extend_transparent: bool,
    /// Engine `+0x59D` bit 4.
    pub runtime_layer: bool,
    /// Engine `+0x6C` bit 0x1000, from the FSS node's `+0x1C`.
    pub forced_transparent: bool,
    /// Engine `+0xAED`, `SSFPARTICLE+0x1D`.
    pub renderer: u8,
    /// Engine `+0xAEE` != 0; see [`transparent_gate`].
    pub transparent: bool,
    /// Engine `+0xAEC`, `SSFPARTICLE+0x6E`.
    pub layer: u8,
}

/// The paint bucket `CParticleEngine::IsTransparent` stores to `+0x60`.
///
/// USA 202260..202328, in its own order: the default `(+0x210 != 0) ? 2 : 0`
/// (202260..20226C), `+0x59D & 0x10` → 10 (202270), `+0x6C & 0x1000` → 7
/// (202290), `+0xAED == 5` → 8 (2022A8), `+0xAEE == 0` → the default (2022C0),
/// then the layer 0 → 1, 1 → 5, 2 → 2, 3 → 3 and anything else the default
/// (2022CC..202320).
#[must_use]
pub fn transparent_bucket(inputs: TransparencyInputs) -> u8 {
    let default = if inputs.extend_transparent { 2 } else { 0 };
    if inputs.runtime_layer {
        return 10;
    }
    if inputs.forced_transparent {
        return 7;
    }
    if inputs.renderer == 5 {
        return 8;
    }
    if !inputs.transparent {
        return default;
    }
    match inputs.layer {
        0 => 1,
        1 => 5,
        2 => 2,
        3 => 3,
        _ => default,
    }
}

/// The two readings the engine takes of a `FISP` element's `+0x0C` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementTransparency {
    /// A non-zero byte among the element's own passes (`+0x01` of them), the
    /// loop `SetAttribute` runs at USA 2004B4..2004F0.
    pub any_pass: bool,
    /// A non-zero byte among `+0x0C..+0x0F` whatever the pass count, the four
    /// loads `PrepareForRendering` makes at USA 201FE0..202008.
    pub any_of_four: bool,
}

/// Engine `+0xAEE`, the gate `IsTransparent` tests before the layer.
///
/// `SetAttribute` (USA 2004A8..200500) stores 1 for an attached `FISP` element
/// with a non-zero pass byte, and the blend index (`SSFPARTICLE+0x2F`) for an
/// engine with no element. An element whose pass bytes are all zero stores
/// nothing: the constructor (202BE0) never writes `+0xAEE` and the allocation
/// is not cleared, so the console's byte is not a function of the package and
/// this returns `None`.
#[must_use]
pub fn transparent_gate(element: Option<ElementTransparency>, blend_index: u8) -> Option<bool> {
    match element {
        Some(element) if element.any_pass => Some(true),
        Some(_) => None,
        None => Some(blend_index != 0),
    }
}

/// `ZBUF_1.ZMSK` of a particle engine's draws.
///
/// Every particle renderer's first chunk (`_$Vu1SpriteParticleRendererFirst`
/// slots 19..34, the same in the Dot, Line, BroadLine, SpriteLine, FilterSprite
/// and 3DSprite programs) reads VU 0x0F lane y and VU 0x61 lane w, ORs them and
/// emits VU 0x42 when the result is non-zero, VU 0x41 otherwise. Those two
/// quads are the camera's prebuilt `ZBUF_1` pairs with ZMSK 1 and ZMSK 0
/// (`CCamera::CCamera` USA 1B5474..1B54D8, unpacked from `+0x5D0` to VU 0x30).
///
/// VU 0x0F lane y is packet `+0x104`: with an element, any of its four `+0x0C`
/// bytes; without one, engine `+0x210` (`PrepareForRendering` USA
/// 201FC8..2020D4). VU 0x61 lane w is the state block's `+0x2C`, which
/// `SetAttribute` sets for a non-zero blend index (USA 200524..200530).
#[must_use]
pub fn depth_write_masked(
    element: Option<ElementTransparency>,
    extend_transparent: bool,
    blend_index: u8,
) -> bool {
    let packet_104 = match element {
        Some(element) => element.any_of_four,
        None => extend_transparent,
    };
    packet_104 || blend_index != 0
}

/// The filter sprite's four strip corners before `R(theta)·diag(Sx, Sy)`.
///
/// `_$prnf_loop` (DEBUG 3867A0..386840) loads quad lane w as `h` and builds
/// `(-h,-h) (h,-h) (-h,h) (h,h)` (`subw.xy` / `addw.xy` and the two lane
/// swaps), the same strip order a sprite record's corners take.
#[must_use]
pub fn filter_corners(half_size: f32) -> [[f32; 2]; 4] {
    let (low, high) = (-half_size, half_size);
    [[low, low], [high, low], [low, high], [high, high]]
}

/// The filter sprite's per-element clip-space UV scale relative to the
/// identity screen mapping: `uv_scale * (Sx, Sy)`.
///
/// `_$prnf_loop` (DEBUG 386850..386890) multiplies VU 0x26 (packet `+0x270`,
/// `m_vClipToUvScale.xy * (+0xA70, +0xA74)`, prepare for rendering USA
/// 202040..20207C) by the element's own `Sx` and `Sy` before forming
/// `ST = scale * clip.xy + offset * clip.w` with `Q = clip.w`.
#[must_use]
pub fn filter_uv_scale(uv_scale: f32, rotation: [f32; 3]) -> [f32; 2] {
    [uv_scale * rotation[1], uv_scale * rotation[2]]
}

/// The filter sprite's UV offset (`+0xA78`/`+0xA7C`) as a shift in native
/// GS pixels, for the CFilterTexture capture mode in force.
///
/// `CFilterTexture::PrepareForRendering` (USA 1C3080) sets
/// `m_vClipToUvScale = (2045 / W, 2045 / H)` and `m_vClipToUvOffset = (0.5,
/// 0.5)` (1C3214..1C3270), `W`/`H` being the draw buffer's `+0x3C6C/+0x3C6E`
/// (576 x 416, the same words SetDefaultCameraPara USA 27B060 centres the
/// camera window on). Mode 0 then replaces both (1C3298..1C334C) with
/// `4090 / 2048` and `W / 2048`, `H / 2048`; modes 1, 2 and any other byte keep
/// them. The camera's ClipMatrix (USA 1EB970, window centred on 2048 by
/// SetDefaultCameraPara) puts the clip box at 2045 GS pixels from the centre,
/// so ST lands on the screen pixel under the vertex: in mode 0 one UV unit is
/// 1024 GS pixels (the capture's TEX0 TW = TH = 10, header bytes `+0x7E/+0x7F`
/// at 1C31C8..1C31D8 and 1C3330..1C3338, packed by TransTexture USA 20E1C8..
/// 20E214), otherwise one UV unit is the whole `W` x `H` screen.
#[must_use]
pub fn filter_uv_offset_pixels(uv_offset: [f32; 2], capture_mode: u8) -> [f32; 2] {
    let unit = if capture_mode == 0 {
        [1024.0, 1024.0]
    } else {
        crate::overlay::AA_SIZE.map(|span| span as f32)
    };
    [uv_offset[0] * unit[0], uv_offset[1] * unit[1]]
}

/// One LINESTRIP segment between two consecutive stream vertices of one
/// element, each with its own untextured colour (`ftoi0` of the stream colour,
/// DEBUG 392718 / 392780; no record RGBA).
#[must_use]
pub fn line_segment(start: &SpriteElement, end: &SpriteElement) -> DrawElement {
    DrawElement {
        centre: [start.position[0], start.position[1], start.position[2]],
        tail: Some([end.position[0], end.position[1], end.position[2]]),
        rotation: [0.0; 3],
        colour: start.element_colour,
        tail_colour: Some(end.element_colour),
        element_colour: start.element_colour,
        tail_element_colour: Some(end.element_colour),
        record_rgba: [1.0; 4],
        corners: [[0.0; 2]; 4],
        uvs: [[0.0; 2]; 4],
    }
}

pub fn prepare_pack(pack: &MapParticlePack) -> io::Result<PackDraw> {
    let mut entries: Vec<Option<PackEntry>> = Vec::new();
    let mut notes = Vec::new();
    entries
        .try_reserve_exact(pack.tree.len())
        .map_err(io::Error::other)?;
    let facts = source_facts(pack, &mut notes);
    for (index, node) in pack.tree.iter().enumerate() {
        let node_index = u32::try_from(node.node_index).map_err(io::Error::other)?;
        if node.parameters.together {
            entries.push(None);
            continue;
        }
        if matches!(node.parameters.renderer, 0 | 1 | 2 | 5) {
            // These native classes attach no FISP/FIS. SetAttribute's own
            // ALPHA table is their material. TME remains clear except for
            // renderer 5, whose SetFilterTexture (USA 2023B0) clears +0x618
            // and binds the FilterTexture capture instead (InitFilterTexturePage
            // 1FFAA0); its +0x6F0 packet carries only TEX0, because the filter
            // program sends VU 0x2E1..0x2E3 alone (DEBUG 3865D0..386600).
            let state = facts
                .get(index)
                .and_then(|entry| entry.blend)
                .ok_or_else(|| invalid(format!("particle node {node_index} has no authored blend")))
                .and_then(|selector| blend_mode(selector).map(|blend| (selector, blend)));
            let (selector, blend) = match state {
                Ok(state) => state,
                Err(error) => {
                    notes.push(format!(
                        "particles.primitive-state-unowned: {} node {node_index}: blend {error}; its engine draws nothing",
                        pack.source_address
                    ));
                    entries.push(None);
                    continue;
                }
            };
            // With no element SetAttribute stores the blend index itself to
            // +0xAEE (USA 200500), so index 0 keeps IsTransparent's default
            // bucket whatever the layer says.
            let bucket = transparent_bucket(TransparencyInputs {
                extend_transparent: false,
                runtime_layer: false,
                forced_transparent: node.parameters.clip_out.object_flags & 0x1000 != 0,
                renderer: node.parameters.renderer,
                transparent: transparent_gate(None, selector).unwrap_or(true),
                layer: node.parameters.layer,
            });
            let filter = node.parameters.renderer == 5;
            let shape = if filter {
                // CreateParticles USA 235BA8..235BC4: +0xA70 = +0xA74 =
                // SSFPARTICLE+0x224, +0xA78/+0xA7C = +0x228/+0x22C.
                ElementShape::FilterSprite {
                    uv_scale: node.parameters.filter.uv_scale,
                    uv_offset: node.parameters.filter.uv_offset,
                }
            } else {
                ElementShape::classify(
                    node.parameters.renderer,
                    node.parameters.connection,
                    node.parameters.extend_line,
                    node.parameters.width,
                    node.parameters.tail_alpha_step,
                )
                .0
            };
            let extent = node.parameters.extent;
            entries.push(Some(PackEntry {
                node_index,
                bucket,
                blend,
                textured: filter,
                image: None,
                bounds: BoundsInputs::with_width(
                    0.0,
                    extent[0].max(extent[1]).max(extent[2]),
                    node.parameters.width,
                ),
                shape,
                passes: 1,
                zmsk: Some(depth_write_masked(None, false, selector)),
            }));
            continue;
        }
        let Some(material) = pack.materials.get(index).and_then(Option::as_ref) else {
            // The provider refused this node's renderer by type and installed
            // no material for it; the tree is still simulated and the draw is
            // named rather than invented.
            notes.push(format!(
                "particles.renderer-unowned: {} node {node_index} has no material for renderer {}; textured renderers require their authored FISP material. This engine has no prepared draw",
                pack.source_address, node.parameters.renderer
            ));
            entries.push(None);
            continue;
        };
        let element = facts.get(index).and_then(|entry| entry.element);
        // An element is attached, so SetAttribute's element arm decides +0xAEE.
        let transparent = match element.map(|element| transparent_gate(Some(element), 0)) {
            Some(Some(gate)) => gate,
            Some(None) => {
                notes.push(format!(
                    "particles.transparent-gate-unwritten: {} node {node_index}: every FISP pass byte (+0x0C) is zero, so set attribute (USA 2004B4) stores nothing to engine +0xAEE and is transparent (USA 2022C0) reads a byte no code wrote; drawn in its layer's bucket",
                    pack.source_address
                ));
                true
            }
            // The element header did not resolve here; the layer decides.
            None => true,
        };
        let bucket = transparent_bucket(TransparencyInputs {
            extend_transparent: false,
            runtime_layer: false,
            forced_transparent: node.parameters.clip_out.object_flags & 0x1000 != 0,
            renderer: node.parameters.renderer,
            transparent,
            layer: node.parameters.layer,
        });
        // Draw using the FISP element's per-pass blend register. Report a conflicting authored
        // blend selector without changing the drawn equation.
        let alpha = material
            .alpha
            .first()
            .copied()
            .ok_or_else(|| invalid(format!("particle node {node_index} has no render pass")))?;
        let blend = match BlendMode::classify_checked(GsAlpha::from_raw(alpha as u32)) {
            Ok(blend) => blend,
            Err(error) => {
                notes.push(format!(
                    "particles.blend-unowned: {} node {node_index}: {error}; its engine draws \
                     nothing",
                    pack.source_address
                ));
                entries.push(None);
                continue;
            }
        };
        let selector = facts.get(index).and_then(|entry| entry.blend);
        let authored = selector.map(blend_mode);
        if !matches!(&authored, Some(Ok(named)) if *named == blend) {
            notes.push(format!(
                "particles.blend-source-split: {} node {node_index} uses per-pass ALPHA {alpha:#x} ({}); authored selector {selector:?} resolves to {}",
                pack.source_address,
                blend.name(),
                match &authored {
                    Some(Ok(named)) => named.name().to_owned(),
                    Some(Err(error)) => error.to_string(),
                    None => "unread".to_owned(),
                }
            ));
        }
        if material.alpha.len() > 1 {
            notes.push(format!(
                "particles.single-pass: {} node {node_index} authors {} FISP render passes; make tag emits one chain per engine and no second particle pass is transcribed, so pass 0 alone is drawn",
                pack.source_address,
                material.alpha.len()
            ));
        }
        let zmsk = match (element, selector) {
            (Some(element), Some(byte)) => Some(depth_write_masked(Some(element), false, byte)),
            (Some(element), None) if element.any_of_four => Some(true),
            (None, Some(byte)) if byte != 0 => Some(true),
            _ => None,
        };
        if zmsk.is_none() {
            notes.push(format!(
                "particles.zmsk-unresolved: {} node {node_index}: neither the element's +0x0C bytes nor authored selector {selector:?} resolved ZBUF_1.ZMSK (particle renderer first chunk, VU 0x0F.y | VU 0x61.w); depth is masked for every blended equation instead",
                pack.source_address
            ));
        }
        let extent = node.parameters.extent;
        let aa8 = extent[0].max(extent[1]).max(extent[2]);
        let aa0 = facts
            .get(index)
            .and_then(|entry| entry.radius)
            .unwrap_or(0.0);
        let (shape, shape_note) = ElementShape::classify(
            node.parameters.renderer,
            node.parameters.connection,
            node.parameters.extend_line,
            node.parameters.width,
            node.parameters.tail_alpha_step,
        );
        if let Some(note) = shape_note {
            notes.push(format!("{} node {node_index}: {note}", pack.source_address));
        }
        if let ElementShape::Line { vertices, .. } = shape
            && vertices > 2
        {
            notes.push(format!(
                    "particles.line-tail-length: {} node {node_index} publishes {vertices} stream vertices (SSFPARTICLE+0x1C, Alloc debug); this port keeps one previous position per element, so only the first segment of the ribbon is drawn",
                    pack.source_address
            ));
        }
        entries.push(Some(PackEntry {
            node_index,
            bucket,
            blend,
            textured: true,
            image: Some(ParticleImage {
                fis_offset: material.fis_offset,
                csa: material.csa,
            }),
            bounds: BoundsInputs::with_width(aa0, aa8, node.parameters.width),
            shape,
            passes: material.alpha.len(),
            zmsk,
        }));
    }
    Ok(PackDraw { entries, notes })
}

const BLEND_INDEX: usize = 0x2f;

const ALPHA_TABLE: [u32; 11] = [
    0x0000_0000, // Cs                — opaque, no blend
    0x0000_0148, // Cs*As + Cd        — additive
    0x0000_0044, // (Cs-Cd)*As + Cd   — alpha
    0x0000_0142, // -Cs*As + Cd       — subtractive
    0x0000_0049, // Cd*As + Cd
    0x0000_0046, // Cd*(1-As)
    0x0000_0009, // Cd*As + Cs
    0x0000_0006, // -Cd*As + Cs
    0x0000_0054, // (Cs-Cd)*Ad + Cd
    0x0000_0058, // Cs*Ad + Cd
    0x0000_0052, // -Cs*Ad + Cd
];

/// Map a blend index to its equation. Indices 4..10 have no BlendMode representation and return
/// explicit errors.
pub fn blend_mode(index: u8) -> io::Result<BlendMode> {
    let raw = ALPHA_TABLE
        .get(usize::from(index))
        .copied()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "SSFPARTICLE+0x2F blend index {index} is outside the 11-entry ALPHA_1 table that set attribute indexes"
                ),
            )
        })?;
    BlendMode::classify_checked(GsAlpha::from_raw(raw))
}

/// One tree entry's facts read back out of the original package bytes.
#[derive(Debug, Clone, Copy, Default)]
struct SourceFacts {
    radius: Option<f32>,
    /// `SSFPARTICLE+0x2F`, the `ALPHA_1` index.
    blend: Option<u8>,
    /// The selected `FISP` element's `+0x0C` bytes, when its header resolved.
    element: Option<ElementTransparency>,
}

fn source_facts(pack: &MapParticlePack, notes: &mut Vec<String>) -> Vec<SourceFacts> {
    match walk_source_facts(pack, notes) {
        Ok(facts) if facts.len() == pack.tree.len() => facts,
        Ok(facts) => {
            notes.push(format!(
                "particles.source-rewalk-partial: {} has {} tree entries but its FSS walk found {}, so neither SSFPARTICLE+0x2F nor engine +0xAA0 (attach texture debug) could be read back and its engines draw nothing",
                pack.source_address,
                pack.tree.len(),
                facts.len()
            ));
            vec![SourceFacts::default(); pack.tree.len()]
        }
        Err(error) => {
            notes.push(format!(
                "particles.source-rewalk-partial: {} could not be re-walked for its authored \
                 blend and element headers ({error}), so its engines draw nothing",
                pack.source_address
            ));
            vec![SourceFacts::default(); pack.tree.len()]
        }
    }
}

fn walk_source_facts(
    pack: &MapParticlePack,
    notes: &mut Vec<String>,
) -> io::Result<Vec<SourceFacts>> {
    const SEGMENT_LIMIT: usize = 65536;
    const NODE_LIMIT: usize = 65536;
    let mut facts = Vec::new();
    facts
        .try_reserve_exact(pack.tree.len())
        .map_err(io::Error::other)?;
    let segments = chain::segments(&pack.package, SEGMENT_LIMIT)?;
    let limits = fisp::Limits::default();
    let mut tree_base = 0usize;
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        for (index, node) in tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type() == 10)
        {
            let node_index = tree_base + index;
            let blend = node
                .referenced_segment(&segments)?
                .and_then(|index| segments.get(index))
                .filter(|segment| segment.magic == fisp::EMITTER_MAGIC)
                .and_then(|segment| segment.payload().get(BLEND_INDEX).copied());
            let header = match element_radius(&pack.package, &segments, node, limits) {
                Ok(header) => header,
                Err(error) => {
                    notes.push(format!(
                        "particles.bounds-partial: {} node {node_index}: the FISP element header (attach texture debug) did not resolve ({error}), so engine +0xAA0 is 0 in its sort sphere",
                        pack.source_address
                    ));
                    None
                }
            };
            facts.push(SourceFacts {
                radius: header.map(|(radius, _)| radius),
                blend,
                element: header.map(|(_, element)| element),
            });
        }
        tree_base += tree.nodes.len();
    }
    Ok(facts)
}

fn element_radius(
    package: &[u8],
    segments: &[chain::Segment<'_>],
    node: &ssf::Node<'_>,
    limits: fisp::Limits,
) -> io::Result<Option<(f32, ElementTransparency)>> {
    let Some(segment_index) = node.referenced_segment(segments)? else {
        return Ok(None);
    };
    let Some(segment) = segments.get(segment_index) else {
        return Ok(None);
    };
    if segment.magic != fisp::EMITTER_MAGIC {
        return Ok(None);
    }
    let Some(texture) = fisp::emitter_texture(package, segment)? else {
        return Ok(None);
    };
    let Some(chain) = fisp::emitter_chain(package, &texture, limits)? else {
        return Ok(None);
    };
    let Some(offset) = chain.fisp else {
        return Ok(None);
    };
    let parsed = fisp::parse(package, offset, limits)?;
    let fisp::Selection::Element(index) = parsed.select(texture.texture_id) else {
        return Ok(None);
    };
    let Some(element) = parsed.elements.get(index) else {
        return Ok(None);
    };
    // PrepareForRendering loads exactly +0x0C..+0x0F (USA 201FE0..202008),
    // which is not the pass-count slice SetAttribute walks.
    let any_of_four = element
        .offset
        .checked_add(0x0c)
        .and_then(|begin| package.get(begin..begin.checked_add(4)?))
        .is_some_and(|bytes| bytes.iter().any(|byte| *byte != 0));
    Ok(Some((
        element.bounding_radius(),
        ElementTransparency {
            any_pass: element.pass_flags.iter().any(|byte| *byte != 0),
            any_of_four,
        },
    )))
}

pub fn map_draws(
    pack: &MapParticlePack,
    prepared: &PackDraw,
    bindings: &[(usize, usize)],
    sprites: &[SpriteElement],
    model_index: u32,
    notes: &mut Vec<String>,
) -> io::Result<Vec<EngineDraw>> {
    map_draws_of(pack, prepared, bindings, sprites, model_index, notes, true)
}

/// [`map_draws`] with the unbound-element note under the caller's control.
///
/// `report_unbound` false is for a caller preparing several sources against one
/// published sprite page: the elements this pack does not bind belong to
/// another owner in the same picture, so the aggregate is the caller's to
/// state.
#[allow(clippy::too_many_arguments)]
pub fn map_draws_of(
    pack: &MapParticlePack,
    prepared: &PackDraw,
    bindings: &[(usize, usize)],
    sprites: &[SpriteElement],
    model_index: u32,
    notes: &mut Vec<String>,
    report_unbound: bool,
) -> io::Result<Vec<EngineDraw>> {
    let mut draws = Vec::new();
    draws
        .try_reserve_exact(bindings.len())
        .map_err(io::Error::other)?;
    let mut bound = 0usize;
    for &(engine, material) in bindings {
        let Some(entry) = prepared.entries.get(material).and_then(Option::as_ref) else {
            // `prepare_pack` already named why this tree entry has no draw.
            bound += sprites
                .iter()
                .filter(|element| element.engine == engine)
                .count();
            continue;
        };
        let node = pack.tree.get(material);
        let sequence = node.map(|node| node.sequence.len()).unwrap_or_default();
        let mut elements = Vec::new();
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        let mut live = 0usize;
        // A filter sprite samples the FilterTexture capture and has no FISP
        // sequence, so only an engine with an image reads sprite records.
        let records = entry.textured && entry.image.is_some();
        // The previous published row: a line strip joins consecutive stream
        // vertices of one element (the same slot) and never two elements.
        let mut previous: Option<&SpriteElement> = None;
        for element in sprites.iter().filter(|element| element.engine == engine) {
            live += 1;
            bound += 1;

            if entry.shape == ElementShape::LineStrip {
                let start = previous.filter(|head| head.slot == element.slot);
                previous = Some(element);
                let centre = [
                    element.position[0],
                    element.position[1],
                    element.position[2],
                ];
                for axis in 0..3 {
                    minimum[axis] = minimum[axis].min(centre[axis]);
                    maximum[axis] = maximum[axis].max(centre[axis]);
                }
                if let Some(start) = start {
                    elements.try_reserve(1).map_err(io::Error::other)?;
                    elements.push(line_segment(start, element));
                }
                continue;
            }

            let record = usize::try_from(element.record)
                .ok()
                .filter(|i| *i < sequence);
            if records && record.is_none() {
                return Err(invalid(format!(
                    "{} node {}: sprite record {} is outside its {sequence}-record sequence (birth index)",
                    pack.source_address, entry.node_index, element.record
                )));
            }
            let centre = [
                element.position[0],
                element.position[1],
                element.position[2],
            ];
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(centre[axis]);
                maximum[axis] = maximum[axis].max(centre[axis]);
            }
            // The record's own `+0x40` RGBA, the second of VU1's two colour
            // multiplies. `sprite_elements` already folded it into `colour`;
            // it is carried separately so `apply_colour_rate` can insert the
            // engine's rate between the two, where the microcode's clamp is.
            let record_rgba = if records {
                record
                    .and_then(|index| node.and_then(|node| node.sequence.get(index)))
                    .map_or([1.0; 4], |record| record.rgba)
            } else {
                [1.0; 4]
            };
            let (corners, uvs) = match entry.shape {
                ElementShape::FilterSprite { .. } => {
                    (filter_corners(element.quad[3]), [[0.0; 2]; 4])
                }
                _ => (element.corners, element.uvs),
            };

            let tail = match entry.shape {
                ElementShape::Line { extend_line, .. }
                | ElementShape::BroadLine { extend_line, .. } => {
                    Some(std::array::from_fn(|lane| {
                        centre[lane] + extend_line * (element.previous[lane] - centre[lane])
                    }))
                }
                _ => None,
            };
            let tail_element_colour = match entry.shape {
                ElementShape::Line {
                    tail_alpha_step, ..
                }
                | ElementShape::BroadLine {
                    tail_alpha_step, ..
                } => Some(line_tail_element_colour(
                    element.previous_colour,
                    tail_alpha_step,
                )),
                _ => None,
            };
            let tail_colour = tail_element_colour.map(|colour| {
                std::array::from_fn(|lane| {
                    (colour[lane] * record_rgba[lane]).min(ELEMENT_COLOUR_MAXIMUM)
                })
            });
            elements.try_reserve(1).map_err(io::Error::other)?;
            elements.push(DrawElement {
                centre,
                tail,
                rotation: [element.quad[0], element.quad[1], element.quad[2]],
                colour: if records {
                    element.colour
                } else {
                    element.element_colour
                },
                tail_colour,
                element_colour: element.element_colour,
                tail_element_colour,
                record_rgba,
                corners,
                uvs,
            });
        }
        draws.push(EngineDraw {
            label: format!("{} node {}", pack.source_address, entry.node_index),
            model_index,
            node_index: entry.node_index,
            render_pass: node.map_or(0, |node| node.multipass.direct_pass),
            clone_passes: node.map_or(0, |node| node.multipass.clone_passes),
            screen_locked: node.is_some_and(|node| node.specified_camera),
            bucket: entry.bucket,
            blend: entry.blend,
            zmsk: entry.zmsk,
            textured: entry.textured,
            shape: entry.shape,
            image: entry.image,
            sphere: engine_sphere(minimum, maximum, live, entry.bounds),
            sphere_complete: entry.bounds.width.is_some(),
            elements,
            lit: node.is_some_and(|node| node.parameters.light_enable),
            light_rate: node.map_or(0.0, |node| node.parameters.light_rate),

            position: node.map_or([0.0; 3], |node| {
                [
                    node.engine_matrix[3][0],
                    node.engine_matrix[3][1],
                    node.engine_matrix[3][2],
                ]
            }),
            light_mask: node.map_or(0, |node| node.light_mask),
            programmable_colour_rate: [1.0; 4],
            colour_rate: None,
        });
    }
    if report_unbound && bound < sprites.len() {
        notes.push(format!(
            "particles.unbound-engines: {} of {} published live element(s) belong to engines with no published material owner (an actor tree or a opcode 0x38 emitter, search particle debug); they are counted and not drawn",
            sprites.len() - bound,
            sprites.len()
        ));
    }
    Ok(draws)
}

#[cfg(test)]
#[path = "../tests/unit/particle_draw/tests.rs"]
mod tests;
