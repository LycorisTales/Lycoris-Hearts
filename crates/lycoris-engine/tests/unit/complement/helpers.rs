use super::*;

impl CharacterAnim {
    pub(crate) fn parked_requests(&self) -> [Option<AnimationRequest>; RING_SLOTS] {
        self.ring
    }
}
