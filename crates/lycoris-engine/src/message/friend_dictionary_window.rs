use super::window::WindowInput;

pub const VISIBLE_ROWS: usize = 10;
pub const TRANSITION_FRAMES: f32 = 9.0;
pub const RESULT_LOADING: i32 = -1;
pub const RESULT_RUNNING: i32 = 0;
pub const RESULT_DONE: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DictionaryPhase {
    WaitingFrame,
    Loading,
    Entering,
    List,
    Detail,
    Complete,
    Exiting,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FriendDictionarySound {
    Cursor,
    Decide,
    Cancel,
    Warning,
    WindowMove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DictionaryRow {
    pub character: u16,
    pub state: u8,
    pub name_sort: u16,
    pub race_sort: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendDictionarySnapshot {
    pub shown: bool,
    pub suspended: bool,
    pub phase: DictionaryPhase,
    clock_bits: u32,
    entry_clock_bits: u32,
    pub outgoing_phase: Option<DictionaryPhase>,
    pub outgoing_character: Option<u16>,
    outgoing_clock_bits: u32,
    pub sort_mode: u8,
    pub cursor: usize,
    pub first: usize,
    pub rows: Vec<DictionaryRow>,
    pub selected_character: Option<u16>,
    pub result: i32,
    pub idle_runs: u32,

    pub cursor_from: Option<u8>,
    cursor_move_bits: u32,
    pub native_cursor: crate::cursor_orbit::CampCursor,
}

impl FriendDictionarySnapshot {
    #[must_use]
    pub fn cursor_move(&self) -> f32 {
        f32::from_bits(self.cursor_move_bits)
    }
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
    #[must_use]
    pub fn outgoing_clock(&self) -> f32 {
        f32::from_bits(self.outgoing_clock_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendDictionaryWindow {
    pub shown: bool,
    pub suspended: bool,
    pub phase: DictionaryPhase,
    clock_bits: u32,
    entry_clock_bits: u32,
    pub outgoing_phase: Option<DictionaryPhase>,
    pub outgoing_character: Option<u16>,
    outgoing_clock_bits: u32,
    pub sort_mode: u8,
    pub cursor: usize,
    pub first: usize,
    source_rows: Vec<DictionaryRow>,
    rows: Vec<DictionaryRow>,
    pub selected_character: Option<u16>,
    pub result: i32,
    pub idle_runs: u32,

    pub setup_runs: u8,

    pub pending_fade_in: bool,
    reflections_taken: bool,
    pending_sounds: Vec<FriendDictionarySound>,
    cursor_from: Option<u8>,
    cursor_move_bits: u32,
    pub native_cursor: crate::cursor_orbit::CampCursor,
}

const CURSOR_MOVE_FRAMES: f32 = 6.0;

impl Default for FriendDictionaryWindow {
    fn default() -> Self {
        Self {
            shown: true,
            suspended: false,
            phase: DictionaryPhase::WaitingFrame,
            clock_bits: 0.0f32.to_bits(),
            entry_clock_bits: 0.0f32.to_bits(),
            outgoing_phase: None,
            outgoing_character: None,
            outgoing_clock_bits: 0.0f32.to_bits(),

            sort_mode: 1,
            cursor: 0,
            first: 0,
            source_rows: Vec::new(),
            rows: Vec::new(),
            selected_character: None,
            result: RESULT_LOADING,
            idle_runs: 0,
            setup_runs: 0,
            pending_fade_in: false,
            reflections_taken: false,
            pending_sounds: Vec::new(),
            cursor_from: None,
            cursor_move_bits: 0.0f32.to_bits(),
            native_cursor: Default::default(),
        }
    }
}

impl FriendDictionaryWindow {
    pub fn run_native_cursor(
        &mut self,
        layout: &crate::world::camp_cursor_layout::CampCursorLayout,
        wide: bool,
        sync: f32,
    ) -> bool {
        if self.suspended {
            return true;
        }
        let slot = (self.phase == DictionaryPhase::List
            && self.cursor < self.rows.len()
            && self.entry_clock() >= TRANSITION_FRAMES)
            .then(|| self.cursor.saturating_sub(self.first).min(9));
        let stop = slot.and_then(|slot| {
            layout
                .dictionary_object(slot, self.entry_clock(), wide)
                .map(|object| (slot as u32, object.float_target()))
        });
        if slot.is_some() && stop.is_none() {
            return false;
        }
        self.native_cursor.run(stop, sync);
        true
    }

    pub fn set_rows(&mut self, rows: &[DictionaryRow]) {
        self.source_rows.clear();
        self.source_rows.extend_from_slice(rows);
        self.rebuild_rows();
    }

    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.shown = true,
            4 => self.shown = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            super::window::message::OPEN if self.phase == DictionaryPhase::WaitingFrame => {
                self.phase = DictionaryPhase::Loading;
                self.result = RESULT_RUNNING;
                self.clock_bits = 0.0f32.to_bits();
            }
            super::window::message::CLOSE
                if !matches!(
                    self.phase,
                    DictionaryPhase::WaitingFrame | DictionaryPhase::Finished
                ) =>
            {
                self.begin_exit()
            }
            1 | 2 | 5 | 6 | 7 | 10 | 11 | 12 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }

    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) {
        self.run_with_pad(sync, input, (0, 0));
    }

    /// `pad` is the cursor's (new-press, repeat) pair; L2/R2 page from it
    /// because the session's tab input is L1/R1 (ChangeSort) here.
    pub fn run_with_pad(&mut self, sync: f32, input: Option<WindowInput>, pad: (u16, u16)) {
        if self.suspended {
            return;
        }
        self.clock_bits = (self.clock() + sync.max(0.0)).to_bits();
        self.cursor_move_bits = (f32::from_bits(self.cursor_move_bits) + sync.max(0.0)).to_bits();
        self.entry_clock_bits = (self.entry_clock() + sync.max(0.0))
            .min(TRANSITION_FRAMES)
            .to_bits();
        if self.outgoing_phase.is_some() {
            self.outgoing_clock_bits = (self.outgoing_clock() + sync.max(0.0)).to_bits();
            if self.outgoing_clock() >= TRANSITION_FRAMES {
                self.outgoing_phase = None;
                self.outgoing_character = None;
                if self.phase == DictionaryPhase::List {
                    self.selected_character = None;
                }
            }
        }
        match self.phase {
            DictionaryPhase::WaitingFrame => {
                if self.setup_runs < 2 {
                    self.setup_runs += 1;
                    if self.setup_runs == 2 {
                        self.result = RESULT_RUNNING;
                        self.pending_fade_in = true;
                    }
                }
            }
            DictionaryPhase::Loading => {
                self.phase = DictionaryPhase::Entering;
                self.entry_clock_bits = 0.0f32.to_bits();
                self.result = RESULT_RUNNING;
                self.clock_bits = 0.0f32.to_bits();
            }
            DictionaryPhase::Entering => {
                // The renderer evaluates members 704 and 716 from this same
                // clock. Input starts when both authored entries have ended.
                if self.clock() >= TRANSITION_FRAMES {
                    self.phase = DictionaryPhase::List;
                    self.clock_bits = 0.0f32.to_bits();
                }
            }
            DictionaryPhase::List => {
                self.idle_runs = self.idle_runs.saturating_add(1);
                if self.accepting_input() {
                    self.run_list(input, pad);
                }
            }
            DictionaryPhase::Detail | DictionaryPhase::Complete => {
                self.idle_runs = self.idle_runs.saturating_add(1);
                if self.accepting_input() {
                    self.run_detail(input);
                }
            }
            DictionaryPhase::Exiting => {
                if self.clock() >= TRANSITION_FRAMES {
                    self.phase = DictionaryPhase::Finished;
                }
            }
            DictionaryPhase::Finished => {}
        }
    }

    fn run_list(&mut self, input: Option<WindowInput>, (pressed, repeated): (u16, u16)) {
        if self.cursor_from.is_some() && f32::from_bits(self.cursor_move_bits) < CURSOR_MOVE_FRAMES
        {
            return;
        }
        // CDictionaryListWindow::OnPush USA3A9390 is an else-if chain on the
        // new press: Cross 3A9400, L1/R1 3A9578 (ChangeSort, WinMove) and
        // Circle 3A95B8 return before the fits guard 3A95F8 and L2/R2
        // 3A9608/3A9648. Past ten rows SetCursorPoints binds the ICampScroll
        // (3A9810) and CCampCursor::Run pages on the repeat word after OnPush
        // (31F1A0/31F238), unless Cross held the cursor (+470, the completion
        // entry) or Cross/Circle stopped the window (SetWorking(false)). A
        // warning Cross and the sort (ChangeSort 3AB010 keeps the cursor
        // point) keep the page. A long list's Up/Down at a scroll edge come
        // first (31F050..31F198).
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        let bound = self.rows.len() > VISIBLE_ROWS;
        let slot = self.cursor.saturating_sub(self.first);
        let page = if scroll_edge(bound, input, slot, VISIBLE_ROWS) {
            None
        } else {
            shoulder_page_bound(bound, pressed, repeated)
        };
        let (pushed, kept) = match input {
            // A page takes the Run's directions (31EF78, 31F1C8).
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
            Some(WindowInput::Up) => {
                if self.move_cursor(false) {
                    self.pending_sounds.push(FriendDictionarySound::Cursor);
                }
                (false, true)
            }
            Some(WindowInput::Down) => {
                if self.move_cursor(true) {
                    self.pending_sounds.push(FriendDictionarySound::Cursor);
                }
                (false, true)
            }
            Some(WindowInput::PreviousTab | WindowInput::NextTab) => {
                self.sort_mode ^= 1;
                self.rebuild_rows();
                self.clock_bits = 0.0f32.to_bits();
                self.pending_sounds.push(FriendDictionarySound::WindowMove);
                (true, true)
            }
            Some(WindowInput::Confirm) => match self.rows.get(self.cursor).copied() {
                None => (true, true),
                Some(row) if row.state == 0 => {
                    self.pending_sounds.push(FriendDictionarySound::Warning);
                    (true, true)
                }
                Some(row) if row.state == 0xfe => {
                    self.pending_sounds.push(FriendDictionarySound::Decide);
                    self.selected_character = None;
                    self.change_view(DictionaryPhase::Complete);
                    (true, false)
                }
                Some(row) => {
                    self.pending_sounds.push(FriendDictionarySound::Decide);
                    self.selected_character = Some(row.character);
                    self.change_view(DictionaryPhase::Detail);
                    (true, false)
                }
            },
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(FriendDictionarySound::Cancel);
                self.begin_exit();
                (true, false)
            }
            None => (false, true),
        };
        // Pages answer with the list's cursor sound (+14, 3A9670).
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && self.page(next, fresh)
        {
            self.pending_sounds.push(FriendDictionarySound::Cursor);
        }
    }

    fn run_detail(&mut self, input: Option<WindowInput>) {
        let known = self
            .rows
            .iter()
            .filter(|row| row.state != 0 && row.state != 0xfe)
            .count();
        match input {
            Some(direction @ (WindowInput::Up | WindowInput::Down))
                if self.phase == DictionaryPhase::Detail && known >= 2 =>
            {
                self.remove_new_state();
                if self.move_page(direction == WindowInput::Down) {
                    self.selected_character = self.rows.get(self.cursor).map(|row| row.character);
                    self.clock_bits = 0.0f32.to_bits();
                    self.pending_sounds.push(FriendDictionarySound::WindowMove);
                }
            }
            Some(WindowInput::Cancel) => {
                if self.phase == DictionaryPhase::Detail {
                    self.remove_new_state();
                }
                self.pending_sounds.push(FriendDictionarySound::Cancel);
                self.change_view(DictionaryPhase::List);
            }
            _ => {}
        }
    }

    fn remove_new_state(&mut self) {
        let Some(row) = self.rows.get_mut(self.cursor) else {
            return;
        };
        if row.state != 1 {
            return;
        }
        row.state = 2;
        let character = row.character;
        for entry in &mut self.source_rows {
            if entry.character == character {
                entry.state = 2;
            }
        }
    }

    fn move_page(&mut self, forward: bool) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let origin = self.cursor;
        for _ in 0..self.rows.len() {
            self.cursor = if forward {
                (self.cursor + 1) % self.rows.len()
            } else {
                self.cursor.checked_sub(1).unwrap_or(self.rows.len() - 1)
            };
            if !matches!(self.rows[self.cursor].state, 0 | 0xfe) {
                break;
            }
        }
        self.keep_cursor_visible();
        self.cursor != origin
    }

    /// The list's L2/R2 (OnPush 3A9608/3A9648, or CCampCursor's ICampScroll
    /// for more than ten rows): shared 31D3A0/31D0B0 paging. A changed slot
    /// is a cursor MoveTo (6 frames); a kept slot only redraws the page.
    fn page(&mut self, next: bool, fresh: bool) -> bool {
        let Some((first, cursor)) = super::list_navigation::scroll_page(
            self.first,
            self.cursor,
            self.rows.len(),
            VISIBLE_ROWS,
            next,
            fresh,
        ) else {
            return false;
        };
        let slot = self.cursor.saturating_sub(self.first).min(VISIBLE_ROWS - 1);
        self.first = first;
        self.cursor = cursor;
        if cursor - first != slot {
            self.cursor_from = Some(slot as u8);
            self.cursor_move_bits = 0.0f32.to_bits();
        }
        true
    }

    fn move_cursor(&mut self, forward: bool) -> bool {
        if self.rows.is_empty() {
            return false;
        }

        let origin = self.cursor;
        let slot = origin.saturating_sub(self.first).min(VISIBLE_ROWS - 1) as u8;
        self.cursor = if forward {
            (self.cursor + 1) % self.rows.len()
        } else {
            self.cursor.checked_sub(1).unwrap_or(self.rows.len() - 1)
        };
        self.keep_cursor_visible();
        if self.cursor != origin {
            self.cursor_from = Some(slot);
            self.cursor_move_bits = 0.0f32.to_bits();
        }
        self.cursor != origin
    }

    fn rebuild_rows(&mut self) {
        let selected = self.rows.get(self.cursor).map(|row| row.character);
        self.rows.clone_from(&self.source_rows);
        let complete = !self.rows.is_empty() && self.rows.iter().all(|row| row.state != 0);
        if complete {
            self.rows.push(DictionaryRow {
                character: 0,
                state: 0xfe,
                // USA3AB330: the completion entry has sort key zero in
                // both modes and participates in the regular sort.
                name_sort: 0,
                race_sort: 0,
            });
        }
        match self.sort_mode {
            0 => self
                .rows
                .sort_by_key(|row| (row.state != 0xfe, row.name_sort, row.character)),
            _ => self
                .rows
                .sort_by_key(|row| (row.state != 0xfe, row.race_sort, row.character)),
        }
        self.cursor = selected
            .and_then(|character| self.rows.iter().position(|row| row.character == character))
            .unwrap_or(0);
        self.keep_cursor_visible();
    }

    fn keep_cursor_visible(&mut self) {
        if self.cursor < self.first {
            self.first = self.cursor;
        } else if self.cursor >= self.first + VISIBLE_ROWS {
            self.first = self.cursor + 1 - VISIBLE_ROWS;
        }
    }

    pub fn take_sounds(&mut self) -> Vec<FriendDictionarySound> {
        std::mem::take(&mut self.pending_sounds)
    }

    pub fn take_reflections(&mut self) -> Vec<(u16, u8)> {
        if self.reflections_taken || self.result != RESULT_DONE {
            return Vec::new();
        }
        self.reflections_taken = true;
        self.source_rows
            .iter()
            .map(|row| (row.character, row.state & 3))
            .collect()
    }

    fn change_view(&mut self, phase: DictionaryPhase) {
        // The list's cursor points are rebuilt when it takes the pad again.
        self.cursor_from = None;
        self.cursor_move_bits = 0.0f32.to_bits();
        self.outgoing_phase = Some(self.phase);
        self.outgoing_character = self.selected_character;
        self.outgoing_clock_bits = 0.0f32.to_bits();
        self.phase = phase;
        self.clock_bits = 0.0f32.to_bits();
        self.entry_clock_bits = 0.0f32.to_bits();
    }

    fn begin_exit(&mut self) {
        self.change_view(DictionaryPhase::Exiting);
        self.clock_bits = 0.0f32.to_bits();
        self.result = RESULT_DONE;
    }

    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
    #[must_use]
    pub fn outgoing_clock(&self) -> f32 {
        f32::from_bits(self.outgoing_clock_bits)
    }

    #[must_use]
    pub fn accepting_input(&self) -> bool {
        self.shown
            && !self.suspended
            && self.entry_clock() >= TRANSITION_FRAMES
            && self.outgoing_phase.is_none()
            && matches!(
                self.phase,
                DictionaryPhase::List | DictionaryPhase::Detail | DictionaryPhase::Complete
            )
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        (self.shown as i32) | ((self.suspended as i32) << 1)
    }

    #[must_use]
    pub fn has_drawable(&self) -> bool {
        // Finished still draws its base under Camp's outgoing fade.
        self.shown && self.phase != DictionaryPhase::WaitingFrame
    }

    #[must_use]
    pub fn publish(&self) -> FriendDictionarySnapshot {
        FriendDictionarySnapshot {
            shown: self.shown,
            suspended: self.suspended,
            phase: self.phase,
            clock_bits: self.clock_bits,
            entry_clock_bits: self.entry_clock_bits,
            outgoing_phase: self.outgoing_phase,
            outgoing_character: self.outgoing_character,
            outgoing_clock_bits: self.outgoing_clock_bits,
            sort_mode: self.sort_mode,
            cursor: self.cursor,
            first: self.first,
            rows: self.rows.clone(),
            selected_character: self.selected_character,
            result: self.result,
            idle_runs: self.idle_runs,
            cursor_from: self.cursor_from,
            cursor_move_bits: self.cursor_move_bits,
            native_cursor: self.native_cursor,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/friend_dictionary_window/tests.rs"]
mod tests;
