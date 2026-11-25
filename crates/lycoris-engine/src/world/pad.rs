use crate::message::window::WindowInput;

pub const HELD_ADDRESS: u32 = 0x003B_2A2C;

pub const EDGE_ADDRESS: u32 = 0x003B_2A52;
/// The address of the logical-button table.
pub const BUTTON_TABLE_ADDRESS: u32 = 0x0037_EA90;

pub const BUTTON_CONFIG_FLAG_A: u32 = 891;

pub const BUTTON_CONFIG_FLAG_B: u32 = 892;

pub const FADE_MASK: u32 = 0xFFFF_0FFF;

pub const DECISION_BUTTONS: u16 = bit::CROSS | bit::CIRCLE;

pub const BUTTON_TABLE: [u16; 16] = [
    0x4000, 0x2000, 0x2000, 0x4000, 0x0001, 0x0000, 0xFFFF, 0xFFFF, 0x0003, 0x0000, 0x0000, 0x0000,
    0x0000, 0x0000, 0xFFFF, 0xFFFF,
];

/// [`BUTTON_TABLE`] with its confirm and cancel entries (0 and 1) on the
/// buttons that confirm and cancel now; entries 2 and 3 name fixed buttons.
#[must_use]
pub fn button_table() -> [u16; 16] {
    let mut table = BUTTON_TABLE;
    table[0] = crate::pad::confirm_button();
    table[1] = crate::pad::cancel_button();
    table
}

/// The pad button bits this session can supply.
pub mod bit {
    pub const SELECT: u16 = 0x0001;
    pub const START: u16 = 0x0008;
    pub const UP: u16 = 0x0010;
    pub const RIGHT: u16 = 0x0020;
    pub const DOWN: u16 = 0x0040;
    pub const LEFT: u16 = 0x0080;
    pub const TRIANGLE: u16 = 0x1000;

    pub const CIRCLE: u16 = 0x2000;
    pub const CROSS: u16 = 0x4000;
    pub const SQUARE: u16 = 0x8000;
}

/// The Run's one semantic window input from the real new-press and repeat
/// words. When any button in mask 0xFF0F is newly pressed, both words lose
/// their directions for that Run, so the button acts and the cursor does not
/// move. `shoulder` is the L1/R1 input, when a window reads one.
#[must_use]
pub fn window_input_from_words(
    pressed: u16,
    repeat: u16,
    shoulder: Option<WindowInput>,
) -> Option<WindowInput> {
    let directions = if pressed & 0xff0f != 0 { 0 } else { repeat };
    if directions & bit::UP != 0 {
        return Some(WindowInput::Up);
    }
    if directions & bit::DOWN != 0 {
        return Some(WindowInput::Down);
    }
    shoulder.or(if pressed & crate::pad::confirm_button() != 0 {
        Some(WindowInput::Confirm)
    } else if pressed & crate::pad::cancel_button() != 0 {
        Some(WindowInput::Cancel)
    } else {
        None
    })
}

/// One Run's pad, and how it was supplied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadState {
    /// Down presses [`crate::world::PlaybackPolicy::debug_pad_row`] has
    /// already made.
    pub policy_rows_walked: u32,
    /// Whether the policy has already committed with circle.
    pub policy_committed: bool,

    pub held: u16,

    pub edge: u16,
    /// Session inputs consumed.
    pub inputs: u64,
    /// Presses the headless policy supplied.
    pub policy_presses: u64,

    pub answered: u64,
    /// Consecutive Runs a base-`0x03` test has been asked with no input, which
    /// is what the headless policy counts.
    pub idle_runs: u32,
    /// The decision buttons the base-`0x03` tests of the Run in progress named,
    /// accumulated by [`Self::observe`].
    pub decisions: u16,
    /// The same, from the Run that has just finished — the poll a session input
    /// arriving now is answering. See [`Self::decide_bits`].
    pub last_decisions: u16,

    pub window_repeat_held: u16,
    /// Initial repeat delay. It starts at 12 and fires on the following held
    /// sample, thirteen samples after the initial edge.
    pub window_repeat_delay: u8,
    /// Subsequent interval. It starts at 3 after a repeat and fires on the
    /// sample after 3 -> 2 -> 1 -> 0, every four held samples.
    pub window_repeat_interval: u8,
    /// The left-stick directions the last pad read ORed into the held word:
    /// zero while the stick-as-d-pad byte was clear. They are part of the
    /// previous-held word the next new-press test reads.
    pub stick_directions: u16,
}

impl PadState {
    pub fn begin_run(&mut self) {
        self.held = 0;
        self.edge = 0;
        // What the Run that just ended polled for is what a button arriving now
        // is answering, so it is rolled forward one Run rather than cleared.
        self.last_decisions = std::mem::take(&mut self.decisions);
    }

    pub fn window_repeat_edges(&mut self, held: u16, pressed: u16) -> u16 {
        const INITIAL_DELAY: u8 = 12;
        const REPEAT_INTERVAL: u8 = 3;
        if held == 0 || held != self.window_repeat_held {
            self.window_repeat_held = held;
            self.window_repeat_delay = if held == 0 { 0 } else { INITIAL_DELAY };
            // Only the delay resets; the repeat phase survives a release or
            // changed held mask until its next eligible countdown.
            return pressed;
        }
        if self.window_repeat_delay != 0 {
            self.window_repeat_delay -= 1;
            return pressed;
        }
        if self.window_repeat_interval != 0 {
            self.window_repeat_interval -= 1;
            return pressed;
        }
        self.window_repeat_interval = REPEAT_INTERVAL;
        held | pressed
    }

    /// Direction-only consumer of the same pad owner.
    pub fn window_direction_edges(&mut self, held: u16, pressed: u16) -> u16 {
        const DIRECTIONS: u16 = bit::UP | bit::RIGHT | bit::DOWN | bit::LEFT;
        self.window_repeat_edges(held, pressed) & DIRECTIONS
    }

    pub fn reset_window_repeat(&mut self) {
        self.window_repeat_held = 0;
        self.window_repeat_delay = 0;
        self.window_repeat_interval = 0;
    }

    #[must_use]
    pub fn window_repeat_pristine(&self) -> bool {
        self.window_repeat_held == 0
            && self.window_repeat_delay == 0
            && self.window_repeat_interval == 0
    }

    pub fn fold_window_repeat_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.window_repeat_held));
        word(u32::from(self.window_repeat_delay));
        word(u32::from(self.window_repeat_interval));
    }

    pub fn observe(&mut self, test: &PadTest) {
        if !test.edge_word {
            return;
        }
        self.decisions |= (test.right as u16) & DECISION_BUTTONS;
    }

    #[must_use]
    pub fn decide_bits(&self) -> u16 {
        match self.last_decisions & DECISION_BUTTONS {
            bit::CIRCLE => bit::CIRCLE,
            bit::CROSS => bit::CROSS,
            _ => crate::pad::confirm_button(),
        }
    }

    pub fn press(&mut self, bits: u16, from_policy: bool) {
        self.held |= bits;
        self.edge |= bits;
        if from_policy {
            self.policy_presses = self.policy_presses.saturating_add(1);
        } else {
            self.inputs = self.inputs.saturating_add(1);
        }
        self.idle_runs = 0;
    }

    pub fn press_input(&mut self, input: WindowInput, from_policy: bool) {
        let bits = match input {
            WindowInput::Confirm => self.decide_bits(),
            WindowInput::Cancel => self.cancel_bits(),
            other => other.pad_bit(),
        };
        self.press(bits, from_policy);
    }

    #[must_use]
    pub fn cancel_bits(&self) -> u16 {
        if self.decide_bits() == bit::CROSS {
            bit::CIRCLE
        } else {
            bit::CROSS
        }
    }

    /// The headless stand-in, consulted once per Run at the first base-`0x03`
    /// test with an empty pad.
    ///
    /// `after` is [`crate::world::PlaybackPolicy::debug_pad_auto_press`] and
    /// `row` is [`crate::world::PlaybackPolicy::debug_pad_row`]. It walks the
    /// cursor `row` rows with the direction bit the menu's own gate tests and
    /// then commits with circle, once, and never presses again.
    pub fn apply_policy(&mut self, after: Option<u32>, row: u32) {
        let Some(after) = after else { return };
        if self.held != 0 || self.edge != 0 || self.policy_committed {
            return;
        }
        if self.idle_runs < after {
            self.idle_runs = self.idle_runs.saturating_add(1);
            return;
        }
        if self.policy_rows_walked < row {
            self.policy_rows_walked = self.policy_rows_walked.saturating_add(1);
            self.press(bit::DOWN, true);
        } else {
            self.policy_committed = true;
            // The button the script itself is polling, read back from the last
            // Run's tests — not a constant. The previous revision pressed
            // circle unconditionally, which was event 516/1's chooser written
            // into the policy.
            self.press(self.decide_bits(), true);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PadTest {
    /// Byte 2 bit 1: `false` reads the held word, `true` the edge word.
    pub edge_word: bool,
    /// Byte 2 bit 0: `false` is "any of these bits", `true` "all of them".
    pub require_all: bool,
    /// The pad word the base put in `left`.
    pub left: u32,
    /// The button mask the base built in `right`.
    pub right: u32,
    pub result: bool,
}

pub fn evaluate(
    word0: u32,
    word1: u32,
    held: u16,
    edge: u16,
    flag_891: bool,
    flag_892: bool,
    fade_running: bool,
) -> PadTest {
    let mut logical = word1 as u16;
    if flag_891 {
        logical &= 0xfffb;
    }
    if flag_892 {
        logical &= 0xfff7;
    }
    let byte2 = (word0 >> 16) as u8;
    let edge_word = byte2 & 0x02 != 0;
    let require_all = byte2 & 0x01 != 0;
    let mut left = u32::from(if edge_word { edge } else { held });
    if fade_running {
        left &= FADE_MASK;
    }
    let mut right = word0 & 0xffff;
    if logical != 0 {
        for (index, mask) in button_table().iter().enumerate() {
            if logical & (1u16 << index) != 0 {
                right |= u32::from(*mask);
            }
        }
    }
    let result = if require_all {
        right & left == right
    } else {
        left & right != 0
    };
    PadTest {
        edge_word,
        require_all,
        left,
        right,
        result,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/pad/repeat_tests.rs"]
mod repeat_tests;
