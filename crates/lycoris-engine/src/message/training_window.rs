use super::window::WindowInput;

pub const LESSONS: usize = 20;
pub const VISIBLE_ROWS: usize = 10;
pub const TRANSITION_FRAMES: f32 = 9.0; // archive 8 members 322/324

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainingPhase {
    Waiting,
    Entering,
    Active,
    Exiting,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainingSound {
    Open,
    Move,
    Decide,
    Cancel,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrainingWindow {
    pub shown: bool,
    pub suspended: bool,
    pub phase: TrainingPhase,
    clock_bits: u32,
    pub weapon: u8,
    pub states: [u8; LESSONS],
    pub cursor: usize,
    pub first: usize,
    pub scroll_from: Option<usize>,
    scroll_clock_bits: u32,
    pub result: i32,
    pub idle_runs: u32,
    pending_open_sound: bool,
}
pub type TrainingSnapshot = TrainingWindow;

impl Default for TrainingWindow {
    fn default() -> Self {
        Self::new(0, [0; LESSONS])
    }
}
impl TrainingWindow {
    pub fn new(weapon: u8, states: [u8; LESSONS]) -> Self {
        let mut window = Self {
            shown: true,
            suspended: false,
            phase: TrainingPhase::Waiting,
            clock_bits: 0f32.to_bits(),
            weapon: 0,
            states: [0; LESSONS],
            cursor: 0,
            first: 0,
            scroll_from: None,
            scroll_clock_bits: 0f32.to_bits(),
            result: -1,
            idle_runs: 0,
            pending_open_sound: false,
        };
        window.set_session(weapon, states);
        window
    }
    /// Stage the live weapon and progress flags before message 11 constructs
    /// the native manager. A framed manager retains the values it initialized.
    pub fn set_session(&mut self, weapon: u8, states: [u8; LESSONS]) {
        if self.phase != TrainingPhase::Waiting {
            return;
        }
        self.weapon = weapon;
        self.states = if (1..=4).contains(&weapon) {
            states.map(|v| v & 3)
        } else {
            [0; LESSONS]
        };
        self.cursor = self
            .states
            .iter()
            .position(|v| *v < 3)
            .unwrap_or(LESSONS - 1);
        self.first = self.cursor.saturating_sub(VISIBLE_ROWS - 1);
    }
    pub fn phase_clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    pub fn snapshot(&self) -> TrainingSnapshot {
        self.clone()
    }
    pub fn publish(&self) -> TrainingSnapshot {
        self.snapshot()
    }
    pub fn accepting_input(&self) -> bool {
        self.shown
            && !self.suspended
            && self.phase == TrainingPhase::Active
            && self.scroll_from.is_none()
    }
    pub fn has_drawable(&self) -> bool {
        self.shown && !matches!(self.phase, TrainingPhase::Waiting | TrainingPhase::Finished)
    }
    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.shown = true,
            4 => self.shown = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 if self.phase == TrainingPhase::Waiting => {
                self.result = 0;
                self.phase = TrainingPhase::Entering;
                self.clock_bits = 0f32.to_bits();
                self.pending_open_sound = true;
            }
            12 if !matches!(
                self.phase,
                TrainingPhase::Waiting | TrainingPhase::Exiting | TrainingPhase::Finished
            ) =>
            {
                self.phase = TrainingPhase::Exiting;
                self.clock_bits = 0f32.to_bits();
            }
            1 | 2 | 5 | 6 | 7 | 10 | 11 | 12 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }
    pub fn window_status(&self) -> i32 {
        i32::from(self.shown) | (i32::from(self.suspended) << 1)
    }
    pub fn scroll_clock(&self) -> f32 {
        f32::from_bits(self.scroll_clock_bits)
    }
    /// Each training state is two consecutive persistent event flags.
    pub fn flag_base(weapon: u8, lesson: usize) -> Option<usize> {
        ((1..=4).contains(&weapon) && lesson < LESSONS)
            .then(|| 1100 + 100 * usize::from(weapon - 1) + 2 * lesson)
    }
    pub fn lesson_packet(&self, lesson: usize) -> Option<u16> {
        ((1..=4).contains(&self.weapon) && lesson < LESSONS)
            .then(|| 5 + 20 * u16::from(self.weapon - 1) + lesson as u16)
    }
    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) -> Option<TrainingSound> {
        let open_sound = std::mem::take(&mut self.pending_open_sound);
        if self.suspended {
            return open_sound.then_some(TrainingSound::Open);
        }
        let sync = if sync.is_finite() { sync.max(0.0) } else { 0.0 };
        match self.phase {
            TrainingPhase::Waiting => {}
            TrainingPhase::Entering | TrainingPhase::Exiting => {
                self.clock_bits = (self.phase_clock() + sync).to_bits();
                if self.phase_clock() >= TRANSITION_FRAMES {
                    self.phase = if self.phase == TrainingPhase::Entering {
                        TrainingPhase::Active
                    } else {
                        TrainingPhase::Finished
                    };
                    self.clock_bits = 0f32.to_bits();
                }
            }
            TrainingPhase::Active => {
                if self.scroll_from.is_some() {
                    self.scroll_clock_bits = (self.scroll_clock() + sync).to_bits();
                    if self.scroll_clock() >= TRANSITION_FRAMES {
                        self.scroll_from = None;
                    }
                    return None;
                }
                self.idle_runs = self.idle_runs.saturating_add(1);
                let previous = self.cursor;
                let old_first = self.first;
                match input {
                    Some(WindowInput::Up) => {
                        if self.cursor == 0 {
                            self.cursor = LESSONS - 1;
                            self.first = LESSONS - VISIBLE_ROWS;
                        } else {
                            self.cursor -= 1;
                        }
                    }
                    Some(WindowInput::Down) => {
                        if self.cursor == LESSONS - 1 {
                            self.cursor = 0;
                            self.first = 0;
                        } else {
                            self.cursor += 1;
                        }
                    }
                    Some(button @ (WindowInput::PreviousTab | WindowInput::NextTab)) => {
                        if let Some(cursor) = super::list_navigation::shoulder_cursor(
                            self.cursor,
                            LESSONS,
                            VISIBLE_ROWS,
                            button == WindowInput::NextTab,
                        ) {
                            self.cursor = cursor;
                        }
                    }
                    Some(WindowInput::Confirm) => {
                        if self.states[self.cursor] < 2 {
                            return Some(TrainingSound::Error);
                        }
                        self.result = self.cursor as i32 + 2;
                        self.phase = TrainingPhase::Exiting;
                        self.clock_bits = 0f32.to_bits();
                        return Some(TrainingSound::Decide);
                    }
                    Some(WindowInput::Cancel) => {
                        self.result = 1;
                        self.phase = TrainingPhase::Exiting;
                        self.clock_bits = 0f32.to_bits();
                        return Some(TrainingSound::Cancel);
                    }
                    None => {}
                }
                if self.cursor < self.first {
                    self.first = self.cursor;
                }
                if self.cursor >= self.first + VISIBLE_ROWS {
                    self.first = self.cursor + 1 - VISIBLE_ROWS;
                }
                if self.first.abs_diff(old_first) == 1
                    && matches!(input, Some(WindowInput::Up | WindowInput::Down))
                {
                    self.scroll_from = Some(old_first);
                    self.scroll_clock_bits = 0f32.to_bits();
                }
                if previous != self.cursor {
                    return Some(TrainingSound::Move);
                }
            }

            TrainingPhase::Finished => self.result = -1,
        }
        open_sound.then_some(TrainingSound::Open)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/training_window/tests.rs"]
mod tests;
