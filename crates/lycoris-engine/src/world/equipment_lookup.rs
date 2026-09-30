use super::World;
use crate::{actors::ACTOR_SLOTS, character_lookup::CharacterIdentity};
use std::io;

impl World {
    pub(super) fn equipment_reference(
        &self,
        code: u32,
        defaults: (u16, u16),
    ) -> io::Result<(u16, u16)> {
        // Preserve empty native slots: list indices are actor slot indices,
        // not indices in the compact live-actor iterator.
        let mut identities = [CharacterIdentity::default(); ACTOR_SLOTS];
        for actor in self.actors.iter() {
            identities[usize::from(actor.id.index)] = CharacterIdentity {
                number: actor.number,
                packed: actor.packed,
            };
        }
        let (number, variant) = crate::equipment_display::resolve_equipment_reference(
            code,
            defaults,
            &identities,
            Some(&self.equipment_lists),
            |number| self.resolve_inventory_character(number),
            |id| {
                let actor = self.actors.get(*id).ok_or_else(|| {
                    io::Error::other("equipment reference holds a stale actor generation")
                })?;
                Ok(CharacterIdentity {
                    number: actor.number,
                    packed: actor.packed,
                })
            },
        )?;
        Ok((u16::try_from(number).map_err(io::Error::other)?, variant))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_lookup/tests.rs"]
mod tests;
