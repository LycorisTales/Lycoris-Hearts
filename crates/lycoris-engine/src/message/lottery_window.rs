use super::window::WindowInput;
use crate::rng::EngineRandom;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LotteryPhase {
    Waiting,
    Entering,
    Active,
    Revealing,
    Hit,
    Exiting,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LotterySound {
    Open,
    Reveal,
    Win,
    Lose,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LotteryEffects {
    /// Apply once to the cards-played count, saturating at i32::MAX.
    pub played: bool,
    /// Apply once to the cards-won count, saturating at i32::MAX.
    pub won: bool,
    pub sound: Option<LotterySound>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LotteryWindow {
    pub shown: bool,
    pub suspended: bool,
    pub phase: LotteryPhase,
    clock_bits: u32,
    pub revealed: u8,
    /// Generated indices, retained separately from the lucky-effect face remap.
    pub faces: [u8; 4],
    pub face_map: [u8; 4],
    pub face_count: u8,
    pub result: i32,
    pub idle_runs: u32,
    open_requested: bool,
    /// Deleted before its outcome: the card plays on, and once settled it
    /// goes without its exit.
    close_requested: bool,
}
pub type LotterySnapshot = LotteryWindow;
impl Default for LotteryWindow {
    fn default() -> Self {
        Self {
            shown: true,
            suspended: false,
            phase: LotteryPhase::Waiting,
            clock_bits: 0f32.to_bits(),
            revealed: 0,
            faces: [0; 4],
            face_map: [0, 1, 2, 3],
            face_count: 4,
            result: -1,
            idle_runs: 0,
            open_requested: false,
            close_requested: false,
        }
    }
}
impl LotteryWindow {
    pub fn phase_clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    pub fn snapshot(&self) -> LotterySnapshot {
        self.clone()
    }
    pub fn publish(&self) -> LotterySnapshot {
        self.snapshot()
    }
    pub fn accepting_input(&self) -> bool {
        self.shown && !self.suspended && self.phase == LotteryPhase::Active
    }
    pub fn has_drawable(&self) -> bool {
        self.shown && !matches!(self.phase, LotteryPhase::Waiting | LotteryPhase::Finished)
    }
    /// A card deleted before its outcome has gone; only the hit card plays
    /// its exit.
    #[must_use]
    pub fn card_left(&self) -> bool {
        self.phase == LotteryPhase::Exiting && self.close_requested
    }
    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.shown = true,
            4 => self.shown = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 if matches!(self.phase, LotteryPhase::Waiting | LotteryPhase::Finished)
                && !self.open_requested =>
            {
                self.phase = LotteryPhase::Waiting;
                self.result = 0;
                self.open_requested = true;
                self.close_requested = false;
            }
            // The card keeps running until its outcome; once it plays its own
            // exit a delete changes nothing.
            12 if self.open_requested
                || matches!(
                    self.phase,
                    LotteryPhase::Entering
                        | LotteryPhase::Active
                        | LotteryPhase::Revealing
                        | LotteryPhase::Hit
                ) =>
            {
                self.close_requested = true;
            }
            1 | 2 | 5 | 6 | 7 | 10 | 11 | 12 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }
    pub fn window_status(&self) -> i32 {
        i32::from(self.shown) | (i32::from(self.suspended) << 1)
    }
    pub fn start(&mut self, lucky_effect_8305: bool, random: &mut EngineRandom) -> LotteryEffects {
        if !self.open_requested || self.phase != LotteryPhase::Waiting {
            return LotteryEffects::default();
        }
        self.open_requested = false;
        self.revealed = 0;
        self.faces = [0; 4];
        self.face_map = [0, 1, 2, 3];
        self.face_count = 4;
        self.idle_runs = 0;
        if lucky_effect_8305 {
            let excluded = (random.draw() % 4) as u8;
            self.face_count = 3;
            let mut index = 0;
            for face in 0..4 {
                if face != excluded {
                    self.face_map[index] = face;
                    index += 1;
                }
            }
        }
        self.phase = LotteryPhase::Entering;
        self.clock_bits = 0f32.to_bits();
        LotteryEffects {
            played: true,
            sound: Some(LotterySound::Open),
            ..LotteryEffects::default()
        }
    }
    fn phase(&mut self, phase: LotteryPhase) {
        self.phase = phase;
        self.clock_bits = 0f32.to_bits();
        self.idle_runs = 0;
        if phase == LotteryPhase::Finished {
            // Scripts read the outcome before waiting for the card to retire.
            self.result = -1;
        }
    }
    pub fn run(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        random: &mut EngineRandom,
    ) -> LotteryEffects {
        self.run_with_confirm(sync, input, false, random)
    }

    /// `confirm_pressed` is confirm in the Run's new-press pad word, which the
    /// card reads itself once its state is 0 and no animation moves, so a
    /// press another window also reads still reaches it. `input` stays for the
    /// queued and policy press.
    pub fn run_with_confirm(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        confirm_pressed: bool,
        random: &mut EngineRandom,
    ) -> LotteryEffects {
        let mut effects = self.start(false, random);
        if self.suspended {
            return effects;
        }
        let sync = if sync.is_finite() { sync.max(0.0) } else { 0.0 };
        match self.phase {
            LotteryPhase::Waiting | LotteryPhase::Finished => {}
            LotteryPhase::Entering
            | LotteryPhase::Revealing
            | LotteryPhase::Hit
            | LotteryPhase::Exiting => {
                self.clock_bits = (self.phase_clock() + sync).to_bits();
                // Durations read from archive 8:192/194=11,196..202=21,206=36, 208=11.
                let duration = match self.phase {
                    LotteryPhase::Revealing => 21.0,
                    LotteryPhase::Hit => 36.0,
                    _ => 11.0,
                };
                if self.phase_clock() >= duration {
                    let next = match self.phase {
                        LotteryPhase::Hit => LotteryPhase::Exiting,
                        LotteryPhase::Exiting => LotteryPhase::Finished,
                        _ => LotteryPhase::Active,
                    };
                    self.phase(next);
                    if self.card_left() {
                        // The deleted card goes at once; the script wait ends.
                        self.result = -1;
                    }
                }
            }
            LotteryPhase::Active => {
                self.idle_runs = self.idle_runs.saturating_add(1);
                // The card tests only confirm, and only after all movement settles.
                if input != Some(WindowInput::Confirm) && !confirm_pressed {
                    return effects;
                }
                if self.revealed < 4 {
                    let index = usize::from(self.revealed);
                    let count = u32::from(self.face_count);
                    self.faces[index] =
                        if index == 3 && self.faces[..3].iter().all(|v| *v == self.faces[0]) {
                            let matching = self.faces[0];
                            let mut candidates = [matching; 8];
                            for candidate in &mut candidates[1..] {
                                let value = (random.draw() % (count - 1)) as u8;
                                *candidate = if value == matching {
                                    self.face_count - 1
                                } else {
                                    value
                                };
                            }
                            candidates[(random.draw() % 8) as usize]
                        } else {
                            (random.draw() % count) as u8
                        };
                    self.revealed += 1;
                    effects.sound = Some(LotterySound::Reveal);
                    self.phase(LotteryPhase::Revealing);
                } else if self.faces.iter().all(|v| *v == self.faces[0]) {
                    self.result = 2 + i32::from(self.faces[0]);
                    effects.won = true;
                    effects.sound = Some(LotterySound::Win);
                    self.phase(LotteryPhase::Hit);
                } else {
                    self.result = 1;
                    effects.sound = Some(LotterySound::Lose);
                    // A deleted card goes without its exit.
                    self.phase(if self.close_requested {
                        LotteryPhase::Finished
                    } else {
                        LotteryPhase::Exiting
                    });
                }
            }
        }
        effects
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/lottery_window/tests.rs"]
mod tests;
