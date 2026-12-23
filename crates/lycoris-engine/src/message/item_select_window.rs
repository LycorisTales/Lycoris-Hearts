use super::window::{WindowInput, WindowParam};
use crate::pad::{DOWN, LEFT, RIGHT, SQUARE, UP, cancel_button, confirm_button};

pub const VISIBLE_ROWS: usize = 8;
pub const SHOP_TRANSITION_FRAMES: f32 = 9.0;
/// The exits the frame-out can start: the lists (0x0E, 0x4A), the info panels
/// (0x22, 0x56), the shop's parameter panel, money, bag count and switch
/// window, the count card and its subtotal, and the asks.
pub const EXIT_PAF_IDS: [u16; 14] = [
    0x0E, 0x4A, 0x22, 0x56, 0x90, 0x86, 0x13A, 0xA4, 0x74, 0x9A, 0x2E, 0x62, 0x19E, 0x34,
];
pub const COMMON_TRANSITION_FRAMES: f32 = 11.0;
pub const RESULT_LOADING: i32 = -1;
/// The count window's up, down, left and right PAFs.
pub const COUNT_UP_PAF: u16 = 118;
pub const COUNT_DOWN_PAF: u16 = 120;
pub const COUNT_LEFT_PAF: u16 = 122;
pub const COUNT_RIGHT_PAF: u16 = 124;
/// Each of the four count PAFs lasts seven frames.
pub const COUNT_ANIM_FRAMES: f32 = 7.0;
/// The count card's entry PAF.
pub const COUNT_ENTRY_PAF: u16 = 112;
pub const RESULT_IDLE: i32 = 0;
pub const RESULT_END: i32 = 1;
/// Every list scroll PAF whose length the window reads: the shop's down and
/// up row scrolls and its purchase and sale settles, then the present list's
/// down and up row scrolls and its settles for setups 0x0A and 0x16.
pub const SCROLL_PAF_IDS: [u16; 8] = [0x4E, 0x50, 0x4C, 0x6C, 0x12, 0x14, 0x10, 0x18];

/// A list's `[down, up, settle]` scroll PAFs: Down at the bottom point plays
/// the first, Up at the top point the second, and a scroll's end the settle.
#[must_use]
pub const fn list_scroll_pafs(kind: ItemSelectKind, subtype: u8) -> Option<[u16; 3]> {
    match kind {
        ItemSelectKind::Invalid => None,
        ItemSelectKind::Shop => Some([0x4E, 0x50, if subtype == 8 { 0x4C } else { 0x6C }]),
        _ => Some([
            0x12,
            0x14,
            if matches!(subtype, 1 | 3 | 5) {
                0x18
            } else {
                0x10
            },
        ]),
    }
}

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
    /// The present's separate Continue/Cancel child.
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
    /// The shop row's own maximum quantity, independent of the merchant's possession quantity.
    pub maximum_quantity: u8,

    pub source_slot: u32,
    pub kind: u8,
    pub price: u32,
    pub owned: u16,
    /// The shop row's flag that shows its collection marker sprite.
    pub owned_marker: bool,
    pub enabled: bool,
    /// False only for a buy list whose customer's money is below the item's
    /// undiscounted price. It picks the shop warning's packet.
    #[serde(default)]
    pub purchasable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemSelectAction {
    /// The gift consumes the donor's selected item; it does not add it to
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
    /// The window move sound, id 15.
    WinMove,
    Cancel,
    Warning,
    MoneyUp,
    MoneyDown,
}

/// The shop's right-hand panel: the simple info (PAF 82/84/86) or, after R1, the character
/// parameter window (PAF 0x8C/0x8E/0x90). Switching deletes the live one (its exit plays) and
/// creates the other (its entry plays).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShopPanel {
    pub param: bool,
    clock_bits: u32,
    /// A deleted panel's entry clock when it was deleted: its exit plays on
    /// from that pose.
    #[serde(default = "settled_entry_bits")]
    entry_bits: u32,
}

fn settled_entry_bits() -> u32 {
    f32::MAX.to_bits()
}

impl ShopPanel {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// Where a deleted panel's entry stood when it was deleted.
    #[must_use]
    pub fn entry(self) -> f32 {
        f32::from_bits(self.entry_bits)
    }
}

/// The shop's simple-info switch window: it builds PAF 0xA0 with no window data and plays no
/// entry; deleting it plays exit 0xA4. Once its animation has stopped it creates a change icon
/// at object 1's sprite, the shop's icon pair 1: setup 0x18C, looping 0x190. Deleting the icon
/// stops it at once (no exit).
pub const SHOP_SINFO_SWITCH_PAF: u16 = 0xA0;
pub const SHOP_SINFO_SWITCH_EXIT_PAF: u16 = 0xA4;
pub const SHOP_SINFO_ICON_PAFS: (u16, u16) = (0x18C, 0x190);

/// The panels' entry and exit PAFs each last 9 frames.
pub const SHOP_PANEL_FRAMES: f32 = 9.0;
/// The shop's bag count window: setup, entry and exit PAFs.
pub const SHOP_BAG_COUNT_SETUP: u16 = 0x136;
pub const SHOP_BAG_COUNT_ENTRY: u16 = 0x138;
pub const SHOP_BAG_COUNT_EXIT: u16 = 0x13A;
pub const SHOP_PARAM_SETUP: u16 = 0x8C;
pub const SHOP_PARAM_ENTRY: u16 = 0x8E;
pub const SHOP_PARAM_EXIT: u16 = 0x90;

/// The customer's live facts behind the shop's character parameter window.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShopParamFacts {
    /// The character's HP and its ceiling: the gauge and number (objects 4/9).
    pub hp: i32,
    pub ceiling: i32,
    /// The attack and defense with the equipped items.
    pub attack: i32,
    pub defense: i32,
    /// The base attack and defense: two record halfword sums each, before any item.
    pub attack_base: i32,
    pub defense_base: i32,
    /// Two more record halfword sums, clamped 0..999 (objects 12 and 14).
    pub raw: [i32; 2],
    /// Per listed item: its kind and its parameter value for that kind.
    pub try_on: Vec<(u16, u8, i32)>,
}

/// What the parameter window shows for one tried-on item.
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
    /// Attack and defense add the item's value only when its kind matches,
    /// so a non-equipment item shows the bare sums. A weapon shows its attack
    /// (red when lower, blue when higher) beside the live defense; armour the
    /// reverse. Item 0 keeps both live.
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
    /// Where the closing window's entry stood when it was deleted.
    #[serde(default = "settled_entry_bits")]
    entry_bits: u32,
    /// Where the closing count card's entry stood when it was deleted.
    #[serde(default = "settled_entry_bits")]
    quantity_entry_bits: u32,
}

impl ItemSelectModalValues {
    /// The closing window's entry pose: its exit plays on from there.
    #[must_use]
    pub fn entry(self) -> f32 {
        f32::from_bits(self.entry_bits)
    }

    /// The closing count card's (and subtotal's) entry pose.
    #[must_use]
    pub fn quantity_entry(self) -> f32 {
        f32::from_bits(self.quantity_entry_bits)
    }
}

/// The read-only detail child (the shop's, or the present's for every present list kind)
/// retains its item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemSelectDetail {
    pub item: u16,
    clock_bits: u32,
    /// Which detail window this is (one window from its creation by the push
    /// to the end of its exit), so its text follows it from the open slot to
    /// the closing ones.
    #[serde(default)]
    pub serial: u32,
    /// A closing detail's entry clock when it was deleted.
    #[serde(default = "settled_entry_bits")]
    entry_bits: u32,
}

impl ItemSelectDetail {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// Where a closing detail's entry stood when it was deleted: its exit
    /// plays on from that pose.
    #[must_use]
    pub fn entry(self) -> f32 {
        f32::from_bits(self.entry_bits)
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
    /// `None` until the first R1: the setup's own simple info.
    pub panel: Option<ShopPanel>,
    pub panel_exit: Option<ShopPanel>,
    pub param_facts: Option<ShopParamFacts>,
    pub cursor: usize,
    pub first: usize,
    pub rows: Vec<ItemSelectRow>,
    pub quantity: u8,
    /// The count window's step is 10 (cursor point 2) rather than 1.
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
    /// The list's warning window: its packet, clock and whether it is playing
    /// its exit.
    #[serde(default)]
    pub warning: Option<(u16, u32, bool)>,
    /// The shop's simple-info switch window: its clock and whether it is
    /// playing its exit 0xA4.
    #[serde(default)]
    pub sinfo_switch: Option<(u32, bool)>,
    /// The shop's bag count window's number: the current character's
    /// normal inventory slots out of 200.
    #[serde(default)]
    pub carried_count: Option<u32>,
    /// The top row the list's rows still show while a scroll waits for its
    /// end.
    #[serde(default)]
    pub scroll_from: Option<usize>,
    /// The one-row scroll PAF playing (`0` when none).
    #[serde(default)]
    pub scroll_paf: u16,
    #[serde(default)]
    scroll_clock_bits: u32,
    /// The settle PAF's clock since the last scroll end.
    #[serde(default)]
    scroll_settle_bits: Option<u32>,
    /// Where the list's entry (with its panels', bag count's and money's)
    /// stood when the frame-out deleted them.
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    /// The count card's (and subtotal's) entry clock.
    #[serde(default = "settled_entry_bits")]
    quantity_clock_bits: u32,
    /// Where a closed warning window's entry stood when it closed.
    #[serde(default = "settled_entry_bits")]
    warning_entry_bits: u32,
    /// The shop list has been deleted by its cancel.
    #[serde(default)]
    pub list_deleted: bool,
    /// The deleted list's exit clock and entry pose while its exit plays.
    #[serde(default)]
    list_exit: Option<(u32, u32)>,
    /// The frame-out's exit has destroyed the list.
    #[serde(default)]
    pub list_gone: bool,
    /// After a held scroll, the list's settle clock once its exit has ended.
    #[serde(default)]
    exit_settle_bits: Option<u32>,
    /// The list's scroll hand.
    #[serde(default)]
    pub scroll_hand: Option<crate::world::camp_equipment::EquipmentScrollHand>,
    /// The hand is on the shop's reset rows.
    #[serde(default)]
    pub scroll_hand_reset: bool,
}

impl ItemSelectSnapshot {
    /// The exiting list's entry pose: its exit plays on from there.
    #[must_use]
    pub fn exit_entry(&self) -> f32 {
        f32::from_bits(self.exit_entry_bits)
    }

    #[must_use]
    pub fn quantity_clock(&self) -> f32 {
        f32::from_bits(self.quantity_clock_bits)
    }

    /// The closed warning window's entry pose.
    #[must_use]
    pub fn warning_entry(&self) -> f32 {
        f32::from_bits(self.warning_entry_bits)
    }

    /// The deleted shop list's exit clock and entry pose while its exit
    /// plays.
    #[must_use]
    pub fn list_exit(&self) -> Option<(f32, f32)> {
        self.list_exit
            .map(|(exit, entry)| (f32::from_bits(exit), f32::from_bits(entry)))
    }

    /// The list still draws: live, or playing its exit.
    #[must_use]
    pub fn list_shown(&self) -> bool {
        (!self.list_deleted || self.list_exit.is_some()) && !self.list_gone
    }

    /// After a held scroll, the list's settle clock once its exit has ended:
    /// the settle sets the list's pose over its exit.
    #[must_use]
    pub fn exit_settle_clock(&self) -> Option<f32> {
        self.exit_settle_bits.map(f32::from_bits)
    }

    /// The list's `[down, up, settle]` scroll PAFs.
    #[must_use]
    pub const fn scroll_pafs(&self) -> Option<[u16; 3]> {
        list_scroll_pafs(self.kind, self.subtype)
    }

    #[must_use]
    pub fn scroll_clock(&self) -> f32 {
        f32::from_bits(self.scroll_clock_bits)
    }

    /// The settle PAF's clock; `None` before the first scroll end.
    #[must_use]
    pub fn scroll_settle_clock(&self) -> Option<f32> {
        self.scroll_settle_bits.map(f32::from_bits)
    }

    /// The row a one-row scroll brings in, drawn on the list's ninth row
    /// objects while its PAF plays.
    #[must_use]
    pub fn scroll_row(&self) -> Option<usize> {
        let from = self.scroll_from?;
        (self.scroll_paf != 0).then_some(if self.first > from {
            from + VISIBLE_ROWS
        } else {
            self.first
        })
    }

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

    /// The parameter window's numbers for the item under the cursor.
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
    /// `None` until the first R1: the setup's own simple info.
    pub panel: Option<ShopPanel>,
    pub panel_exit: Option<ShopPanel>,
    pub param_facts: Option<ShopParamFacts>,
    pub cursor: usize,
    pub first: usize,
    pub rows: Vec<ItemSelectRow>,
    pub quantity: u8,
    /// The count window's step is 10 (cursor point 2) rather than 1.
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
    /// This Run's repeat word, which pages a bound list.
    repeat_pad: u16,
    /// The warning window (PAF 350/352/354, its packet centred on object 3):
    /// its entry clock while open.
    #[serde(default)]
    pub warning_bits: Option<u32>,
    /// A closed warning window playing its exit 354, with its exit clock.
    #[serde(default)]
    pub warning_exit_bits: Option<u32>,
    /// The packet the warning window shows: 42 for the present lists; the
    /// shop's 42, or 43 when the purchase is not affordable.
    #[serde(default)]
    pub warning_packet: u16,
    /// The shop's simple-info switch window: its clock while live (showing
    /// the icon creates one when none is live, hiding it deletes it).
    #[serde(default)]
    pub sinfo_switch_bits: Option<u32>,
    /// A deleted switch window playing its exit 0xA4, with its exit clock.
    #[serde(default)]
    pub sinfo_switch_exit_bits: Option<u32>,
    /// An accepted purchase waiting for the shop's settle state: the money
    /// window's status reads 1 once the shown money equals the party's.
    /// `Some(true)` when the equip question follows.
    #[serde(default)]
    pub settle: Option<bool>,
    /// An equip Yes waiting for the model change to finish.
    #[serde(default)]
    pub sinfo_after_equip: bool,
    /// The last detail window's serial ([`ItemSelectDetail::serial`]).
    #[serde(default)]
    pub detail_serial: u32,
    /// The warning window's exit 354 length: its element (and its message
    /// text) goes once the exit has played.
    #[serde(default)]
    pub warning_exit_frames: Option<u16>,
    /// The camp PAF archive has been read for [`Self::warning_exit_frames`].
    #[serde(default)]
    pub paf_checked: bool,
    /// The lengths of [`EXIT_PAF_IDS`], read from the camp PAF archive.
    #[serde(default)]
    exit_paf_frames: [Option<u16>; 14],
    /// How long the frame-out's exits run: the longest exit it started.
    #[serde(default)]
    exit_length_bits: u32,
    /// The frame-out came while the list scrolled and the cursor held it.
    #[serde(default)]
    exit_held_scroll: bool,
    /// The shop's bag count: the current character's possession slots, or
    /// `None` when that character has no personal data.
    #[serde(default)]
    pub carried_count: Option<u32>,
    /// The cursor waits on a list scroll (a one-row scroll, a wrap or a bound
    /// page): no push reaches the list until the list's PAFs stop, when the
    /// rows update and the settle PAF plays.
    #[serde(default)]
    pub scroll_pending: bool,
    /// The top row the list's rows still show while a scroll waits.
    #[serde(default)]
    pub scroll_from: Option<usize>,
    /// The one-row scroll PAF playing (`0` when none), with its clock.
    #[serde(default)]
    pub scroll_paf: u16,
    #[serde(default)]
    scroll_clock_bits: u32,
    /// The settle PAF's clock since the last scroll end.
    #[serde(default)]
    scroll_settle_bits: Option<u32>,
    /// The lengths of [`SCROLL_PAF_IDS`], read from the camp PAF archive.
    #[serde(default)]
    scroll_paf_frames: [Option<u16>; 8],
    /// The shop list's scroll hand: it slides to the cursor's row.
    #[serde(default)]
    scroll_hand: crate::world::camp_equipment::EquipmentScrollHand,
    /// The shop list's reset moved the hand onto rows 0x15..0x1C.
    #[serde(default)]
    scroll_hand_reset: bool,
    /// Where the list's entry stood when the frame-out deleted it.
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    /// The count card's entry clock: from its opening, through the price
    /// ask over it, until it is deleted.
    #[serde(default = "settled_entry_bits")]
    quantity_clock_bits: u32,
    /// Where a closed warning window's entry stood when it closed.
    #[serde(default = "settled_entry_bits")]
    warning_exit_entry_bits: u32,
    /// The count card's entry length, read from the camp PAF archive.
    #[serde(default)]
    count_entry_frames: Option<u16>,
    /// The shop list's cancel waits for the manager's next Run to delete it.
    #[serde(default)]
    list_close_pending: bool,
    /// The shop list has been deleted; the other windows wait for the
    /// frame-out.
    #[serde(default)]
    list_deleted: bool,
    /// The deleted list's exit clock, until its exit ends.
    #[serde(default)]
    list_exit_bits: Option<u32>,
    #[serde(default = "settled_entry_bits")]
    list_exit_entry_bits: u32,
    /// The manager's calls on its cursor.
    #[serde(default)]
    pub cursor_calls: crate::cursor_orbit::CursorCalls,
}

/// The warning window's setup, entry and exit PAFs.
pub const PRESENT_WARNING_PAFS: [u16; 3] = [350, 352, 354];
/// The packet the present list's warning window shows, centred on object 3.
pub const PRESENT_WARNING_PACKET: u16 = 42;
/// The packet the shop shows instead when the purchase is not affordable, the shop's
/// not-enough-money line.
pub const SHOP_PURCHASE_WARNING_PACKET: u16 = 43;

impl Default for ItemSelectWindow {
    fn default() -> Self {
        Self {
            scroll_hand: Default::default(),
            scroll_hand_reset: false,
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
            exit_paf_frames: [None; 14],
            exit_length_bits: 0,
            exit_held_scroll: false,
            paf_checked: false,
            carried_count: None,
            scroll_pending: false,
            scroll_from: None,
            scroll_paf: 0,
            scroll_clock_bits: 0.0f32.to_bits(),
            scroll_settle_bits: None,
            scroll_paf_frames: [None; 8],
            exit_entry_bits: settled_entry_bits(),
            quantity_clock_bits: settled_entry_bits(),
            warning_exit_entry_bits: settled_entry_bits(),
            count_entry_frames: None,
            list_close_pending: false,
            list_deleted: false,
            list_exit_bits: None,
            list_exit_entry_bits: settled_entry_bits(),
            cursor_calls: crate::cursor_orbit::CursorCalls::default(),
        }
    }
}

impl ItemSelectWindow {
    /// The list has been deleted before the frame-out.
    #[must_use]
    pub const fn list_deleted(&self) -> bool {
        self.list_deleted
    }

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
        self.scroll_hand = Default::default();
        self.scroll_hand_reset = false;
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
        self.scroll_pending = false;
        self.scroll_from = None;
        self.scroll_paf = 0;
        self.scroll_clock_bits = 0.0f32.to_bits();
        self.scroll_settle_bits = None;
        self.list_close_pending = false;
        self.list_deleted = false;
        self.list_exit_bits = None;
        if self.phase == ItemSelectPhase::Entering {
            self.frame_in_sinfo();
            self.cursor_calls.create();
        }
    }

    /// The shop's frame-in creates the switch window beside the list.
    fn frame_in_sinfo(&mut self) {
        self.sinfo_switch_bits = None;
        self.sinfo_switch_exit_bits = None;
        self.show_sinfo();
    }

    /// Showing the icon: a new switch window only when none is live. Shop
    /// windows only.
    /// After a purchase settles the shop list resets onto rows 0x15..0x1C,
    /// whose anchors travel 224.
    fn reset_shop_list(&mut self) {
        if self.kind() == ItemSelectKind::Shop {
            self.scroll_hand.rebind(224);
            self.scroll_hand_reset = true;
        }
    }

    fn show_sinfo(&mut self) {
        if self.kind() == ItemSelectKind::Shop && self.sinfo_switch_bits.is_none() {
            self.sinfo_switch_bits = Some(0.0f32.to_bits());
        }
    }

    /// Hiding the icon, also at frame-out: the switch window plays exit 0xA4
    /// and drops the icon.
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
                        // The frame-in makes the windows and their cursor.
                        self.cursor_calls.create();
                    }
                }
            }
            12 => {
                if !matches!(
                    self.phase,
                    ItemSelectPhase::WaitingParameter
                        | ItemSelectPhase::Exiting
                        | ItemSelectPhase::Finished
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

    /// Square is a raw push bit, absent from the common WindowInput enum;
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

    /// [`Self::run_with_pads`] with the Run's raw new-press confirm for the
    /// shop's money window, which reads new-press confirm itself
    /// whatever the cursor does. The cursor words get the cursor's direction
    /// mask here.
    pub fn run_with_pad_words(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        pressed: u16,
        repeated: u16,
        money_confirm: bool,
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
        self.advance_scroll(sync);
        if self.kind() != ItemSelectKind::Invalid {
            // The hand shows while the list has the focus, and slides in only
            // while the list's own PAFs are still.
            let count = u8::try_from(self.rows.len()).unwrap_or(u8::MAX);
            let selected = u8::try_from(self.cursor).unwrap_or(u8::MAX);
            let working = self.phase == ItemSelectPhase::Active
                && self.focus == ItemSelectFocus::List
                && !self.list_deleted;
            let moving = self.scroll_pending || self.scroll_paf != 0;
            self.scroll_hand
                .tick(count, selected, moving, working, sync.max(0.0));
        }
        // The cursor ends a waiting scroll once the list's PAFs stop, then
        // takes this Run's push. A frame-out's exit keeps the list moving.
        if self.scroll_pending && !self.list_animating() {
            self.end_scroll();
        }
        let admitted = self.accepting_input();
        if self.detail.is_some() || self.warning_bits.is_some() {
            self.run_base(sync, None, money_confirm);
            let had_detail = self.detail.is_some();
            if let Some(detail) = &mut self.detail {
                detail.clock_bits = (detail.clock() + sync.max(0.0)).to_bits();
            }
            // Every fresh button except R3 closes the child. The close press
            // never reaches the list or transaction behind it. Only the shop
            // plays a sound on the close.
            if admitted
                && pressed & 0xfffb != 0
                && let Some(detail) = self.detail.take()
            {
                // Deleting plays the exit; the element stays until it ends,
                // so a second closing detail can be live beside the first.
                if let Some(exit) = self.detail_exit.take() {
                    self.detail_exit_older = Some(exit);
                }
                self.detail_exit = Some(ItemSelectDetail {
                    item: detail.item,
                    clock_bits: 0.0f32.to_bits(),
                    serial: detail.serial,
                    entry_bits: detail.clock_bits,
                });
                if self.kind() == ItemSelectKind::Shop && pressed & 0xff0f != 0 {
                    self.pending_sounds.push(ItemSelectSound::Decide);
                }
                // Show the simple-info icon again.
                self.show_sinfo();
            }
            // In the present list the same press then closes the warning
            // window (exit 354) and releases the cursor, silently. The shop
            // tests its warning only when no detail was open, and closes it on
            // confirm alone, silently, releasing the cursor.
            let warning_closes = if self.kind() == ItemSelectKind::Shop {
                !had_detail && pressed & confirm_button() != 0
            } else {
                pressed & 0xfffb != 0
            };
            if admitted
                && warning_closes
                && let Some(entry) = self.warning_bits.take()
            {
                // Its exit plays on from where its entry stood.
                self.warning_exit_entry_bits = entry;
                self.warning_exit_bits = Some(0.0f32.to_bits());
                // Show the simple-info icon again.
                self.show_sinfo();
            }
            return admitted && (input.is_some() || pressed != 0);
        }
        let opening = admitted
            && self.kind() != ItemSelectKind::Invalid
            && self.focus == ItemSelectFocus::List
            && pressed & SQUARE != 0
            && pressed & (confirm_button() | cancel_button()) == 0
            // Window type 6 has no detail for its first row.
            && !(self.subtype == 6 && self.cursor == 0);
        self.run_base(sync, if opening { None } else { input }, money_confirm);
        // Shop: Square counts the manager's detail windows (closing ones
        // included) and opens a detail only below 2, for the row's item
        // whatever it is (item 0 on an empty list, whose row table was
        // cleared) and for a disabled sale row. The present opens its detail
        // for any nonzero item.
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
            // Holds the cursor and plays the decide sound.
            self.detail_serial = self.detail_serial.wrapping_add(1);
            self.detail = Some(ItemSelectDetail {
                item,
                clock_bits: 0.0f32.to_bits(),
                serial: self.detail_serial,
                entry_bits: settled_entry_bits(),
            });
            self.pending_sounds.push(ItemSelectSound::Decide);
            // Hide the simple-info icon.
            self.hide_sinfo();
        }
        opening
    }

    /// Detail windows still playing their exit.
    fn live_detail_exits(&self) -> usize {
        usize::from(self.detail_exit.is_some()) + usize::from(self.detail_exit_older.is_some())
    }

    /// Swap the shop's right-hand panel.
    fn switch_panel(&mut self) {
        let param = self.panel.is_some_and(|panel| panel.param);
        // The first panel's entry runs with the list's.
        let list_entry = if self.phase == ItemSelectPhase::Entering {
            self.phase_clock_bits
        } else {
            settled_entry_bits()
        };
        let entry_bits = self.panel.map_or(list_entry, |panel| panel.clock_bits);
        self.panel_exit = Some(ShopPanel {
            param,
            clock_bits: 0.0f32.to_bits(),
            entry_bits,
        });
        self.panel = Some(ShopPanel {
            param: !param,
            clock_bits: 0.0f32.to_bits(),
            entry_bits: settled_entry_bits(),
        });
        self.pending_sounds.push(ItemSelectSound::WinMove);
    }

    /// Reads the warning window's exit 354 length and the list's scroll PAF
    /// lengths (each one's widescreen member when it exists) from the camp
    /// PAF archive.
    pub fn install_paf_archive(
        &mut self,
        archive: &lycoris_formats::paf::PafArchive,
        widescreen: bool,
    ) -> std::io::Result<()> {
        self.paf_checked = true;
        let limits = lycoris_formats::paf::Limits::default();
        let frames = |base: u16| -> std::io::Result<Option<u16>> {
            let mut member = archive.member(usize::from(base), &limits)?;
            if widescreen
                && let Some(wide) = archive.member(usize::from(base + 1), &limits)?
                && wide.duration != u16::MAX
            {
                member = Some(wide);
            }
            Ok(member
                .map(|paf| paf.duration)
                .filter(|duration| *duration != u16::MAX))
        };
        self.warning_exit_frames = frames(PRESENT_WARNING_PAFS[2])?;
        self.count_entry_frames = frames(COUNT_ENTRY_PAF)?;
        for (slot, id) in self.scroll_paf_frames.iter_mut().zip(SCROLL_PAF_IDS) {
            *slot = frames(id)?;
        }
        for (slot, id) in self.exit_paf_frames.iter_mut().zip(EXIT_PAF_IDS) {
            *slot = frames(id)?;
        }
        Ok(())
    }

    /// A scroll PAF's length; one the archive lacks never moves.
    fn scroll_paf_length(&self, paf: u16) -> f32 {
        SCROLL_PAF_IDS
            .iter()
            .position(|id| *id == paf)
            .and_then(|slot| self.scroll_paf_frames[slot])
            .map_or(0.0, f32::from)
    }

    /// The list window's own PAFs move: its entry, a one-row scroll or the
    /// settle.
    fn list_animating(&self) -> bool {
        // The frame-out's exit stopped the scroll and moves the list itself.
        if self.phase == ItemSelectPhase::Exiting && !self.list_deleted {
            return self.phase_clock() < self.list_exit_length();
        }
        let scrolling = self.scroll_paf != 0
            && f32::from_bits(self.scroll_clock_bits) < self.scroll_paf_length(self.scroll_paf);
        self.phase == ItemSelectPhase::Entering || scrolling || self.settling()
    }

    fn settling(&self) -> bool {
        self.scroll_settle_bits
            .is_some_and(|bits| f32::from_bits(bits) < self.settle_length())
    }

    fn settle_length(&self) -> f32 {
        list_scroll_pafs(self.kind(), self.subtype)
            .map_or(0.0, |[_, _, settle]| self.scroll_paf_length(settle))
    }

    fn exit_paf_length(&self, id: u16) -> Option<f32> {
        EXIT_PAF_IDS
            .iter()
            .position(|exit| *exit == id)
            .and_then(|slot| self.exit_paf_frames[slot])
            .map(f32::from)
    }

    /// The list's own exit length.
    #[must_use]
    pub fn list_exit_length(&self) -> f32 {
        let id = if self.kind() == ItemSelectKind::Shop {
            0x4A
        } else {
            0x0E
        };
        self.exit_paf_length(id)
            .unwrap_or_else(|| self.transition_frames())
    }

    /// A frame-out during a held scroll: once the list's exit ends the
    /// cursor ends the scroll, and the list plays its settle before it is
    /// destroyed. The settle's clock while it plays.
    #[must_use]
    pub fn exit_scroll_end(&self) -> Option<f32> {
        (matches!(
            self.phase,
            ItemSelectPhase::Exiting | ItemSelectPhase::Finished
        ) && self.exit_held_scroll)
            .then(|| self.scroll_settle_bits.map(f32::from_bits))
            .flatten()
            .filter(|_| !self.scroll_pending)
    }

    /// The cursor still holds a scroll: the scroll plays, or the frame-out's
    /// exit stopped it and has not ended.
    #[must_use]
    pub fn cursor_scroll_held(&self) -> bool {
        self.scroll_paf != 0
            || self
                .exit_scroll_end()
                .is_some_and(|clock| clock < self.settle_length())
    }

    /// The list still lives during the frame-out's exits: until its exit
    /// ends, or after a held scroll until its settle ends.
    #[must_use]
    pub fn list_alive_in_exit(&self) -> bool {
        if self.list_deleted {
            return false;
        }
        if self.exit_held_scroll {
            return self.scroll_pending
                || self
                    .exit_scroll_end()
                    .is_some_and(|clock| clock < self.settle_length());
        }
        self.phase_clock() < self.list_exit_length()
    }

    /// The list is destroyed this Run: its exit, or after a held scroll its
    /// settle, has just ended.
    #[must_use]
    pub fn list_cleared_in_exit(&self, sync: f32) -> bool {
        if !matches!(
            self.phase,
            ItemSelectPhase::Exiting | ItemSelectPhase::Finished
        ) || self.list_deleted
        {
            return false;
        }
        let (clock, end) = if self.exit_held_scroll {
            match self.scroll_settle_bits {
                Some(bits) if !self.scroll_pending => (f32::from_bits(bits), self.settle_length()),
                _ => return false,
            }
        } else {
            (self.phase_clock(), self.list_exit_length())
        };
        clock >= end && clock - sync.max(0.0) < end
    }

    fn advance_scroll(&mut self, sync: f32) {
        let step = sync.max(0.0);
        // The frame-out's exit stops the scroll where it stands.
        if self.phase == ItemSelectPhase::Exiting && self.exit_held_scroll && self.scroll_pending {
            return;
        }
        if self.scroll_paf != 0 {
            self.scroll_clock_bits = (f32::from_bits(self.scroll_clock_bits) + step).to_bits();
        }
        if let Some(bits) = &mut self.scroll_settle_bits {
            *bits = (f32::from_bits(*bits) + step).to_bits();
        }
    }

    /// The scroll's end: the rows update to the new top and the settle PAF
    /// plays.
    fn end_scroll(&mut self) {
        self.scroll_pending = false;
        self.scroll_from = None;
        self.scroll_paf = 0;
        self.scroll_clock_bits = 0.0f32.to_bits();
        self.scroll_settle_bits = Some(0.0f32.to_bits());
    }

    /// Down at the bottom point of a bound list: below the last page the rows
    /// scroll one down with the down PAF and the cursor takes the arriving
    /// row; on the last page only a fresh Down wraps to the top, and a held
    /// one stops. Refused while the list's PAFs move.
    fn scroll_rows_down(&mut self) {
        let Some([down, _, _]) = list_scroll_pafs(self.kind(), self.subtype) else {
            return;
        };
        if self.list_animating() {
            return;
        }
        if self.first + VISIBLE_ROWS < self.rows.len() {
            self.begin_scroll(down);
            self.first += 1;
            self.cursor = self.first + VISIBLE_ROWS - 1;
        } else if self.fresh_pad & DOWN != 0 {
            self.begin_scroll(0);
            self.first = 0;
            self.cursor = 0;
        }
    }

    /// Up at the top point of a bound list: above the first page the rows
    /// scroll one up with the up PAF; on the first page only a fresh Up wraps
    /// to the last row.
    fn scroll_rows_up(&mut self) {
        let Some([_, up, _]) = list_scroll_pafs(self.kind(), self.subtype) else {
            return;
        };
        if self.list_animating() {
            return;
        }
        if self.first > 0 {
            self.begin_scroll(up);
            self.first -= 1;
            self.cursor = self.first;
        } else if self.fresh_pad & UP != 0 {
            self.begin_scroll(0);
            self.first = self.rows.len().saturating_sub(VISIBLE_ROWS);
            self.cursor = self.rows.len() - 1;
        }
    }

    /// A row scroll (`paf`) or a wrap (`0`, no PAF) keeps the old rows until
    /// its end.
    fn begin_scroll(&mut self, paf: u16) {
        self.scroll_pending = true;
        self.scroll_from = Some(self.first);
        self.scroll_paf = paf;
        self.scroll_clock_bits = 0.0f32.to_bits();
    }

    pub fn set_param_facts(&mut self, facts: Option<ShopParamFacts>) {
        self.param_facts = facts;
    }

    pub fn set_carried_count(&mut self, count: Option<u32>) {
        self.carried_count = count;
    }

    /// `money_confirm` is the Run's raw new-press confirm the money window reads;
    /// `input` may carry the queued or policy Confirm instead.
    fn run_base(&mut self, sync: f32, input: Option<WindowInput>, money_confirm: bool) {
        if self.suspended {
            return;
        }
        let step = sync.max(0.0);
        // Deleted by the frame-out, the live panel's entry stops where it is.
        if self.phase != ItemSelectPhase::Exiting
            && let Some(panel) = &mut self.panel
        {
            panel.clock_bits = (panel.clock() + step).to_bits();
        }
        if let Some(panel) = &mut self.panel_exit {
            panel.clock_bits = (panel.clock() + step).to_bits();
            if panel.clock() >= SHOP_PANEL_FRAMES {
                self.panel_exit = None;
            }
        }
        if let Some(bits) = &mut self.list_exit_bits {
            *bits = (f32::from_bits(*bits) + step).to_bits();
            if f32::from_bits(*bits) >= SHOP_TRANSITION_FRAMES {
                self.list_exit_bits = None;
            }
        }

        // Money window status: 1 when the shown money already equals the
        // party's or a new confirm snaps it; 2 while it rolls.
        let mut money_settled = false;
        if self.kind() == ItemSelectKind::Shop
            && matches!(
                self.phase,
                ItemSelectPhase::Active | ItemSelectPhase::Exiting
            )
        {
            if money_confirm || input == Some(WindowInput::Confirm) {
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
            ItemSelectPhase::WaitingParameter => {}
            // The exit clock runs on past the end.
            ItemSelectPhase::Finished => self.advance_clock(sync),
            // The list takes its pushes while its entry still plays.
            ItemSelectPhase::Entering | ItemSelectPhase::Active => {
                // The shop's cancel: the manager's next Run deletes the list
                // alone; the other windows stay until the frame-out.
                if std::mem::take(&mut self.list_close_pending) {
                    self.delete_list();
                }
                if self.phase == ItemSelectPhase::Entering {
                    self.advance_clock(sync);
                    if self.phase_clock() >= self.transition_frames() {
                        self.phase = ItemSelectPhase::Active;
                        self.phase_clock_bits = 0.0f32.to_bits();
                    }
                } else {
                    self.idle_runs = self.idle_runs.saturating_add(1);
                }
                self.focus_clock_bits =
                    (f32::from_bits(self.focus_clock_bits) + sync.max(0.0)).to_bits();
                if matches!(
                    self.focus,
                    ItemSelectFocus::Quantity | ItemSelectFocus::Confirm
                ) {
                    self.quantity_clock_bits = (self.quantity_clock() + step).to_bits();
                }
                if self.count_paf != 0 {
                    self.count_clock_bits = (f32::from_bits(self.count_clock_bits) + sync.max(0.0))
                        .min(COUNT_ANIM_FRAMES)
                        .to_bits();
                }
                self.advance_outgoing(sync);
                if self.list_deleted {
                    return;
                }
                // The manager runs before the list and its child. The child
                // releases first; the list consumes it next Run, and the
                // manager publishes a completed gift on the following Run. Do
                // not reuse the same press in its parent.
                if let Some(result) = self.result_pending.take() {
                    self.result = result;
                    self.phase = ItemSelectPhase::Decided;
                    return;
                }
                if let Some(child) = self.child_result.take() {
                    self.resolve_child(child);
                    return;
                }
                // Settle state: the stopped list waits for the money window's
                // status 1.
                if let Some(offer_equip) = self.settle {
                    if money_settled {
                        self.settle = None;
                        if offer_equip {
                            self.confirm_yes = true;
                            self.set_focus(ItemSelectFocus::Equip);
                        } else {
                            self.reset_shop_list();
                            self.show_sinfo();
                        }
                    }
                    return;
                }
                if self.sinfo_after_equip && !self.equipment_pending {
                    self.sinfo_after_equip = false;
                    self.reset_shop_list();
                    self.show_sinfo();
                }
                if !self.equipment_pending && !self.scroll_pending {
                    self.run_active(input);
                }
            }
            ItemSelectPhase::Decided => self.advance_outgoing(sync),
            ItemSelectPhase::Exiting => {
                self.advance_outgoing(sync);
                self.advance_clock(sync);
                // A held scroll ends once the list's exit has played: the
                // list's settle plays before it is destroyed.
                if self.exit_held_scroll
                    && self.scroll_pending
                    && self.phase_clock() >= self.list_exit_length()
                {
                    self.end_scroll();
                }
                // The process ends once every window the frame-out deleted
                // is gone.
                let switch_done = self.sinfo_switch_exit_bits.is_none_or(|bits| {
                    f32::from_bits(bits)
                        >= self
                            .exit_paf_length(SHOP_SINFO_SWITCH_EXIT_PAF)
                            .unwrap_or(0.0)
                });
                if self.phase_clock() >= f32::from_bits(self.exit_length_bits)
                    && !(self.exit_held_scroll && self.list_alive_in_exit())
                    && self.outgoing_focus.is_none()
                    && self.list_exit_bits.is_none()
                    && self.panel_exit.is_none()
                    && self.warning_exit_bits.is_none()
                    && self.detail_exit.is_none()
                    && self.detail_exit_older.is_none()
                    && switch_done
                {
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

    /// The shop and present list pushes are else-if chains on the new press:
    /// confirm, cancel, Square and (shop only) R1 return before the fits guard
    /// and L2/R2. Past eight rows the list binds a scroll and the cursor pages
    /// on the repeat word after the push, unless the push opened a child (it
    /// takes the cursor), held the cursor or stopped the window.
    fn run_list(&mut self, input: Option<WindowInput>) {
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        if self.detail.is_some() {
            // The open detail holds the cursor; run_with_pads owns its close
            // press.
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
            // A page takes the Run's directions.
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => (false, true),
            // On a bound list Up at the top point and Down at the bottom
            // point scroll the rows; the cursor sound answers a taken scroll.
            Some(WindowInput::Up) if !self.rows.is_empty() => {
                let previous = self.cursor;
                if bound && slot == 0 {
                    self.scroll_rows_up();
                } else {
                    self.cursor = self.cursor.checked_sub(1).unwrap_or(self.rows.len() - 1);
                    self.keep_cursor_visible();
                }
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
                (false, true)
            }
            Some(WindowInput::Down) if !self.rows.is_empty() => {
                let previous = self.cursor;
                if bound && slot + 1 == VISIBLE_ROWS {
                    self.scroll_rows_down();
                } else {
                    self.cursor = (self.cursor + 1) % self.rows.len();
                    self.keep_cursor_visible();
                }
                if self.cursor != previous {
                    self.pending_sounds.push(ItemSelectSound::Cursor);
                }
                (false, true)
            }
            // The shop list refuses confirm while any of its PAFs moves.
            Some(WindowInput::Confirm) if shop && self.list_animating() => return,
            Some(WindowInput::Confirm) => (true, self.confirm_list()),
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                if self.kind() == ItemSelectKind::Present {
                    self.confirm_yes = true;
                    self.set_focus(ItemSelectFocus::Leave);
                } else if shop {
                    self.list_close_pending = true;
                } else {
                    // The manager answers 1 on its next Run; the windows stay
                    // until the frame-out.
                    self.result_pending = Some(RESULT_END);
                }
                (true, false)
            }
            // Square: run_with_pads opens the detail and holds the cursor;
            // the press never pages.
            _ if self.fresh_pad & SQUARE != 0 => (
                true,
                if shop {
                    self.live_detail_exits() >= 2
                } else {
                    (self.subtype == 6 && self.cursor == 0)
                        || self.rows.get(self.cursor).is_none_or(|row| row.item == 0)
                },
            ),
            // R1 swaps the right-hand panel and plays the window move sound;
            // the cursor stays.
            _ if shop && self.fresh_pad & crate::pad::R1 != 0 => {
                self.switch_panel();
                (true, true)
            }
            _ => (false, true),
        };
        // A bound list's page is refused while the list's PAFs move.
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && !(bound && self.list_animating())
            && let Some((first, cursor)) = super::list_navigation::scroll_page(
                self.first,
                self.cursor,
                count,
                VISIBLE_ROWS,
                next,
                fresh,
            )
        {
            // A page turn plays the cursor sound and redraws the rows at
            // once; a bound page then waits for the scroll's end like a row
            // scroll.
            self.first = first;
            self.cursor = cursor;
            self.pending_sounds.push(ItemSelectSound::Cursor);
            self.scroll_pending |= bound;
        }
    }

    /// The list's confirm. Return whether the cursor stays with the list: a
    /// plain warning keeps it, while the warning window (a disabled buy or
    /// present row that cannot be received) holds it and an accepted row
    /// opens the count or ask child.
    fn confirm_list(&mut self) -> bool {
        let shop = self.kind() == ItemSelectKind::Shop;
        let Some(row) = self.rows.get(self.cursor).copied() else {
            // Present: an index at or past the count plays the Warning sound.
            // The shop keeps point 1 on an empty list and reads row 0 of a
            // cleared table: item 0 warns too.
            if self.kind() != ItemSelectKind::Invalid {
                self.pending_sounds.push(ItemSelectSound::Warning);
            }
            return true;
        };
        if !row.enabled {
            self.pending_sounds.push(ItemSelectSound::Warning);
            // Present: a row that cannot be received opens the warning window
            // (when none is open), holds the cursor and plays the Warning
            // sound. The shop does the same for a buy row that cannot be
            // received (or has no count), with packet 42, or 43 when the
            // purchase is not affordable; a sale row's own flag is only the
            // plain warning.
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
                // Hide the simple-info icon, only when the warning window was
                // created.
                self.hide_sinfo();
            }
            // A sale row's own flag (subtype 9, entry bit 0) is the plain
            // warning before the receive test.
            return self.subtype == 9;
        }
        self.pending_sounds.push(ItemSelectSound::Decide);
        self.selected_item = Some(row.item);
        match self.kind() {
            ItemSelectKind::Bookshelf
            | ItemSelectKind::Library
            | ItemSelectKind::Gramophone
            | ItemSelectKind::Present => {
                // The choice resets the list (its hand binds again) before the
                // ask opens.
                self.scroll_hand.rebind(225);
                self.confirm_yes = true;
                self.set_focus(ItemSelectFocus::Confirm);
            }
            ItemSelectKind::Shop => {
                self.quantity = 1;
                self.quantity_tens = false;
                self.count_paf = 0;
                self.set_focus(ItemSelectFocus::Quantity);
                // Hide the simple-info icon once the count window exists.
                self.hide_sinfo();
            }
            ItemSelectKind::Invalid => {}
        }
        false
    }

    /// The count window. Left/Right move the cursor between the ones (step 1,
    /// Right PAF) and tens (step 10, Left PAF) points. Up/Down add the step:
    /// a repeat stops at 1 and the maximum, a fresh press wraps from there,
    /// and an overshoot clamps. Each push plays its PAF and the cursor sound;
    /// none is accepted while a PAF moves.
    fn run_quantity(&mut self, input: Option<WindowInput>) {
        let max = i32::from(
            self.rows
                .get(self.cursor)
                .map_or(1, |row| row.maximum_quantity.max(1)),
        );
        let moving =
            self.count_paf != 0 && f32::from_bits(self.count_clock_bits) < COUNT_ANIM_FRAMES;
        // Up/Down also wait for the card's own entry.
        let settled = !moving
            && self
                .count_entry_frames
                .is_none_or(|frames| self.quantity_clock() >= f32::from(frames));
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
            Some(WindowInput::Up) if settled => {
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
            Some(WindowInput::Down) if settled => {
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
                // A count window that ends without result 1 puts the cursor
                // back and shows the simple-info icon.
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
                // The count window ends without result 1.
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
                // The list stops (result 1) and the count and subtotal
                // windows go; the manager books the purchase, then waits for
                // the money window before the equip question, or shows the
                // simple-info icon and lets the list work.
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
            ChildResult::Leave(true) => {} // point 1: resume the list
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
            // Any answer but 1 resets the list, shows the simple-info icon and
            // lets the list work.
            Some(WindowInput::Cancel) => {
                self.pending_sounds.push(ItemSelectSound::Cancel);
                self.set_focus(ItemSelectFocus::List);
                self.reset_shop_list();
                self.show_sinfo();
            }
            Some(WindowInput::Confirm) if !self.confirm_yes => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                self.set_focus(ItemSelectFocus::List);
                self.reset_shop_list();
                self.show_sinfo();
            }
            Some(WindowInput::Confirm) => {
                self.pending_sounds.push(ItemSelectSound::Decide);
                // The icon shows once the model change answers true.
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
        // Confirmation overlays the count/subtotal cards, which stay open. Only a return
        // to the list dismisses those cards; returning to count dismisses confirm.
        if previous != focus
            && ((matches!(previous, ItemSelectFocus::Confirm | ItemSelectFocus::Leave)
                && focus != ItemSelectFocus::Equip)
                || previous == ItemSelectFocus::Equip
                || (previous == ItemSelectFocus::Quantity && focus == ItemSelectFocus::List))
        {
            self.outgoing_focus = Some(previous);
            // Each deleted window's exit plays on from where its entry stood.
            self.outgoing_values = Some(ItemSelectModalValues {
                closing_quantity: self.kind() == ItemSelectKind::Shop
                    && focus == ItemSelectFocus::List
                    && previous != ItemSelectFocus::Equip,
                visible_row: self.cursor.saturating_sub(self.first).min(VISIBLE_ROWS - 1),
                quantity: self.quantity,
                tens: self.quantity_tens,
                unit_price: self.rows.get(self.cursor).map_or(0, |row| row.price),
                money: self.money,
                entry_bits: if previous == ItemSelectFocus::Quantity {
                    self.quantity_clock_bits
                } else {
                    self.focus_clock_bits
                },
                quantity_entry_bits: self.quantity_clock_bits,
            });
            self.outgoing_focus_clock_bits = 0.0f32.to_bits();
        }
        if previous == ItemSelectFocus::List && focus == ItemSelectFocus::Quantity {
            self.quantity_clock_bits = 0.0f32.to_bits();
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
        // Frame-out deletes the shop windows; a list still entering stops
        // where it stands.
        self.exit_length_bits = self.frame_out_exit_length().to_bits();
        // Only a row scroll's PAF holds the cursor; a wrap has none.
        self.exit_held_scroll = self.scroll_pending && self.scroll_paf != 0;
        self.hide_sinfo();
        self.exit_entry_bits = if self.phase == ItemSelectPhase::Entering {
            self.phase_clock_bits
        } else {
            settled_entry_bits()
        };
        self.phase = ItemSelectPhase::Exiting;
        self.phase_clock_bits = 0.0f32.to_bits();
        self.cursor_calls.delete();
        if self.result == RESULT_IDLE {
            self.result = RESULT_END;
        }
    }

    /// The longest exit among the windows the frame-out deletes; the
    /// common transition when the archive gave no lengths.
    fn frame_out_exit_length(&self) -> f32 {
        let shop = self.kind() == ItemSelectKind::Shop;
        let mut ids = Vec::new();
        if !self.list_deleted {
            ids.push(if shop { 0x4A } else { 0x0E });
        }
        if self.panel.is_some_and(|panel| panel.param) {
            ids.push(SHOP_PARAM_EXIT);
        } else {
            ids.push(if shop { 0x56 } else { 0x22 });
        }
        if shop {
            ids.extend([0x86, SHOP_BAG_COUNT_EXIT]);
            if self.sinfo_switch_bits.is_some() {
                ids.push(SHOP_SINFO_SWITCH_EXIT_PAF);
            }
        }
        match self.focus {
            ItemSelectFocus::Quantity | ItemSelectFocus::Confirm if shop => {
                ids.extend([0x74, 0x9A]);
            }
            _ => {}
        }
        match self.focus {
            ItemSelectFocus::Confirm => ids.push(if shop { 0x62 } else { 0x2E }),
            ItemSelectFocus::Equip => ids.push(0x19E),
            ItemSelectFocus::Leave => ids.push(0x34),
            _ => {}
        }
        let lengths: Vec<f32> = ids
            .into_iter()
            .filter_map(|id| self.exit_paf_length(id))
            .collect();
        if lengths.is_empty() {
            self.transition_frames()
        } else {
            lengths.into_iter().fold(0.0, f32::max)
        }
    }

    /// Deleting the shop list plays its exit from where its entry stood and
    /// publishes the end result.
    fn delete_list(&mut self) {
        self.list_deleted = true;
        self.list_exit_entry_bits = if self.phase == ItemSelectPhase::Entering {
            self.phase_clock_bits
        } else {
            settled_entry_bits()
        };
        self.list_exit_bits = Some(0.0f32.to_bits());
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

    #[must_use]
    pub fn quantity_clock(&self) -> f32 {
        f32::from_bits(self.quantity_clock_bits)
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
            && matches!(
                self.phase,
                ItemSelectPhase::Entering | ItemSelectPhase::Active
            )
            && !self.list_close_pending
            && !self.list_deleted
            && self.child_result.is_none()
            && self.result_pending.is_none()
            && !self.equipment_pending
            && self.settle.is_none()
            && !self.scroll_pending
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
            carried_count: self.carried_count,
            scroll_from: self.scroll_from,
            scroll_paf: self.scroll_paf,
            scroll_clock_bits: self.scroll_clock_bits,
            scroll_settle_bits: self.scroll_settle_bits,
            exit_entry_bits: self.exit_entry_bits,
            quantity_clock_bits: self.quantity_clock_bits,
            warning_entry_bits: self.warning_exit_entry_bits,
            list_deleted: self.list_deleted,
            list_exit: self
                .list_exit_bits
                .map(|bits| (bits, self.list_exit_entry_bits)),
            list_gone: self.phase == ItemSelectPhase::Exiting
                && !self.list_deleted
                && !self.list_alive_in_exit(),
            exit_settle_bits: self.exit_scroll_end().map(f32::to_bits),
            scroll_hand: (self.kind() != ItemSelectKind::Invalid).then_some(self.scroll_hand),
            scroll_hand_reset: self.scroll_hand_reset,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_window/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_window/pad_word_tests.rs"]
mod pad_word_tests;
