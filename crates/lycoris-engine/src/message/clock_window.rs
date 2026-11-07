use std::f32::consts::{PI, TAU};

pub const CLOCK_WINDOW_ID: u32 = 26;

pub const CLOCK_PAD_BIT: u16 = 0x0400;

pub const DAY_TICKS: u32 = 0x004F_1A00;

pub const DAY_START_TICK: u32 = 0x0013_C681;

pub const NIGHT_START_TICK: u32 = 0x003B_5381;

/// PAF archive 6's clock-card records, loaded in primitive-animation slot 1.
pub const SETUP_PAF: u16 = 10;
pub const ENTRY_PAF: u16 = 12;
pub const EXIT_PAF: u16 = 14;
pub const TO_DAY_PAF: u16 = 16;
pub const TO_NIGHT_PAF: u16 = 18;

/// Durations decoded from the retail PAF records.
pub const ENTRY_FRAMES: f32 = 9.0;
pub const EXIT_FRAMES: f32 = 9.0;
pub const FACE_TRANSITION_FRAMES: f32 = 17.0;

/// Object ids within the clock card's setup, not PAF archive members.
pub const HAND_OBJECT: u16 = 4;
pub const DAY_FACE_OBJECT: u16 = 5;
pub const NIGHT_FACE_OBJECT: u16 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClockFace {
    Day,
    Night,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClockTransitionKind {
    ToDay,
    ToNight,
}

impl ClockTransitionKind {
    #[must_use]
    pub const fn paf(self) -> u16 {
        match self {
            Self::ToDay => TO_DAY_PAF,
            Self::ToNight => TO_NIGHT_PAF,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClockTransitionState {
    pub kind: ClockTransitionKind,
    pub elapsed_frames: f32,
}

// Every clock in this module is finite and clamped before publication; exact
// equality is the same snapshot convention used by the other window clocks.
impl Eq for ClockTransitionState {}

/// Renderer-facing state. Entry and exit remain explicit because the native
/// nine-frame translations are visible even though the clock accepts no input.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClockWindowSnapshot {
    pub visible: bool,
    pub face: ClockFace,
    pub hand_radians: f32,
    /// Clamped to [`ENTRY_FRAMES`] after the entry has settled.
    pub entry_elapsed_frames: f32,
    /// Present while PAF 14 is still carrying the retired card off screen.
    pub exit_elapsed_frames: Option<f32>,
    /// Present while PAF 16 or 18 is crossfading the day/night objects.
    pub transition: Option<ClockTransitionState>,
}

impl Eq for ClockWindowSnapshot {}

/// The native card and its base-window presentation state.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClockWindow {
    shown: bool,
    suspended: bool,
    result: i32,
    framed_in: bool,
    face: ClockFace,
    hand_radians: f32,
    entry_elapsed_frames: f32,
    exit_elapsed_frames: Option<f32>,
    transition: Option<ClockTransitionState>,
    pending_move_sounds: u32,
}

impl Eq for ClockWindow {}

impl Default for ClockWindow {
    fn default() -> Self {
        Self {
            shown: true,
            suspended: false,

            result: -1,
            framed_in: false,
            face: ClockFace::Night,
            hand_radians: 0.0,
            entry_elapsed_frames: ENTRY_FRAMES,
            exit_elapsed_frames: None,
            transition: None,
            pending_move_sounds: 0,
        }
    }
}

impl ClockWindow {
    pub fn send(&mut self, message: i32, world_ticks: i32, can_frame_in: bool) -> bool {
        match message {
            3 => self.shown = true,
            4 => self.shown = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 => self.frame_in(world_ticks, can_frame_in),
            12 => self.frame_out(),
            // The shared base accepts its other lifecycle/query messages.
            1 | 2 | 5 | 6 | 7 | 10 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }

    pub fn run(&mut self, sync: f32, world_ticks: i32, invalidated: bool) {
        if self.suspended {
            return;
        }
        if self.framed_in && invalidated {
            self.frame_out();
        }

        if self.framed_in {
            self.hand_radians = hand_radians(world_ticks);
            let face = face_at(world_ticks);
            if face != self.face {
                self.face = face;
                self.transition = Some(ClockTransitionState {
                    kind: match face {
                        ClockFace::Day => ClockTransitionKind::ToDay,
                        ClockFace::Night => ClockTransitionKind::ToNight,
                    },
                    elapsed_frames: 0.0,
                });
            }
            self.entry_elapsed_frames =
                (self.entry_elapsed_frames + sync.max(0.0)).min(ENTRY_FRAMES);
            if let Some(transition) = &mut self.transition {
                // The final PAF colour is persistent object state. Keep the
                // completed direction, clamped at its last frame, until the
                // opposite boundary animation replaces it.
                transition.elapsed_frames =
                    (transition.elapsed_frames + sync.max(0.0)).min(FACE_TRANSITION_FRAMES);
            }
        }

        if let Some(elapsed) = &mut self.exit_elapsed_frames {
            *elapsed += sync.max(0.0);
            if *elapsed >= EXIT_FRAMES {
                self.exit_elapsed_frames = None;
            }
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> ClockWindowSnapshot {
        ClockWindowSnapshot {
            visible: self.shown && (self.framed_in || self.exit_elapsed_frames.is_some()),
            face: self.face,
            hand_radians: self.hand_radians,
            entry_elapsed_frames: self.entry_elapsed_frames,
            exit_elapsed_frames: self.exit_elapsed_frames,
            transition: self.transition,
        }
    }

    #[must_use]
    pub const fn framed_in(&self) -> bool {
        self.framed_in
    }

    pub fn take_move_sounds(&mut self) -> u32 {
        std::mem::take(&mut self.pending_move_sounds)
    }

    #[must_use]
    pub const fn result(&self) -> i32 {
        self.result
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        self.shown as i32 | ((self.suspended as i32) << 1)
    }

    fn frame_in(&mut self, world_ticks: i32, can_frame_in: bool) {
        if self.framed_in || !can_frame_in {
            return;
        }
        if self.result == -1 {
            self.result = 0;
        }
        self.framed_in = true;
        self.pending_move_sounds = self.pending_move_sounds.saturating_add(1);
        self.face = face_at(world_ticks);
        self.hand_radians = hand_radians(world_ticks);
        self.entry_elapsed_frames = 0.0;
        self.exit_elapsed_frames = None;
        self.transition = None;
    }

    fn frame_out(&mut self) {
        if !self.framed_in {
            return;
        }
        self.framed_in = false;
        self.pending_move_sounds = self.pending_move_sounds.saturating_add(1);

        self.exit_elapsed_frames = Some(0.0);
        // PAF 14 translates the card that already owns the current face
        // colours. Preserve a completed or in-flight boundary state while it
        // leaves the screen; a later frame-in allocates a fresh card.
    }
}

/// The retail face test uses an unsigned day remainder and deliberately keeps
/// exactly 06:00:00 and 18:00:00 on the previous face; the +1 thresholds are
/// visible in both `Init` and `Run`.
#[must_use]
pub const fn face_at(world_ticks: i32) -> ClockFace {
    let tick = (world_ticks as u32) % DAY_TICKS;
    if tick >= DAY_START_TICK && tick < NIGHT_START_TICK {
        ClockFace::Day
    } else {
        ClockFace::Night
    }
}

/// Clockwise half-degree-per-minute angle written to object 4.
#[must_use]
pub fn hand_radians(world_ticks: i32) -> f32 {
    let tick = (world_ticks as u32) % DAY_TICKS;
    let minute_in_half_day = (tick / 3_600) % 720;
    (TAU - (minute_in_half_day as f32 * (PI / 360.0))).rem_euclid(TAU)
}

#[cfg(test)]
#[path = "../../tests/unit/message/clock_window/tests.rs"]
mod tests;
