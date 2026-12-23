use super::*;
use crate::combat::window_frame::{BattleWindowFrame, BattleWindowTexture};

impl World {
    pub(super) fn battle_prepared_window_textures(&self) -> Vec<BattleWindowTexture> {
        (0..crate::script_sprites::TEXTURE_SLOTS as u32)
            .filter_map(|slot| {
                Some(BattleWindowTexture {
                    slot: slot as u16,
                    identity: self.script_sprites.prepared_texture_identity(slot)?,
                    image: self.script_sprites.prepared_texture(slot)?,
                })
            })
            .collect()
    }
    pub(crate) fn battle_window_frame(&self) -> Option<BattleWindowFrame> {
        let huds = self.battle_hud_frames();
        let fence = self.battle_fence_frame();
        let primitives = self.battle_floating_frames();
        let menus = self.battle_tactics_menu_frames();
        let results = self.battle_results_frames();
        let kh2_menu = self.kh2_menu_frame();
        if huds.is_empty()
            && fence.is_none()
            && primitives.is_empty()
            && menus.is_empty()
            && results.is_empty()
            && kh2_menu.is_none()
        {
            return None;
        }
        let mut textures = self.battle_prepared_window_textures();
        // Native DetachTexture removes only the source-file handle. Existing
        // exit sprites still refer to the cached GS page; a newly loaded slot
        // takes precedence if later native work replaces that page.
        for texture in self.battle_results_exit_textures() {
            if !textures.iter().any(|current| current.slot == texture.slot) {
                textures.push(texture);
            }
        }
        textures.sort_unstable_by_key(|texture| texture.slot);
        let fence_right = fence.is_some() && self.kh2_fence_right();
        Some(BattleWindowFrame {
            huds,
            fence,
            primitives,
            menus,
            results,
            textures,
            kh2_menu,
            fence_right,
        })
    }
}
