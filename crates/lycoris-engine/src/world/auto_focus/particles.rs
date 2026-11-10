//! The particle engines whose quads are in CAutoFocus's Z readback.
//!
//! Retail (USA, read this pass):
//!
//! - CParticleEngine::IsTransparent 202260..202328 picks the paint bucket:
//!   `+0x210 ? 2 : 0`, `+0x59D` bit 4 → 10, `+0x6C & 0x1000` → 7, renderer
//!   (`+0xAED`) 5 → 8, `+0xAEE == 0` → the default, then layer (`+0xAEC`)
//!   0 → 1, 1 → 5, 2 → 2, 3 → 3, else the default. MakePaintingListSub
//!   paints lists 8 and 9 after list 7, where the store sits (1F2AB8,
//!   1F2C80), so an engine in bucket 8 or more is not in the readback.
//! - CParticleEngine::SetAttribute 2004A8..200530: with an element (`+0x618`)
//!   `+0xAEE` = 1 when a pass byte (`+0x0C`, `+0x01` of them) is non-zero,
//!   untouched otherwise; without one, `+0xAEE` = the blend index; state
//!   `+0x2C` = 1 for a non-zero blend index.
//! - ZBUF_1.ZMSK is VU 0x0F.y | VU 0x61.w (the particle programs' first
//!   chunk, DEBUG microcode as `fix-particles-b.md` reads it, not re-read
//!   here): packet `+0x104` (any of the element's `+0x0C..+0x0F` bytes, or
//!   `+0x210` without one) OR the blend index.
//! - TEST_1 is the camera's (PrepareForRendering 201E74..201ED0): ATST
//!   GREATER, AREF 0, AFAIL KEEP, so a pixel whose alpha is 0 writes no Z.
//!
//! The quads are built as the renderer builds them from the engine's
//! published elements (`lycoris_render::particle_draw` / `sprites`).
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use super::depth::{AlphaPlane, BlockBounds, Face, FaceAlpha, Surface};
use crate::world::MapParticlePack;
use lycoris_formats::{chain, fisp, gs, ssf, texture};
use std::collections::BTreeMap;
use std::sync::Arc;

const SEGMENT_LIMIT: usize = 65_536;
const NODE_LIMIT: usize = 65_536;
/// `SSFPARTICLE+0x2F`, the ALPHA_1 table index.
const BLEND_INDEX: usize = 0x2f;
/// MakePaintingListSub's lists before and including the store's list 7.
const FIRST_LIST_AFTER_STORE: u8 = 8;
/// The element colour ceiling (`_$Vu1ShaderColorRateEnter` slot 0x2B1).
const ELEMENT_COLOUR_MAXIMUM: f32 = 255.0;
const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const VRAM_BYTES: usize = 4 * 1024 * 1024;
const TEXEL_LIMIT: usize = 4 * 1024 * 1024;

/// The two readings the engine takes of a `FISP` element's `+0x0C` bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ElementBytes {
    /// A non-zero byte among the element's own passes (SetAttribute
    /// 2004B4..2004F0).
    pub any_pass: bool,
    /// A non-zero byte among `+0x0C..+0x0F` (PrepareForRendering
    /// 201FE0..202008).
    pub any_of_four: bool,
}

/// One tree entry's authored bytes, read back out of the package.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceFacts {
    pub blend: Option<u8>,
    pub element: Option<ElementBytes>,
}

/// ZBUF_1.ZMSK of an engine's draws: VU 0x0F.y | VU 0x61.w.
#[must_use]
pub fn depth_write_masked(
    element: Option<ElementBytes>,
    extend_transparent: bool,
    blend_index: u8,
) -> bool {
    let packet_104 = match element {
        Some(element) => element.any_of_four,
        None => extend_transparent,
    };
    packet_104 || blend_index != 0
}

/// CParticleEngine::IsTransparent 202260..202328 with `+0x210` and
/// `+0x59D` bit 4 clear (no SetExtendTransparent or runtime layer store
/// reaches a particle engine the port runs).
#[must_use]
pub fn bucket(forced_transparent: bool, renderer: u8, transparent: bool, layer: u8) -> u8 {
    if forced_transparent {
        return 7;
    }
    if renderer == 5 {
        return 8;
    }
    if !transparent {
        return 0;
    }
    match layer {
        0 => 1,
        1 => 5,
        2 => 2,
        3 => 3,
        _ => 0,
    }
}

/// How one renderer expands an element (`particle_draw::ElementShape`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// Renderer 0, a GS POINT: one pixel.
    Point,
    /// Renderer 1, a GS LINESTRIP: one-pixel segments.
    LineStrip,
    /// Renderer 2, the untextured head-to-tail strip.
    BroadLine {
        extend_line: f32,
        width: f32,
        tail_alpha_step: f32,
    },
    /// Renderer 4 with a tail (`SSFPARTICLE+0x1C >= 2`).
    Line {
        extend_line: f32,
        width: f32,
        tail_alpha_step: f32,
    },
    /// Renderer 3 (and 4 without a tail): the camera-facing quad.
    Sprite,
    /// Renderer 5, the FilterTexture sprite (bucket 8).
    Filter,
    /// Renderer 6, the element-local quad.
    Sprite3D,
}

#[must_use]
pub fn shape(
    renderer: u8,
    connection: u8,
    extend_line: f32,
    width: f32,
    tail_alpha_step: f32,
) -> Shape {
    match renderer {
        0 => Shape::Point,
        1 => Shape::LineStrip,
        2 => Shape::BroadLine {
            extend_line,
            width,
            tail_alpha_step,
        },
        4 if connection >= 2 => Shape::Line {
            extend_line,
            width,
            tail_alpha_step,
        },
        5 => Shape::Filter,
        6 => Shape::Sprite3D,
        _ => Shape::Sprite,
    }
}

/// `sprites::quad_from_record`: the record corners scaled by `(Sx, Sy)`,
/// turned by `R(theta)` and laid on the camera's view axes.
#[must_use]
pub fn sprite_corners(
    position: [f32; 3],
    rotation: [f32; 3],
    source: [[f32; 2]; 4],
    right: [f32; 3],
    up: [f32; 3],
) -> [[f32; 3]; 4] {
    let (theta, scale_x, scale_y) = (rotation[0], rotation[1], rotation[2]);
    let (sin, cos) = (theta.sin(), theta.cos());
    std::array::from_fn(|index| {
        let cx = source[index][0] * scale_x;
        let cy = source[index][1] * scale_y;
        let ox = cos * cx + sin * cy;
        let oy = -sin * cx + cos * cy;
        std::array::from_fn(|lane| position[lane] + ox * right[lane] + oy * up[lane])
    })
}

/// `DrawElement::line_quad`: the segment widened across its screen direction.
#[must_use]
pub fn line_corners(
    centre: [f32; 3],
    tail: [f32; 3],
    width: f32,
    right: [f32; 3],
    up: [f32; 3],
) -> [[f32; 3]; 4] {
    let delta: [f32; 3] = std::array::from_fn(|lane| centre[lane] - tail[lane]);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (tx, ty) = (dot(delta, right), dot(delta, up));
    let length = (tx * tx + ty * ty).sqrt();
    let half = if length > 0.0 { width / length } else { 0.0 };
    let (ox, oy) = (ty * half, -tx * half);
    let offset = |point: [f32; 3], sign: f32| -> [f32; 3] {
        std::array::from_fn(|lane| point[lane] + sign * (ox * right[lane] + oy * up[lane]))
    };
    [
        offset(centre, 1.0),
        offset(centre, -1.0),
        offset(tail, 1.0),
        offset(tail, -1.0),
    ]
}

/// `particle_sprite3d::quad_corners`, program 9's element-local quad.
#[must_use]
pub fn sprite3d_corners(
    centre: [f32; 3],
    rotation: [f32; 3],
    record: [[f32; 2]; 4],
) -> [[f32; 3]; 4] {
    use crate::particles::math::fast_sincos;
    let [theta, scale_x, scale_y] = rotation;
    let [cos_theta, sin_theta] = fast_sincos(theta);
    let sin_scale_x = fast_sincos(scale_x)[1];
    let sin_scale_y = fast_sincos(scale_y)[1];
    let raw_cos = cos_theta * scale_y;
    let raw_sin = sin_theta * scale_y;
    let raw_negative_sin = -raw_sin;
    std::array::from_fn(|corner| {
        let [x, y] = record[corner];
        let transformed_y = sin_scale_y * y;
        let transformed_z = sin_scale_x * y;
        [
            (raw_cos * x + raw_sin * transformed_y) + centre[0],
            (raw_negative_sin * x + raw_cos * transformed_y) + centre[1],
            transformed_z + centre[2],
        ]
    })
}

/// One strip of four corners (triangles 0-1-2 and 2-1-3), drawn from both
/// sides (the sprite programs make no facing test), with each corner's
/// colour alpha and UV for the alpha test.
pub fn push_quad(
    corners: [[f32; 3]; 4],
    uvs: [[f32; 2]; 4],
    alpha: [f32; 4],
    texture: Option<u32>,
    blocks: &[BlockBounds],
    out: &mut Surface,
) {
    for [a, b, c] in [[0usize, 1, 2], [2, 1, 3]] {
        let triangle = [corners[a], corners[b], corners[c]];
        if blocks.iter().all(|block| block.triangle_outside(&triangle)) {
            continue;
        }
        out.push(
            triangle,
            Face {
                single_sided: false,
                alpha: Some(FaceAlpha {
                    vertex: [alpha[a], alpha[b], alpha[c]],
                    uvs: [uvs[a], uvs[b], uvs[c]],
                    texture,
                }),
            },
        );
    }
}

/// The blend byte and element bytes of every non-together tree entry, in
/// the tree's order (`particle_draw::walk_source_facts`). `None` when the
/// package's walk does not line up with the tree.
#[must_use]
pub fn source_facts(pack: &MapParticlePack) -> Option<Vec<SourceFacts>> {
    let segments = chain::segments(&pack.package, SEGMENT_LIMIT).ok()?;
    let limits = fisp::Limits::default();
    let mut facts = Vec::new();
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT).ok()?;
        for node in tree.nodes.iter().filter(|node| node.node_type() == 10) {
            let emitter = node
                .referenced_segment(&segments)
                .ok()
                .flatten()
                .and_then(|index| segments.get(index))
                .filter(|segment| segment.magic == fisp::EMITTER_MAGIC);
            let blend = emitter.and_then(|segment| segment.payload().get(BLEND_INDEX).copied());
            let element = emitter.and_then(|segment| element_bytes(&pack.package, segment, limits));
            facts.push(SourceFacts { blend, element });
        }
    }
    (facts.len() == pack.tree.len()).then_some(facts)
}

fn element_bytes(
    package: &[u8],
    segment: &chain::Segment<'_>,
    limits: fisp::Limits,
) -> Option<ElementBytes> {
    let texture = fisp::emitter_texture(package, segment).ok()??;
    let chain = fisp::emitter_chain(package, &texture, limits).ok()??;
    let parsed = fisp::parse(package, chain.fisp?, limits).ok()?;
    let fisp::Selection::Element(index) = parsed.select(texture.texture_id) else {
        return None;
    };
    let element = parsed.elements.get(index)?;
    let any_of_four = element
        .offset
        .checked_add(0x0c)
        .and_then(|begin| package.get(begin..begin.checked_add(4)?))
        .is_some_and(|bytes| bytes.iter().any(|byte| *byte != 0));
    Some(ElementBytes {
        any_pass: element.pass_flags.iter().any(|byte| *byte != 0),
        any_of_four,
    })
}

/// The engine's FIS image alpha (`decode_particle_image`: the camera's
/// initial TEXA, the CSA for a 4-bit image).
#[must_use]
pub fn image_alpha(package: &[u8], fis_offset: usize, csa: u8) -> Option<AlphaPlane> {
    let entry = texture::Entry {
        package_offset: 0,
        id: 0,
        kind: 4,
        raw: &[],
        image: texture::ImageReference::ClutHeader {
            package_offset: fis_offset.checked_add(16)?,
        },
    };
    let image = entry
        .decode_with_options(
            package,
            u32::from(csa),
            texture::DecodeOptions {
                max_image_bytes: IMAGE_BYTES,
                max_pixels: TEXEL_LIMIT,
                max_vram_bytes: VRAM_BYTES,
                texa: Some(gs::Texa::initial_camera_profile()),
            },
        )
        .ok()?;
    AlphaPlane::from_image(&image)
}

/// One owner's engine bindings: `(engine, tree entry)`.
struct Owner<'w> {
    pack: &'w Arc<MapParticlePack>,
    bindings: Vec<(usize, usize)>,
    /// The owner's engines draw through its specified camera (bucket 12).
    specified_camera: bool,
}

impl crate::world::World {
    /// The Z-writing quads of every particle engine painted before the store:
    /// the map's and the drawn characters' engines, each through its
    /// renderer's quad, with its depth mask, bucket and alpha test.
    pub(super) fn auto_focus_particle_surfaces(
        &self,
        right: [f32; 3],
        up: [f32; 3],
        blocks: &[BlockBounds],
        out: &mut Vec<Surface>,
    ) {
        let owners = self.auto_focus_particle_owners();
        if owners.iter().all(|owner| owner.bindings.is_empty()) {
            return;
        }
        let mut elements = Vec::new();
        self.particles
            .world_sprite_elements(usize::MAX, &mut elements);
        if elements.is_empty() {
            return;
        }
        let mut images: BTreeMap<(usize, usize, u8), Option<Arc<AlphaPlane>>> = BTreeMap::new();
        for owner in owners {
            let Some(facts) = source_facts(owner.pack) else {
                continue;
            };
            for &(engine_index, material) in &owner.bindings {
                let Some(engine) = self.particles.engines.get(engine_index) else {
                    continue;
                };
                // MakePaintingListSub skips +0x6C & 0x59 (1F18F4); the
                // culling bit is the engine's own clip-out state.
                if engine.draw_flags & 0x59 != 0 || engine.clip_out.culled {
                    continue;
                }
                let (Some(node), Some(fact)) = (owner.pack.tree.get(material), facts.get(material))
                else {
                    continue;
                };
                if node.specified_camera && owner.specified_camera {
                    continue;
                }
                let parameters = &node.parameters;
                let renderer = parameters.renderer;
                let forced = parameters.clip_out.object_flags & 0x1000 != 0;
                let untextured = matches!(renderer, 0 | 1 | 2 | 5);
                let (zmsk, transparent, image) = if untextured {
                    // No element: SetAttribute stores the blend index to
                    // +0xAEE (200500). An engine without a readable blend
                    // byte is not drawn by the renderer either.
                    let Some(blend) = fact.blend else {
                        continue;
                    };
                    (depth_write_masked(None, false, blend), blend != 0, None)
                } else {
                    let Some(material_entry) =
                        owner.pack.materials.get(material).and_then(Option::as_ref)
                    else {
                        continue;
                    };
                    let zmsk = match (fact.element, fact.blend) {
                        (Some(element), Some(blend)) => {
                            Some(depth_write_masked(Some(element), false, blend))
                        }
                        (Some(element), None) if element.any_of_four => Some(true),
                        (None, Some(blend)) if blend != 0 => Some(true),
                        _ => None,
                    };
                    // Unresolved bytes: the mask is not known; left out.
                    let Some(zmsk) = zmsk else {
                        continue;
                    };
                    // An element with no non-zero pass byte leaves +0xAEE
                    // unwritten (no code writes it); the renderer reads it as
                    // set, and so does this query.
                    (
                        zmsk,
                        true,
                        Some((material_entry.fis_offset, material_entry.csa)),
                    )
                };
                if zmsk
                    || bucket(forced, renderer, transparent, parameters.layer)
                        >= FIRST_LIST_AFTER_STORE
                {
                    continue;
                }
                let shape = shape(
                    renderer,
                    parameters.connection,
                    parameters.extend_line,
                    parameters.width,
                    parameters.tail_alpha_step,
                );
                if matches!(shape, Shape::Point | Shape::LineStrip | Shape::Filter) {
                    continue;
                }
                let mut surface = Surface::default();
                let texture = image.and_then(|(fis_offset, csa)| {
                    let key = (Arc::as_ptr(owner.pack) as usize, fis_offset, csa);
                    images
                        .entry(key)
                        .or_insert_with(|| {
                            image_alpha(&owner.pack.package, fis_offset, csa).map(Arc::new)
                        })
                        .clone()
                });
                // A textured engine whose image does not decode is not tested.
                if image.is_some() && texture.is_none() {
                    continue;
                }
                let texture_index = texture.as_ref().map(|plane| surface.texture_index(plane));
                for element in elements
                    .iter()
                    .filter(|element| element.engine == engine_index)
                {
                    let centre = [
                        element.position[0],
                        element.position[1],
                        element.position[2],
                    ];
                    let rotation = [element.quad[0], element.quad[1], element.quad[2]];
                    let colour = if image.is_some() {
                        element.colour
                    } else {
                        element.element_colour
                    };
                    let record_rgba = if image.is_some() {
                        usize::try_from(element.record)
                            .ok()
                            .and_then(|index| node.sequence.get(index))
                            .map_or([1.0; 4], |record| record.rgba)
                    } else {
                        [1.0; 4]
                    };
                    let (corners, alpha) = match shape {
                        Shape::Sprite => (
                            sprite_corners(centre, rotation, element.corners, right, up),
                            [colour[3]; 4],
                        ),
                        Shape::Sprite3D => (
                            sprite3d_corners(centre, rotation, element.corners),
                            [colour[3]; 4],
                        ),
                        Shape::Line {
                            extend_line,
                            width,
                            tail_alpha_step,
                        }
                        | Shape::BroadLine {
                            extend_line,
                            width,
                            tail_alpha_step,
                        } => {
                            let tail = std::array::from_fn(|lane| {
                                centre[lane] + extend_line * (element.previous[lane] - centre[lane])
                            });
                            // line_tail_element_colour, then the record RGBA.
                            let tail_alpha = ((element.previous_colour[3] - tail_alpha_step)
                                .max(0.0)
                                * record_rgba[3])
                                .min(ELEMENT_COLOUR_MAXIMUM);
                            (
                                line_corners(centre, tail, width, right, up),
                                [colour[3], colour[3], tail_alpha, tail_alpha],
                            )
                        }
                        Shape::Point | Shape::LineStrip | Shape::Filter => continue,
                    };
                    push_quad(
                        corners,
                        element.uvs,
                        alpha,
                        texture_index,
                        blocks,
                        &mut surface,
                    );
                }
                if !surface.is_empty() {
                    out.push(surface);
                }
            }
        }
    }

    fn auto_focus_particle_owners(&self) -> Vec<Owner<'_>> {
        let mut owners = Vec::new();
        if let Some(owner) = self.map_particle_owner.as_ref() {
            let bindings = owner
                .emitters
                .iter()
                .enumerate()
                .filter_map(|(material, emitter)| {
                    let node = owner.pack.tree.get(material)?;
                    // Named visibility or the whole background's display.
                    if node.parameters.together || owner.hidden.get(material) == Some(&true) {
                        return None;
                    }
                    Some((self.particles.emitters.get(*emitter)?.engine, material))
                })
                .collect();
            owners.push(Owner {
                pack: &owner.pack,
                bindings,
                specified_camera: false,
            });
        }
        for owner in &self.actor_particle_owners {
            let Some(pack) = owner.pack.as_ref() else {
                continue;
            };
            let Some(actor) = self.actors.get(owner.actor) else {
                continue;
            };
            if !actor.render.drawn(actor.data_attached) || actor.render.clip_out {
                continue;
            }
            let bindings = owner
                .emitters
                .iter()
                .enumerate()
                .filter_map(|(material, emitter)| {
                    let node = pack.tree.get(material)?;
                    if node.parameters.together {
                        return None;
                    }
                    Some((self.particles.emitters.get(*emitter)?.engine, material))
                })
                .collect();
            owners.push(Owner {
                pack,
                bindings,
                specified_camera: actor.specified_camera.is_some(),
            });
        }
        owners
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/world/auto_focus_particle_tests.rs"]
mod tests;
