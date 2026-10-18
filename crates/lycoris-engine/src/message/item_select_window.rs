use super::window::{WindowInput, WindowParam};
use crate::pad::{CIRCLE, CROSS, DOWN, LEFT, RIGHT, SQUARE, UP};

pub const VISIBLE_ROWS: usize = 8;
pub const SHOP_TRANSITION_FRAMES: f32 = 9.0;
pub const COMMON_TRANSITION_FRAMES: f32 = 11.0;
pub const RESULT_LOADING: i32 = -1;
/// CShopItemCountWindow Get{Up,Down,Left,Right}PafID, USA2F7F00..2F7F34.
pub const COUNT_UP_PAF: u16 = 118;
pub const COUNT_DOWN_PAF: u16 = 120;
pub const COUNT_LEFT_PAF: u16 = 122;
pub const COUNT_RIGHT_PAF: u16 = 124;
/// Each of the four count PAFs lasts seven frames.
pub const COUNT_ANIM_FRAMES: f32 = 7.0;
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
    /// The count card's arrows stand over the tens digit.
    pub tens: bool,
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
    /// CItemCountWindowBase `+0xF8` is 10 (cursor point 2) rather than 1.
    pub quantity_tens: bool,
    /// The count PAF last played (`0` when none has played).
    pub count_paf: u16,
    count_clock_bits: u32,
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

    #[must_use]
    pub fn count_clock(&self) -> f32 {
        f32::from_bits(self.count_clock_bits)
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
    /// CItemCountWindowBase `+0xF8` is 10 (cursor point 2) rather than 1.
    pub quantity_tens: bool,
    /// The count PAF last played (`0` when none has played).
    pub count_paf: u16,
    count_clock_bits: u32,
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
    /// This Run's fresh pad word; Up/Down repeats arrive without it.
    fresh_pad: u16,
    /// This Run's repeat word (Radi+54C), which pages a bound list.
    repeat_pad: u16,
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
            quantity_tens: false,
            count_paf: 0,
            count_clock_bits: 0.0f32.to_bits(),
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
            fresh_pad: 0,
            repeat_pad: 0,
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

    /// A semantic input alone counts as a fresh press of its button; a tab
    /// stands for a fresh L2/R2 (the viewer's page keys).
    pub fn run(&mut self, sync: f32, input: Option<WindowInput>) {
        let pressed = match input {
            Some(WindowInput::PreviousTab | WindowInput::NextTab) => 0,
            other => other.map_or(0, WindowInput::pad_bit),
        };
        self.run_with_pads(sync, input, pressed, pressed);
    }

    /// [`Self::run_with_pads`] with the new press as its own repeat.
    pub fn run_with_pad(&mut self, sync: f32, input: Option<WindowInput>, pressed: u16) -> bool {
        self.run_with_pads(sync, input, pressed, pressed)
    }

    /// Square is a raw OnPush bit, absent from the common WindowInput enum;
    /// L2/R2 page from the cursor's (new-press, repeat) words. Return whether
    /// a detail child consumed this Run's input.
    pub fn run_with_pads(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        pressed: u16,
        repeated: u16,
    ) -> bool {
        if self.suspended {
            return false;
        }
        let (input, (pressed, repeated)) =
            super::list_navigation::tab_as_page(input, (pressed, repeated));
        self.fresh_pad = pressed;
        self.repeat_pad = repeated;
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
                if self.count_paf != 0 {
                    self.count_clock_bits = (f32::from_bits(self.count_clock_bits) + sync.max(0.0))
                        .min(COUNT_ANIM_FRAMES)
                        .to_bits();
                }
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

    /// CShopItemList::OnPush USA2F86A0 and CPresentItemList::OnPush 39A490 are
    /// else-if chains on the new press: Cross, Circle, Square and (shop
    /// only) R1 return before the fits guard (2F8CB8, 39A880) and L2/R2
    /// (2F8CC8/2F8D08, 39A890/39A8D0). Past eight rows SetCursorPoints binds
    /// the ICampScroll (2F9118, 39AAE8) and CCampCursor::Run pages on the
    /// repeat word after OnPush, unless OnPush opened a child (its
    /// SetCursorPoints takes the cursor), held the cursor (+470) or stopped
    /// the window.
    fn run_list(&mut self, input: Option<WindowInput>) {
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        if self.detail.is_some() {
            // The open detail holds the cursor (+470); run_with_pads owns
            // its close press.
            return;
        }
        let count = self.rows.len();
        let bound = count > VISIBLE_ROWS;
        let slot = self.cursor.saturating_sub(self.first);
        let page = if scroll_edge(bound, input, slot, VISIBLE_ROWS) {
            None
        } else {
            shoulder_page_bound(bound, self.fresh_pad, self.repeat_pad)
        };
        let shop = self.kind() == ItemSelectKind::Shop;
        let (pushed, kept) = match input {
            // A page takes the Run's directions (31EF78, 31F1C8).
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
            Some(WindowInput::Up) if !self.rows.is_empty() => {
                let previous = self.cursor;
                self.cursor = self.cursor.checked_sub(1).unwrap_or(self.rows.len() - 1);
                self.keep_cursor_visible();
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
                (false, true)
            }
            Some(WindowInput::Down) if !self.rows.is_empty() => {
                let previous = self.cursor;
                self.cursor = (self.cursor + 1) % self.rows.len();
                self.keep_cursor_visible();
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
                (false, true)
            }
            Some(WindowInput::Confirm) => (true, self.confirm_list()),
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                if self.kind() == ItemSelectKind::Present {
                    self.confirm_yes = true;
                    self.set_focus(ItemSelectFocus::Leave);
                } else {
                    self.begin_exit();
                }
                (true, false)
            }
            // Square (2F8B48, 39A718): the shop opens its detail in
            // run_with_pads and holds the cursor; the present detail
            // (CPresentDtlCmtWindow) is not ported, so it only blocks the page.
            _ if self.fresh_pad & SQUARE != 0 => (
                true,
                shop && self.rows.get(self.cursor).is_none_or(|row| row.item == 0),
            ),
            // R1 2F8C60: SwitchParamWindow (not ported) keeps the cursor.
            _ if shop && self.fresh_pad & crate::pad::R1 != 0 => (true, true),
            _ => (false, true),
        };
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && let Some((first, cursor)) = super::list_navigation::scroll_page(
                self.first,
                self.cursor,
                count,
                VISIBLE_ROWS,
                next,
                fresh,
            )
        {
            // OnScrollPagePrev 31D3A0 / PageNext 31D0B0: true plays +14.
            self.first = first;
            self.cursor = cursor;
            self.pending_sounds.push(ItemSelectSound::Cursor);
        }
    }

    /// The list's Cross. Return whether the cursor stays with the list: a
    /// plain warning keeps it, while the warning window (IsCanReceive
    /// 2F8A00 / 39A5A0 false: a disabled buy or present row) holds it and an
    /// accepted row opens the count or ask child.
    fn confirm_list(&mut self) -> bool {
        let Some(row) = self.rows.get(self.cursor).copied() else {
            return true;
        };
        if !row.enabled {
            self.pending_sounds.push(ItemSelectSound::Warning);
            // A sale row's own flag (subtype 9, entry bit 0) is the plain
            // warning before IsCanReceive.
            return self.subtype == 9;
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
                self.quantity_tens = false;
                self.count_paf = 0;
                self.set_focus(ItemSelectFocus::Quantity);
            }
            ItemSelectKind::Invalid => {}
        }
        false
    }

    /// CItemCountWindowBase USA31AE40/31AEF0. Left/Right move the cursor
    /// between the ones (step 1, Right PAF) and tens (step 10, Left PAF)
    /// points. Up/Down add the step: a repeat stops at 1 and the maximum, a
    /// fresh press wraps from there, and an overshoot clamps. Each push plays
    /// its PAF and the cursor sound; none is admitted while a PAF moves.
    fn run_quantity(&mut self, input: Option<WindowInput>) {
        let max = i32::from(
            self.rows
                .get(self.cursor)
                .map_or(1, |row| row.maximum_quantity.max(1)),
        );
        let moving =
            self.count_paf != 0 && f32::from_bits(self.count_clock_bits) < COUNT_ANIM_FRAMES;
        let fresh = self.fresh_pad;
        if !moving && fresh & LEFT != 0 && !self.quantity_tens {
            self.quantity_tens = true;
            self.play_count(COUNT_LEFT_PAF);
            return;
        }
        if !moving && fresh & RIGHT != 0 && self.quantity_tens {
            self.quantity_tens = false;
            self.play_count(COUNT_RIGHT_PAF);
            return;
        }
        let step = if self.quantity_tens { 10 } else { 1 };
        let value = i32::from(self.quantity);
        match input {
            Some(WindowInput::Up) if !moving => {
                if value == max && fresh & UP == 0 {
                    return;
                }
                let mut next = value + step;
                if next > max {
                    next = if next - step == max { 1 } else { max };
                }
                self.quantity = next as u8;
                self.play_count(COUNT_UP_PAF);
            }
            Some(WindowInput::Down) if !moving => {
                if value == 1 && fresh & DOWN == 0 {
                    return;
                }
                let mut next = value - step;
                if next <= 0 {
                    next = if next + step == 1 { max } else { 1 };
                }
                self.quantity = next as u8;
                self.play_count(COUNT_DOWN_PAF);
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

    fn play_count(&mut self, paf: u16) {
        self.count_paf = paf;
        self.count_clock_bits = 0.0f32.to_bits();
        self.pending_sounds.push(ItemSelectSound::Cursor);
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
                tens: self.quantity_tens,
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
            quantity_tens: self.quantity_tens,
            count_paf: self.count_paf,
            count_clock_bits: self.count_clock_bits,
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
