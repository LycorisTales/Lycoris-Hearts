//! The handler's no-render and visibility writes reach an emitter's engine (a
//! together emitter's through its partner): a hidden character's emitters
//! stop and its engines leave culling and the picture.
use super::{EventAssets, World};

impl World {
    /// Each character effect tree's engines take bit 0x01 from the
    /// character's no-render flag and bit 0x40 from the engine's own
    /// visibility; a bit that cannot be read is clear.
    pub(super) fn sync_character_engine_flags(&mut self, assets: &mut dyn EventAssets) {
        for index in 0..self.actor_particle_owners.len() {
            let Some(owner) = self.actor_particle_owners.get(index) else {
                continue;
            };
            let Some(pack) = owner.pack.clone() else {
                continue;
            };
            let actor = owner.actor;
            let no_render = self
                .actors
                .get(actor)
                .is_some_and(|entry| entry.data_attached && entry.render.no_render);
            for (slot, entry) in pack.tree.iter().enumerate() {
                if entry.parameters.together {
                    continue;
                }
                let hidden = self
                    .actor_engine_hidden_40(assets, actor, &pack, slot)
                    .unwrap_or(false);
                let flags = u16::from(no_render) | if hidden { 0x40 } else { 0 };
                if let Some(&emitter) = self.actor_particle_owners[index].emitters.get(slot) {
                    self.particles.set_engine_visibility(emitter, flags);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/character_engine_flags_tests.rs"]
mod tests;
