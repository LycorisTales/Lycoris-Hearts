pub const SLOT_TALK: u8 = 3;

pub const SLOT_WINDOW: u8 = 1;

pub const MEMBER_CURSOR: u16 = 2;

pub const MEMBER_BALLOON_FRAME: u16 = 3;

pub const MEMBER_BALLOON_DECORATION: u16 = 4;

pub const MEMBER_WINDOW_FRAME: u16 = 1;

pub const MEMBER_WINDOW_CURSOR: u16 = 2;

pub const MEMBER_WINDOW_DECISION: u16 = 3;

pub type LoopMode = lycoris_formats::paf::LoopMode;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sequence {
    pub slot: u8,
    /// Its second: the `Kods` member.
    pub member: u16,

    pub clock: f32,

    pub speed: f32,
    /// `+0x13` bits 6-7.
    pub mode: LoopMode,

    pub offset: [i16; 2],

    pub seed: u32,

    pub depth: u32,
    /// The colour the owner forces onto the first four sprites through the
    /// vtable's `+0x1C`, when it does. `None` leaves the frame's own.
    pub colour: Option<u32>,
    /// False while the owner has the sequence stopped.
    pub live: bool,
}

pub const DEFAULT_SPEED: f32 = 1.0;

impl Sequence {
    #[must_use]
    pub const fn new(slot: u8, member: u16, seed: u32, depth: u32) -> Self {
        Self {
            slot,
            member,
            clock: 0.0,
            speed: DEFAULT_SPEED,
            mode: LoopMode::Restart,
            offset: [0, 0],
            seed,
            depth,
            colour: None,
            live: true,
        }
    }

    pub const fn change_frame(&mut self, clock: f32) {
        self.clock = clock;
    }

    pub const fn set_offset(&mut self, offset: [i16; 2]) {
        self.offset = offset;
    }

    pub fn run(&mut self, sync: f32, duration: f32) {
        if !self.live {
            return;
        }
        let next = self.clock + self.speed * sync;
        if duration <= 0.0 {
            self.clock = next;
            return;
        }
        if next < duration && next > 0.0 {
            self.clock = next;
            return;
        }
        self.clock = match self.mode {
            LoopMode::Hold => next,
            LoopMode::Stop => {
                if self.speed < 0.0 {
                    0.0
                } else {
                    duration
                }
            }
            LoopMode::Restart => next.rem_euclid(duration),
            LoopMode::PingPong => {
                self.speed = -self.speed;
                if next > duration {
                    duration - (next - duration)
                } else {
                    -next
                }
            }
        };
    }

    #[must_use]
    pub fn phase(&self, duration: f32) -> f32 {
        if duration > 0.0 && self.clock.is_finite() {
            self.clock.rem_euclid(duration)
        } else {
            0.0
        }
    }
}

/// A published live sequence: what the picture needs and nothing more.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SequenceSnapshot {
    pub slot: u8,
    pub member: u16,
    pub clock: f32,
    pub offset: [i16; 2],
    pub seed: u32,
    pub depth: u32,
    pub colour: Option<u32>,
}

impl From<&Sequence> for SequenceSnapshot {
    fn from(sequence: &Sequence) -> Self {
        Self {
            slot: sequence.slot,
            member: sequence.member,
            clock: sequence.clock,
            offset: sequence.offset,
            seed: sequence.seed,
            depth: sequence.depth,
            colour: sequence.colour,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/paf/tests.rs"]
mod tests;
