//! USA CCountDownWindow (3019F0, 3F1460..3F1B30).
//!
//! This facade owns an ordinary character model. The finish checker owns the
//! remaining-time word; the facade only seeks its authored motion to that word.

pub const WINDOW: u16 = 0x0f;
pub const CHARACTER: u32 = 0x104e;
pub const MODEL: u8 = 1;
pub const ANIMATION: u16 = 0x1401;
pub const VALUE: usize = 30;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u32)]
pub enum CountdownState {
    #[default]
    Dormant = 0,
    Create = 1,
    Load = 2,
    Run = 3,
    Finish = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CountdownWindow {
    pub(crate) state: CountdownState,
    pub(crate) variant: u32,
    flags: u8,
}

impl Default for CountdownWindow {
    fn default() -> Self {
        Self {
            state: CountdownState::Dormant,
            variant: 0,
            flags: 1,
        }
    }
}

impl CountdownWindow {
    pub fn state(&self) -> CountdownState {
        self.state
    }
    pub fn variant(&self) -> u32 {
        self.variant
    }
    pub fn shown(&self) -> bool {
        self.flags & 1 != 0
    }
    pub fn stopped(&self) -> bool {
        self.flags & 2 != 0
    }
    pub fn framing(&self) -> bool {
        self.flags & 4 != 0
    }
    pub fn status(&self) -> i32 {
        i32::from(self.flags & 3)
    }
    pub(crate) fn show(&mut self, shown: bool) {
        self.flags = (self.flags & !1) | u8::from(shown);
    }
    pub(crate) fn stop(&mut self, stopped: bool) {
        self.flags = (self.flags & !2) | (u8::from(stopped) << 1);
    }
    pub(crate) fn set_parameter(&mut self) {
        // OnSetParameter ignores its pointer, including null.
        self.flags &= !4;
        if self.state == CountdownState::Dormant {
            self.state = CountdownState::Create;
        }
    }
    pub(crate) fn frame_in(&mut self) {
        self.flags |= 4;
        if self.state == CountdownState::Dormant {
            self.state = CountdownState::Create;
        }
    }
    pub(crate) fn deleted(&mut self) {
        self.state = CountdownState::Dormant;
        self.variant = 0;
        self.flags &= !1;
    }
    pub fn frame(remaining: u32) -> f32 {
        // SUBU then CVT.S.W at3F18EC..3F190C uses the EE's RTZ mode.
        // Construct the single-precision significand by discarding low bits,
        // rather than the host integer cast's round-to-nearest conversion.
        let word = 5940u32.wrapping_sub(remaining) as i32;
        let magnitude = word.unsigned_abs();
        if magnitude == 0 {
            return 0.0;
        }
        let exponent = 31 - magnitude.leading_zeros();
        let significand = if exponent <= 23 {
            magnitude << (23 - exponent)
        } else {
            magnitude >> (exponent - 23)
        };
        f32::from_bits(
            (u32::from(word < 0) << 31) | ((exponent + 127) << 23) | (significand & 0x007f_ffff),
        )
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.state as u32);
        fold(self.variant);
        fold(u32::from(self.flags));
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/countdown.rs"]
mod tests;
