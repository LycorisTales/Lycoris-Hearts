use super::camp_paf_window::CampPafWindow;
use lycoris_formats::paf::Paf;
use std::sync::Arc;

/// The item footer shares its parent's animation pool. Its text objects
/// finish fading independently after the parent's queued tracks retire.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemsParent {
    window: CampPafWindow,
    content: [u32; 2],
}

impl CampItemsParent {
    pub fn new(setup: Arc<Paf>, entry: Arc<Paf>, sync: f32) -> Option<Self> {
        let mut window = CampPafWindow::with_setup(134, setup, sync)?;
        if !window.play(128, entry, true, sync) {
            return None;
        }
        Some(Self {
            window,
            content: [u32::MAX; 2],
        })
    }

    pub fn pose(&self) -> &Paf {
        self.window.pose()
    }

    pub fn run_primitives(&mut self, sync: f32) {
        self.window.run_primitives(sync);
    }

    pub fn run_window(&mut self, usage: Option<(u16, u16)>, sync: f32) {
        self.window.run_window(sync);
        let content = usage.map_or([u32::MAX; 2], |(count, capacity)| {
            [20, u32::from(count) | u32::from(capacity) << 16]
        });
        let idle = self.window.idle();
        let mut pool = self.window.pose().evaluate(0.0, [0, 0]);
        let mut changed = false;
        for (index, id) in content.into_iter().enumerate() {
            let reset = self.content[index] != id && self.content[index] != u32::MAX;
            self.content[index] = id;
            let Some(colours) = pool
                .primitives
                .get_mut(index)
                .and_then(|p| p.colours.as_mut())
            else {
                continue;
            };
            let colour = colours[0];
            let mut alpha = if reset { 0 } else { (colour >> 24) as u8 };
            if idle {
                alpha = message_alpha(alpha, sync);
            }
            if reset || alpha != (colour >> 24) as u8 {
                colours.fill((colour & 0x00ff_ffff) | u32::from(alpha) << 24);
                changed = true;
            }
        }
        if changed {
            *self.window.pose_mut() = pool.snapshot();
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.window.fold_digest(fold);
        for id in self.content {
            fold(id);
        }
    }
}

pub(super) fn message_alpha(alpha: u8, sync: f32) -> u8 {
    let direction = (128 - i32::from(alpha)).signum();
    // Round each multiplication before truncating to an integer.
    use crate::camera_runtime::r5900::mul;
    let step = mul(mul(9.0, sync.max(0.0)), direction as f32) as i32;
    i32::from(alpha).saturating_add(step).clamp(0, 128) as u8
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_items_parent/tests.rs"]
mod tests;
