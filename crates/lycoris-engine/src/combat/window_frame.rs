//! Immutable battle window output, with the exact prepared texture owners.
use super::presentation::{BattleHudFrame, BattlePrimitiveFrame};
use lycoris_formats::paf::{Paf, TexturePageImage};
use std::sync::Arc;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleWindowTexture {
    pub slot: u16,
    pub identity: u32,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub image: Arc<TexturePageImage>,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleWindowFrame {
    pub huds: Vec<BattleHudFrame>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub fence: Option<Arc<Paf>>,
    pub primitives: Vec<BattlePrimitiveFrame>,
    pub menus: Vec<super::tactics_presentation::TacticsMenuFrame>,
    pub results: Vec<super::results_presentation::ResultsMenuFrame>,
    pub textures: Vec<BattleWindowTexture>,
    /// Mod feature `kh2-combo`: Jack's battle command menu.
    #[serde(default)]
    pub kh2_menu: Option<super::kh2_menu::MenuFrame>,
    /// Mod feature `kh2-combo`: the bust-up the fence frames stands on the
    /// screen's right, so the fence is drawn mirrored.
    #[serde(default)]
    pub fence_right: bool,
}

impl BattleWindowFrame {
    pub fn texture(&self, slot: u16) -> Option<&BattleWindowTexture> {
        self.textures.iter().find(|texture| texture.slot == slot)
    }
    pub fn retained_bytes(&self) -> usize {
        self.huds.capacity() * std::mem::size_of::<BattleHudFrame>()
            + self.textures.capacity() * std::mem::size_of::<BattleWindowTexture>()
            + self
                .textures
                .iter()
                .map(|texture| texture.image.bytes().len())
                .sum::<usize>()
            + self
                .huds
                .iter()
                .map(|hud| pose_bytes(&hud.pose))
                .sum::<usize>()
            + self.fence.as_ref().map_or(0, |pose| pose_bytes(pose))
            + self.primitives.capacity() * std::mem::size_of::<BattlePrimitiveFrame>()
            + self
                .primitives
                .iter()
                .map(|primitive| pose_bytes(&primitive.pose))
                .sum::<usize>()
            + self.menus.capacity()
                * std::mem::size_of::<super::tactics_presentation::TacticsMenuFrame>()
            + self
                .menus
                .iter()
                .map(|menu| menu.retained_bytes())
                .sum::<usize>()
            + self.results.capacity()
                * std::mem::size_of::<super::results_presentation::ResultsMenuFrame>()
            + self
                .results
                .iter()
                .map(|menu| menu.retained_bytes())
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.huds.len() as u32);
        for hud in &self.huds {
            for width in hud.gauge_widths {
                fold(width.map_or(u32::MAX, u32::from));
            }
            for value in [
                hud.hp,
                hud.hp_before,
                hud.hp_max,
                hud.volty,
                hud.volty_before,
                hud.volty_max,
                u32::from(hud.hp_warning),
                u32::from(hud.volty_warning),
                u32::from(hud.volty_full),
            ] {
                fold(value);
            }
            fold_pose(&hud.pose, fold);
        }
        fold(u32::from(self.fence.is_some()));
        if let Some(pose) = &self.fence {
            fold_pose(pose, fold);
        }
        fold(self.primitives.len() as u32);
        for primitive in &self.primitives {
            fold(u32::from(primitive.visible));
            fold_pose(&primitive.pose, fold);
        }
        fold(self.menus.len() as u32);
        for menu in &self.menus {
            menu.fold_digest(fold);
        }
        fold(self.results.len() as u32);
        for menu in &self.results {
            menu.fold_digest(fold);
        }
        fold(self.textures.len() as u32);
        for texture in &self.textures {
            fold(u32::from(texture.slot));
            fold(texture.identity);
        }
        fold(u32::from(self.kh2_menu.is_some()));
        if let Some(menu) = &self.kh2_menu {
            menu.fold_digest(fold);
        }
        if self.fence_right {
            fold(0x4b32_4652);
        }
    }
}

pub(super) fn pose_bytes(pose: &Paf) -> usize {
    pose.blocks.capacity() * std::mem::size_of::<lycoris_formats::paf::FrameBlock>()
        + pose
            .blocks
            .iter()
            .map(|block| {
                block.records.capacity() * std::mem::size_of::<lycoris_formats::paf::Record>()
                    + block
                        .records
                        .iter()
                        .map(|record| {
                            record.commands.capacity()
                                * std::mem::size_of::<lycoris_formats::paf::Command>()
                                + record
                                    .commands
                                    .iter()
                                    .map(|command| command.operand.capacity())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum::<usize>()
}

pub(super) fn fold_pose(pose: &Paf, fold: &mut impl FnMut(u32)) {
    fold(u32::from(pose.primitive_count));
    fold(u32::from(pose.duration));
    fold(pose.blocks.len() as u32);
    for block in &pose.blocks {
        fold(u32::from(block.timestamp));
        fold(block.records.len() as u32);
        for record in &block.records {
            fold(u32::from(record.primitive));
            fold(record.mask);
            fold(record.commands.len() as u32);
            for command in &record.commands {
                fold(command.slot as u32);
                fold(match command.kind {
                    lycoris_formats::paf::CommandKind::Absolute => 1,
                    lycoris_formats::paf::CommandKind::Relative(value) => u32::from(value),
                });
                fold(command.operand.len() as u32);
                for chunk in command.operand.chunks(4) {
                    let mut word = [0; 4];
                    word[..chunk.len()].copy_from_slice(chunk);
                    fold(u32::from_le_bytes(word));
                }
            }
        }
    }
}
