use super::window::WindowInput;

pub const LESSONS: usize = 20;
pub const VISIBLE_ROWS: usize = 10;
pub const TRANSITION_FRAMES: f32 = 9.0; // archive 8 members 322/324
/// The list's scroll end PAF 326: one frame.
pub const SCROLL_END_FRAMES: f32 = 1.0;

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
    /// The list's entry clock when it was deleted: its exit plays on from
    /// that pose.
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    /// The manager's calls on its cursor.
    #[serde(default)]
    pub cursor_calls: crate::cursor_orbit::CursorCalls,
    /// The frame-out has run since the frame-in.
    #[serde(default)]
    framed_out: bool,
    /// The list's push, which the manager answers on its next Run.
    #[serde(default)]
    decision: Option<i32>,
    /// A held scroll's end PAF clock after the list was deleted, as bits.
    #[serde(default)]
    exit_scroll_end_bits: Option<u32>,
    /// The list's scroll hand: rows 0x1E..0x27 of PAF 320 travel 289 over
    /// the 20 lessons.
    #[serde(default = "training_hand")]
    pub hand: crate::world::camp_equipment::EquipmentScrollHand,
}
fn training_hand() -> crate::world::camp_equipment::EquipmentScrollHand {
    crate::world::camp_equipment::EquipmentScrollHand::with_span(289)
}
/// An entry clock past its end: the list stands settled.
fn settled_entry_bits() -> u32 {
    f32::MAX.to_bits()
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
            exit_entry_bits: settled_entry_bits(),
            cursor_calls: crate::cursor_orbit::CursorCalls::default(),
            framed_out: false,
            decision: None,
            exit_scroll_end_bits: None,
            hand: training_hand(),
        };
        window.set_session(weapon, states);
        window
    }
    /// Stage the live weapon and progress flags before message 11 constructs
    /// the manager. A framed manager keeps the values it initialized.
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
    /// Where the list's entry stood when it was deleted.
    #[must_use]
    pub fn exit_entry(&self) -> f32 {
        f32::from_bits(self.exit_entry_bits)
    }
    /// Deleted mid-entry, the list stops where it stands.
    fn begin_exit(&mut self) {
        self.exit_entry_bits = if self.phase == TrainingPhase::Entering {
            self.clock_bits
        } else {
            settled_entry_bits()
        };
        self.phase = TrainingPhase::Exiting;
        self.clock_bits = 0f32.to_bits();
    }
    /// The frame-out deletes the live list and the cursor, once.
    fn frame_out(&mut self) {
        if std::mem::replace(&mut self.framed_out, true) {
            return;
        }
        if matches!(self.phase, TrainingPhase::Entering | TrainingPhase::Active) {
            self.begin_exit();
        }
        self.cursor_calls.delete();
    }
    /// The held scroll's end PAF clock after a frame-out.
    #[must_use]
    pub fn exit_scroll_end(&self) -> Option<f32> {
        self.exit_scroll_end_bits.map(f32::from_bits)
    }
    /// The cursor still holds the list's scroll.
    #[must_use]
    pub fn cursor_scroll_held(&self) -> bool {
        self.scroll_from.is_some()
            || self
                .exit_scroll_end()
                .is_some_and(|clock| clock < SCROLL_END_FRAMES)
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
                self.cursor_calls.create();
                self.framed_out = false;
                self.decision = None;
                self.exit_scroll_end_bits = None;
                self.hand = training_hand();
            }
            12 if self.phase != TrainingPhase::Waiting => self.frame_out(),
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

    /// What this Run's real pad words do. The list cursor reads the repeat
    /// and new-press words (a new button in 0xFF0F drops the directions); the
    /// list's push tests new-press Cross before Circle, and the cursor then
    /// moves on repeat Up, else Down. L2/R2 stay with `pad` itself.
    #[must_use]
    pub fn pad_input((pressed, repeated): (u16, u16)) -> Option<WindowInput> {
        crate::world::pad::window_input_from_words(pressed, repeated, None)
    }

    /// `pad` is the Run's (new-press, repeat) pair, which the window reads
    /// itself and never consumes; L2/R2 page from it. When the words are not
    /// both zero they alone decide, so the semantic input the session derived
    /// from the same press cannot act a second time; `input` is the queued or
    /// policy press, used only when the words are idle. A warning Cross and a
    /// page in the same Run give two sounds.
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
        // The hand shows while the list works and slides in while it is
        // still.
        self.hand.tick(
            20,
            u8::try_from(self.cursor).unwrap_or(u8::MAX),
            self.phase != TrainingPhase::Active || self.scroll_from.is_some(),
            self.phase == TrainingPhase::Active,
            sync,
        );
        match self.phase {
            TrainingPhase::Waiting => {}
            TrainingPhase::Entering | TrainingPhase::Exiting => {
                self.clock_bits = (self.phase_clock() + sync).to_bits();
                if let Some(bits) = &mut self.exit_scroll_end_bits {
                    *bits = (f32::from_bits(*bits) + sync).to_bits();
                }
                // Deleted while the cursor held its scroll, the list ends the
                // scroll once its exit has played and plays its end PAF.
                if self.phase == TrainingPhase::Exiting
                    && self.phase_clock() >= TRANSITION_FRAMES
                    && self.scroll_from.take().is_some()
                {
                    self.exit_scroll_end_bits = Some(0f32.to_bits());
                }
                let scroll_end = self
                    .exit_scroll_end()
                    .is_some_and(|clock| clock < SCROLL_END_FRAMES);
                if self.phase_clock() >= TRANSITION_FRAMES && !scroll_end {
                    self.phase = if self.phase == TrainingPhase::Entering {
                        TrainingPhase::Active
                    } else {
                        TrainingPhase::Finished
                    };
                    // The exit clock runs on past the end.
                    if self.phase == TrainingPhase::Active {
                        self.clock_bits = 0f32.to_bits();
                    }
                }
            }
            TrainingPhase::Active => {
                // The manager answers the list's push and deletes it; the
                // cursor stays until the frame-out.
                if let Some(result) = self.decision.take() {
                    self.result = result;
                    self.begin_exit();
                    return open();
                }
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
                // The list's push is an else-if chain on the new press: Cross
                // and Circle return before the fits guard. Twenty lessons
                // always exceed the ten shown, so the list binds a scroll and
                // the cursor pages on the repeat word after the push. Accept
                // and Cancel stop the window; a warning Cross keeps the page.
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
                    // A page takes the Run's directions.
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
                            self.decision = Some(self.cursor as i32 + 2);
                            return vec![TrainingSound::Decide];
                        }
                        sounds.push(TrainingSound::Error);
                        (true, true)
                    }
                    Some(WindowInput::Cancel) => {
                        self.decision = Some(1);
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
                // A true page plays the cursor sound.
                if paged || previous != self.cursor {
                    sounds.push(TrainingSound::Move);
                }
                if !sounds.is_empty() {
                    return sounds;
                }
            }

            // Counted on so a cursor sees the Run its list was destroyed.
            TrainingPhase::Finished => {
                self.result = -1;
                self.clock_bits = (self.phase_clock() + sync).to_bits();
            }
        }
        open()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/training_window/tests.rs"]
mod tests;
