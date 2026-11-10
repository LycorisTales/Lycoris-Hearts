//! Device-independent, active-high PS2 button and analog state.
pub const SELECT: u16 = 0x0001;
pub const L3: u16 = 0x0002;
pub const R3: u16 = 0x0004;
pub const START: u16 = 0x0008;
pub const UP: u16 = 0x0010;
pub const RIGHT: u16 = 0x0020;
pub const DOWN: u16 = 0x0040;
pub const LEFT: u16 = 0x0080;
pub const L2: u16 = 0x0100;
pub const R2: u16 = 0x0200;
pub const L1: u16 = 0x0400;
pub const R1: u16 = 0x0800;
pub const TRIANGLE: u16 = 0x1000;
pub const CIRCLE: u16 = 0x2000;
pub const CROSS: u16 = 0x4000;
pub const SQUARE: u16 = 0x8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ps2PadState {
    pub connected: bool,
    pub held: u16,
    pub pressed: u16,
    pub released: u16,
    /// Raw unsigned PS2 axes, centered at 128: left X/Y, right X/Y.
    pub sticks: [u8; 4],
    /// Right, left, up, down, triangle, circle, cross, square, L1, R1, L2, R2.
    pub pressure: [u8; 12],
}
impl Default for Ps2PadState {
    fn default() -> Self {
        Self {
            connected: false,
            held: 0,
            pressed: 0,
            released: 0,
            sticks: [128; 4],
            pressure: [0; 12],
        }
    }
}
impl Ps2PadState {
    #[must_use]
    pub fn native_stick_position(self) -> [f32; 2] {
        self.native_stick_pair(0)
    }

    /// The right stick through the same CRadiPad::ReadPad pair (USA
    /// 2BDFD8..2BDFF8, words +0xC/+0x10): ResetParameter 2B4A20 gives all
    /// four axes SetAnalogMax 90.
    #[must_use]
    pub fn native_right_stick_position(self) -> [f32; 2] {
        self.native_stick_pair(2)
    }

    fn native_stick_pair(self, first: usize) -> [f32; 2] {
        if !self.connected {
            return [0.; 2];
        }
        use crate::fall_control::ee;
        let axis = |raw: u8| {
            let value = i16::from(raw) - 128;
            i32::from((value.abs() - 32).clamp(0, 90) * value.signum())
        };
        let [x, y] = [axis(self.sticks[first]), axis(self.sticks[first + 1])];
        // CRadiPad::ReadPad 2BDF24..2BE000, on every read: the integer
        // x*x + y*y through cvt.s.w, rsqrt.s 1/sqrt of it, sqrt.s clamped to
        // 90 (`c.lt.s` else 90), and each cvt.s.w axis mul.s by inverse * root.
        let squared = ee::cvt_s_w(x * x + y * y);
        let inverse = ee::rsqrt(1.0, squared);
        let root = ee::sqrt(squared);
        let root = if ee::lt(root, 90.0) { root } else { 90.0 };
        let scale = ee::mul(inverse, root);
        [
            ee::mul(ee::cvt_s_w(x), scale),
            ee::mul(ee::cvt_s_w(y), scale),
        ]
    }

    /// CRadiPad::ReadPad USA2BDEE0..2BDF20, before it normalizes: an axis whose
    /// GetAnalogPosition word has the other sign bit from the nonzero word the
    /// previous ReadPad stored (+0x14..+0x20, copied from +4..+10 at
    /// 2BDE60..2BDE7C) reads zero for this ReadPad. `previous` is that stored
    /// left X/Y, right X/Y (pad 0: Radi+0x52C..+0x538).
    pub fn zero_sign_flips(&mut self, previous: [i32; 4]) {
        if !self.connected {
            return;
        }
        for (index, previous) in previous.into_iter().enumerate() {
            let value = i16::from(self.sticks[index]) - 128;
            let word = i32::from((value.abs() - 32).clamp(0, 90) * value.signum());
            if previous != 0 && (previous < 0) != (word < 0) {
                self.sticks[index] = 128;
            }
        }
    }

    /// The words ReadPad stores at 2BE1F0..2BE220 (cvt.w.s): left X/Y, right X/Y.
    #[must_use]
    pub fn native_analog_words(self) -> [i32; 4] {
        let [lx, ly] = self.native_stick_position();
        let [rx, ry] = self.native_right_stick_position();
        [lx as i32, ly as i32, rx as i32, ry as i32]
    }

    #[must_use]
    pub fn native_direction_bits(self) -> u16 {
        Self::direction_bits_of(self.native_stick_position())
    }

    /// ReadPad 2BE0F8..2BE188's stick directions for one left-stick pair; the
    /// stored truncated words give the same bits as the floats.
    #[must_use]
    pub fn direction_bits_of([x, y]: [f32; 2]) -> u16 {
        let mut bits = 0;
        if x <= -60.0 {
            bits |= LEFT;
        }
        if x >= 60.0 {
            bits |= RIGHT;
        }
        if y <= -60.0 {
            bits |= UP;
        }
        if y >= 60.0 {
            bits |= DOWN;
        }
        bits
    }
    /// Merge host polls that arrive before one simulation Run consumes them.
    pub fn accumulate_sample(&mut self, mut latest: Self) {
        if latest.connected {
            latest.pressed |= self.pressed;
            latest.released |= self.released;
        } else {
            // A disconnect/focus flush must discard queued presses.
            latest.pressed = 0;
        }
        *self = latest;
    }
    /// Publish exactly once per simulation tick, including disconnect ticks.
    pub fn sample(&mut self, connected: bool, held: u16, sticks: [u8; 4], pressure: [u8; 12]) {
        let next = if connected { held } else { 0 };
        self.pressed = next & !self.held;
        self.released = self.held & !next;
        self.held = next;
        self.connected = connected;
        self.sticks = if connected { sticks } else { [128; 4] };
        self.pressure = if connected { pressure } else { [0; 12] };
    }
}

#[cfg(test)]
#[path = "../tests/unit/pad/tests.rs"]
mod tests;

/// The simulation's current modal input owner. Device bindings live in the app;
/// scripts continue receiving the same native pad bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InputContext {
    Overworld,
    Menus,

    FreeCursor,
    #[default]
    DialogueEvents,
    DebugEntry,
}
