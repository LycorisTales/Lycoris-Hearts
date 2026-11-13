//! The GS state of the projector pass a receiving mesh draws (see `lycoris_engine::projector`).
//!
//! The projection shader rewrites the record packet's header before the multi-texture pass re-sends
//! the same primitives: quad `0x0F .x` takes the pass's alpha word, quads `0x10`/`0x11` the
//! projector's TEX0 words, and quad `0x12 .y` (the re-kick GIFtag's upper word, PRIM at bits
//! 15..25) takes the pass's tag word. The alpha word is the transparent alpha table entry the
//! projector's blend index picks (8-byte entries); the tag word is the first record's GIFtag upper
//! word (SPF header `+0x40 + 0x64`) with TME (bit 0x8_0000) and, for a non-zero blend index, ABE
//! (bit 0x20_0000). The texture is TEX0 with TCC=1 and TFX=MODULATE (`4 << 32`), so the vertex
//! alpha of the pass scales the texture's.

use crate::blend::{BlendMode, GsAlpha, Prim, TRANSPARENT_ALPHA_TABLE};

/// CLAMP_1 of the receiving object: WMS=WMT=CLAMP (`..FFF5`) for the clamp
/// address mode 1 and REPEAT (`..FFF0`) for 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionAddress {
    Clamp,
    Repeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectionPassState {
    pub prim: Prim,
    /// The ALPHA the pass programs (`None` when ABE is clear).
    pub alpha: Option<GsAlpha>,
    pub blend: BlendMode,
    pub address: ProjectionAddress,
}

/// The pass state from the first record's GIFtag upper word, the
/// projector's blend index and the receiver's address mode. `None` when the
/// index is past the table or the mode is neither 1 nor 2; the caller leaves
/// the projection out and reports it.
#[must_use]
pub fn projection_pass_state(
    header_tag_upper: u32,
    blend_2be: u8,
    address_796: u8,
) -> Option<ProjectionPassState> {
    let alpha_word = *TRANSPARENT_ALPHA_TABLE.get(usize::from(blend_2be))?;
    let address = match address_796 {
        1 => ProjectionAddress::Clamp,
        2 => ProjectionAddress::Repeat,
        _ => return None,
    };
    // TME, and ABE for a blending projector.
    let word = header_tag_upper | 0x0008_0000 | if blend_2be != 0 { 0x0020_0000 } else { 0 };
    let prim = Prim {
        raw: ((word >> 15) & 0x7ff) as u16,
    };
    let alpha = prim.blending().then(|| GsAlpha::from_raw(alpha_word));
    let blend = alpha.map_or(BlendMode::Opaque, BlendMode::classify);
    Some(ProjectionPassState {
        prim,
        alpha,
        blend,
        address,
    })
}

#[cfg(test)]
#[path = "../tests/unit/projector_draw/tests.rs"]
mod tests;
