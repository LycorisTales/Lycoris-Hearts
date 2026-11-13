use std::fmt;

pub const OBI_WINDOW: u32 = 0x19;

pub const OBI_ENTITY: u32 = 4014;

pub const OBI_CHARA_ID: u32 = 240;

pub const OBI_RAMP_FULL: f32 = 8.0;

pub const OBI_TRAVEL: f32 = 40.0;

pub const OBI_TOP_NODE: &str = "obi_Top";
/// The lower bar's node name.
pub const OBI_BOTTOM_NODE: &str = "obi_Under";

pub mod message {

    pub const START: i32 = 1;

    pub const STOP: i32 = 2;

    pub const SHOW: i32 = 3;

    pub const HIDE: i32 = 4;

    pub const PUBLISH_RESULT: i32 = 5;

    pub const SUSPEND: i32 = 8;

    pub const RESUME: i32 = 9;

    pub const RAISE: i32 = 0x0B;

    pub const LOWER: i32 = 0x0C;

    pub const WINDOW_STATUS: i32 = 0x0D;

    pub const SET_HEIGHT: i32 = 1004;
}

pub mod state {

    pub const DOWN: u8 = 0;

    pub const UP: u8 = 1;

    pub const LOWERING: u8 = 2;

    pub const RAISING: u8 = 3;
}

pub const WINDOW_RESULT_ABSENT: i32 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ObiWindow {
    pub stage: u32,
    /// Bit 0 visible (show/hide messages), bit 1 suspended (messages 8/9).
    pub flags: u8,
    /// See [`state`].
    pub state: u8,
    /// The open ramp, as bits.
    ramp_bits: u32,

    pub running: bool,
}

impl Default for ObiWindow {
    fn default() -> Self {
        Self {
            stage: 0,
            flags: 0,
            state: state::DOWN,
            ramp_bits: 0.0f32.to_bits(),
            running: false,
        }
    }
}

impl fmt::Display for ObiWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "obi(window {OBI_WINDOW:#04X}) running {} stage {} state {} ramp {:.3}",
            self.running,
            self.stage,
            self.state,
            self.ramp()
        )
    }
}

impl ObiWindow {
    /// The open ramp, `0.0 ..= 8.0`.
    #[must_use]
    pub fn ramp(&self) -> f32 {
        f32::from_bits(self.ramp_bits)
    }

    fn set_ramp(&mut self, value: f32) {
        self.ramp_bits = value.to_bits();
    }

    /// Flag bit 0 — show set it, hide cleared it.
    #[must_use]
    pub fn visible(&self) -> bool {
        self.flags & 1 != 0
    }

    #[must_use]
    pub fn suspended(&self) -> bool {
        self.flags & 2 != 0
    }

    /// State bit 0: open or opening, the test both `0x0B` and `0x0C` make.
    #[must_use]
    pub fn open(&self) -> bool {
        self.state & 1 != 0
    }

    #[must_use]
    pub fn progress(&self) -> f32 {
        (self.ramp() / OBI_RAMP_FULL).clamp(0.0, 1.0)
    }

    pub fn start(&mut self) {
        if self.running {
            return;
        }
        *self = Self {
            stage: 1,

            flags: 1,
            state: state::DOWN,
            ramp_bits: 0.0f32.to_bits(),
            running: true,
        };
    }

    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn send(&mut self, message: i32) -> bool {
        match message {
            message::SHOW => {
                self.flags = (self.flags & !1) | 1;
                true
            }
            message::HIDE => {
                self.flags &= !1;
                true
            }

            message::PUBLISH_RESULT => true,

            message::SUSPEND => {
                self.flags = (self.flags & !2) | 2;
                true
            }
            message::RESUME => {
                self.flags &= !2;
                true
            }

            message::RAISE => {
                if !self.open() {
                    self.state = state::RAISING;
                    if self.stage == 0 {
                        self.stage = 1;
                    }
                }
                true
            }

            message::LOWER => {
                if self.open() {
                    self.state = state::LOWERING;
                }
                true
            }

            message::WINDOW_STATUS => true,

            message::SET_HEIGHT => {
                if self.state == state::LOWERING {
                    self.set_ramp(0.0);
                } else if self.state == state::RAISING {
                    self.set_ramp(OBI_RAMP_FULL);
                }
                true
            }
            _ => false,
        }
    }

    #[must_use]
    pub fn window_status(&self) -> i32 {
        let low = i32::from(self.flags & 3);

        low | (i32::from(self.stage < 2) << 2)
    }

    pub fn run(&mut self, sync: f32) -> bool {
        if !self.running {
            return false;
        }

        if self.suspended() {
            return false;
        }
        if self.stage < 3 {
            self.stage = 3;
        }
        let before = *self;
        match self.state {
            state::LOWERING => {
                let next = self.ramp() - sync;
                if next < 0.0 {
                    self.set_ramp(0.0);
                    self.state = state::DOWN;
                } else {
                    self.set_ramp(next);
                }
            }

            state::RAISING => {
                let next = self.ramp() + sync;
                if next < OBI_RAMP_FULL {
                    self.set_ramp(next);
                } else {
                    self.set_ramp(OBI_RAMP_FULL);
                    self.state = state::UP;
                }
            }
            _ => {}
        }
        *self != before
    }

    #[must_use]
    pub fn node_offsets(&self) -> (f32, f32) {
        let travel = OBI_TRAVEL * self.progress();
        (travel - OBI_TRAVEL, OBI_TRAVEL - travel)
    }

    /// The published form.
    #[must_use]
    pub fn publish(&self) -> ObiState {
        ObiState {
            running: self.running,
            stage: self.stage,
            state: self.state,
            ramp: self.ramp(),
            visible: self.visible(),
            suspended: self.suspended(),
            package_load_owned: false,
        }
    }
}

/// The obi's tick publication, carried on
/// [`crate::message::MessageSnapshot::obi`].
///
/// Everything a presentation needs to place the two bars: the state byte the
/// script polls, the ramp `Run` advances, and the two flag bits.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObiState {
    pub running: bool,
    /// The window's stage.
    pub stage: u32,
    /// See [`state`].
    pub state: u8,
    /// The open ramp, `0.0 ..= 8.0`.
    pub ramp: f32,
    /// Flag bit 0.
    pub visible: bool,
    /// Flag bit 1.
    pub suspended: bool,

    pub package_load_owned: bool,
}

impl Default for ObiState {
    fn default() -> Self {
        ObiWindow::default().publish()
    }
}

impl ObiState {
    /// The ramp over 8.0.
    #[must_use]
    pub fn progress(&self) -> f32 {
        (self.ramp / OBI_RAMP_FULL).clamp(0.0, 1.0)
    }

    /// True while the band is on screen at all — the window is running, is not
    /// hidden by a hide message and has ramp above the value at which the bars are
    /// still entirely outside the camera's window.
    ///
    /// The threshold itself is geometry and lives with the geometry
    /// (`lycoris_render::overlay::obi_band_rows`); this only answers the state
    /// half.
    #[must_use]
    pub fn drawable(&self) -> bool {
        self.running && self.visible && !self.suspended && self.ramp > 0.0
    }
}
