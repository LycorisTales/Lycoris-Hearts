use super::window::WindowInput;

pub const LESSONS: usize = 20;
pub const VISIBLE_ROWS: usize = 10;
pub const TRANSITION_FRAMES: f32 = 9.0; // archive 8 members 322/324

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrainingPhase {
    Waiting,
    Entering,
    Active,
    Exiting,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrainingSound {
    Open,
    Move,
    Decide,
    Cancel,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// A semantic tab stands for a fresh L2/R2 (the viewer's page keys).
    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) -> Option<TrainingSound> {
        self.run_with_pad(sync, input, (0, 0)).first().copied()
    }

    /// What this Run's real pad words do. The list goes through
    /// CCampCursor::Run (USA31EF3C/31EF4C: repeat and new-press;
    /// 31EF60..31EF78: a new button in 0xFF0F drops the directions);
    /// CTraningMenuList::OnPush tests new-press Cross (3A2F60) before Circle
    /// (3A3060), and the cursor then moves on repeat Up, else Down
    /// (31F368/31F3E8). L2/R2 stay with `pad` itself.
    #[must_use]
    pub fn pad_input((pressed, repeated): (u16, u16)) -> Option<WindowInput> {
        crate::world::pad::window_input_from_words(pressed, repeated, None)
    }

    /// `pad` is the Run's (new-press, repeat) pair, Radi+0x54E and +0x54C,
    /// which the window reads itself and never consumes; L2/R2 page from it.
    /// When the words are not both zero they alone decide, so the semantic
    /// input the session derived from the same press cannot act a second
    /// time; `input` is the queued or policy press, used only when the words
    /// are idle. A warning Cross and a page in the same Run give two sounds.
    pub fn run_with_pad(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        pad: (u16, u16),
    ) -> Vec<TrainingSound> {
        let input = if pad == (0, 0) {
            input
        } else {
            Self::pad_input(pad)
        };
        let (input, (pressed, repeated)) = super::list_navigation::tab_as_page(input, pad);
        let open_sound = std::mem::take(&mut self.pending_open_sound);
        let open = || {
            if open_sound {
                vec![TrainingSound::Open]
            } else {
                Vec::new()
            }
        };
        if self.suspended {
            return open();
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
                    return Vec::new();
                }
                self.idle_runs = self.idle_runs.saturating_add(1);
                let previous = self.cursor;
                let old_first = self.first;
                // CTraningMenuList::OnPush USA3A2F20 is an else-if chain on
                // the new press: Cross 3A2F60 and Circle 3A3060 return before
                // the fits guard 3A30B0. Twenty lessons always exceed the ten
                // shown, so SetCursorPoints binds the ICampScroll (3A3278) and
                // CCampCursor::Run 31F1A0/31F238 pages on the repeat word after
                // OnPush. Accept and Cancel stop the window (SetWorking(false));
                // a warning Cross keeps the page.
                use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
                let bound = LESSONS > VISIBLE_ROWS;
                let slot = self.cursor.saturating_sub(self.first);
                let page = if scroll_edge(bound, input, slot, VISIBLE_ROWS) {
                    None
                } else {
                    shoulder_page_bound(bound, pressed, repeated)
                };
                let mut sounds = Vec::new();
                let (pushed, kept) = match input {
                    // A page takes the Run's directions (31F1C8).
                    Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
                    Some(WindowInput::Up) => {
                        if self.cursor == 0 {
                            self.cursor = LESSONS - 1;
                            self.first = LESSONS - VISIBLE_ROWS;
                        } else {
                            self.cursor -= 1;
                        }
                        (false, true)
                    }
                    Some(WindowInput::Down) => {
                        if self.cursor == LESSONS - 1 {
                            self.cursor = 0;
                            self.first = 0;
                        } else {
                            self.cursor += 1;
                        }
                        (false, true)
                    }
                    Some(WindowInput::Confirm) => {
                        if self.states[self.cursor] >= 2 {
                            self.result = self.cursor as i32 + 2;
                            self.phase = TrainingPhase::Exiting;
                            self.clock_bits = 0f32.to_bits();
                            return vec![TrainingSound::Decide];
                        }
                        sounds.push(TrainingSound::Error);
                        (true, true)
                    }
                    Some(WindowInput::Cancel) => {
                        self.result = 1;
                        self.phase = TrainingPhase::Exiting;
                        self.clock_bits = 0f32.to_bits();
                        return vec![TrainingSound::Cancel];
                    }
                    _ => (false, true),
                };
                let mut paged = false;
                if let Some((next, fresh)) = page
                    && page_survives(bound, pushed, kept)
                    && let Some((first, cursor)) = super::list_navigation::scroll_page(
                        self.first,
                        self.cursor,
                        LESSONS,
                        VISIBLE_ROWS,
                        next,
                        fresh,
                    )
                {
                    self.first = first;
                    self.cursor = cursor;
                    paged = true;
                }
                if self.cursor < self.first {
                    self.first = self.cursor;
                }
                if self.cursor >= self.first + VISIBLE_ROWS {
                    self.first = self.cursor + 1 - VISIBLE_ROWS;
                }
                if !paged
                    && self.first.abs_diff(old_first) == 1
                    && matches!(input, Some(WindowInput::Up | WindowInput::Down))
                {
                    self.scroll_from = Some(old_first);
                    self.scroll_clock_bits = 0f32.to_bits();
                }
                // A true page plays the cursor sound (+14).
                if paged || previous != self.cursor {
                    sounds.push(TrainingSound::Move);
                }
                if !sounds.is_empty() {
                    return sounds;
                }
            }

            TrainingPhase::Finished => self.result = -1,
        }
        open()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/training_window/tests.rs"]
mod tests;
