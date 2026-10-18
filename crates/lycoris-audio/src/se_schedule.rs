//! The engine-tick to sample-position schedule for SE and voice requests.
//!
//! The interpreter emits an `AudioCommand` tagged with the tick that ran it
//! (`lycoris_engine::commands::request::RequestOrigin::tick`). Sound is
//! rendered ahead of the device on a worker, so a request must be placed on the
//! sample timeline before the mixer reaches it. This module owns that placement
//! and, when a request arrives for a tick the mixer has already rendered,
//! reports it as **late** instead of quietly playing it in the wrong place.
//!
//! Three diagnostics stay separate: a late event (this module), starvation
//! silence (the mixer running
//! out of scheduled work) and a device underrun (the transport). None of them
//! is inferred from another.
//!
//! Tick mapping uses [`crate::clock::tick_to_sample`], so it is the same
//! integer rational the rest of the audio crate uses and it never accumulates
//! floating-point drift.
use crate::clock::{ClockError, tick_to_sample};
use crate::sequencer::PlaySe;

pub const ENGINE_TICK_RATE: u32 = 60;

/// What one decoded `AudioCommand` asks for.
///
/// Only the opcodes with a transcribed operand layout carry named fields; the
/// rest travel with their operands so a report can show exactly what was asked
/// and refused. Opcode numbers are `lycoris-engine`'s command table rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRequest {
    PlaySe(PlaySe),
    Spatial(lycoris_engine::world::audio::SpatialVolume),
    Stack {
        pushed: bool,
        fade: u32,
    },

    StopSe {
        key: u32,
        mask: u32,
        fade: u32,
    },
    /// `0x74` `load_sound_file_or_voice`: the command's mode byte selects the
    /// bank slot and the operand names the datacenter alias.
    LoadBank {
        slot: i32,
        alias: u32,
    },
    /// `0x70`-`0x73`: BGM lives on the SAC path, not here.
    Bgm {
        opcode: u8,
        operands: Vec<i64>,
    },
    /// `0x78`/`0x79`/`0x7A`: the listener, field and stack commands D005 leaves
    /// open. Carried, never guessed at.
    Positional {
        opcode: u8,
        operands: Vec<i64>,
    },
    /// Any other audio-family opcode.
    Other {
        opcode: u8,
        operands: Vec<i64>,
    },
}

impl AudioRequest {
    /// True when this port renders the request rather than only reporting it.
    pub fn rendered_here(&self) -> bool {
        matches!(
            self,
            Self::PlaySe(_) | Self::Spatial(_) | Self::StopSe { .. } | Self::Stack { .. }
        )
    }
    pub fn opcode(&self) -> u8 {
        match self {
            Self::PlaySe(_) => 0x75,
            Self::Spatial(_) => 0x79,
            Self::Stack { .. } => 0x7a,
            Self::StopSe { .. } => 0x76,
            Self::LoadBank { .. } => 0x74,
            Self::Bgm { opcode, .. }
            | Self::Positional { opcode, .. }
            | Self::Other { opcode, .. } => *opcode,
        }
    }
}

/// One request placed on the tick timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledRequest {
    pub tick: u64,
    /// Submission order inside a tick, which is the interpreter's own command
    /// order and must not be reordered by any container.
    pub order: usize,
    pub request: AudioRequest,
}

/// A request that arrived for a tick the schedule had already passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateRequest {
    pub request: ScheduledRequest,
    /// The tick the schedule had already reached.
    pub reached: u64,
    /// How far behind, in ticks.
    pub behind: u64,
}

/// Late reports [`SeSchedule::late`] keeps for inspection. Every late report is
/// also returned by [`SeSchedule::submit`], which is what the timeline counts,
/// so older ones are released once twice this many are held.
pub const LATE_REPORTS_KEPT: usize = 256;

/// Requests ordered by tick, drained as the mixer walks the timeline.
///
/// Requests [`Self::due`] has already handed out are released on the next
/// [`Self::submit`], as [`crate::voice_schedule::VoiceSchedule`] does: nothing
/// reads them again, and the timeline clones this schedule into every audio
/// checkpoint, so keeping them made each checkpoint carry every SE request of
/// the session.
#[derive(Debug, Clone)]
pub struct SeSchedule {
    sample_rate: u32,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
    queue: Vec<ScheduledRequest>,
    cursor: usize,
    reached: u64,
    started: bool,
    late: Vec<LateRequest>,
}

impl SeSchedule {
    /// `tick_rate_numerator / tick_rate_denominator` is ticks per second: 60/1
    /// for the engine's own rate, 60000/1001 for exact NTSC field timing.
    pub fn try_new(
        sample_rate: u32,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Result<Self, ClockError> {
        // Validate the rational once, so every later mapping is total.
        tick_to_sample(1, sample_rate, tick_rate_numerator, tick_rate_denominator)?;
        Ok(Self {
            sample_rate,
            tick_rate_numerator,
            tick_rate_denominator,
            queue: Vec::new(),
            cursor: 0,
            reached: 0,
            started: false,
            late: Vec::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    /// The first sample of a tick.
    pub fn sample_of_tick(&self, tick: u64) -> Result<u64, ClockError> {
        tick_to_sample(
            tick,
            self.sample_rate,
            self.tick_rate_numerator,
            self.tick_rate_denominator,
        )
    }
    /// Frames one tick occupies, which is what a renderer advances per tick.
    pub fn frames_in_tick(&self, tick: u64) -> Result<u64, ClockError> {
        Ok(self.sample_of_tick(tick + 1)? - self.sample_of_tick(tick)?)
    }
    pub fn pending(&self) -> &[ScheduledRequest] {
        self.queue.get(self.cursor..).unwrap_or_default()
    }
    /// The newest late reports, oldest first: at least the last
    /// [`LATE_REPORTS_KEPT`] (all of them while fewer were made).
    pub fn late(&self) -> &[LateRequest] {
        &self.late
    }
    pub fn reached(&self) -> u64 {
        self.reached
    }

    /// Place a request. A tick the schedule has already rendered is recorded as
    /// late **and still queued at the current tick**, because dropping it would
    /// lose a stop the script relied on; the caller decides what to do with the
    /// report.
    pub fn submit(&mut self, mut request: ScheduledRequest) -> Option<LateRequest> {
        if self.cursor != 0 {
            self.queue.drain(..self.cursor);
            self.cursor = 0;
        }
        let mut late = None;
        if self.started && request.tick < self.reached {
            let behind = self.reached - request.tick;
            let record = LateRequest {
                request: request.clone(),
                reached: self.reached,
                behind,
            };
            if self.late.len() >= 2 * LATE_REPORTS_KEPT {
                self.late.drain(..LATE_REPORTS_KEPT);
            }
            self.late.push(record.clone());
            late = Some(record);
            request.tick = self.reached;
        }
        // Stable insert: equal ticks keep submission order.
        let position = self.queue[self.cursor..]
            .iter()
            .position(|held| held.tick > request.tick)
            .map_or(self.queue.len(), |offset| self.cursor + offset);
        self.queue.insert(position, request);
        None.or(late)
    }

    /// Every request due at exactly `tick`, in submission order. Ticks must be
    /// visited in increasing order; the schedule records the highest it reached
    /// so a later submission can be judged.
    pub fn due(&mut self, tick: u64) -> &[ScheduledRequest] {
        self.reached = if self.started {
            self.reached.max(tick)
        } else {
            tick
        };
        self.started = true;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|request| request.tick < tick)
        {
            self.cursor += 1;
        }
        let start = self.cursor;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|request| request.tick == tick)
        {
            self.cursor += 1;
        }
        self.queue.get(start..self.cursor).unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "../tests/unit/se_schedule/tests.rs"]
mod tests;
