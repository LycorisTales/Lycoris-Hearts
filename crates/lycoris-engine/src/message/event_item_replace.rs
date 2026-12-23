//! Event reward overflow lists: the incoming rewards beside the owned items,
//! and the swaps between them.
use super::window::WindowInput;
use crate::inventory::{ItemInfo, PersonalInventory, special_bank};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;
// Authored archive8 entry/exit432/434,448/450,476/478 all last9frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Incoming,
    Owned,
    ConfirmLeave,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OwnedRow {
    pub index: u32,
    pub item: u16,
    pub count: u8,
    pub releasable: bool,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Replacement {
    pub phase: Phase,
    pub incoming: [(u16, u8); 5],
    pub incoming_releasable: [bool; 5],
    pub incoming_len: u8,
    pub incoming_cursor: u8,
    #[serde_as(as = "[_; crate::inventory::TOTAL_CAPACITY]")]
    pub owned: [OwnedRow; crate::inventory::TOTAL_CAPACITY],
    pub owned_len: u8,
    pub owned_cursor: u8,
    pub owned_first: u8,
    pub scroll_from: Option<u8>,
    pub scroll_clock_bits: u32,

    pub owned_layout_reset: bool,
    /// The owned list's scroll hand: rows 0x0C..0x13 of PAF 430 travel 225.
    #[serde(default)]
    pub owned_hand: crate::world::camp_equipment::EquipmentScrollHand,
    /// Switching focus changes both list selections.
    pub focus_from_owned: bool,
    pub focus_owned: bool,
    pub focus_changed: bool,
    pub focus_clock_bits: u32,
    pub leave_yes: bool,
    pub can_leave: bool,
    pub pending_swap: Option<(u8, u32)>,
    /// The lists' exits have ended: they are destroyed this Run.
    pub finished: bool,
    /// The Run after: the replacement is gone.
    #[serde(default)]
    pub gone: bool,
    pub panel_clock_bits: u32,
    pub confirm_clock_bits: u32,
    pub exiting: bool,
    pub confirm_closing: bool,
    pub leave_after_confirm: bool,
    /// The owned list's item detail window: its item and entry clock. The
    /// incoming list's own detail (the same kind of window) shares it: only
    /// the list with the cursor can open one.
    detail: Option<(u16, u32)>,
    /// A closed detail playing its exit, with its exit clock.
    detail_exit: Option<(u16, u32)>,
    /// An earlier closed detail still playing its exit: it stays in the
    /// window manager until then, so it still counts for the Square guard.
    #[serde(default)]
    detail_exit_older: Option<(u16, u32)>,
    /// The incoming list's caution window (PAF 468/470/472, packet 69 on
    /// object 3 at pitch 28): its entry clock while it is open.
    #[serde(default)]
    caution: Option<u32>,
    /// A closed caution playing its exit 472, with its exit clock.
    #[serde(default)]
    caution_exit: Option<u32>,
    /// Where each deleted window's entry stood when it was deleted: its exit
    /// plays on from that pose. The caution, then the two closing details in
    /// `detail_exit`, `detail_exit_older` order.
    #[serde(default = "settled_entry_bits")]
    caution_entry_bits: u32,
    /// Where the answered final ask's entry, and the lists' and panels'
    /// shared entry, stood when they were deleted.
    #[serde(default = "settled_entry_bits")]
    confirm_entry_bits: u32,
    #[serde(default = "settled_entry_bits")]
    panel_entry_bits: u32,
    #[serde(default = "settled_entry_bits")]
    detail_exit_entry_bits: u32,
    #[serde(default = "settled_entry_bits")]
    detail_exit_older_entry_bits: u32,
}

fn settled_entry_bits() -> u32 {
    f32::MAX.to_bits()
}
/// The caution window's init, entry and exit PAF ids.
pub const CAUTION_PAFS: [u16; 3] = [468, 470, 472];
/// The caution window's message: packet 0x45 on object 3, line pitch 0x1C.
pub const CAUTION_PACKET: u16 = 69;
/// The detail card's exit (camp items member 8) lasts 9 frames.
const DETAIL_EXIT_FRAMES: f32 = 9.0;
impl Replacement {
    pub fn new(
        incoming: &[(u16, u8)],
        inventory: &PersonalInventory,
        table: &ItemParameters<'_>,
    ) -> io::Result<Self> {
        let mut this = Self {
            phase: Phase::Incoming,
            incoming: [(0, 0); 5],
            incoming_releasable: [false; 5],
            incoming_len: incoming.len().min(5) as u8,
            incoming_cursor: 0,
            owned: [OwnedRow::default(); crate::inventory::TOTAL_CAPACITY],
            owned_len: 0,
            owned_cursor: 0,
            owned_first: 0,
            scroll_from: None,
            scroll_clock_bits: 0,
            owned_layout_reset: false,
            owned_hand: Default::default(),
            focus_from_owned: false,
            focus_owned: false,
            focus_changed: false,
            focus_clock_bits: 0,
            leave_yes: false,
            can_leave: false,
            pending_swap: None,
            finished: false,
            gone: false,
            panel_clock_bits: 0,
            confirm_clock_bits: 0,
            exiting: false,
            confirm_closing: false,
            leave_after_confirm: false,
            detail: None,
            detail_exit: None,
            detail_exit_older: None,
            caution: None,
            caution_exit: None,
            caution_entry_bits: settled_entry_bits(),
            confirm_entry_bits: settled_entry_bits(),
            panel_entry_bits: settled_entry_bits(),
            detail_exit_entry_bits: settled_entry_bits(),
            detail_exit_older_entry_bits: settled_entry_bits(),
        };
        this.incoming[..usize::from(this.incoming_len)]
            .copy_from_slice(&incoming[..usize::from(this.incoming_len)]);
        this.refresh(inventory, table)?;
        Ok(this)
    }
    pub fn refresh(
        &mut self,
        inventory: &PersonalInventory,
        table: &ItemParameters<'_>,
    ) -> io::Result<()> {
        self.owned_len = 0;
        for (index, row) in inventory.entries().enumerate() {
            let flags = table.record(u32::from(row.item()))?.bytes()[0x15];
            if flags & 1 != 0 {
                continue;
            }
            self.owned[usize::from(self.owned_len)] = OwnedRow {
                index: index as u32,
                item: row.item(),
                count: row.quantity(),
                releasable: flags & 0x80 != 0 && !row.equipped(),
            };
            self.owned_len += 1;
        }
        self.can_leave = true;
        for (index, &(item, _)) in self.incoming[..usize::from(self.incoming_len)]
            .iter()
            .enumerate()
        {
            self.incoming_releasable[index] =
                table.record(u32::from(item))?.bytes()[0x15] & 0x80 != 0;
            self.can_leave &= self.incoming_releasable[index];
        }
        self.owned_cursor = self.owned_cursor.min(self.owned_len.saturating_sub(1));
        self.keep_owned_visible(false);
        Ok(())
    }
    /// Every live item detail window: the open one (item, entry clock)
    /// and the closing ones (item, where the entry stood when it was
    /// deleted, exit clock), oldest last.
    #[must_use]
    pub fn details(&self) -> Vec<(u16, f32, Option<f32>)> {
        self.detail
            .map(|(item, bits)| (item, f32::from_bits(bits), None))
            .into_iter()
            .chain(
                [
                    (self.detail_exit, self.detail_exit_entry_bits),
                    (self.detail_exit_older, self.detail_exit_older_entry_bits),
                ]
                .into_iter()
                .filter_map(|(exit, entry)| {
                    exit.map(|(item, bits)| {
                        (item, f32::from_bits(entry), Some(f32::from_bits(bits)))
                    })
                }),
            )
            .collect()
    }
    /// Detail windows identify as single windows and other camp windows do
    /// not, so both lists' Square guard counts the detail windows in the
    /// manager, closing ones included, and opens a new one only below 2.
    #[must_use]
    pub fn live_details(&self) -> usize {
        usize::from(self.detail.is_some())
            + usize::from(self.detail_exit.is_some())
            + usize::from(self.detail_exit_older.is_some())
    }
    /// Close the open detail (deleting it plays its exit); an earlier closing
    /// one keeps playing beside it.
    fn close_detail(&mut self) {
        if let Some((item, entry)) = self.detail.take() {
            if self.detail_exit.is_some() {
                self.detail_exit_older = self.detail_exit;
                self.detail_exit_older_entry_bits = self.detail_exit_entry_bits;
            }
            self.detail_exit = Some((item, 0f32.to_bits()));
            self.detail_exit_entry_bits = entry;
        }
    }
    /// The open detail (item, entry clock), else the closing one (item,
    /// where its entry stood when it was deleted, exit clock), for the
    /// shared detail card.
    #[must_use]
    pub fn detail(&self) -> Option<(u16, f32, Option<f32>)> {
        self.detail
            .map(|(item, bits)| (item, f32::from_bits(bits), None))
            .or_else(|| {
                self.detail_exit.map(|(item, bits)| {
                    (
                        item,
                        f32::from_bits(self.detail_exit_entry_bits),
                        Some(f32::from_bits(bits)),
                    )
                })
            })
    }
    /// The caution card: `(clock, exiting)`, the entry clock while open or
    /// the exit clock once closed.
    #[must_use]
    pub fn caution(&self) -> Option<(f32, bool)> {
        self.caution
            .map(|bits| (f32::from_bits(bits), false))
            .or_else(|| self.caution_exit.map(|bits| (f32::from_bits(bits), true)))
    }
    /// Where a closed caution's entry stood when it closed.
    #[must_use]
    pub fn caution_entry(&self) -> f32 {
        f32::from_bits(self.caution_entry_bits)
    }
    /// Where an answered final ask's entry stood when it was deleted.
    #[must_use]
    pub fn confirm_entry(&self) -> f32 {
        f32::from_bits(self.confirm_entry_bits)
    }
    /// The lists' and panels' entry clock, stopped where it stood once they
    /// are deleted.
    #[must_use]
    pub fn panel_entry(&self) -> f32 {
        if self.exiting {
            f32::from_bits(self.panel_entry_bits)
        } else {
            self.panel_clock()
        }
    }
    pub fn panel_clock(&self) -> f32 {
        f32::from_bits(self.panel_clock_bits)
    }
    pub fn confirm_clock(&self) -> f32 {
        f32::from_bits(self.confirm_clock_bits)
    }
    pub fn scroll_clock(&self) -> f32 {
        f32::from_bits(self.scroll_clock_bits)
    }
    pub fn focus_clock(&self) -> f32 {
        f32::from_bits(self.focus_clock_bits)
    }
    fn select_owned(&mut self, owned: bool) {
        if self.focus_owned != owned {
            self.focus_from_owned = self.focus_owned;
            self.focus_owned = owned;
            self.focus_changed = true;
            self.focus_clock_bits = 0;
        }
    }
    /// The draw and cursor paths consume the same authored list composition.
    /// The incoming list uses PAF 442/444 and the owned list 452/454. Each
    /// lasts five frames; the shared six-frame cursor transition gates a
    /// subsequent list switch. Reset 436 is already in the owned-selected
    /// pose, unlike entry 430/432.
    pub fn list_pafs(&self, incoming: bool) -> (u16, [Option<(u16, f32)>; 5]) {
        let base = if incoming { 446 } else { 430 };
        let reset = !incoming && self.owned_layout_reset;
        let mut tracks = [None; 5];
        let mut next = 0;
        let mut push = |id, clock| {
            tracks[next] = Some((id, clock));
            next += 1;
        };
        if !reset {
            push(base + 2, self.panel_entry());
        }
        let focus_paf = |owned| match (incoming, owned) {
            (false, true) => 442,
            (false, false) => 444,
            (true, true) => 454,
            (true, false) => 452,
        };
        if self.focus_changed {
            if reset != self.focus_from_owned {
                push(focus_paf(self.focus_from_owned), 5.0);
            }
            push(focus_paf(self.focus_owned), self.focus_clock());
        }
        if !incoming
            && !self.exiting
            && let Some(first) = self.scroll_from
        {
            push(
                if self.owned_first > first { 438 } else { 440 },
                self.scroll_clock(),
            );
        }
        if self.exiting {
            push(base + 4, self.panel_clock());
        }
        (if reset { 436 } else { base }, tracks)
    }
    /// The lists and the final ask take their pushes while their entries
    /// still play; only the cursor's move holds a push back.
    pub fn accepting_input(&self) -> bool {
        self.pending_swap.is_none() && !self.finished && !self.exiting && self.scroll_from.is_none()
    }
    fn keep_owned_visible(&mut self, animate: bool) {
        let old = self.owned_first;
        self.owned_first = self.owned_first.min(self.owned_len.saturating_sub(8));
        if self.owned_cursor < self.owned_first {
            self.owned_first = self.owned_cursor;
        }
        if self.owned_cursor >= self.owned_first + 8 {
            self.owned_first = self.owned_cursor + 1 - 8;
        }
        if animate && old != self.owned_first {
            self.scroll_from = Some(old);
            self.scroll_clock_bits = 0;
        }
    }
    pub fn advance(&mut self, sync: f32) {
        let sync = sync.max(0.0);
        self.gone |= self.finished;
        self.panel_clock_bits = (self.panel_clock() + sync).to_bits();
        // The owned list's hand shows while that list has the cursor and
        // slides in while the lists are still.
        self.owned_hand.tick(
            self.owned_len.max(1),
            self.owned_cursor,
            self.scroll_from.is_some()
                || self.panel_clock() < 9.0
                || self.focus_changed && self.focus_clock() < 5.0,
            self.focus_owned && self.phase == Phase::Owned && !self.exiting,
            sync,
        );
        if let Some((_, bits)) = &mut self.detail {
            *bits = (f32::from_bits(*bits) + sync).to_bits();
        }
        for exit in [&mut self.detail_exit, &mut self.detail_exit_older] {
            if let Some((_, bits)) = exit {
                *bits = (f32::from_bits(*bits) + sync).to_bits();
                if f32::from_bits(*bits) >= DETAIL_EXIT_FRAMES {
                    *exit = None;
                }
            }
        }
        // The caution's exit runs until its member ends; the drawer reads
        // PAF 472's own duration.
        for bits in [&mut self.caution, &mut self.caution_exit]
            .into_iter()
            .flatten()
        {
            *bits = (f32::from_bits(*bits) + sync).to_bits();
        }
        // A list switch queues behind the lists' entry.
        if !self.exiting && self.focus_changed && self.panel_clock() >= 9.0 {
            self.focus_clock_bits = (self.focus_clock() + sync).min(5.0).to_bits();
        }
        if self.scroll_from.is_some() {
            self.scroll_clock_bits = (self.scroll_clock() + sync).to_bits();
            // PAF 438/440 are installed; both authored tracks last 9.
            if self.scroll_clock() >= 9.0 {
                self.scroll_from = None;
                self.owned_layout_reset = true;
            }
        }
        if self.exiting && self.panel_clock() >= 9.0 {
            self.finished = true;
        }
        // The final ask window's entry 476 and, once answered, its exit 478,
        // which only draws: the list has already taken the answer.
        if self.phase == Phase::ConfirmLeave || self.confirm_closing {
            self.confirm_clock_bits = (self.confirm_clock() + sync).to_bits();
            if self.confirm_closing && self.confirm_clock() >= 9.0 {
                self.confirm_closing = false;
            }
        }
    }
    /// The incoming list's End stop opens the final ask window, which starts
    /// with the cursor on point 1, the answer that leaves (point 1 is
    /// result 1).
    fn open_confirmation(&mut self) {
        self.phase = Phase::ConfirmLeave;
        self.confirm_clock_bits = 0;
        self.confirm_closing = false;
        self.leave_yes = true;
    }
    /// The ask window's answer only clears the child's working byte, and the
    /// incoming list acts on it in its next call: result 1 stops the list
    /// with result 2, anything else puts the cursor back on the End stop;
    /// either way deleting the child only starts its exit 478, which plays
    /// out beside the list.
    fn close_confirmation(&mut self, leave: bool) {
        self.confirm_closing = true;
        self.confirm_entry_bits = self.confirm_clock_bits;
        self.confirm_clock_bits = 0;
        self.leave_after_confirm = leave;
        self.phase = Phase::Incoming;
        self.incoming_cursor = self.incoming_len;
        if leave {
            self.exiting = true;
            self.panel_entry_bits = self.panel_clock_bits;
            self.panel_clock_bits = 0;
        }
    }
    pub fn input(&mut self, input: WindowInput) {
        self.input_with_pad(input, u16::MAX);
    }
    /// One semantic press: `pressed` gives only the directions' freshness and
    /// a tab stands for a fresh L2/R2 (the viewer's page keys).
    pub fn input_with_pad(&mut self, input: WindowInput, pressed: u16) -> Option<u32> {
        self.input_with_pads(Some(input), (pressed & 0x00f0, 0))
            .first()
            .copied()
    }
    /// Both lists read the cursor's press word; the common cursor permits
    /// endpoint wrapping on a new directional press only. `pad` is
    /// the cursor's (new-press, repeat) pair, which pages the owned list.
    /// Returns the bank-0 sounds in order (a warning confirm can precede a page).
    pub fn input_with_pads(&mut self, input: Option<WindowInput>, pad: (u16, u16)) -> Vec<u32> {
        let (input, (pressed, repeated)) = super::list_navigation::tab_as_page(input, pad);
        if !self.accepting_input() {
            return Vec::new();
        }
        let before = (
            self.phase,
            self.incoming_cursor,
            self.owned_cursor,
            self.leave_yes,
        );
        if self.phase == Phase::Owned {
            // An open detail takes the press. Every fresh button except R3
            // closes it, silently, and releases the cursor.
            if self.detail.is_some() {
                if pressed & 0xfffb != 0 {
                    self.close_detail();
                }
                return Vec::new();
            }
            return self.input_owned(input, pressed, repeated, before);
        }
        if self.phase == Phase::Incoming {
            // In the incoming list an open detail takes the press; every fresh
            // button except R3 closes it, releases the cursor and plays OK.
            if self.detail.is_some() {
                if pressed & 0xfffb != 0 {
                    self.close_detail();
                    return vec![1];
                }
                return Vec::new();
            }
            // An open caution closes on confirm or cancel, releases the cursor
            // and plays OK.
            if let Some(entry) = self.caution {
                if pressed & (crate::pad::confirm_button() | crate::pad::cancel_button()) != 0 {
                    self.caution = None;
                    self.caution_entry_bits = entry;
                    self.caution_exit = Some(0f32.to_bits());
                    return vec![1];
                }
                return Vec::new();
            }
            // Square, tested after confirm and before cancel: on the End stop it
            // warns; on a reward whose item is not 0 it opens the item detail,
            // holds the cursor and plays OK. The rows' item table is read for
            // index <= count.
            if pressed & crate::pad::confirm_button() == 0 && pressed & crate::pad::SQUARE != 0 {
                if self.incoming_cursor >= self.incoming_len {
                    return vec![3];
                }
                if self.live_details() >= 2 {
                    return Vec::new();
                }
                let item = self.incoming[usize::from(self.incoming_cursor)].0;
                if item != 0 {
                    self.detail = Some((item, 0f32.to_bits()));
                    return vec![1];
                }
                return Vec::new();
            }
        }
        let Some(input) = input else {
            return Vec::new();
        };
        let mut sound = None;
        match self.phase {
            Phase::Incoming => match input {
                WindowInput::Up => {
                    self.incoming_cursor = if self.incoming_cursor == 0 {
                        self.incoming_len
                    } else {
                        self.incoming_cursor - 1
                    }
                }
                WindowInput::Down => {
                    self.incoming_cursor = (self.incoming_cursor + 1) % (self.incoming_len + 1)
                }
                WindowInput::Confirm if self.incoming_cursor < self.incoming_len => {
                    self.phase = Phase::Owned;
                    self.select_owned(true);
                    sound = Some(1);
                }
                // Cancel away from the End stop (point 6) only jumps the
                // cursor to it, with the Cancel sound.
                WindowInput::Cancel if self.incoming_cursor < self.incoming_len => {
                    self.incoming_cursor = self.incoming_len;
                    sound = Some(2);
                }
                // On the End stop confirm and cancel do the same. When the list
                // may end, the ask window opens with the OK sound.
                WindowInput::Confirm | WindowInput::Cancel if self.can_leave => {
                    self.open_confirmation();
                    sound = Some(1);
                }
                // Otherwise the caution window opens, holds the cursor and
                // plays the Warning sound.
                WindowInput::Confirm | WindowInput::Cancel => {
                    self.caution = Some(0f32.to_bits());
                    self.caution_exit = None;
                    sound = Some(3);
                }
                _ => {}
            },
            Phase::Owned => unreachable!("owned input runs in input_owned"),
            Phase::ConfirmLeave => match input {
                WindowInput::Up | WindowInput::Down => self.leave_yes = !self.leave_yes,
                WindowInput::Cancel => {
                    self.close_confirmation(false);
                    sound = Some(2);
                }
                WindowInput::Confirm => {
                    self.close_confirmation(self.leave_yes);
                    sound = Some(1);
                }
                _ => {}
            },
        }
        let after = (
            self.phase,
            self.incoming_cursor,
            self.owned_cursor,
            self.leave_yes,
        );
        sound
            .or_else(|| (before != after).then_some(0))
            .into_iter()
            .collect()
    }
    /// The owned list's press handling is an else-if chain on the new press:
    /// confirm, cancel and Square return before the fits guard and L2/R2. Past
    /// eight rows the camp scroll pages, and the camp cursor pages on the
    /// repeat word after the press; the scroll's end plays reset 436. An
    /// accepted confirm and cancel stop the window; a warning confirm keeps the
    /// page.
    fn input_owned(
        &mut self,
        input: Option<WindowInput>,
        pressed: u16,
        repeated: u16,
        before: (Phase, u8, u8, bool),
    ) -> Vec<u32> {
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        let count = usize::from(self.owned_len);
        let bound = count > 8;
        let slot = usize::from(self.owned_cursor.saturating_sub(self.owned_first));
        let page = if scroll_edge(bound, input, slot, 8) {
            None
        } else {
            shoulder_page_bound(bound, pressed, repeated)
        };
        let mut sounds = Vec::new();
        let (pushed, kept) = match input {
            // A page takes the frame's directions.
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
            Some(button @ (WindowInput::Up | WindowInput::Down)) if self.owned_len != 0 => {
                let down = button == WindowInput::Down;
                let end = self.owned_len - 1;
                let boundary = if down {
                    self.owned_cursor == end
                } else {
                    self.owned_cursor == 0
                };
                let fresh = pressed & if down { 0x40 } else { 0x10 } != 0;
                if !boundary {
                    self.owned_cursor = if down {
                        self.owned_cursor + 1
                    } else {
                        self.owned_cursor - 1
                    };
                } else if self.owned_len <= 8 || fresh {
                    self.owned_cursor = if down { 0 } else { end };
                }
                self.keep_owned_visible(!boundary);
                (false, true)
            }
            Some(WindowInput::Confirm) if self.owned_len != 0 => {
                let row = self.owned[usize::from(self.owned_cursor)];
                if row.releasable {
                    self.pending_swap = Some((self.incoming_cursor, row.index));
                    sounds.push(1);
                    (true, false)
                } else {
                    sounds.push(3);
                    (true, true)
                }
            }
            // An index at or past the count warns; an empty list keeps one
            // cursor point.
            Some(WindowInput::Confirm) => {
                sounds.push(3);
                (true, true)
            }
            Some(WindowInput::Cancel) => {
                self.phase = Phase::Incoming;
                self.select_owned(false);
                sounds.push(2);
                (true, false)
            }
            // Square: a nonzero item at the cursor opens the item detail,
            // holds the cursor and plays sound 1. The guard is
            // `index <= count`, so the row one past the list reads as empty.
            // With two detail windows already in the manager the Square
            // returns silently.
            _ if pressed & crate::pad::SQUARE != 0 && self.live_details() >= 2 => (true, true),
            _ if pressed & crate::pad::SQUARE != 0 => {
                let item = self
                    .owned
                    .get(usize::from(self.owned_cursor))
                    .filter(|_| self.owned_cursor <= self.owned_len)
                    .map_or(0, |row| row.item);
                if item != 0 {
                    self.detail = Some((item, 0f32.to_bits()));
                    sounds.push(1);
                }
                (true, false)
            }
            _ => (false, true),
        };
        let after = (
            self.phase,
            self.incoming_cursor,
            self.owned_cursor,
            self.leave_yes,
        );
        if sounds.is_empty() && before != after {
            sounds.push(0);
        }
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && let Some((first, cursor)) = super::list_navigation::scroll_page(
                usize::from(self.owned_first),
                usize::from(self.owned_cursor),
                count,
                8,
                next,
                fresh,
            )
        {
            self.owned_first = first as u8;
            self.owned_cursor = cursor as u8;
            self.owned_layout_reset |= bound;
            sounds.push(0);
        }
        sounds
    }
    pub fn apply_pending(
        &mut self,
        inventory: &mut PersonalInventory,
        table: &ItemParameters<'_>,
    ) -> io::Result<bool> {
        let Some((incoming, index)) = self.pending_swap.take() else {
            return Ok(false);
        };
        // The owned list's data reset binds its hand again.
        self.owned_hand.rebind(225);
        let (item, count) = self.incoming[usize::from(incoming)];
        let Some(displaced) = swap(
            inventory,
            table,
            index,
            ItemInfo([item as u8, (item >> 8) as u8, count, 0]),
        )?
        else {
            return Ok(false);
        };
        self.incoming[usize::from(incoming)] = (displaced.item(), displaced.quantity());
        self.refresh(inventory, table)?;
        self.phase = Phase::Incoming;
        self.select_owned(false);
        Ok(true)
    }
}
/// The item change forbids either special bank and existing stackable IDs.
/// The list additionally checks that the item can be released before
/// requesting this swap.
pub fn swap(
    inventory: &mut PersonalInventory,
    table: &ItemParameters<'_>,
    index: u32,
    incoming: ItemInfo,
) -> io::Result<Option<ItemInfo>> {
    let Some(old) = inventory.get(index).copied() else {
        return Ok(None);
    };
    let flags = table.record(u32::from(old.item()))?.bytes()[0x15];
    if flags & 1 != 0
        || flags & 0x80 == 0
        || old.equipped()
        || special_bank(table, u32::from(incoming.item()))?
    {
        return Ok(None);
    }
    if table.record(u32::from(incoming.item()))?.bytes()[0x16] & 0x10 == 0
        && inventory.search(u32::from(incoming.item()), 0).is_some()
    {
        return Ok(None);
    }
    *inventory.get_mut(index).unwrap() = incoming;
    Ok(Some(old))
}

#[cfg(test)]
#[path = "../../tests/unit/message/event_item_replace/tests.rs"]
mod tests;
