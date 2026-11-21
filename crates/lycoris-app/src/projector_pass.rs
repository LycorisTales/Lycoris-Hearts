//! The projector pass of a receiving mesh: choosing a projector, and the extra draw the projection
//! and multi-texture microprograms make over the same primitives.
//!
//! Everything here works on the scene pass's world-space vertices, so the receiver block is built
//! with an identity mesh world and the facing product is taken in world space (the same sign as the
//! shader's mesh-space product for a rigid or uniformly scaled world).
//!
//! The polygonizer multiplies vertex quad 1 (read back with `itof12`) by `Q = 1/w` before the GS
//! divides S and T by Q, so texels are walked linearly in screen space. Quad 2 is the RGBAQ colour
//! sent unchanged: the pass keeps the base pass's lit RGB and the shader's alpha lands in A.

use lycoris_engine::projector::{
    ProjectorPresentation, ProjectorReceiver, projected_vertex, receiver,
};
use lycoris_formats::chain::Segment;
use lycoris_render::projector_draw::{ProjectionPassState, projection_pass_state};
use std::collections::HashMap;

/// FPS header `+0x54` bit 1: the mesh asks for a projector every picture.
#[must_use]
pub fn receives_projection(segment: &Segment<'_>) -> bool {
    lycoris_formats::fps::transparency_header(segment).is_ok_and(|header| {
        header.flags_54 & lycoris_assets::material_animation::SPECIAL_PROJECTOR != 0
    })
}

/// Each receiving mesh's preferred projector, the one the lookup tries first,
/// by (tree ordinal, node).
#[derive(Debug, Default, Clone)]
pub struct ReceiverMemory {
    previous: HashMap<(usize, u32), usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PassVertex {
    /// `itof12` of the shader's fixed-point (s, t, q).
    pub stq: [f32; 3],
    /// The base vertex's RGB with the pass alpha.
    pub colour: [u8; 4],
}

/// One receiving object's projector for this picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObjectProjection {
    /// Index of the chosen projector in the presentation's manager.
    pub projector: usize,
    /// What the projector leaves in the object, its CLAMP_1 byte included.
    pub block: ProjectorReceiver,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectorPass {
    /// Index of the chosen projector in the presentation's manager.
    pub projector: usize,
    pub state: ProjectionPassState,
    /// The object's CLAMP_1 byte for this picture (1 clamp, 2 repeat).
    pub address_796: u8,
    pub vertices: Vec<PassVertex>,
}

/// The projector lookup for one receiving object, once per picture, with its
/// node mask and world sphere. `None` when no projector lights it; the object
/// then forgets its projector.
pub fn choose(
    presentation: &mut ProjectorPresentation,
    memory: &mut ReceiverMemory,
    mesh: (usize, u32),
    mask: u32,
    sphere: [f32; 4],
) -> Option<ObjectProjection> {
    let previous = memory.previous.get(&mesh).copied();
    let Some(index) = presentation.select(mask, sphere, previous) else {
        memory.previous.remove(&mesh);
        return None;
    };
    let projector = presentation.manager.projectors.get(index)?;
    memory.previous.insert(mesh, projector.node);
    Some(ObjectProjection {
        projector: index,
        block: receiver(projector, &lycoris_engine::dynamics::IDENTITY),
    })
}

/// The projector pass of one receiving record of a lit object: its GS state
/// and vertices. An `Err` is a fault the caller reports, leaving the pass out;
/// the object's addressing stands either way.
pub fn build_pass(
    choice: &ObjectProjection,
    header_tag_upper: u32,
    points: &[[f32; 3]],
    normals: &[[f32; 3]],
    colours: &[[u8; 4]],
) -> Result<ProjectorPass, String> {
    if normals.len() != points.len() || colours.len() != points.len() {
        return Err(format!(
            "projector pass: a record has {} positions, {} normals, {} colours",
            points.len(),
            normals.len(),
            colours.len()
        ));
    }
    let block = &choice.block;
    let state = projection_pass_state(header_tag_upper, block.blend_2be, block.address_796)
        .ok_or_else(|| {
            format!(
                "projector pass: blend index {} is past m_ulTransparentAlphaTable",
                block.blend_2be
            )
        })?;
    let vertices = points
        .iter()
        .zip(normals)
        .zip(colours)
        .map(|((point, normal), colour)| {
            let vertex = projected_vertex(block, *point, *normal);
            PassVertex {
                stq: vertex.stq_fixed12.map(|value| value as f32 / 4096.0),
                colour: [colour[0], colour[1], colour[2], vertex.alpha as u8],
            }
        })
        .collect();
    Ok(ProjectorPass {
        projector: choice.projector,
        state,
        address_796: block.address_796,
        vertices,
    })
}

#[cfg(test)]
#[path = "../tests/unit/projector_pass/tests.rs"]
mod tests;
