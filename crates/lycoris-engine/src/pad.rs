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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        if !self.connected {
            return [0.; 2];
        }
        let axis = |raw: u8| {
            let value = i16::from(raw) - 128;
            f32::from((value.abs() - 32).clamp(0, 90) * value.signum())
        };
        let mut position = [axis(self.sticks[0]), axis(self.sticks[1])];
        let radius = position[0].hypot(position[1]);
        if radius > 90. {
            for component in &mut position {
                *component *= 90. / radius;
            }
        }
        position
    }

    #[must_use]
    pub fn native_direction_bits(self) -> u16 {
        let [x, y] = self.native_stick_position();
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputContext {
    Overworld,
    Menus,

    FreeCursor,
    #[default]
    DialogueEvents,
    DebugEntry,
}
