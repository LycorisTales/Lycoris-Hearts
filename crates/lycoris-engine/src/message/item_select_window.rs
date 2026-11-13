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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemSelectPhase {
    WaitingParameter,
    Entering,
    Active,
    Exiting,
    Finished,
    /// Manager published its result; the authored caller owns message12.
    Decided,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemSelectFocus {
    List,
    Quantity,
    Confirm,
    Equip,
    /// Present's separate Continue/Cancel child (USA399460..3995C8).
    Leave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum ChildResult {
    Confirm(bool),
    Leave(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// CShopWindowBase::IsPurchase (USA2FA0D0): false only for a buy list
    /// (+0x350 == 8) whose customer's money (+0x68) is below the item's
    /// undiscounted price (kind-5 record +0xC). It picks the shop warning's
    /// packet (2F8878..2F888C).
    #[serde(default)]
    pub purchasable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemSelectSound {
    Cursor,
    Decide,
    /// CCampSound PlayWinMoveSound (+0xD0 vt4C), id 15.
    WinMove,
    Cancel,
    Warning,
    MoneyUp,
    MoneyDown,
}

/// The shop's right-hand panel: CShopSInfo (+0x2FC, PAF 82/84/86) or, after
/// R1, CShopChrParamWindow (+0x304, PAF 0x8C/0x8E/0x90).
/// CShopWindowBase::SwitchParamWindow 2FA360 deletes the live one (its exit
/// plays) and creates the other (its entry plays).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShopPanel {
    pub param: bool,
    clock_bits: u32,
}

impl ShopPanel {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

/// CShopSInfoSwitchWindow (CShopWindowBase +0x308): Init 2F6BE0 builds PAF
/// 0xA0 with no CAMPWINDAT and plays no entry; DeleteThis 2F6990 plays exit
/// 0xA4. Its Run 2F69E0 creates, once its animation has stopped, a
/// CCampDispChangeIcon at object 1's sprite (+0xD8 = 1), whose Init 319790
/// takes pair 1 of CShopWindowBase::GetDispChgIconInfo 2FBC70: setup 0x18C,
/// looping 0x190. The icon's DeleteThis 319750 stops it at once (no exit).
pub const SHOP_SINFO_SWITCH_PAF: u16 = 0xA0;
pub const SHOP_SINFO_SWITCH_EXIT_PAF: u16 = 0xA4;
pub const SHOP_SINFO_ICON_PAFS: (u16, u16) = (0x18C, 0x190);

/// The panels' entry and exit PAFs each last 9 frames.
pub const SHOP_PANEL_FRAMES: f32 = 9.0;
pub const SHOP_PARAM_SETUP: u16 = 0x8C;
pub const SHOP_PARAM_ENTRY: u16 = 0x8E;
pub const SHOP_PARAM_EXIT: u16 = 0x90;

/// The customer's live facts behind CShopChrParamWindow::Update 2F6EE0.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShopParamFacts {
    /// Character record +0xC and its ceiling: SetGauge / SetNumber2 (obj 4/9).
    pub hp: i32,
    pub ceiling: i32,
    /// GetStrAttack / GetDefense with item -1 (equipped).
    pub attack: i32,
    pub defense: i32,
    /// The +14/+16 and +18/+1A halfword sums, before any item.
    pub attack_base: i32,
    pub defense_base: i32,
    /// The +1C/+1E and +20/+22 sums, clamped 0..999 (objects 12 and 14).
    pub raw: [i32; 2],
    /// Per listed item: its kind and GetItemParam value for that kind.
    pub try_on: Vec<(u16, u8, i32)>,
}

/// What Update writes for one tried-on item (+0xF0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShopParamNumbers {
    pub hp: i32,
    pub ceiling: i32,
    pub attack: i32,
    pub attack_colour: u32,
    pub defense: i32,
    pub defense_colour: u32,
    pub raw: [i32; 2],
}

impl ShopParamFacts {
    /// 2F7068..2F7164: GetStrAttack/GetDefense(item) add the item's value
    /// only when its kind matches, so a non-equipment item shows the bare
    /// sums. A weapon shows its attack (red when lower, blue when higher)
    /// beside the live defense; armour the reverse. Item 0 keeps both live.
    #[must_use]
    pub fn numbers(&self, item: u16) -> Option<ShopParamNumbers> {
        const LOWER: u32 = 0x8050_0A00;
        const HIGHER: u32 = 0x8005_0F69;
        let colour = |now: i32, tried: i32| match tried.cmp(&now) {
            std::cmp::Ordering::Less => LOWER,
            std::cmp::Ordering::Greater => HIGHER,
            std::cmp::Ordering::Equal => u32::MAX,
        };
        let clamp = |value: i32| value.clamp(0, 999);
        let (attack, attack_colour, defense, defense_colour) = if item == 0 {
            (self.attack, u32::MAX, self.defense, u32::MAX)
        } else {
            let &(_, kind, value) = self.try_on.iter().find(|(held, ..)| *held == item)?;
            let tried_attack = clamp(self.attack_base + if kind == 1 { value } else { 0 });
            let tried_defense = clamp(self.defense_base + if kind == 2 { value } else { 0 });
            match kind {
                1 => (
                    tried_attack,
                    colour(self.attack, tried_attack),
                    self.defense,
                    u32::MAX,
                ),
                2 => (
                    self.attack,
                    u32::MAX,
                    tried_defense,
                    colour(self.defense, tried_defense),
                ),
                _ => (tried_attack, u32::MAX, tried_defense, u32::MAX),
            }
        };
        Some(ShopParamNumbers {
            hp: self.hp,
            ceiling: self.ceiling,
            attack,
            attack_colour,
            defense,
            defense_colour,
            raw: self.raw,
        })
    }
}

/// Values belong to the dismissed card, even after the transaction updates inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemSelectModalValues {
    pub closing_quantity: bool,
    /// The count card's arrows stand over the tens digit.
    pub tens: bool,
    pub visible_row: usize,
    pub quantity: u8,
    pub unit_price: u32,
    pub money: i64,
}

/// The read-only CCampDtlCmtWinBase child (CShopDtlCmtWindow, or
/// CPresentDtlCmtWindow for every CPresentItemList kind) retains its item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemSelectDetail {
    pub item: u16,
    clock_bits: u32,
    /// Which detail window this is (one `CCampWindow` from its creation by
    /// OnPush to the end of its exit), so its text follows it from the open
    /// slot to the closing ones.
    #[serde(default)]
    pub serial: u32,
}

impl ItemSelectDetail {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// A second detail still playing its exit (an element until it ends).
    #[serde(default)]
    pub detail_exit_older: Option<ItemSelectDetail>,
    /// `None` until the first R1: the setup's own CShopSInfo.
    pub panel: Option<ShopPanel>,
    pub panel_exit: Option<ShopPanel>,
    pub param_facts: Option<ShopParamFacts>,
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
    /// The list's CPresentWarningWindow (CPresentItemList +0x114,
    /// CShopItemList +0x11C): its packet, clock and whether it is playing
    /// its exit.
    #[serde(default)]
    pub warning: Option<(u16, u32, bool)>,
    /// The shop's CShopSInfoSwitchWindow (+0x308): its clock and whether it
    /// is playing its exit 0xA4.
    #[serde(default)]
    pub sinfo_switch: Option<(u32, bool)>,
}

impl ItemSelectSnapshot {
    /// The shop's switch window `(clock, exiting)`. While it is live its
    /// change icon (pair 0x18C/0x190) loops on the same clock.
    #[must_use]
    pub fn sinfo_switch(&self) -> Option<(f32, bool)> {
        self.sinfo_switch
            .map(|(bits, exiting)| (f32::from_bits(bits), exiting))
    }

    /// The warning window's `(packet, clock, exiting)`.
    #[must_use]
    pub fn warning(&self) -> Option<(u16, f32, bool)> {
        self.warning
            .map(|(packet, bits, exiting)| (packet, f32::from_bits(bits), exiting))
    }

    /// Update's numbers for the item under the cursor (TryOnItem 2F6E90).
    #[must_use]
    pub fn param_numbers(&self) -> Option<ShopParamNumbers> {
        let item = self.rows.get(self.cursor).map_or(0, |row| row.item);
        self.param_facts.as_ref()?.numbers(item)
    }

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// A second detail still playing its exit (an element until it ends).
    #[serde(default)]
    pub detail_exit_older: Option<ItemSelectDetail>,
    /// `None` until the first R1: the setup's own CShopSInfo.
    pub panel: Option<ShopPanel>,
    pub panel_exit: Option<ShopPanel>,
    pub param_facts: Option<ShopParamFacts>,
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
    /// CPresentItemList +0x114, CPresentWarningWindow (PAF 350/352/354,
    /// packet 42 centred on object 3): its entry clock while open.
    #[serde(default)]
    pub warning_bits: Option<u32>,
    /// A closed warning window playing its exit 354, with its exit clock.
    #[serde(default)]
    pub warning_exit_bits: Option<u32>,
    /// The packet the warning window shows (its +0xD0): 42 for the present
    /// lists (39A5A0); the shop's 42, or 43 when IsPurchase answers false
    /// (2F887C..2F888C).
    #[serde(default)]
    pub warning_packet: u16,
    /// CShopWindowBase +0x308, CShopSInfoSwitchWindow: its clock while live
    /// (ShowSInfoIcon 2F9FB0 true creates one when none is live, false
    /// deletes it).
    #[serde(default)]
    pub sinfo_switch_bits: Option<u32>,
    /// A deleted switch window playing its exit 0xA4, with its exit clock.
    #[serde(default)]
    pub sinfo_switch_exit_bits: Option<u32>,
    /// An accepted purchase waiting for CShopWindowBase::winRun state 2
    /// (2FB908..2FB9D8): the money window's status (+0xDC, GetStatusResult
    /// 2FBAF0) reads 1 once the shown money equals the party's. `Some(true)`
    /// when the equip question follows.
    #[serde(default)]
    pub settle: Option<bool>,
    /// An equip Yes waiting for winRun state 4 (JackModelChange 2FBA88).
    #[serde(default)]
    pub sinfo_after_equip: bool,
    /// The last detail window's serial ([`ItemSelectDetail::serial`]).
    #[serde(default)]
    pub detail_serial: u32,
    /// The warning window's exit 354 length: its element (and its message
    /// text) goes once the exit has played (CPresentWarningWindow::
    /// DeleteThis 399D60 -> PlayExitAnim).
    #[serde(default)]
    pub warning_exit_frames: Option<u16>,
    /// The camp PAF archive has been read for [`Self::warning_exit_frames`].
    #[serde(default)]
    pub paf_checked: bool,
}

/// CPresentWarningWindow::Init / DeleteThis (USA399E30, 399E54, 399D6C).
pub const PRESENT_WARNING_PAFS: [u16; 3] = [350, 352, 354];
/// The packet CPresentItemList::OnPush stores at the window's +0xD0
/// (USA39A5A0) and Update sets on object 3 (399DBC..399DE4, then
/// ChangeCenter).
pub const PRESENT_WARNING_PACKET: u16 = 42;
/// The packet CShopItemList::OnPush stores instead when IsPurchase answers
/// false, the shop's not-enough-money line (2F8840..2F8924).
pub const SHOP_PURCHASE_WARNING_PACKET: u16 = 43;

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
            detail_exit_older: None,
            panel: None,
            panel_exit: None,
            param_facts: None,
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
            warning_bits: None,
            warning_exit_bits: None,
            warning_packet: PRESENT_WARNING_PACKET,
            sinfo_switch_bits: None,
            sinfo_switch_exit_bits: None,
            settle: None,
            sinfo_after_equip: false,
            detail_serial: 0,
            warning_exit_frames: None,
            paf_checked: false,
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
        self.detail_exit_older = None;
        self.panel = None;
        self.panel_exit = None;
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
        self.settle = None;
        self.sinfo_after_equip = false;
        if self.phase == ItemSelectPhase::Entering {
            self.frame_in_sinfo();
        }
    }

    /// CShopWindowBase::winFrameIn 2FB7B0 -> CreateShopWindow 2FB390 creates
    /// the switch window (2FB500..2FB54C) beside the list.
    fn frame_in_sinfo(&mut self) {
        self.sinfo_switch_bits = None;
        self.sinfo_switch_exit_bits = None;
        self.show_sinfo();
    }

    /// CShopWindowBase::ShowSInfoIcon(true) 2F9FF0..2FA03C: a new switch
    /// window only when none is live. Shop windows only.
    fn show_sinfo(&mut self) {
        if self.kind() == ItemSelectKind::Shop && self.sinfo_switch_bits.is_none() {
            self.sinfo_switch_bits = Some(0.0f32.to_bits());
        }
    }

    /// ShowSInfoIcon(false) 2F9FCC..2F9FEC, and DeleteShopWindow 2FB2F0 at
    /// frame-out: DeleteThis 2F6990 plays exit 0xA4 and drops the icon.
    fn hide_sinfo(&mut self) {
        if self.sinfo_switch_bits.take().is_some() {
            self.sinfo_switch_exit_bits = Some(0.0f32.to_bits());
        }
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
                        self.frame_in_sinfo();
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
                purchasable: true,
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
        self.run_with_pad_words(sync, input, pressed, repeated, false)
    }

    /// [`Self::run_with_pads`] with the Run's raw new-press Cross for the
    /// shop's money window: CShopMoneyWindow runs CMoneyWindowBase::Work
    /// (vtable 1571B0 +0x8C, USA38CDB0), which reads Radi+0x54E & 0x4000
    /// itself (38CEAC) whatever the cursor does. The cursor words get
    /// CCampCursor::Run's direction mask (USA31EF60..31EF78) here.
    pub fn run_with_pad_words(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        pressed: u16,
        repeated: u16,
        money_cross: bool,
    ) -> bool {
        if self.suspended {
            return false;
        }
        let (pressed, repeated) = super::list_navigation::camp_cursor_words(pressed, repeated);
        let (input, (pressed, repeated)) =
            super::list_navigation::tab_as_page(input, (pressed, repeated));
        self.fresh_pad = pressed;
        self.repeat_pad = repeated;
        for slot in [&mut self.detail_exit, &mut self.detail_exit_older] {
            if let Some(exit) = slot {
                exit.clock_bits = (exit.clock() + sync.max(0.0)).to_bits();
                if exit.clock() >= SHOP_TRANSITION_FRAMES {
                    *slot = None;
                }
            }
        }
        for bits in [
            &mut self.warning_bits,
            &mut self.warning_exit_bits,
            &mut self.sinfo_switch_bits,
            &mut self.sinfo_switch_exit_bits,
        ]
        .into_iter()
        .flatten()
        {
            *bits = (f32::from_bits(*bits) + sync.max(0.0)).to_bits();
        }
        // The closed warning window is deleted once its exit 354 has played.
        if let (Some(bits), Some(frames)) = (self.warning_exit_bits, self.warning_exit_frames)
            && f32::from_bits(bits) >= f32::from(frames)
        {
            self.warning_exit_bits = None;
        }
        let admitted = self.accepting_input();
        if self.detail.is_some() || self.warning_bits.is_some() {
            self.run_base(sync, None, money_cross);
            let had_detail = self.detail.is_some();
            if let Some(detail) = &mut self.detail {
                detail.clock_bits = (detail.clock() + sync.max(0.0)).to_bits();
            }
            // USA2F8D48 / 39A910: every fresh button except R3 closes the
            // child. The close press never reaches the retained list or
            // transaction. Only the shop plays a sound on the close.
            if admitted
                && pressed & 0xfffb != 0
                && let Some(detail) = self.detail.take()
            {
                // DeleteThis plays the exit; the element stays until it ends,
                // so a second closing detail can be live beside the first.
                if let Some(exit) = self.detail_exit.take() {
                    self.detail_exit_older = Some(exit);
                }
                self.detail_exit = Some(ItemSelectDetail {
                    item: detail.item,
                    clock_bits: 0.0f32.to_bits(),
                    serial: detail.serial,
                });
                if self.kind() == ItemSelectKind::Shop && pressed & 0xff0f != 0 {
                    self.pending_sounds.push(ItemSelectSound::Decide);
                }
                // CShopItemList::OnPush 2F8DB0: ShowSInfoIcon(true).
                self.show_sinfo();
            }
            // CPresentItemList::OnPush 39A958..39A98C: the same press then
            // closes the warning window (DeleteThis 399D60, exit 354) and
            // releases the cursor, silently.
            // CShopItemList::OnPush 2F8DC8..2F8E14 tests its warning (+0x11C)
            // only when no detail (+0x114) was open, and closes it on Cross
            // alone, silently, releasing the cursor.
            let warning_closes = if self.kind() == ItemSelectKind::Shop {
                !had_detail && pressed & CROSS != 0
            } else {
                pressed & 0xfffb != 0
            };
            if admitted && warning_closes && self.warning_bits.take().is_some() {
                self.warning_exit_bits = Some(0.0f32.to_bits());
                // CShopItemList::OnPush 2F8E0C: ShowSInfoIcon(true).
                self.show_sinfo();
            }
            return admitted && (input.is_some() || pressed != 0);
        }
        let opening = admitted
            && self.kind() != ItemSelectKind::Invalid
            && self.focus == ItemSelectFocus::List
            && pressed & SQUARE != 0
            && pressed & (CROSS | CIRCLE) == 0
            // CPresentItemList::OnPush 39A738: window type 6 has no detail
            // for its first row.
            && !(self.subtype == 6 && self.cursor == 0);
        self.run_base(sync, if opening { None } else { input }, money_cross);
        // CShopItemList::OnPush 2F8B48..2F8C58: Square counts the manager's
        // elements whose GetSingleID answers 1 (CCampDtlCmtWinBase 2FCD30:
        // the detail windows, closing ones included) and opens a detail
        // only below 2, for the row's item whatever it is (item 0 on an
        // empty list, whose row table UpdateItemData cleared) and for a
        // disabled sale row. CPresentItemList 39A7B0..39A86C opens the
        // present detail for any nonzero item.
        let shop = self.kind() == ItemSelectKind::Shop;
        let detail_item = if shop {
            (self.live_detail_exits() < 2)
                .then(|| self.rows.get(self.cursor).map_or(0, |row| row.item))
        } else {
            self.rows
                .get(self.cursor)
                .map(|row| row.item)
                .filter(|item| *item != 0)
        };
        if opening && let Some(item) = detail_item {
            // Holds the cursor (+470) and plays +D0 vt8.
            self.detail_serial = self.detail_serial.wrapping_add(1);
            self.detail = Some(ItemSelectDetail {
                item,
                clock_bits: 0.0f32.to_bits(),
                serial: self.detail_serial,
            });
            self.pending_sounds.push(ItemSelectSound::Decide);
            // CShopItemList::OnPush 2F8C3C: ShowSInfoIcon(false).
            self.hide_sinfo();
        }
        opening
    }

    /// Detail windows still playing their exit.
    fn live_detail_exits(&self) -> usize {
        usize::from(self.detail_exit.is_some()) + usize::from(self.detail_exit_older.is_some())
    }

    /// CShopWindowBase::SwitchParamWindow 2FA360.
    fn switch_panel(&mut self) {
        let param = self.panel.is_some_and(|panel| panel.param);
        self.panel_exit = Some(ShopPanel {
            param,
            clock_bits: 0.0f32.to_bits(),
        });
        self.panel = Some(ShopPanel {
            param: !param,
            clock_bits: 0.0f32.to_bits(),
        });
        self.pending_sounds.push(ItemSelectSound::WinMove);
    }

    /// Reads the warning window's exit 354 length (its widescreen member
    /// when one exists) from the camp PAF archive.
    pub fn install_paf_archive(
        &mut self,
        archive: &lycoris_formats::paf::PafArchive,
        widescreen: bool,
    ) -> std::io::Result<()> {
        self.paf_checked = true;
        let limits = lycoris_formats::paf::Limits::default();
        let base = PRESENT_WARNING_PAFS[2];
        let mut member = archive.member(usize::from(base), &limits)?;
        if widescreen
            && let Some(wide) = archive.member(usize::from(base + 1), &limits)?
            && wide.duration != u16::MAX
        {
            member = Some(wide);
        }
        self.warning_exit_frames = member
            .map(|paf| paf.duration)
            .filter(|duration| *duration != u16::MAX);
        Ok(())
    }

    pub fn set_param_facts(&mut self, facts: Option<ShopParamFacts>) {
        self.param_facts = facts;
    }

    /// `money_cross` is the Run's raw new-press Cross (CMoneyWindowBase::Work
    /// USA38CEAC); `input` may carry the queued or policy Confirm instead.
    fn run_base(&mut self, sync: f32, input: Option<WindowInput>, money_cross: bool) {
        if self.suspended {
            return;
        }
        let step = sync.max(0.0);
        if let Some(panel) = &mut self.panel {
            panel.clock_bits = (panel.clock() + step).to_bits();
        }
        if let Some(panel) = &mut self.panel_exit {
            panel.clock_bits = (panel.clock() + step).to_bits();
            if panel.clock() >= SHOP_PANEL_FRAMES {
                self.panel_exit = None;
            }
        }

        // CMoneyWindowBase::Work 38CDB0: status (+0xDC) 1 when the shown
        // money already equals the party's (38CF88) or a new Cross snaps it
        // (38CEAC..38CF64); 2 while it rolls (38CF68).
        let mut money_settled = false;
        if self.kind() == ItemSelectKind::Shop
            && matches!(
                self.phase,
                ItemSelectPhase::Active | ItemSelectPhase::Exiting
            )
        {
            if money_cross || input == Some(WindowInput::Confirm) {
                self.money_shown = self.money;
                self.money_roll_phase = 0;
                money_settled = true;
            } else if self.money_shown == self.money {
                self.money_roll_phase = 0;
                money_settled = true;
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
                // winRun state 2 (2FB908..2FB9D8): the stopped list waits for
                // the money window's status 1.
                if let Some(offer_equip) = self.settle {
                    if money_settled {
                        self.settle = None;
                        if offer_equip {
                            self.confirm_yes = true;
                            self.set_focus(ItemSelectFocus::Equip);
                        } else {
                            self.show_sinfo();
                        }
                    }
                    return;
                }
                if self.sinfo_after_equip && !self.equipment_pending {
                    self.sinfo_after_equip = false;
                    self.show_sinfo();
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
            // Square (2F8B48, 39A718): run_with_pads opens the detail and
            // holds the cursor; the press never pages.
            _ if self.fresh_pad & SQUARE != 0 => (
                true,
                if shop {
                    self.live_detail_exits() >= 2
                } else {
                    (self.subtype == 6 && self.cursor == 0)
                        || self.rows.get(self.cursor).is_none_or(|row| row.item == 0)
                },
            ),
            // R1 2F8C60: SwitchParamWindow swaps the right-hand panel and
            // plays PlayWinMoveSound; the cursor stays.
            _ if shop && self.fresh_pad & crate::pad::R1 != 0 => {
                self.switch_panel();
                (true, true)
            }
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
        let shop = self.kind() == ItemSelectKind::Shop;
        let Some(row) = self.rows.get(self.cursor).copied() else {
            // CPresentItemList::OnPush USA39A50C..39A618: an index at or
            // past the count plays the Warning sound. CShopItemList keeps
            // point 1 on an empty list (SetCursorPoints 2F906C) and reads row
            // 0 of a table UpdateItemData cleared (memset 2FAA1C): item 0
            // warns too (2F87D4..2F87F0).
            if self.kind() != ItemSelectKind::Invalid {
                self.pending_sounds.push(ItemSelectSound::Warning);
            }
            return true;
        };
        if !row.enabled {
            self.pending_sounds.push(ItemSelectSound::Warning);
            // CPresentItemList::OnPush 39A570..39A5EC: IsCanReceive false
            // opens CPresentWarningWindow (when none is open), holds the
            // cursor (+0x470) and plays the Warning sound. CShopItemList::
            // OnPush 2F8840..2F8924 does the same for a buy row that cannot
            // be received (or has no count), with packet 42, or 43 when
            // IsPurchase answers false; a sale row's own flag is only the
            // plain warning (2F87C4..2F87F0).
            let opens = match self.kind() {
                ItemSelectKind::Shop => self.subtype != 9,
                ItemSelectKind::Invalid => false,
                _ => true,
            };
            if opens && self.warning_bits.is_none() {
                self.warning_bits = Some(0.0f32.to_bits());
                self.warning_exit_bits = None;
                self.warning_packet = if shop && !row.purchasable {
                    SHOP_PURCHASE_WARNING_PACKET
                } else {
                    PRESENT_WARNING_PACKET
                };
                // CShopItemList::OnPush 2F88E8: ShowSInfoIcon(false), only
                // when the warning window was created.
                self.hide_sinfo();
            }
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
                // CShopItemList::OnPush 2F8AE0: ShowSInfoIcon(false) once the
                // count window exists.
                self.hide_sinfo();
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
                // CShopItemList::Work 2F8568..2F85A4: a count window that
                // ends without result 1 puts the cursor back and calls
                // ShowSInfoIcon(true).
                self.show_sinfo();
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
                // The count window ends without result 1 (Work 2F85A0).
                self.show_sinfo();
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
                // CShopItemList::Work 2F8544..2F8560 stops the list (result
                // 1) and deletes the count and subtotal windows; winRun
                // state 1 (2FB840..2FB8C8) books the purchase, and state 2
                // (2FB908..2FB9D8) waits for the money window before the
                // equip question (2FB944..2FB99C) or ShowSInfoIcon(true)
                // and a working list (2FB9A8..2FB9D4).
                self.set_focus(ItemSelectFocus::List);
                self.settle = Some(offer_equip);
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
            // winRun state 3, 2FBA38..2FBA64: any answer but 1 resets the
            // list, calls ShowSInfoIcon(true) and lets the list work.
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.set_focus(ItemSelectFocus::List);
                self.show_sinfo();
            }
            Some(WindowInput::Confirm) if !self.confirm_yes => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.set_focus(ItemSelectFocus::List);
                self.show_sinfo();
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                // State 4 (2FBA88..2FBAC8) shows it once JackModelChange
                // answers true.
                self.sinfo_after_equip = true;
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
        // CShopWindowBase::winFrameOut 2FB780 -> DeleteShopWindow 2FB2F0.
        self.hide_sinfo();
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
            && self.settle.is_none()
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
            detail_exit_older: self.detail_exit_older,
            panel: self.panel,
            panel_exit: self.panel_exit,
            param_facts: self.param_facts.clone(),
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
            warning: self
                .warning_bits
                .map(|bits| (self.warning_packet, bits, false))
                .or_else(|| {
                    self.warning_exit_bits
                        .map(|bits| (self.warning_packet, bits, true))
                }),
            sinfo_switch: self
                .sinfo_switch_bits
                .map(|bits| (bits, false))
                .or_else(|| self.sinfo_switch_exit_bits.map(|bits| (bits, true))),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_window/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_window/pad_word_tests.rs"]
mod pad_word_tests;
