//! The combat-used Command31 writes into the selected model's live RCAD block.

use super::World;
use crate::{
    actors::{ActorId, InteractionBounds},
    commands::actor_requests::{AttributeSetup, AttributeValue},
};
use std::io;

impl World {
    pub(super) fn apply_actor_attribute_setup(
        &mut self,
        actor: ActorId,
        request: &AttributeSetup,
    ) -> io::Result<bool> {
        // The USA combat census uses only bit9: seven weapon mode2 scripts.
        // Other decoded arms retain their explicit unowned request boundary.
        if request.flags != 0x200 || request.walk.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Command31 attribute flags have no qualified live consumer",
            ));
        }
        let Some(selected) = self.actors.get(actor) else {
            return Ok(false);
        };
        // USA2D0EA0..2D0EB8 follows CCharacter+50 once, then reads +70.
        // The RCAD is shared with native clones, independently of their own
        // collision or animation controllers.
        let owner = if request.through_clone_when_present {
            selected.clone_of.unwrap_or(actor)
        } else {
            actor
        };
        let source = self.actors.get(owner).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Command31 RCAD owner is absent")
        })?;
        if source.attributes.is_none() {
            // Native NULL RCAD refuses at error line0x693; stale clone facts
            // cannot stand in for the selected source pointer.
            self.note_once_dynamic(
                format!(
                    "session.actor.rcad_missing:{}:{}",
                    actor.index, actor.generation
                ),
                "session.actor.engine_error",
                "opcode0x31 has no selected RCAD at handler step0x693 and returns-1".into(),
                Some(0x31),
            );
            return Ok(false);
        }

        let mut lanes = [0.0; 5];
        if request.writes.len() != lanes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Command31 bit9 does not contain five native halfword writes",
            ));
        }
        for (index, write) in request.writes.iter().enumerate() {
            let expected = 0x92 + index as u16 * 2;
            let AttributeValue::U16(value) = write.value else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Command31 bit9 has a non-halfword write",
                ));
            };
            if write.offset != expected || write.indirect {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Command31 bit9 halfwords are out of native order",
                ));
            }
            // The native handler stores raw u16 (2D1074..2D10A4), while the
            // interaction consumer loads signed halfwords. Every i16 is exact
            // in this already-prepared floating-point view.
            lanes[index] = f32::from(value as i16);
        }
        let bounds = InteractionBounds {
            radius: lanes[0],
            min_y: lanes[1],
            max_y: lanes[2],
            offset_x: lanes[3],
            offset_z: lanes[4],
        };
        for borrower in self.actors.iter_mut() {
            if borrower.id == owner || borrower.clone_of == Some(owner) {
                borrower.interaction_bounds = Some(bounds);
            }
        }
        // The existing model-facts owner carries the write until model
        // replacement invalidates it; ActorStore checkpoints clone this view.
        // Repeated identical native writes still have a qualified consumer.
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/actor_attribute_setup/tests.rs"]
mod tests;
