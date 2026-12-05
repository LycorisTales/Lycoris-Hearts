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

std::thread_local! {
    /// The Confirm Button setting's Swap and whether the disc confirms with
    /// Circle without it.
    static CONFIRM_LAYOUT: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((false, false)) };
}

/// The confirm layout of windows and menus on this thread: the setting's
/// `swapped`, over a disc that confirms with Circle (`circle_default`) or
/// Cross. The session running here sets it from its world before each Run.
pub fn set_confirm_layout(swapped: bool, circle_default: bool) {
    CONFIRM_LAYOUT.with(|cell| cell.set((swapped, circle_default)));
}

/// The setting's Swap alone.
#[must_use]
pub fn confirm_swapped() -> bool {
    CONFIRM_LAYOUT.with(std::cell::Cell::get).0
}

/// The disc confirms with Circle without the setting's Swap.
#[must_use]
pub fn circle_default() -> bool {
    CONFIRM_LAYOUT.with(std::cell::Cell::get).1
}

/// Circle confirms and Cross cancels in windows and menus.
#[must_use]
pub fn circle_confirms() -> bool {
    let (swapped, circle_default) = CONFIRM_LAYOUT.with(std::cell::Cell::get);
    swapped != circle_default
}

/// The button that confirms in windows and menus: Cross, or Circle
/// ([`circle_confirms`]). Field and battle controls keep their own buttons.
#[must_use]
pub fn confirm_button() -> u16 {
    if circle_confirms() { CIRCLE } else { CROSS }
}

/// The button that cancels in windows and menus: Circle, or Cross when
/// Circle confirms.
#[must_use]
pub fn cancel_button() -> u16 {
    if circle_confirms() { CROSS } else { CIRCLE }
}

/// The map windows' close and shortcut buttons: Circle or R1 closes and L1
/// jumps, or when Circle confirms Cross closes and L1 or R1 jumps.
#[must_use]
pub fn map_buttons() -> (u16, u16) {
    if circle_confirms() {
        (CROSS, L1 | R1)
    } else {
        (CIRCLE | R1, L1)
    }
}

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

    /// The right stick through the same pad-read pair; all four axes share the
    /// analog maximum 90.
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
        // On every read: the integer x*x + y*y through cvt.s.w, rsqrt.s 1/sqrt
        // of it, sqrt.s clamped to 90 (`c.lt.s` else 90), and each cvt.s.w axis
        // mul.s by inverse * root.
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

    /// Before normalizing, an axis whose analog word has the other sign bit
    /// from the nonzero word the previous read stored reads zero for this read.
    /// `previous` is that stored left X/Y, right X/Y.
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

    /// The words a pad read stores (cvt.w.s): left X/Y, right X/Y.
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

    /// The stick directions for one left-stick pair; the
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
/// scripts continue receiving the same game pad bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InputContext {
    Overworld,
    Menus,

    FreeCursor,
    #[default]
    DialogueEvents,
    DebugEntry,
}
