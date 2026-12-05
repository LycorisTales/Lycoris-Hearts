use super::window::WindowInput;
use crate::flags::EventFlags;

pub const VISIBLE_ROWS: usize = 10;
pub const MISSION_MESSAGE_DATA: u16 = 1;
pub const MISSION_FLAG_BASE: u32 = 7500;
pub const LIST_TRANSITION: f32 = 9.0;
pub const MODAL_TRANSITION: f32 = 11.0;
/// The list's scroll end PAF 276: one frame.
pub const SCROLL_END_FRAMES: f32 = 1.0;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissionRow {
    pub mission: u8,
    pub status: u8,
}
#[must_use]
pub fn rows(flags: &EventFlags) -> Vec<MissionRow> {
    let mut rows = (1u8..=50)
        .filter_map(|mission| {
            let first = MISSION_FLAG_BASE + 2 * u32::from(mission - 1);
            let status = u8::from(flags.get(first)) | (u8::from(flags.get(first + 1)) << 1);
            (status != 0).then_some(MissionRow { mission, status })
        })
        .collect::<Vec<_>>();
    // The ascending shell sort swaps when the later unsigned key is smaller.
    rows.sort_by_key(|row| (u32::from(row.status) << 16) | u32::from(row.mission - 1));
    rows
}

#[must_use]
pub fn ongoing_count(rows: &[MissionRow]) -> u32 {
    rows.iter()
        .filter(|row| row.mission < 50 && row.status == 1)
        .count() as u32
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MissionPhase {
    Waiting,
    Entering,
    Active,
    Exiting,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MissionFocus {
    List,
    TakeAsk,
    EndAsk,
    CurrentDetail,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissionSnapshot {
    pub rows: Vec<MissionRow>,
    pub cursor: usize,
    pub first: usize,
    pub current_mission: u8,
    pub selected_mission: Option<u8>,
    pub phase: MissionPhase,
    pub focus: MissionFocus,
    pub yes: bool,
    pub scroll_from: Option<usize>,
    pub outgoing_focus: Option<MissionFocus>,
    pub outgoing_mission: Option<u8>,
    pub outgoing_yes: bool,
    clock_bits: u32,
    focus_clock_bits: u32,
    scroll_clock_bits: u32,
    outgoing_clock_bits: u32,
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    #[serde(default)]
    exit_scroll_end_bits: Option<u32>,
    #[serde(default = "mission_hand")]
    pub hand: crate::world::camp_equipment::EquipmentScrollHand,
}
/// The list's scroll hand: rows 0x0E..0x17 of the list PAF 270 travel 288.
fn mission_hand() -> crate::world::camp_equipment::EquipmentScrollHand {
    crate::world::camp_equipment::EquipmentScrollHand::with_span(288)
}
/// An entry clock past its end: the window stands settled.
fn settled_entry_bits() -> u32 {
    f32::MAX.to_bits()
}
impl MissionSnapshot {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn focus_clock(&self) -> f32 {
        f32::from_bits(self.focus_clock_bits)
    }
    #[must_use]
    pub fn scroll_clock(&self) -> f32 {
        f32::from_bits(self.scroll_clock_bits)
    }
    #[must_use]
    pub fn outgoing_clock(&self) -> f32 {
        f32::from_bits(self.outgoing_clock_bits)
    }
    /// Where the focused window's entry (the list's, else the modal's) stood
    /// when the windows were deleted.
    #[must_use]
    pub fn exit_entry(&self) -> f32 {
        f32::from_bits(self.exit_entry_bits)
    }
    /// After a frame-out during a held scroll, the list's end PAF clock.
    #[must_use]
    pub fn exit_scroll_end(&self) -> Option<f32> {
        self.exit_scroll_end_bits.map(f32::from_bits)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissionWindow {
    pub rows: Vec<MissionRow>,
    pub cursor: usize,
    pub first: usize,
    pub current_mission: u8,
    pub phase: MissionPhase,
    pub focus: MissionFocus,
    pub yes: bool,
    pub result: i32,
    ongoing: u32,
    clock_bits: u32,
    focus_clock_bits: u32,
    detail_dwell_bits: u32,
    pending_mission: Option<u32>,
    suspended: bool,
    visible: bool,
    scroll_from: Option<usize>,
    scroll_clock_bits: u32,
    outgoing_focus: Option<MissionFocus>,
    outgoing_clock_bits: u32,
    outgoing_mission: Option<u8>,
    outgoing_yes: bool,
    pending_sounds: Vec<u16>,
    /// The list's answer (1 or 2): set in the element pass of the Run the ask
    /// stops, and published as the window's result by the next Run's manager
    /// step, which runs before the elements.
    #[serde(default)]
    pending_result: Option<i32>,
    /// The focused window's entry clock when the windows were deleted: its
    /// exit plays on from that pose.
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    /// The manager's calls on its cursor.
    #[serde(default)]
    pub cursor_calls: crate::cursor_orbit::CursorCalls,
    /// The frame-out has run since the frame-in.
    #[serde(default)]
    framed_out: bool,
    /// A frame-out during a held scroll: the list's scroll end PAF plays once
    /// its exit has ended, before it is destroyed. Its clock as bits.
    #[serde(default)]
    exit_scroll_end_bits: Option<u32>,
    #[serde(default = "mission_hand")]
    hand: crate::world::camp_equipment::EquipmentScrollHand,
}
impl Default for MissionWindow {
    fn default() -> Self {
        Self {
            hand: mission_hand(),
            rows: Vec::new(),
            cursor: 0,
            first: 0,
            current_mission: 0,
            phase: MissionPhase::Waiting,
            focus: MissionFocus::List,
            yes: true,
            result: -1,
            ongoing: 0,
            clock_bits: 0,
            focus_clock_bits: 0,
            detail_dwell_bits: 0,
            pending_mission: None,
            suspended: false,
            visible: true,
            scroll_from: None,
            scroll_clock_bits: 0,
            outgoing_focus: None,
            outgoing_clock_bits: 0,
            outgoing_mission: None,
            outgoing_yes: true,
            pending_sounds: Vec::new(),
            pending_result: None,
            exit_entry_bits: settled_entry_bits(),
            cursor_calls: crate::cursor_orbit::CursorCalls::default(),
            framed_out: false,
            exit_scroll_end_bits: None,
        }
    }
}
impl MissionWindow {
    pub fn set_session(&mut self, rows: &[MissionRow], current_mission: u32) {
        self.ongoing = ongoing_count(rows);
        if !matches!(self.phase, MissionPhase::Waiting | MissionPhase::Finished) {
            return;
        }
        self.rows = rows.to_vec();
        self.current_mission = u8::try_from(current_mission)
            .ok()
            .filter(|n| (1..=50).contains(n))
            .unwrap_or(0);
    }
    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.visible = true,
            4 => self.visible = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 if matches!(self.phase, MissionPhase::Waiting | MissionPhase::Finished) => {
                self.cursor_calls.create();
                self.hand = mission_hand();
                self.framed_out = false;
                self.exit_scroll_end_bits = None;
                self.pending_sounds.push(15);
                self.phase = MissionPhase::Entering;
                self.clock_bits = 0;
                self.focus_clock_bits = 0;
                self.result = 0;
                self.pending_result = None;
                self.cursor = 0;
                self.first = 0;
                self.yes = true;
                self.scroll_from = None;
                self.outgoing_focus = None;
                self.focus = if self.current_mission == 0 {
                    MissionFocus::List
                } else {
                    MissionFocus::CurrentDetail
                };
                self.detail_dwell_bits = 60.0f32.to_bits();
            }
            12 => self.frame_out(),
            2 | 5 | 6 | 7 | 10 | 11 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }
    /// The frame-out deletes the live windows and the cursor, once.
    fn frame_out(&mut self) {
        if self.framed_out || self.phase == MissionPhase::Waiting {
            return;
        }
        self.framed_out = true;
        self.delete_windows();
        self.cursor_calls.delete();
    }
    fn delete_windows(&mut self) {
        if matches!(self.phase, MissionPhase::Entering | MissionPhase::Active) {
            // Deleted mid-entry, the focused window stops where it stands.
            self.exit_entry_bits = if self.phase == MissionPhase::Entering {
                self.clock_bits
            } else if matches!(self.focus, MissionFocus::TakeAsk | MissionFocus::EndAsk) {
                self.focus_clock_bits
            } else {
                settled_entry_bits()
            };
            self.phase = MissionPhase::Exiting;
            self.clock_bits = 0;
        }
    }
    fn open_focus(&mut self, focus: MissionFocus) {
        if focus == MissionFocus::List && self.focus != MissionFocus::List {
            self.outgoing_focus = Some(self.focus);
            self.outgoing_clock_bits = 0;
            self.outgoing_mission = self.rows.get(self.cursor).map(|r| r.mission);
            self.outgoing_yes = self.yes;
        }
        self.focus = focus;
        self.focus_clock_bits = 0;
        self.yes = true;
    }
    fn keep_visible(&mut self, animate: bool) {
        let old = self.first;
        if self.cursor < self.first {
            self.first = self.cursor;
        }
        if self.cursor >= self.first + VISIBLE_ROWS {
            self.first = self.cursor + 1 - VISIBLE_ROWS;
        }
        if animate && old != self.first {
            self.scroll_from = Some(old);
            self.scroll_clock_bits = 0;
        }
    }
    /// The mission list's push handler is an else-if chain on the new press:
    /// confirm and cancel return before the fits guard and L2/R2. Past ten rows
    /// the cursor points bind a scroll and the camp cursor pages on the repeat
    /// word after the push, unless confirm/cancel opened an ask window (whose
    /// cursor points take the cursor). A warning-only confirm keeps the page.
    fn run_list(&mut self, input: Option<WindowInput>, (pressed, repeated): (u16, u16)) {
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        let bound = self.rows.len() > VISIBLE_ROWS;
        let slot = self.cursor.saturating_sub(self.first);
        let page = if scroll_edge(bound, input, slot, VISIBLE_ROWS) {
            None
        } else {
            shoulder_page_bound(bound, pressed, repeated)
        };
        let (pushed, kept) = match input {
            // A page takes the Run's directions.
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
            Some(WindowInput::Up) => {
                let old = self.cursor;
                // Up to ten rows link the last point back to the first, so
                // the cursor wraps.
                self.cursor = if !bound && self.cursor == 0 {
                    self.rows.len().saturating_sub(1)
                } else {
                    self.cursor.saturating_sub(1)
                };
                self.keep_visible(true);
                if self.cursor != old {
                    self.pending_sounds.push(0);
                }
                (false, true)
            }
            Some(WindowInput::Down) => {
                let old = self.cursor;
                self.cursor = if !bound && self.cursor + 1 >= self.rows.len() {
                    0
                } else {
                    (self.cursor + 1).min(self.rows.len().saturating_sub(1))
                };
                self.keep_visible(true);
                if self.cursor != old {
                    self.pending_sounds.push(0);
                }
                (false, true)
            }
            Some(WindowInput::Confirm)
                if self
                    .rows
                    .get(self.cursor)
                    .is_some_and(|row| row.status == 1) =>
            {
                self.pending_sounds.push(1);
                self.open_focus(MissionFocus::TakeAsk);
                (true, false)
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(3);
                (true, true)
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(2);
                self.open_focus(MissionFocus::EndAsk);
                (true, false)
            }
            _ => (false, true),
        };
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && let Some((first, cursor)) = super::list_navigation::scroll_page(
                self.first,
                self.cursor,
                self.rows.len(),
                VISIBLE_ROWS,
                next,
                fresh,
            )
        {
            self.first = first;
            self.cursor = cursor;
            self.pending_sounds.push(0);
        }
    }
    /// A semantic tab stands for a fresh L2/R2 (the viewer's page keys).
    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) {
        self.run_with_pad(sync, input, (0, 0));
    }

    /// What this Run's real pad words do. The detail reads only new-press
    /// confirm. The list and the ask windows go through the camp cursor (repeat
    /// and new-press words; a new button in 0xFF0F drops the directions),
    /// whose push handlers test new-press confirm before cancel; the cursor
    /// then moves on repeat Up, else Down. L2/R2 stay with `pad` itself.
    #[must_use]
    pub fn pad_input(&self, (pressed, repeated): (u16, u16)) -> Option<WindowInput> {
        if self.focus == MissionFocus::CurrentDetail {
            (pressed & crate::pad::confirm_button() != 0).then_some(WindowInput::Confirm)
        } else {
            crate::world::pad::window_input_from_words(pressed, repeated, None)
        }
    }

    /// `pad` is the Run's (new-press, repeat) pair,
    /// which the window reads itself and never consumes (L2/R2 page from it
    /// too). When the words are not both zero they alone decide, so the
    /// semantic input the session derived from the same press cannot act a
    /// second time; `input` is the queued or policy press, used only when
    /// the words are idle.
    pub fn run_with_pad(&mut self, sync: f32, input: Option<WindowInput>, pad: (u16, u16)) {
        if self.suspended {
            return;
        }
        let input = if pad == (0, 0) {
            input
        } else {
            self.pad_input(pad)
        };
        let (input, pad) = super::list_navigation::tab_as_page(input, pad);
        let sync = sync.max(0.0);
        // The hand shows while the list has the focus and slides in while the
        // list is still.
        self.hand.tick(
            u8::try_from(self.rows.len()).unwrap_or(u8::MAX),
            u8::try_from(self.cursor).unwrap_or(u8::MAX),
            self.phase != MissionPhase::Active || self.scroll_from.is_some(),
            self.phase == MissionPhase::Active && self.focus == MissionFocus::List,
            sync,
        );
        match self.phase {
            MissionPhase::Entering | MissionPhase::Exiting => {
                self.clock_bits = (f32::from_bits(self.clock_bits) + sync).to_bits();
                let duration = if self.focus == MissionFocus::List {
                    LIST_TRANSITION
                } else {
                    MODAL_TRANSITION
                };
                // A declined ask was deleted on its own: its exit plays on, and
                // the windows end once every exit has played.
                let departing = self.phase == MissionPhase::Exiting && self.tick_outgoing(sync);
                if let Some(bits) = &mut self.exit_scroll_end_bits {
                    *bits = (f32::from_bits(*bits) + sync).to_bits();
                }
                // Deleted while the cursor held its scroll, the list ends the
                // scroll once its exit has played and plays its end PAF.
                if self.phase == MissionPhase::Exiting
                    && f32::from_bits(self.clock_bits) >= duration
                    && self.focus == MissionFocus::List
                    && self.scroll_from.take().is_some()
                {
                    self.exit_scroll_end_bits = Some(0.0f32.to_bits());
                }
                let scroll_end = self
                    .exit_scroll_end()
                    .is_some_and(|clock| clock < SCROLL_END_FRAMES);
                if f32::from_bits(self.clock_bits) >= duration && !departing && !scroll_end {
                    self.phase = if self.phase == MissionPhase::Entering {
                        MissionPhase::Active
                    } else {
                        MissionPhase::Finished
                    };
                    // The exit clock runs on past the end.
                    if self.phase == MissionPhase::Active {
                        self.clock_bits = 0;
                    }
                    if self.phase == MissionPhase::Finished {
                        self.result = -1;
                    }
                }
            }
            // Counted on so a cursor sees the Run its window was destroyed.
            MissionPhase::Finished => {
                self.clock_bits = (f32::from_bits(self.clock_bits) + sync).to_bits();
            }
            MissionPhase::Active => {
                if let Some(result) = self.pending_result.take() {
                    self.result = result;
                    return;
                }
                if self.result != 0 {
                    return;
                }
                self.tick_outgoing(sync);
                if self.scroll_from.is_some() {
                    self.scroll_clock_bits =
                        (f32::from_bits(self.scroll_clock_bits) + sync).to_bits();
                    if f32::from_bits(self.scroll_clock_bits) < LIST_TRANSITION {
                        return;
                    }
                    self.scroll_from = None;
                }
                self.focus_clock_bits = (f32::from_bits(self.focus_clock_bits) + sync).to_bits();
                if self.focus == MissionFocus::CurrentDetail {
                    let dwell = f32::from_bits(self.detail_dwell_bits) - sync;
                    self.detail_dwell_bits = dwell.to_bits();
                    // The dwell test is strictly < 0, then the confirm edge.
                    // The manager deletes the detail; the cursor stays.
                    if dwell < 0.0 && input == Some(WindowInput::Confirm) {
                        self.delete_windows();
                    }
                    return;
                }
                if self.focus != MissionFocus::List
                    && f32::from_bits(self.focus_clock_bits) < MODAL_TRANSITION
                {
                    return;
                }
                match self.focus {
                    MissionFocus::List => self.run_list(input, pad),
                    MissionFocus::TakeAsk | MissionFocus::EndAsk => match input {
                        Some(WindowInput::Up) => {
                            if !self.yes {
                                self.yes = true;
                                self.pending_sounds.push(0);
                            }
                        }
                        Some(WindowInput::Down) => {
                            if self.yes {
                                self.yes = false;
                                self.pending_sounds.push(0);
                            }
                        }
                        Some(choice @ (WindowInput::Confirm | WindowInput::Cancel)) => {
                            self.pending_sounds.push(if choice == WindowInput::Confirm {
                                1
                            } else {
                                2
                            });
                            let accept = if choice == WindowInput::Cancel {
                                self.focus == MissionFocus::EndAsk
                            } else {
                                self.yes
                            };
                            if accept {
                                if self.focus == MissionFocus::TakeAsk {
                                    if let Some(row) = self.rows.get(self.cursor) {
                                        self.pending_mission = Some(u32::from(row.mission));
                                        self.pending_result = Some(1);
                                    }
                                } else {
                                    self.pending_result = Some(2);
                                }
                            } else {
                                self.open_focus(MissionFocus::List);
                            }
                        }
                        _ => {}
                    },
                    MissionFocus::CurrentDetail => {}
                }
            }
            _ => {}
        }
    }
    /// Plays a declined ask's exit on; true while it still plays.
    fn tick_outgoing(&mut self, sync: f32) -> bool {
        if self.outgoing_focus.is_some() {
            self.outgoing_clock_bits = (f32::from_bits(self.outgoing_clock_bits) + sync).to_bits();
            if f32::from_bits(self.outgoing_clock_bits) >= MODAL_TRANSITION {
                self.outgoing_focus = None;
            }
        }
        self.outgoing_focus.is_some()
    }
    pub fn take_mission_change(&mut self) -> Option<u32> {
        self.pending_mission.take()
    }
    /// Drain the bank-0 KEEPSE ids emitted since the previous drain.
    pub fn take_sounds(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.pending_sounds)
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        self.visible as i32 | ((self.suspended as i32) << 1)
    }
    #[must_use]
    pub fn index_number(&self) -> u32 {
        self.ongoing
    }
    #[must_use]
    pub fn accepting_input(&self) -> bool {
        !self.suspended
            && self.result == 0
            && self.pending_result.is_none()
            && self.phase == MissionPhase::Active
            && self.scroll_from.is_none()
            && (self.focus == MissionFocus::List
                || f32::from_bits(self.focus_clock_bits) >= MODAL_TRANSITION)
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
    #[must_use]
    pub const fn visible(&self) -> bool {
        self.visible
    }
    #[must_use]
    pub fn snapshot(&self) -> Option<MissionSnapshot> {
        (self.visible && !matches!(self.phase, MissionPhase::Waiting | MissionPhase::Finished))
            .then(|| self.state_snapshot())
    }
    /// The live state whatever the phase.
    #[must_use]
    pub fn state_snapshot(&self) -> MissionSnapshot {
        MissionSnapshot {
            rows: self.rows.clone(),
            cursor: self.cursor,
            first: self.first,
            current_mission: self.current_mission,
            selected_mission: self.rows.get(self.cursor).map(|r| r.mission),
            phase: self.phase,
            focus: self.focus,
            yes: self.yes,
            clock_bits: self.clock_bits,
            focus_clock_bits: self.focus_clock_bits,
            scroll_from: self.scroll_from,
            scroll_clock_bits: self.scroll_clock_bits,
            outgoing_focus: self.outgoing_focus,
            outgoing_clock_bits: self.outgoing_clock_bits,
            outgoing_mission: self.outgoing_mission,
            outgoing_yes: self.outgoing_yes,
            exit_entry_bits: self.exit_entry_bits,
            exit_scroll_end_bits: self.exit_scroll_end_bits,
            hand: self.hand,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/mission_window/tests.rs"]
mod tests;
