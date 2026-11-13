//! The field game state the field pad control reads and writes.
//!
//! The field task start zeroes the step, the step-5 state and both lockout
//! timers; `FieldGame::default()` is that state.

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldGame {
    /// The step-5 state while the field game is in step 5: 1 after a Triangle
    /// camp request, 2 after an R1 request; 0 when not in step 5. The port runs
    /// step 2 (`run_field_control`) for every other step, so only this one is
    /// kept.
    pub step5_state: u32,
    /// The kick lockout. Pad control counts it down; the kick start needs it
    /// at 0.
    pub kick_wait: f32,
    /// The talk-search lockout. Pad control counts it down; the look-around
    /// talk check needs it at 0.
    pub talk_wait: f32,
    /// Whether this Run's pad control reached one of its two map changes: the
    /// kick branch or the tail with no talk started. Both also need land atari
    /// byte 2 and collision attribute 0x10, which the exit consumer tests.
    /// Set by `run_field_control`, taken by the exit consumer.
    pub change_map: bool,
}

/// The timers only hold EE values (no NaN), so equality is total.
impl Eq for FieldGame {}

impl FieldGame {
    /// The field task start: zeroes the step, its state and both lockouts.
    pub fn task_start(&mut self) {
        *self = Self::default();
    }

    /// Each nonzero timer takes `t - sync` (`sub.s`) and is stored, then 0
    /// when below 0. The talk lockout goes first.
    pub fn count_down(&mut self, sync: f32) {
        use crate::fall_control::ee;
        for timer in [&mut self.talk_wait, &mut self.kick_wait] {
            if !ee::eq(0.0, *timer) {
                let next = ee::sub(*timer, sync);
                *timer = if ee::lt(next, 0.0) { 0.0 } else { next };
            }
        }
    }

    /// The end of a person's talk reaction: the talk lockout = 48.0, then the
    /// kick lockout = 48.0.
    pub fn talk_reaction_ended(&mut self) {
        self.talk_wait = 48.0;
        self.kick_wait = 48.0;
    }

    /// Leaving camp mode: the kick lockout = 30.0.
    pub fn camp_mode_ended(&mut self) {
        self.kick_wait = 30.0;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_game/tests.rs"]
mod tests;
