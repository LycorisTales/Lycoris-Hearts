use crate::{commands::actor_semantics::AnimDatCopies, interpreter::ScriptSlot};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimDatContext {
    pub event_words: [u32; 10],

    pub object_name: [u8; 16],

    pub float_slot: [u32; 4],

    pub angle_slot: [u32; 4],
}

impl AnimDatContext {
    pub fn from_slot(slot: &ScriptSlot, copies: AnimDatCopies) -> Self {
        Self {
            event_words: if copies.event_floats {
                slot.values.local
            } else {
                [0; 10]
            },
            object_name: if copies.object_name && slot.defaults.status & 0x80 != 0 {
                // Command23 calls strncpy(dst, src, 16), which pads after
                // the first NUL even if the script data retained later raw bytes.
                let mut name = slot.defaults.object_name;
                if let Some(end) = name.iter().position(|byte| *byte == 0) {
                    name[end..].fill(0);
                }
                name
            } else {
                [0; 16]
            },
            float_slot: if copies.slot_quads {
                slot.float_slot
            } else {
                [0; 4]
            },
            angle_slot: if copies.slot_quads {
                slot.angle_slot
            } else {
                [0; 4]
            },
        }
    }

    /// Feed a stable raw-word representation to the world digest.
    pub fn fold_words(self, mut emit: impl FnMut(u32)) {
        for word in self.event_words {
            emit(word);
        }
        for bytes in self.object_name.chunks_exact(4) {
            emit(u32::from_le_bytes(bytes.try_into().unwrap()));
        }
        for word in self.float_slot {
            emit(word);
        }
        for word in self.angle_slot {
            emit(word);
        }
    }

    pub fn apply_to_private_slot(self, slot: &mut ScriptSlot) {
        slot.values.local = self.event_words;
        slot.defaults.object_name = self.object_name;
        slot.float_slot = self.float_slot;
        slot.angle_slot = self.angle_slot;
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_context/tests.rs"]
mod tests;
