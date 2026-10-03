use super::window::{WindowInput, WindowParam};
use crate::pad::{CIRCLE, CROSS, SQUARE};

pub const VISIBLE_ROWS: usize = 8;
pub const SHOP_TRANSITION_FRAMES: f32 = 9.0;
pub const COMMON_TRANSITION_FRAMES: f32 = 11.0;
pub const RESULT_LOADING: i32 = -1;
pub const RESULT_IDLE: i32 = 0;
pub const RESULT_END: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelectKind {
    Bookshelf,
    Library,
    Gramophone,
    Present,
    Shop,
    Invalid,
}

impl ItemSelectKind {
    #[must_use]
    pub const fn from_subtype(subtype: u8) -> Self {
        match subtype {
            0 | 1 => Self::Bookshelf,
            2 | 3 => Self::Library,
            4..=6 => Self::Gramophone,
            7 => Self::Present,
            8 | 9 => Self::Shop,
            _ => Self::Invalid,
        }
    }

    #[must_use]
    pub const fn required_item_kind(self) -> Option<u8> {
        match self {
            Self::Bookshelf | Self::Library => Some(4),
            Self::Gramophone => Some(5),
            Self::Present | Self::Shop | Self::Invalid => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelectPhase {
    WaitingParameter,
    Entering,
    Active,
    Exiting,
    Finished,
    /// Manager published its result; the authored caller owns message12.
    Decided,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelectFocus {
    List,
    Quantity,
    Confirm,
    Equip,
    /// Present's separate Continue/Cancel child (USA399460..3995C8).
    Leave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildResult {
    Confirm(bool),
    Leave(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemSelectRow {
    pub item: u16,
    pub count: u8,
    /// Native Shop row +8; independent of merchant possession quantity.
    pub maximum_quantity: u8,

    pub source_slot: u32,
    pub kind: u8,
    pub price: u32,
    pub owned: u16,
    /// Native Shop row +0x14 controls its collection marker sprite.
    pub owned_marker: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelectAction {
    /// USA399010 consumes the donor's selected item; it does not add it to
    /// the recipient's possession inventory.
    Gift {
        from: u16,
        to: u16,
        item: u16,
        source_slot: u32,
    },
    PlayRecord {
        item: Option<u16>,
    },
    Transfer {
        from: u16,
        to: u16,
        item: u16,
        count: u8,
        source_slot: u32,
    },
    Shop {
        buyer: u16,
        seller: u16,
        player: u16,
        buying: bool,
        item: u16,
        count: u8,
        unit_price: u32,
        source_slot: u32,
    },
    Equip {
        player: u16,
        item: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSelectSound {
    Cursor,
    Decide,
    Cancel,
    Warning,
    MoneyUp,
    MoneyDown,
}

/// Values belong to the dismissed card, even after the transaction updates inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemSelectModalValues {
    pub closing_quantity: bool,
    pub visible_row: usize,
    pub quantity: u8,
    pub unit_price: u32,
    pub money: i64,
}

/// The shop's read-only CCampDtlCmtWinBase child retains its selected item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemSelectDetail {
    pub item: u16,
    clock_bits: u32,
}

impl ItemSelectDetail {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSelectSnapshot {
    pub shown: bool,
    pub suspended: bool,
    pub kind: ItemSelectKind,
    pub subtype: u8,
    pub variant: u8,
    pub characters: [u16; 2],
    pub phase: ItemSelectPhase,
    phase_clock_bits: u32,
    focus_clock_bits: u32,
    pub focus: ItemSelectFocus,
    pub outgoing_focus: Option<ItemSelectFocus>,
    pub outgoing_values: Option<ItemSelectModalValues>,
    outgoing_focus_clock_bits: u32,
    pub detail: Option<ItemSelectDetail>,
    pub detail_exit: Option<ItemSelectDetail>,
    pub cursor: usize,
    pub first: usize,
    pub rows: Vec<ItemSelectRow>,
    pub quantity: u8,
    pub confirm_yes: bool,
    pub money: i64,

    pub money_shown: i64,
    pub selected_item: Option<u16>,
    pub committed_item: Option<u16>,
    pub playing_item: Option<u16>,
    pub result: i32,
    pub idle_runs: u32,
    pub equipment_pending: bool,
}

impl ItemSelectSnapshot {
    #[must_use]
    pub fn phase_clock(&self) -> f32 {
        f32::from_bits(self.phase_clock_bits)
    }

    #[must_use]
    pub fn focus_clock(&self) -> f32 {
        f32::from_bits(self.focus_clock_bits)
    }

    #[must_use]
    pub fn outgoing_focus_clock(&self) -> f32 {
        f32::from_bits(self.outgoing_focus_clock_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSelectWindow {
    pub shown: bool,
    pub suspended: bool,
    pub subtype: u8,
    pub variant: u8,
    pub characters: [u16; 2],
    pub phase: ItemSelectPhase,
    phase_clock_bits: u32,
    focus_clock_bits: u32,
    pub focus: ItemSelectFocus,
    pub outgoing_focus: Option<ItemSelectFocus>,
    pub outgoing_values: Option<ItemSelectModalValues>,
    outgoing_focus_clock_bits: u32,
    pub detail: Option<ItemSelectDetail>,
    pub detail_exit: Option<ItemSelectDetail>,
    pub cursor: usize,
    pub first: usize,
    pub rows: Vec<ItemSelectRow>,
    pub quantity: u8,
    pub confirm_yes: bool,
    pub money: i64,

    pub money_shown: i64,
    pub selected_item: Option<u16>,
    pub committed_item: Option<u16>,
    pub playing_item: Option<u16>,
    pub result: i32,
    pub idle_runs: u32,
    pub equipment_pending: bool,
    pending_action: Option<ItemSelectAction>,
    child_result: Option<ChildResult>,
    result_pending: Option<i32>,
    pending_sounds: Vec<ItemSelectSound>,
    money_roll_phase: u8,
    money_initialized: bool,
    parameter_ready: bool,
    open_requested: bool,
}

impl Default for ItemSelectWindow {
    fn default() -> Self {
        Self {
            shown: true,
            suspended: false,
            subtype: 0,
            variant: 0,
            characters: [0; 2],
            phase: ItemSelectPhase::WaitingParameter,
            phase_clock_bits: 0.0f32.to_bits(),
            focus_clock_bits: 0.0f32.to_bits(),
            focus: ItemSelectFocus::List,
            outgoing_focus: None,
            outgoing_values: None,
            outgoing_focus_clock_bits: 0.0f32.to_bits(),
            detail: None,
            detail_exit: None,
            cursor: 0,
            first: 0,
            rows: Vec::new(),
            quantity: 1,
            confirm_yes: true,
            money: 0,
            money_shown: 0,
            selected_item: None,
            committed_item: None,
            playing_item: None,
            result: RESULT_LOADING,
            idle_runs: 0,
            equipment_pending: false,
            pending_action: None,
            child_result: None,
            result_pending: None,
            pending_sounds: Vec::new(),
            money_roll_phase: 0,
            money_initialized: false,
            parameter_ready: false,
            open_requested: false,
        }
    }
}

impl ItemSelectWindow {
    #[must_use]
    pub const fn kind(&self) -> ItemSelectKind {
        ItemSelectKind::from_subtype(self.subtype)
    }

    #[must_use]
    pub fn phase_clock(&self) -> f32 {
        f32::from_bits(self.phase_clock_bits)
    }

    #[must_use]
    pub fn transition_frames(&self) -> f32 {
        if self.kind() == ItemSelectKind::Shop {
            SHOP_TRANSITION_FRAMES
        } else {
            COMMON_TRANSITION_FRAMES
        }
    }

    pub fn set_parameter(&mut self, parameter: Option<&WindowParam>) {
        let Some(WindowParam::ItemSelect {
            character_a,
            character_b,
            field_08,
            field_09,
        }) = parameter
        else {
            return;
        };
        self.characters = [*character_a, *character_b];
        self.subtype = *field_08;
        self.variant = *field_09;
        self.parameter_ready = self.kind() != ItemSelectKind::Invalid;
        self.phase = if self.parameter_ready && self.open_requested {
            ItemSelectPhase::Entering
        } else {
            ItemSelectPhase::WaitingParameter
        };
        self.phase_clock_bits = 0.0f32.to_bits();
        self.focus_clock_bits = 0.0f32.to_bits();
        self.focus = ItemSelectFocus::List;
        self.outgoing_focus = None;
        self.outgoing_values = None;
        self.outgoing_focus_clock_bits = 0.0f32.to_bits();
        self.detail = None;
        self.detail_exit = None;
        self.cursor = 0;
        self.first = 0;
        self.quantity = 1;
        self.confirm_yes = true;
        self.selected_item = None;
        self.committed_item = None;
        self.playing_item = None;
        self.money_initialized = false;
        self.money_roll_phase = 0;
        if self.open_requested {
            self.result = RESULT_IDLE;
        }
        self.idle_runs = 0;
        self.equipment_pending = false;
        self.pending_action = None;
        self.child_result = None;
        self.result_pending = None;
        self.pending_sounds.clear();
    }

    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.shown = true,
            4 => self.shown = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 => {
                if !self.open_requested {
                    self.open_requested = true;
                    self.result = RESULT_IDLE;
                    if self.parameter_ready {
                        self.phase = ItemSelectPhase::Entering;
                        self.phase_clock_bits = 0.0f32.to_bits();
                    }
                }
            }
            12 => {
                if !matches!(
                    self.phase,
                    ItemSelectPhase::WaitingParameter | ItemSelectPhase::Finished
                ) {
                    self.begin_exit();
                }
            }
            1 | 2 | 5 | 6 | 7 | 10 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        (self.shown as i32) | ((self.suspended as i32) << 1)
    }

    #[must_use]
    pub fn has_drawable(&self) -> bool {
        self.shown
            && !matches!(
                self.phase,
                ItemSelectPhase::WaitingParameter | ItemSelectPhase::Finished
            )
    }

    pub fn set_session(&mut self, rows: &[ItemSelectRow], money: i64) {
        self.money = money;
        if !self.money_initialized {
            self.money_shown = money;
            self.money_initialized = true;
        }
        self.rows.clear();
        let kind = self.kind();
        let required = kind.required_item_kind();
        if kind == ItemSelectKind::Gramophone && self.subtype == 6 {
            self.rows.push(ItemSelectRow {
                item: 0,
                count: 0,
                maximum_quantity: 0,
                source_slot: u32::MAX,
                kind: 5,
                price: 0,
                owned: 0,
                owned_marker: false,
                enabled: true,
            });
        }
        self.rows.extend(
            rows.iter()
                .copied()
                .filter(|row| required.is_none_or(|kind| row.kind == kind)),
        );
        if self.cursor >= self.rows.len() {
            self.cursor = self.rows.len().saturating_sub(1);
        }
        self.keep_cursor_visible();
    }

    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) {
        self.run_with_pad(sync, input, 0);
    }

    /// Square is a raw OnPush bit, absent from the common WindowInput enum.
    /// Return whether a detail child consumed this Run's input.
    pub fn run_with_pad(&mut self, sync: f32, input: Option<WindowInput>, pressed: u16) -> bool {
        if self.suspended {
            return false;
        }
        if let Some(exit) = &mut self.detail_exit {
            exit.clock_bits = (exit.clock() + sync.max(0.0)).to_bits();
            if exit.clock() >= SHOP_TRANSITION_FRAMES {
                self.detail_exit = None;
            }
        }
        let admitted = self.accepting_input();
        if self.detail.is_some() {
            self.run_base(sync, None);
            if let Some(detail) = &mut self.detail {
                detail.clock_bits = (detail.clock() + sync.max(0.0)).to_bits();
            }
            // USA2F8D48: every fresh button except R3 closes the child.
            // The close press never reaches the retained list/transaction.
            if admitted
                && pressed & 0xfffb != 0
                && let Some(detail) = self.detail.take()
            {
                self.detail_exit = Some(ItemSelectDetail {
                    item: detail.item,
                    clock_bits: 0.0f32.to_bits(),
                });
                if pressed & 0xff0f != 0 {
                    self.pending_sounds.push(ItemSelectSound::Decide);
                }
            }
            return admitted && (input.is_some() || pressed != 0);
        }
        let opening = admitted
            && self.kind() == ItemSelectKind::Shop
            && self.focus == ItemSelectFocus::List
            && pressed & SQUARE != 0
            && pressed & (CROSS | CIRCLE) == 0;
        self.run_base(sync, if opening { None } else { input });
        if opening && let Some(row) = self.rows.get(self.cursor).filter(|row| row.item != 0) {
            // USA2F8B48..2F8C58 accepts a disabled sale row as read-only data.
            self.detail = Some(ItemSelectDetail {
                item: row.item,
                clock_bits: 0.0f32.to_bits(),
            });
            self.pending_sounds.push(ItemSelectSound::Decide);
        }
        opening
    }

    fn run_base(&mut self, sync: f32, input: Option<WindowInput>) {
        if self.suspended {
            return;
        }

        if self.kind() == ItemSelectKind::Shop
            && matches!(
                self.phase,
                ItemSelectPhase::Active | ItemSelectPhase::Exiting
            )
        {
            if input == Some(WindowInput::Confirm) {
                self.money_shown = self.money;
                self.money_roll_phase = 0;
            } else if self.money_shown == self.money {
                self.money_roll_phase = 0;
            } else if super::camp_windows::money_roll_due(&mut self.money_roll_phase) {
                let step = super::camp_windows::money_step(self.money_shown, self.money);
                self.money_shown = step.shown;
                if let Some(sound) = step.se {
                    self.pending_sounds
                        .push(if sound == super::camp_windows::MONEY_COUNT_UP_SE {
                            ItemSelectSound::MoneyUp
                        } else {
                            ItemSelectSound::MoneyDown
                        });
                }
            }
        }
        match self.phase {
            ItemSelectPhase::WaitingParameter | ItemSelectPhase::Finished => {}
            ItemSelectPhase::Entering => {
                self.advance_clock(sync);
                if self.phase_clock() >= self.transition_frames() {
                    self.phase = ItemSelectPhase::Active;
                    self.phase_clock_bits = 0.0f32.to_bits();
                }
            }
            ItemSelectPhase::Active => {
                self.idle_runs = self.idle_runs.saturating_add(1);
                self.focus_clock_bits =
                    (f32::from_bits(self.focus_clock_bits) + sync.max(0.0)).to_bits();
                self.advance_outgoing(sync);
                // Native winRun precedes the list/child Work. The child
                // releases first; list Work consumes it next Run (39A320),
                // and winRun publishes a completed gift on the following
                // Run (39BB58). Do not reuse the same press in its parent.
                if let Some(result) = self.result_pending.take() {
                    self.result = result;
                    self.phase = ItemSelectPhase::Decided;
                    return;
                }
                if let Some(child) = self.child_result.take() {
                    self.resolve_child(child);
                    return;
                }
                if !self.equipment_pending {
                    self.run_active(input);
                }
            }
            ItemSelectPhase::Decided => self.advance_outgoing(sync),
            ItemSelectPhase::Exiting => {
                self.advance_outgoing(sync);
                self.advance_clock(sync);
                if self.phase_clock() >= self.transition_frames() && self.outgoing_focus.is_none() {
                    self.phase = ItemSelectPhase::Finished;

                    self.result = -1;
                }
            }
        }
    }

    fn run_active(&mut self, input: Option<WindowInput>) {
        match self.focus {
            ItemSelectFocus::List => self.run_list(input),
            ItemSelectFocus::Quantity => self.run_quantity(input),
            ItemSelectFocus::Confirm => self.run_confirm(input),
            ItemSelectFocus::Equip => self.run_equip(input),
            ItemSelectFocus::Leave => self.run_leave(input),
        }
    }

    fn run_list(&mut self, input: Option<WindowInput>) {
        match input {
            Some(WindowInput::Up) if !self.rows.is_empty() => {
                let previous = self.cursor;
                self.cursor = self.cursor.checked_sub(1).unwrap_or(self.rows.len() - 1);
                self.keep_cursor_visible();
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
            }
            Some(WindowInput::Down) if !self.rows.is_empty() => {
                let previous = self.cursor;
                self.cursor = (self.cursor + 1) % self.rows.len();
                self.keep_cursor_visible();
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
            }
            Some(button @ (WindowInput::PreviousTab | WindowInput::NextTab))
                if self.kind() != ItemSelectKind::Shop =>
            {
                // USA39A880..3900: fresh L2/R2, with the same native
                // total<=visible guard as Mission/Training (eight here).
                if let Some(next) = super::list_navigation::shoulder_cursor(
                    self.cursor,
                    self.rows.len(),
                    VISIBLE_ROWS,
                    button == WindowInput::NextTab,
                ) && next != self.cursor
                {
                    self.cursor = next;
                    self.keep_cursor_visible();
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
            }
            Some(WindowInput::Confirm) => {
                let Some(row) = self.rows.get(self.cursor).copied() else {
                    return;
                };
                if !row.enabled {
                    self.pending_sounds.push(ItemSelectSound::Warning);
                    return;
                }
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.selected_item = Some(row.item);
                match self.kind() {
                    ItemSelectKind::Bookshelf
                    | ItemSelectKind::Library
                    | ItemSelectKind::Gramophone
                    | ItemSelectKind::Present => {
                        self.confirm_yes = true;
                        self.set_focus(ItemSelectFocus::Confirm);
                    }
                    ItemSelectKind::Shop => {
                        self.quantity = 1;
                        self.set_focus(ItemSelectFocus::Quantity);
                    }
                    ItemSelectKind::Invalid => {}
                }
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                if self.kind() == ItemSelectKind::Present {
                    self.confirm_yes = true;
                    self.set_focus(ItemSelectFocus::Leave);
                } else {
                    self.begin_exit();
                }
            }
            _ => {}
        }
    }

    fn run_quantity(&mut self, input: Option<WindowInput>) {
        let max = self
            .rows
            .get(self.cursor)
            .map_or(1, |row| row.maximum_quantity.max(1));
        match input {
            Some(WindowInput::Up | WindowInput::NextTab) => {
                if max > 1 {
                    self.quantity = if self.quantity >= max {
                        1
                    } else {
                        self.quantity + 1
                    };
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
            }
            Some(WindowInput::Down | WindowInput::PreviousTab) => {
                if max > 1 {
                    self.quantity = if self.quantity <= 1 {
                        max
                    } else {
                        self.quantity - 1
                    };
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.confirm_yes = true;
                self.set_focus(ItemSelectFocus::Confirm);
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.set_focus(ItemSelectFocus::List);
            }
            _ => {}
        }
    }

    fn run_confirm(&mut self, input: Option<WindowInput>) {
        if self.kind() != ItemSelectKind::Shop {
            match input {
                Some(WindowInput::Up | WindowInput::Down) => {
                    self.confirm_yes = !self.confirm_yes;
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
                Some(WindowInput::Cancel) => {
                    self.pending_sounds.push(ItemSelectSound::Cancel);
                    self.child_result = Some(ChildResult::Confirm(false));
                }
                Some(WindowInput::Confirm) => {
                    self.pending_sounds.push(ItemSelectSound::Decide);
                    self.child_result = Some(ChildResult::Confirm(self.confirm_yes));
                }
                _ => {}
            }
            return;
        }
        match input {
            Some(WindowInput::Up | WindowInput::Down) => {
                self.confirm_yes = !self.confirm_yes;
                self.pending_sounds.push(ItemSelectSound::Cursor);
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.set_focus(if self.kind() == ItemSelectKind::Shop {
                    ItemSelectFocus::Quantity
                } else {
                    ItemSelectFocus::List
                });
            }
            Some(WindowInput::Confirm) if !self.confirm_yes => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.set_focus(ItemSelectFocus::List);
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                let mut offer_equip = false;
                if let Some(row) = self.rows.get(self.cursor).copied() {
                    let (buyer, seller, player, buying) = if self.subtype == 8 {
                        (
                            self.characters[1],
                            self.characters[0],
                            self.characters[1],
                            true,
                        )
                    } else {
                        (
                            self.characters[1],
                            self.characters[0],
                            self.characters[0],
                            false,
                        )
                    };
                    self.pending_action = Some(ItemSelectAction::Shop {
                        buyer,
                        seller,
                        player,
                        buying,
                        item: row.item,
                        count: self.quantity,
                        unit_price: row.price,
                        source_slot: row.source_slot,
                    });
                    offer_equip = buying && (row.kind == 2 || (row.kind == 1 && player == 1));
                }
                self.confirm_yes = true;
                self.set_focus(if offer_equip {
                    ItemSelectFocus::Equip
                } else {
                    ItemSelectFocus::List
                });
            }
            _ => {}
        }
    }

    fn run_leave(&mut self, input: Option<WindowInput>) {
        match input {
            Some(WindowInput::Up | WindowInput::Down) => {
                self.confirm_yes = !self.confirm_yes;
                self.pending_sounds.push(ItemSelectSound::Cursor);
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.child_result = Some(ChildResult::Leave(self.confirm_yes));
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.child_result = Some(ChildResult::Leave(false));
            }
            _ => {}
        }
    }

    fn resolve_child(&mut self, child: ChildResult) {
        self.set_focus(ItemSelectFocus::List);
        match child {
            ChildResult::Leave(true) => {} // native point1: resume the list
            ChildResult::Leave(false) => {
                self.result = 2; // point0/Circle: caller owns frame-out
                self.phase = ItemSelectPhase::Decided;
            }
            ChildResult::Confirm(false) => {}
            ChildResult::Confirm(true) => {
                let Some(row) = self.rows.get(self.cursor).copied() else {
                    return;
                };
                let [from, to] = self.characters;
                self.pending_action = Some(if self.kind() == ItemSelectKind::Present {
                    self.committed_item = Some(row.item);
                    self.result_pending = Some(1);
                    ItemSelectAction::Gift {
                        from,
                        to,
                        item: row.item,
                        source_slot: row.source_slot,
                    }
                } else if self.subtype == 6 {
                    self.playing_item = (row.item != 0).then_some(row.item);
                    ItemSelectAction::PlayRecord {
                        item: self.playing_item,
                    }
                } else {
                    ItemSelectAction::Transfer {
                        from,
                        to,
                        item: row.item,
                        count: 1,
                        source_slot: row.source_slot,
                    }
                });
            }
        }
    }

    fn run_equip(&mut self, input: Option<WindowInput>) {
        match input {
            Some(WindowInput::Up | WindowInput::Down) => {
                self.confirm_yes = !self.confirm_yes;
                self.pending_sounds.push(ItemSelectSound::Cursor);
            }
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.set_focus(ItemSelectFocus::List);
            }
            Some(WindowInput::Confirm) if !self.confirm_yes => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.set_focus(ItemSelectFocus::List);
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                if let Some(item) = self.selected_item {
                    let player = if self.subtype == 8 {
                        self.characters[1]
                    } else {
                        self.characters[0]
                    };
                    self.pending_action = Some(ItemSelectAction::Equip { player, item });
                    self.equipment_pending = true;
                }
                self.set_focus(ItemSelectFocus::List);
            }
            _ => {}
        }
    }

    fn set_focus(&mut self, focus: ItemSelectFocus) {
        let previous = self.focus;
        // Confirmation overlays the retained count/subtotal cards. Only a return
        // to the list dismisses those cards; returning to count dismisses confirm.
        if previous != focus
            && ((matches!(previous, ItemSelectFocus::Confirm | ItemSelectFocus::Leave)
                && focus != ItemSelectFocus::Equip)
                || previous == ItemSelectFocus::Equip
                || (previous == ItemSelectFocus::Quantity && focus == ItemSelectFocus::List))
        {
            self.outgoing_focus = Some(previous);
            self.outgoing_values = Some(ItemSelectModalValues {
                closing_quantity: self.kind() == ItemSelectKind::Shop
                    && focus == ItemSelectFocus::List
                    && previous != ItemSelectFocus::Equip,
                visible_row: self.cursor.saturating_sub(self.first).min(VISIBLE_ROWS - 1),
                quantity: self.quantity,
                unit_price: self.rows.get(self.cursor).map_or(0, |row| row.price),
                money: self.money,
            });
            self.outgoing_focus_clock_bits = 0.0f32.to_bits();
        }
        self.focus = focus;
        self.focus_clock_bits =
            if previous == ItemSelectFocus::Confirm && focus == ItemSelectFocus::Quantity {
                f32::MAX.to_bits()
            } else {
                0.0f32.to_bits()
            };
    }

    fn advance_outgoing(&mut self, sync: f32) {
        if self.outgoing_focus.is_none() {
            return;
        }
        let clock = self.outgoing_focus_clock() + sync.max(0.0);
        self.outgoing_focus_clock_bits = clock.to_bits();
        // Count exit116 lasts eleven runs; confirm98, subtotal154 and Equip414 last nine.
        let duration = if self.outgoing_focus == Some(ItemSelectFocus::Leave)
            || self.outgoing_values.is_some_and(|v| v.closing_quantity)
        {
            11.0
        } else {
            9.0
        };
        if clock >= duration {
            self.outgoing_focus = None;
            self.outgoing_values = None;
        }
    }

    fn begin_exit(&mut self) {
        self.phase = ItemSelectPhase::Exiting;
        self.phase_clock_bits = 0.0f32.to_bits();
        if self.result == RESULT_IDLE {
            self.result = RESULT_END;
        }
    }

    pub fn take_action(&mut self) -> Option<ItemSelectAction> {
        self.pending_action.take()
    }

    pub fn take_sounds(&mut self) -> Vec<ItemSelectSound> {
        std::mem::take(&mut self.pending_sounds)
    }

    #[must_use]
    pub fn outgoing_focus_clock(&self) -> f32 {
        f32::from_bits(self.outgoing_focus_clock_bits)
    }

    fn keep_cursor_visible(&mut self) {
        if self.cursor < self.first {
            self.first = self.cursor;
        } else if self.cursor >= self.first + VISIBLE_ROWS {
            self.first = self.cursor + 1 - VISIBLE_ROWS;
        }
    }

    fn advance_clock(&mut self, sync: f32) {
        self.phase_clock_bits = (self.phase_clock() + sync.max(0.0)).to_bits();
    }

    #[must_use]
    pub const fn accepting_input(&self) -> bool {
        self.shown
            && !self.suspended
            && matches!(self.phase, ItemSelectPhase::Active)
            && self.child_result.is_none()
            && self.result_pending.is_none()
            && !self.equipment_pending
    }

    #[must_use]
    pub fn publish(&self) -> ItemSelectSnapshot {
        ItemSelectSnapshot {
            shown: self.shown,
            suspended: self.suspended,
            kind: self.kind(),
            subtype: self.subtype,
            variant: self.variant,
            characters: self.characters,
            phase: self.phase,
            phase_clock_bits: self.phase_clock_bits,
            focus_clock_bits: self.focus_clock_bits,
            focus: self.focus,
            outgoing_focus: self.outgoing_focus,
            outgoing_values: self.outgoing_values,
            outgoing_focus_clock_bits: self.outgoing_focus_clock_bits,
            detail: self.detail,
            detail_exit: self.detail_exit,
            cursor: self.cursor,
            first: self.first,
            rows: self.rows.clone(),
            quantity: self.quantity,
            confirm_yes: self.confirm_yes,
            money: self.money,
            money_shown: self.money_shown,
            selected_item: self.selected_item,
            committed_item: self.committed_item,
            playing_item: self.playing_item,
            result: self.result,
            idle_runs: self.idle_runs,
            equipment_pending: self.equipment_pending,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_window/tests.rs"]
mod tests;
