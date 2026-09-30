use super::*;

impl EventLeaveManager {
    pub(crate) fn slot_bits(&self, index: usize) -> u8 {
        self.slots[index]
    }
}
