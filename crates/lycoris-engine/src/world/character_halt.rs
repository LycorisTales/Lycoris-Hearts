//! CCharacter::SetHaltFlag (USA 28A430): the character's halt byte (+9) and,
//! through its model handler (+58), every particle node
//! (SetNameParticleHalt 3125E0) and connected dynamics manager
//! (SetNameConnectDynamicsHalt 312110) with the same value and mask.
//! CRadiSceneSaveEnv::PushCharacterHalt 2C23F0 and PopCharacterHalt 2C2310
//! reach every character through it, so a pause also stops their effects.
use super::*;

impl World {
    pub(crate) fn set_character_halt(&mut self, id: ActorId, value: u8, mask: u8) {
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        actor.halt_mask = (actor.halt_mask & !mask) | (value & mask);
        if let Some(rig) = actor.dynamics.as_mut() {
            rig.rig.set_native_halt(value, mask);
        }
        if let Some(owner) = self
            .actor_particle_owners
            .iter()
            .find(|owner| owner.actor == id)
        {
            for &emitter in &owner.emitters {
                self.particles.set_particle_halt(emitter, value, mask);
            }
        }
    }

    /// PushCharacterHalt's per-character SetHaltFlag.
    pub(crate) fn set_all_character_halts(&mut self, value: u8, mask: u8) {
        for index in 0..crate::actors::ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index) {
                self.set_character_halt(id, value, mask);
            }
        }
    }

    /// PopCharacterHalt's SetHaltFlag(saved, mask) for each occupied slot.
    pub(crate) fn restore_character_halts(
        &mut self,
        saved: [u8; crate::actors::ACTOR_SLOTS],
        mask: u8,
    ) {
        for (index, halt) in saved.into_iter().enumerate() {
            if let Some(id) = self.actors.id_at_index(index) {
                self.set_character_halt(id, halt, mask);
            }
        }
    }
}
