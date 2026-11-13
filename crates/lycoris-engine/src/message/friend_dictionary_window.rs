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
    /// Ticks since the current view's entry began, never held at its end:
    /// what the view's own change icons (CCampDispChangeIcon, windows of
    /// their own whose loop runs from their Init) animate on.
    #[serde(default)]
    view_clock_bits: u32,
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
    /// The detail's text objects 4..7 and 11 are empty (ClearChangeMsg
    /// 3AA680 until Run's Update, +0xEA).
    #[serde(default)]
    pub detail_message_hidden: bool,
    /// The top picture's alpha (CDictionaryTopWindow+0xD1 from its attach,
    /// 0x80 once ready); `None` before the texture is attached (states 1
    /// and 2).
    #[serde(default)]
    pub top_alpha: Option<u8>,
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
    /// Ticks since the current view's entry began, never held at its end.
    #[must_use]
    pub fn view_clock(&self) -> f32 {
        f32::from_bits(self.view_clock_bits)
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
    /// Ticks since the current view's entry began, never held at its end:
    /// what the view's own change icons (CCampDispChangeIcon, windows of
    /// their own whose loop runs from their Init) animate on.
    #[serde(default)]
    view_clock_bits: u32,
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
    /// The list cursor has a point and stands off the screen
    /// (CCampCursor::Run USA31EF7C..31F010 drops a new Cross then).
    #[serde(default)]
    cursor_offscreen: bool,
    /// CDictionaryDetailWindow+0xE4, the portrait texture's load state:
    /// 1 asked, 2 loading, 3 fading in, 999 (0x3E7) ready; 0 before any
    /// detail opened.
    #[serde(default)]
    pub detail_texture_state: u16,
    /// CDictionaryDetailWindow+0xE8, the portrait's alpha while it fades in.
    #[serde(default)]
    pub detail_texture_alpha: u8,
    /// The list's answer (CDictionaryListWindow +0x100, 2 for a detail, 1
    /// to leave) and the chosen character, set by OnPush 3A9540/3A95C4 in
    /// the element pass and read by the next Run's winRun (3ABA5C..3ABB74).
    #[serde(default)]
    pending_list_result: Option<(i32, u16)>,
    /// CDictionaryDetailWindow+0xEA: ClearChangeMsg 3AA680 empties the
    /// text objects 4..7 and 11 and sets 2; Run 3AA2D0..3AA2FC counts it
    /// down and calls Update at 0.
    #[serde(default)]
    pub detail_message_delay: u16,
    /// CDictionaryTopWindow+0xD4, the top picture's load state (Init 3AAF30
    /// sets 1; Run 3AABB0: 1 asked, 2 loading, 3 fading in, 0x3E7 ready).
    #[serde(default)]
    pub top_texture_state: u16,
    /// CDictionaryTopWindow+0xD1, the picture's alpha while it fades in.
    #[serde(default)]
    pub top_texture_alpha: u8,
}

const CURSOR_MOVE_FRAMES: f32 = 6.0;
/// CDictionaryDetailWindow+0xE4's ready value (USA3AA120, 3AA3C0, 3AA538).
pub const DETAIL_TEXTURE_READY: u16 = 0x3E7;

impl Default for FriendDictionaryWindow {
    fn default() -> Self {
        Self {
            shown: true,
            suspended: false,
            phase: DictionaryPhase::WaitingFrame,
            clock_bits: 0.0f32.to_bits(),
            entry_clock_bits: 0.0f32.to_bits(),
            view_clock_bits: 0.0f32.to_bits(),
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
            cursor_offscreen: false,
            detail_texture_state: 0,
            detail_texture_alpha: 0,
            pending_list_result: None,
            detail_message_delay: 0,
            top_texture_state: 0,
            top_texture_alpha: 0,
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
        // Read by the next Run's list input: the position only changes
        // while the cursor moves, and the list takes no input then.
        self.cursor_offscreen = stop.is_some()
            && super::list_navigation::camp_cursor_offscreen(self.native_cursor.position(), wide);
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

    /// What this Run's real pad words do, tested the way retail tests them.
    /// - List: CCampCursor::Run (USA31EF3C/31EF4C: repeat and new-press;
    ///   31EF60..31EF78: a new button in 0xFF0F drops the directions), then
    ///   CDictionaryListWindow::OnPush on the new press: Cross 3A9400, else
    ///   L1/R1 3A9578 (either one calls ChangeSort), else Circle 3A95B8; the
    ///   cursor then moves on repeat Up, else Down (31F368/31F3E8).
    /// - Detail: CDictionaryDetailWindow::Work 3AA0DC reads the new-press word
    ///   alone, with no direction mask: Circle 3AA0E0, else Up 3AA148, else
    ///   Down 3AA168 (new presses only, so a held direction does not repeat).
    /// - Complete: CCompleteWindow::state_Run 3A8E0C..3A8E14 ends on
    ///   new-press Cross or Circle (0x6000).
    ///
    /// L2/R2 stay with `pad` itself.
    #[must_use]
    pub fn pad_input(&self, (pressed, repeated): (u16, u16)) -> Option<WindowInput> {
        use crate::pad::{CIRCLE, CROSS, DOWN, L1, R1, UP};
        match self.phase {
            DictionaryPhase::List if pressed & 0xff0f != 0 => {
                if pressed & CROSS != 0 {
                    Some(WindowInput::Confirm)
                } else if pressed & L1 != 0 {
                    Some(WindowInput::PreviousTab)
                } else if pressed & R1 != 0 {
                    Some(WindowInput::NextTab)
                } else if pressed & CIRCLE != 0 {
                    Some(WindowInput::Cancel)
                } else {
                    None
                }
            }
            DictionaryPhase::List if repeated & UP != 0 => Some(WindowInput::Up),
            DictionaryPhase::List if repeated & DOWN != 0 => Some(WindowInput::Down),
            DictionaryPhase::Detail if pressed & CIRCLE != 0 => Some(WindowInput::Cancel),
            DictionaryPhase::Detail if pressed & UP != 0 => Some(WindowInput::Up),
            DictionaryPhase::Detail if pressed & DOWN != 0 => Some(WindowInput::Down),
            // The port's Complete exit is its Cancel arm.
            DictionaryPhase::Complete if pressed & (CROSS | CIRCLE) != 0 => {
                Some(WindowInput::Cancel)
            }
            _ => None,
        }
    }

    /// `pad` is the Run's (new-press, repeat) pair, Radi+0x54E and +0x54C,
    /// which the window reads itself and never consumes; L2/R2 page from it
    /// (L1/R1 are the sort). When the words are not both zero they alone
    /// decide, so the semantic input the session derived from the same press
    /// cannot act a second time; `input` is the queued or policy press, used
    /// only when the words are idle.
    pub fn run_with_pad(&mut self, sync: f32, input: Option<WindowInput>, pad: (u16, u16)) {
        if self.suspended {
            return;
        }
        let physical = pad != (0, 0);
        // The list's words come through CCampCursor::Run, which drops a new
        // Cross while the cursor stands off the screen (USA31EF7C..31F010).
        let pad = if self.phase == DictionaryPhase::List && self.cursor_offscreen {
            super::list_navigation::drop_offscreen_cross(pad.0, pad.1)
        } else {
            pad
        };
        let input = if physical { self.pad_input(pad) } else { input };
        self.clock_bits = (self.clock() + sync.max(0.0)).to_bits();
        self.cursor_move_bits = (f32::from_bits(self.cursor_move_bits) + sync.max(0.0)).to_bits();
        self.entry_clock_bits = (self.entry_clock() + sync.max(0.0))
            .min(TRANSITION_FRAMES)
            .to_bits();
        self.view_clock_bits = (f32::from_bits(self.view_clock_bits) + sync.max(0.0)).to_bits();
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
                self.view_clock_bits = 0.0f32.to_bits();
                self.result = RESULT_RUNNING;
                self.clock_bits = 0.0f32.to_bits();
                // winFrameIn 3AB92C..3AB998 creates the top window, whose
                // Init 3AAF30 asks for its picture.
                self.top_texture_start();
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
                // CFrendDictionaryWindowManager::winRun 3ABA5C..3ABB74 runs
                // before the elements: a list that stopped in the previous
                // Run's OnPush is answered now. Result 2 creates the detail
                // (3ABA84..3ABAFC); result 1 reflects the entries and sets
                // the window's result 2 (3ABB14..3ABB30); either way the
                // list and the top window are deleted (3ABB38..3ABB6C).
                if let Some((result, character)) = self.pending_list_result.take() {
                    if result == 2 {
                        self.selected_character = Some(character);
                        self.change_view(DictionaryPhase::Detail);
                    } else {
                        self.begin_exit();
                    }
                } else if self.accepting_input() {
                    self.run_list(input, pad);
                }
            }
            DictionaryPhase::Detail | DictionaryPhase::Complete => {
                self.idle_runs = self.idle_runs.saturating_add(1);
                if self.accepting_input() {
                    self.run_detail(input);
                }
                // CDictionaryDetailWindow::Run 3AA2D0..3AA2FC: +0xEA counts
                // down and Update refills the texts at 0.
                if self.phase == DictionaryPhase::Detail && self.detail_message_delay != 0 {
                    self.detail_message_delay -= 1;
                }
                // CCampStyleWindowBase::basestate_Run USA3177C0..317808
                // calls the manager's winRun (vt+0x108) first, whose Work
                // (CFrendDictionaryWindowManager::winRun 3ABB84) takes the
                // input, and only when it answers 0 runs the manager's
                // elements (CCampWindowManager::Run 38DA10 -> each child's
                // vt+0x20), where CDictionaryDetailWindow::Run 3AA320..3AA53C
                // steps the portrait load.
                if self.phase == DictionaryPhase::Detail {
                    self.run_detail_texture(sync);
                }
            }
            DictionaryPhase::Exiting => {
                if self.clock() >= TRANSITION_FRAMES {
                    self.phase = DictionaryPhase::Finished;
                }
            }
            DictionaryPhase::Finished => {}
        }
        // CDictionaryTopWindow::Run 3AABB0, an element of the manager: it
        // runs after winRun while the top window exists.
        if matches!(
            self.phase,
            DictionaryPhase::Entering | DictionaryPhase::List | DictionaryPhase::Complete
        ) {
            self.run_top_texture(sync);
        }
    }

    /// CDictionaryTopWindow::Init 3AAF30: `+0xD4 = 1` (the constructor's
    /// 0x3E7 is overwritten), alpha 0.
    fn top_texture_start(&mut self) {
        self.top_texture_state = 1;
        self.top_texture_alpha = 0;
    }

    /// CDictionaryTopWindow::Run 3AABB0..3AADA8: state 1 asks LoadTextureFile
    /// (file 3, member 1003 or 1004 for the complete book, slot 0x26) and
    /// takes 2 when it answers 0, 0x3E7 otherwise (3AAC14..3AAC38); state 2
    /// waits for the slot, attaches it and takes 3 in the same call
    /// (3AAC40..3AACBC); state 3 adds `(u32)(16.0 * gfSyncCount)` to the
    /// byte alpha, clamps it at 0x80, colours object 1 and is ready at 0x80
    /// (3AACD0..3AADA0). The port's picture is resident when asked.
    fn run_top_texture(&mut self, sync: f32) {
        if self.top_texture_state == 1 {
            self.top_texture_state = 2;
            return;
        }
        if self.top_texture_state == 2 {
            self.top_texture_state = 3;
        }
        if self.top_texture_state != 3 {
            return;
        }
        self.top_texture_alpha = self
            .top_texture_alpha
            .wrapping_add(Self::sync_alpha_step(sync));
        if self.top_texture_alpha > 0x80 {
            self.top_texture_alpha = 0x80;
        }
        if self.top_texture_alpha == 0x80 {
            self.top_texture_state = DETAIL_TEXTURE_READY;
        }
    }

    /// `(u32)(16.0 * gfSyncCount)` as both windows convert it (3AACD0..
    /// 3AAD24, 3AA468..3AA4B8), truncated to the byte they add it to.
    fn sync_alpha_step(sync: f32) -> u8 {
        use crate::camera_runtime::r5900;
        let step = r5900::mul_register(16.0, sync);
        let step = if step >= 2_147_483_648.0 {
            (r5900::cvt_w_s(r5900::sub(step, 2_147_483_648.0)) as u32) | 0x8000_0000
        } else {
            r5900::cvt_w_s(step) as u32
        };
        step as u8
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
                // 3A9518..3A956C: result 2, SetWorking(false), OK; winRun
                // creates the detail in the next Run.
                Some(row) => {
                    self.pending_sounds.push(FriendDictionarySound::Decide);
                    self.pending_list_result = Some((2, row.character));
                    (true, false)
                }
            },
            // 3A95B8..3A95F0: result 1, SetWorking(false), Cancel.
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(FriendDictionarySound::Cancel);
                self.pending_list_result = Some((1, 0));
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
            // Work USA3AA11C..3AA124: Up/Down page only once the portrait's
            // texture is ready (+0xE4 == 0x3E7); Circle is taken whatever
            // the state (3AA0E0).
            Some(direction @ (WindowInput::Up | WindowInput::Down))
                if self.phase == DictionaryPhase::Detail
                    && known >= 2
                    && self.detail_texture_state == DETAIL_TEXTURE_READY =>
            {
                self.remove_new_state();
                if self.move_page(direction == WindowInput::Down) {
                    self.selected_character = self.rows.get(self.cursor).map(|row| row.character);
                    self.clock_bits = 0.0f32.to_bits();
                    self.pending_sounds.push(FriendDictionarySound::WindowMove);
                    // 3AA190: the next portrait loads, and ClearChangeMsg
                    // 3AA198 empties the texts until Run's Update (+0xEA 2).
                    self.detail_texture_start();
                    self.detail_message_delay = 2;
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

    /// CDictionaryDetailWindow::TextureLoadStart USA3A9FD0: state 1, alpha 0
    /// (3A9FE4..3A9FEC). Init calls it (3AAAB8), and Work after every page
    /// change (3AA190).
    fn detail_texture_start(&mut self) {
        self.detail_texture_state = 1;
        self.detail_texture_alpha = 0;
    }

    /// CDictionaryDetailWindow::Run USA3AA320..3AA53C, the portrait load.
    /// State 1 asks LoadTextureFile (3AA3A8), which answers 0 once it has
    /// queued the load (2A93F4..2A9420): state 2. State 2 waits for
    /// CPrimitiveGroup::IsTextureLoading (3AA3D8), then attaches the page and
    /// takes state 3 in the same call (3AA450..3AA468). State 3 adds
    /// `(u32)(16.0 * gfSyncCount)` to the byte alpha, clamps it at 0x80 and is
    /// ready (0x3E7) at 0x80 (3AA46C..3AA538). The port's portrait texture is
    /// resident when asked, so state 2 never waits.
    fn run_detail_texture(&mut self, sync: f32) {
        if self.detail_texture_state == 1 {
            self.detail_texture_state = 2;
            return;
        }
        if self.detail_texture_state == 2 {
            self.detail_texture_state = 3;
        }
        if self.detail_texture_state != 3 {
            return;
        }
        use crate::camera_runtime::r5900;
        let step = r5900::mul_register(16.0, sync);
        // 3AA478..3AA4B8: the unsigned conversion around 2^31.
        let step = if step >= 2_147_483_648.0 {
            (r5900::cvt_w_s(r5900::sub(step, 2_147_483_648.0)) as u32) | 0x8000_0000
        } else {
            r5900::cvt_w_s(step) as u32
        };
        self.detail_texture_alpha = self.detail_texture_alpha.wrapping_add(step as u8);
        if self.detail_texture_alpha > 0x80 {
            self.detail_texture_alpha = 0x80;
        }
        if self.detail_texture_alpha == 0x80 {
            self.detail_texture_state = DETAIL_TEXTURE_READY;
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
        let previous = self.phase;
        self.outgoing_phase = Some(self.phase);
        self.outgoing_character = self.selected_character;
        self.outgoing_clock_bits = 0.0f32.to_bits();
        self.phase = phase;
        self.clock_bits = 0.0f32.to_bits();
        self.entry_clock_bits = 0.0f32.to_bits();
        self.view_clock_bits = 0.0f32.to_bits();
        // Init 3AAAA8 runs Update itself; nothing is pending.
        self.detail_message_delay = 0;
        if phase == DictionaryPhase::Detail {
            // CDictionaryDetailWindow::Init 3AAAB8.
            self.detail_texture_start();
        }
        // winRun 3ABBA8..3ABC1C: a closed detail brings a new top window.
        if previous == DictionaryPhase::Detail && phase == DictionaryPhase::List {
            self.top_texture_start();
        }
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
            && self.pending_list_result.is_none()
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
            view_clock_bits: self.view_clock_bits,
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
            detail_message_hidden: self.detail_message_delay != 0,
            top_alpha: match self.top_texture_state {
                1 | 2 => None,
                3 => Some(self.top_texture_alpha),
                _ => Some(0x80),
            },
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/friend_dictionary_window/tests.rs"]
mod tests;
