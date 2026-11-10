//! The GS state of the projector pass a receiving mesh draws (see
//! `lycoris_engine::projector`).
//!
//! `_$Vu1ProjectionShader` (DEBUG `.vudata` 39C348, vu1_stdpolygonizer)
//! rewrites the record packet's header before `_$Vu1MultiTextureMain`
//! re-sends the same primitives: quad `0x0F .x` takes VU `+0x110`, quads
//! `0x10`/`0x11` the TEX0 words InitProjectorTexture built at `+0x290`/
//! `+0x2A0`, and quad `0x12 .y` (the re-kick GIFtag's upper word, PRIM at
//! bits 15..25) takes VU `+0x114`. CPolygonObject::InitProjectorTexture (USA
//! 209F94..209FE8) fills those two words: `+0x110` is
//! `CTransparentable::m_ulTransparentAlphaTable[+0x2BE]` (0x329220, 8-byte
//! entries) and `+0x114` is the first record's GIFtag upper word (SPF header
//! `+0x40 + 0x64`) with TME (0x80000) and, for a non-zero `+0x2BE`, ABE
//! (0x200000). The texture is TEX0 with TCC=1 and TFX=MODULATE (209FB0,
//! `4 << 32`), so the vertex alpha of the pass scales the texture's.

use crate::blend::{BlendMode, GsAlpha, Prim, TRANSPARENT_ALPHA_TABLE};

/// CLAMP_1 of the receiving object: MakeTag (USA 20C368..20C3F0) writes
/// WMS=WMT=CLAMP (`..FFF5`) for `+0x796` = 1 and REPEAT (`..FFF0`) for 2.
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
/// projector's `+0x2BE` and the receiver's `+0x796`. `None` when the
/// index is past the table (retail reads beyond it) or `+0x796` is neither
/// 1 nor 2; the caller leaves the projection out and reports it.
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
    // 209FD4..209FE8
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
