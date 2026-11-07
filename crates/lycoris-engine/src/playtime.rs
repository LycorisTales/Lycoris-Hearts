#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlayTime {
    seconds: u32,
    subsecond: u8,
}
impl PlayTime {
    pub const MAX_SECONDS: u32 = 0x36ee7f;
    /// The native setter preserves its input and clears the VSync remainder.
    pub const fn new(seconds: u32) -> Self {
        Self {
            seconds,
            subsecond: 0,
        }
    }
    pub const fn seconds(self) -> u32 {
        self.seconds
    }
    pub const fn subsecond(self) -> u8 {
        self.subsecond
    }
    pub fn advance(&mut self) {
        self.subsecond += 1;
        if self.subsecond == 60 {
            self.subsecond = 0;
            if self.seconds < Self::MAX_SECONDS {
                self.seconds += 1;
            }
        }
    }
    pub fn fold_digest(self, mut word: impl FnMut(u32)) {
        word(self.seconds);
        word(u32::from(self.subsecond));
    }
}
#[cfg(test)]
#[path = "../tests/unit/playtime/tests.rs"]
mod tests;
