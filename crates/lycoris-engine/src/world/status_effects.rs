//! Field ailment state ownership: dispatch, start, per-frame run and finish.
//! Battle admission is checked at World boundaries.
use super::{
    World,
    special_effects::{CharacterEffects, SpecialEffectCollection, SpecialEffectElement},
};
use crate::game_state::PersistentGameState;
use std::io;

pub(super) fn is_status(id: u32) -> bool {
    (1..=9).contains(&(id & 0xfff)) && matches!(id >> 12, 0 | 9 | 11 | 14)
}
fn add_penalty(person: &mut crate::personal::PersonalData, amount: i16) {
    for offset in [0x1e, 0x22] {
        let old = i16::from_le_bytes(person.prefix()[offset..offset + 2].try_into().unwrap());
        person.prefix_mut()[offset..offset + 2]
            .copy_from_slice(&old.wrapping_add(amount).to_le_bytes());
    }
}
pub(super) fn finish_status(
    effect: &SpecialEffectElement,
    state: &mut PersistentGameState,
    character: u32,
) {
    if let Some(person) = state.people.get_mut(character) {
        person.prefix_mut()[0x54] = 0;
        if effect.runtime[0] == 1 {
            add_penalty(person, 9990);
        }
    }
}
impl SpecialEffectCollection {
    pub(super) fn execute_status(
        &mut self,
        state: &mut PersistentGameState,
        target: (u32, u32),
        id: u32,
        value: u32,
    ) -> io::Result<()> {
        // The category table sends categories 0 and 0xB through battle admission.
        if matches!(id >> 12, 0 | 11) {
            return Err(io::Error::other(
                "P24 status category requires native battle admission",
            ));
        }
        let (character, variant) = target;
        let low = id & 0xfff;
        // The current ailment reads 0 for a number >= 305 (no record).
        let current = state.people.get(character).map_or(0, |p| p.prefix()[0x54]);
        // The same status and the protected 5 and 10 are not replaced.
        if u32::from(current) == low || matches!(current, 5 | 10) {
            return Ok(());
        }
        if current != 0 {
            for category in [0, 0x9000, 0xb000, 0xe000] {
                self.abort_field_owner_id(state, target, category | u32::from(current))?;
            }
        }
        // Common install tail has a different category list than replacement.
        self.replace_owner_categories(state, target, id)?;
        let mut effect = SpecialEffectElement {
            id,
            value,
            runtime: [0; 2],
        };
        if let Some(person) = state.people.get_mut(character) {
            person.prefix_mut()[0x54] = low as u8;
            if low == 8 {
                add_penalty(person, -9990);
                effect.runtime[0] = 1;
            }
        }
        // runtime[0] is the applied flag; runtime[1] is the active flag.
        // Field-created records are inactive, so their run returns 0 without
        // field expiry. Only a field record writes the ailment byte and the
        // penalty at start.
        let index = self
            .owners
            .iter()
            .position(|o| o.character == character && (character < 305 || o.variant == variant))
            .unwrap_or_else(|| {
                self.owners.push(CharacterEffects {
                    character,
                    variant,
                    elements: Vec::new(),
                });
                self.owners.len() - 1
            });
        self.owners[index].elements.push(effect);
        Ok(())
    }
}
impl World {
    pub(super) fn require_field_effect_context(&self) -> io::Result<()> {
        if self.application.task_readiness(4) == 4
            || self
                .session_seed
                .as_ref()
                .is_some_and(|s| s.state.flags.get(220))
        {
            return Err(io::Error::other(
                "P24 effect mutation requires field context; battle task/owner is unowned; inventory unchanged",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/status_effects/tests.rs"]
mod tests;
