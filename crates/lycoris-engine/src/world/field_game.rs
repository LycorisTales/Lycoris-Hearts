//! USA step1_01 CGame fields the field pad control reads and writes.
//!
//! CGame::TaskStart 385598..3855B4 zeroes +0x14, +0x18, +0x24 and +0x28;
//! `FieldGame::default()` is that state.

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldGame {
    /// CGame+0x18 while CGame+0x14 is 5 (Step5 383A90): 1 after a Triangle
    /// camp request (388104), 2 after an R1 request (388148); 0 when CGame
    /// is not in Step5. The port runs Step2 (`run_field_control`) for every
    /// other CGame step, so only this one is kept.
    pub step5_state: u32,
    /// CGame+0x24: the kick lockout. CharacterControlByJoyPad 388918..388944
    /// counts it down; the kick start needs it at 0 (388A38..388A48).
    pub kick_wait: f32,
    /// CGame+0x28: the CheckAround lockout. 3888E8..388914 counts it down;
    /// CheckAround needs it at 0 (3889A0..3889B0).
    pub talk_wait: f32,
    /// Whether this Run's CharacterControlByJoyPad reached one of its two
    /// ChangeMap 3872F0 calls: the kick branch (3881A8..3881C8) or the tail
    /// with no talk started (388BD8..388C10). Both also need land atari
    /// byte 2 and collision attribute 0x10, which the exit consumer tests.
    /// Set by `run_field_control`, taken by the exit consumer.
    pub change_map: bool,
}

/// The timers only hold EE values (no NaN), so equality is total.
impl Eq for FieldGame {}

impl FieldGame {
    /// CGame::TaskStart 385598..3855B4.
    pub fn task_start(&mut self) {
        *self = Self::default();
    }

    /// CharacterControlByJoyPad 3888E8..388944: each nonzero timer takes
    /// `t - gfSyncCount` (`sub.s`) and is stored, then 0 when below 0. +0x28
    /// goes first.
    pub fn count_down(&mut self, sync: f32) {
        use crate::fall_control::ee;
        for timer in [&mut self.talk_wait, &mut self.kick_wait] {
            if !ee::eq(0.0, *timer) {
                let next = ee::sub(*timer, sync);
                *timer = if ee::lt(next, 0.0) { 0.0 } else { next };
            }
        }
    }

    /// CCharacterPerson::ActRun 38BDDC..38BE18 (the end of a person's talk
    /// reaction): GetProcessTask(2) is CGame; +0x28 = 48.0, then +0x24 = 48.0.
    pub fn talk_reaction_ended(&mut self) {
        self.talk_wait = 48.0;
        self.kick_wait = 48.0;
    }

    /// CRadiScene::GameModeChangeProc_Camp 2C3540..2C3558: +0x24 = 30.0.
    pub fn camp_mode_ended(&mut self) {
        self.kick_wait = 30.0;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_game/tests.rs"]
mod tests;
