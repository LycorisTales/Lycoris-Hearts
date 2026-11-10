//! The native manual-pause sign, sampled from resident `ucSystemTextureDat`.
//! USA `PauseProcess` 0x2C4998..4A10: slot0, PSMT4HL, palette3, DECAL RGBA,
//! linear filtering, priority5; the scene counter owns the four-frame timing.
use crate::live_message::{MAX_OVERLAY_ASSET_BYTES, MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_core::GameBuild;
use lycoris_engine::world::pause::PauseSprite;
use lycoris_formats::paf;
use lycoris_render::{
    blend::{BlendMode, GsAlpha},
    overlay::{ColourScale, OverlayImage, OverlayItem, OverlayKind, Space, TextureKey, TextureRef},
    sprites,
};
use std::io;

const TEXTURE_KEY: TextureKey = TextureKey {
    id: 0x5041_5553_4500_0000,
    revision: 1,
};
const SIGN_SIZE: [u16; 2] = [126, 62];
const SIGN_RECT: [f64; 4] = [-64.0, -32.0, 126.0, 62.0];

pub(crate) struct PauseArtwork {
    image: OverlayImage,
}

impl PauseArtwork {
    pub(crate) fn load(build: GameBuild) -> io::Result<Self> {
        let page = paf::read_system_page(build, MAX_OVERLAY_ASSET_BYTES)?;
        // GetTpage(0, ..., TCC=1, TFX=1, CSA=3, PSM=0x24). The original
        // 8-bit page's low nibbles select this sixteen-colour CLUT window.
        let binding = paf::TexturePage::from_word(0x0033_2400).binding(paf::PSMT8H);
        let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        Ok(Self {
            image: OverlayImage::new(TEXTURE_KEY, &rgba)?,
        })
    }

    pub(crate) fn compose(
        &self,
        sprite: PauseSprite,
        sequence: u32,
    ) -> io::Result<(OverlayItem, OverlayImage)> {
        let uv = sprites::page_uv(sprite.source_uv(), SIGN_SIZE, self.image.dimensions)?;
        let points = [
            [-64.0f64, -32.0f64],
            [62.0, -32.0],
            [-64.0, 30.0],
            [62.0, 30.0],
        ]
        .map(|point| point.map(f64::to_bits));
        Ok((
            OverlayItem {
                reach: lycoris_render::overlay::Reach::Layout,
                helper_priority: None,
                kind: OverlayKind::ScriptSprite {
                    points,
                    tfx: 1,
                    tcc: 1,
                    // TEX1_2=0x61: MMAG=LINEAR and MMIN=LINEAR.
                    filter: 3,
                    alpha_fix: None,
                    window: None,
                },
                priority: 5,
                sequence,
                space: Space::Plane,
                rect: SIGN_RECT,
                // The native CreateSPRT colour argument is zero. DECAL uses
                // the palette's own RGB/alpha instead of modulating it.
                corners: [0; 4],
                texture: Some(TextureRef {
                    key: TEXTURE_KEY,
                    uv,
                }),
                // Context2's inherited ALPHA_2=0x44, confirmed in Pause.p2s.
                alpha: GsAlpha::from_raw(0x44),
                blend: BlendMode::Alpha,
                scale: ColourScale::Modulate128,
                note: None,
            },
            self.image.clone(),
        ))
    }
}

#[cfg(test)]
#[path = "../tests/unit/pause_draw/tests.rs"]
mod tests;
