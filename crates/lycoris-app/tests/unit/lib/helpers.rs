impl AudioPresentPacer {
    fn is_armed(&self) -> bool {
        self.enabled && self.last_picture.is_some()
    }
}

impl AudioPresentPacer {
    fn permits(&self, ready: Option<(u64, lycoris_core::Tick)>) -> bool {
        if !self.is_armed() {
            return true;
        }
        let Some((epoch, tick)) = ready else {
            return false;
        };
        if self
            .last_picture
            .is_some_and(|(last_epoch, last_tick)| epoch == last_epoch && tick.0 <= last_tick)
        {
            return false;
        }
        true
    }
}
