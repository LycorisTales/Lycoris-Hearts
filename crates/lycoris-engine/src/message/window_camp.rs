use super::window::{WindowInput, WindowSe, WindowSeReason};

/// The party-select managers' `CCharaFaceIcon` sheet (declared here so the
/// message module list stays untouched; the file sits beside this one).
#[path = "face_icon_sheet.rs"]
pub mod face_icon_sheet;
use face_icon_sheet::{FaceIconSheet, FaceSprite};

// ---------------------------------------------------------------------------
// Window configuration and state constants
// ---------------------------------------------------------------------------

pub const CAMP_PAF_SLOT: u16 = 14;
/// The archive id that call passes.
pub const CAMP_PAF_ID: u16 = 8;

pub const CAMP_RESULT_IDLE: i32 = -1;

pub const CAMP_RESULT_RUNNING: i32 = 0;
/// The result the card-based managers publish when their card has finished.
pub const CAMP_RESULT_DONE: i32 = 1;

pub const CARD_DWELL_FRAMES: f32 = 600.0;

pub const CARD_SKIP_PAD_BIT: u16 = 0x4000;

pub mod camp_state {

    pub const ON: i32 = 2;

    pub const OFF: i32 = -2;

    pub const PENDING_ON: i32 = 1;

    pub const PENDING_OFF: i32 = -1;

    pub const IDLE: i32 = 0;
}

// ---------------------------------------------------------------------------
// The per-class manager programs
// ---------------------------------------------------------------------------

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCardSpec {
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub class: crate::snapshot::StaticName,
    pub setup_paf: u16,
    pub entry_paf: u16,
    pub exit_paf: u16,
    pub se_bank: i32,
    pub se_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampFinish {
    CardDwell,

    CardAnimation,

    PointCursor,

    MoneyRoll,

    PartySelect,
}

impl CampFinish {
    /// Which button an unattended policy press supplies. The point cursor
    /// cancels; a session cross can confirm its selected route (`point + 2`).
    #[must_use]
    pub const fn input(self) -> WindowInput {
        match self {
            Self::CardDwell | Self::CardAnimation | Self::MoneyRoll => WindowInput::Confirm,
            Self::PointCursor | Self::PartySelect => WindowInput::Cancel,
        }
    }

    #[must_use]
    pub const fn presses_for_policy(self) -> bool {
        match self {
            // The money card's own `Work` never ends it either: the script
            // frames it out. A stand-in press would only snap the roll.
            Self::CardDwell | Self::MoneyRoll => false,
            Self::CardAnimation | Self::PointCursor | Self::PartySelect => true,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::CardDwell => "card dwell",
            Self::CardAnimation => "card entry animation",
            Self::PointCursor => "point cursor",
            Self::MoneyRoll => "money roll",
            Self::PartySelect => "party selector",
        }
    }
}

/// One camp-style window class's manager, as data.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampProgram {
    pub window: u32,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub manager: crate::snapshot::StaticName,
    pub paf_slot: u16,
    pub paf_id: u16,
    pub finish: CampFinish,
    pub init_result: Option<i32>,
    pub loading_result: Option<i32>,
    pub run_result: Option<i32>,
    pub card: Option<CampCardSpec>,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub content: crate::snapshot::StaticName,
}

/// The camp-style classes the shipped corpus reaches, transcribed.
///
/// Rows are ordered by the `event-sweep` execution census.
pub const CAMP_PROGRAMS: &[CampProgram] = &[
    CampProgram {
        window: 13,
        manager: "party select window manager",
        paf_slot: CAMP_PAF_SLOT,
        paf_id: CAMP_PAF_ID,
        finish: CampFinish::PartySelect,

        init_result: Some(CAMP_RESULT_IDLE),
        loading_result: Some(CAMP_RESULT_RUNNING),

        run_result: None,
        card: None,
        content: "the candidate list is character ids 1..304 whose character data+0x10 bit 4 is set (create party list USA); the selected four are reflected through release party, add party and swap party",
    },
    CampProgram {
        window: 24,
        manager: "ev item get window manager",
        paf_slot: CAMP_PAF_SLOT,
        paf_id: CAMP_PAF_ID,
        finish: CampFinish::CardDwell,

        init_result: Some(CAMP_RESULT_IDLE),

        loading_result: Some(CAMP_RESULT_RUNNING),

        run_result: Some(CAMP_RESULT_DONE),
        card: Some(CampCardSpec {
            class: "ev item get card",
            setup_paf: 180,
            entry_paf: 182,
            exit_paf: 184,
            se_bank: 0,
            se_id: 6,
        }),
        content: "the item name is set item msg over other-data block 3 (get item msg), the caption is camp message 23 through set camp msg, and the icon is set item icon out of 2-D texture slot 15 (get item icon tex slot); the grant itself is set possession item from item get disp",
    },
    CampProgram {
        window: 2,
        manager: "money window manager",
        // Not overridden: the field base's own.
        paf_slot: CAMP_PAF_SLOT,
        paf_id: CAMP_PAF_ID,
        finish: CampFinish::MoneyRoll,
        init_result: None,
        loading_result: None,

        run_result: Some(CAMP_RESULT_DONE),
        card: Some(CampCardSpec {
            class: "money card",
            setup_paf: 170,
            entry_paf: 172,
            exit_paf: 174,

            se_bank: 0,
            se_id: 15,
        }),
        content: "the party's money is [chara record + 0x68] of the 880-byte record get abstraction character number selects, read identically, and, and rolled onto the card by set number eight digits wide",
    },
    CampProgram {
        window: 23,
        manager: "frend get window manager",
        paf_slot: CAMP_PAF_SLOT,
        paf_id: CAMP_PAF_ID,
        finish: CampFinish::CardDwell,
        init_result: Some(CAMP_RESULT_IDLE),
        loading_result: Some(CAMP_RESULT_RUNNING),
        run_result: Some(CAMP_RESULT_DONE),
        card: Some(CampCardSpec {
            class: "frend get card",
            setup_paf: 420,
            entry_paf: 422,
            exit_paf: 424,
            se_bank: 0,
            se_id: 11,
        }),
        content: "the friend's name is set chara name over get chara parameter data(1) (, called) indexed by the chara id on set parameter stored at window+0x3C, and the caption is camp message 62 through set camp msg over message data 7 (shop msg)",
    },
    CampProgram {
        window: 20,
        manager: "event chr in out window manager",
        paf_slot: CAMP_PAF_SLOT,
        paf_id: CAMP_PAF_ID,
        finish: CampFinish::CardAnimation,

        init_result: Some(CAMP_RESULT_IDLE),

        loading_result: Some(CAMP_RESULT_RUNNING),

        run_result: Some(CAMP_RESULT_DONE),
        card: Some(CampCardSpec {
            class: "event chr in out cmt",

            setup_paf: 71,
            entry_paf: 71,
            exit_paf: 71,

            se_bank: 0,
            se_id: 0,
        }),
        content: "the party change itself is add party, release party and release all party, driven by the three parameter bools: +0x40 selects state_partybreakup, +0x3F selects state_outchrdisp over state_inchrdisp, and +0x3E is the add party protection / release party force argument; the character name and face come from create party list and create face icon over load chara face icon data",
    },
    CampProgram {
        window: 18,
        manager: "warp window manager",

        paf_slot: 10,
        paf_id: 5,
        finish: CampFinish::PointCursor,
        init_result: None,

        loading_result: Some(CAMP_RESULT_RUNNING),

        run_result: Some(CAMP_RESULT_DONE),
        card: None,
        content: "get map point name msg selects a packet from OtherData 8 name RMF member 2/4/6; win init uploads three texture members for the chosen region. get config event flag tests flag 787 before cursor input. win frame in builds camp free cursor and a camp cursor stop window",
    },
];

/// The program for a window id, when this port has one.
#[must_use]
pub fn program(window: u32) -> Option<&'static CampProgram> {
    CAMP_PROGRAMS.iter().find(|row| row.window == window)
}

/// A snapshot stores a program as its window id and resolves it in
/// [`CAMP_PROGRAMS`] on load.
mod program_by_window {
    use super::{CampProgram, program};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<&'static CampProgram>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.map(|program| program.window).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<&'static CampProgram>, D::Error> {
        let window: Option<u32> = Deserialize::deserialize(deserializer)?;
        match window {
            None => Ok(None),
            Some(window) => program(window).map(Some).ok_or_else(|| {
                serde::de::Error::custom(format!("no camp program for window {window}"))
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum BaseState {
    #[default]
    Init,

    Loading,

    Run,
}

impl BaseState {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Loading => "loading",
            Self::Run => "run",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampPafDuration {
    pub entry: u16,
    pub exit: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCard {
    /// The card's animation clock since it was created, held as bits so the
    /// state is `Eq`. It drives the drawn entry and keeps running.
    clock_bits: u32,
    /// `card+0xD4`, the dwell timer. It counts only once the card has
    /// settled (USA394B24..394B84).
    #[serde(default)]
    dwell_bits: u32,

    pub working: bool,
    /// Whether the skip button ended the dwell rather than the clock.
    pub skipped: bool,

    pub animation_current: u8,
    pub animation_target: u8,
}

impl Default for CampCard {
    fn default() -> Self {
        Self {
            clock_bits: 0,
            dwell_bits: 0,
            working: true,
            skipped: false,
            animation_current: 0,
            animation_target: 0,
        }
    }
}

impl CampCard {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// `card+0xD4`.
    #[must_use]
    pub fn dwell(&self) -> f32 {
        f32::from_bits(self.dwell_bits)
    }

    /// CEvItemGetCard::Work (USA394AD0) and CFrendGetCard::Work (USA391390),
    /// one body. While an animation moves nothing is read and the timer does
    /// not count (394AE0..394B0C). Settled, held Cross closes
    /// (394B14..394B1C); otherwise a timer below 600 adds gfSyncCount and one
    /// at 600 closes (394B24..394B84). `close` is that held Cross, or the
    /// queued or policy press.
    fn work(&mut self, sync: f32, settled: bool, close: bool) {
        if !self.working {
            return;
        }
        // The drawn animation clock runs on; only the dwell waits.
        self.clock_bits = (self.clock() + sync).to_bits();
        if !settled {
            return;
        }
        if close {
            self.working = false;
            self.skipped = true;
        } else if self.dwell() < CARD_DWELL_FRAMES {
            self.dwell_bits = (self.dwell() + sync).to_bits();
        } else {
            self.working = false;
        }
    }

    /// Advance the clock without the dwell rule, for the finishes whose wait
    /// this port does not own.
    fn accumulate(&mut self, sync: f32) {
        if !self.working {
            return;
        }
        self.clock_bits = (self.clock() + sync).to_bits();
    }
}

/// The Run's pad words a card's own `Work` reads from Radi itself: held
/// (Radi+0x528) and new-press (Radi+0x54E). The manager passes them every
/// Run; nothing reading them consumes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CardPad {
    pub held: u16,
    pub pressed: u16,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampStyleWindow {
    /// `+0x0C`.
    pub show: i32,
    /// `+0x10`.
    pub frame: i32,

    pub result: i32,
    /// `+0x18`.
    pub index_number: i32,
    /// `+0x1C`.
    pub item_num: i32,
    /// `+0x20`.
    pub emotion_num: i32,
    /// `+0x24`, the running maximum of the manager's element count.
    pub peak: i32,
    /// `+0x34`: bit 0 data loaded, bit 1 suspended, bit 2 load check armed.
    pub flags: u8,
    /// `+0x28`, the state ptmf.
    pub state: BaseState,

    pub manager_elements: i32,

    pub(super) manager_retiring: u8,
    /// The transcribed manager program, when this port has one for the id.
    #[serde(with = "program_by_window")]
    pub program: Option<&'static CampProgram>,

    pub has_manager: bool,

    pub card: Option<CampCard>,
    /// Source-backed member durations indexed by card variant (0..11). The
    /// active card clock and these immutable values are part of checkpoints.
    pub paf_durations: [Option<CampPafDuration>; super::camp_windows::CAMP_CARD_VARIANTS],
    /// Exit PAF retention; the manager element remains alive through it.
    pub card_exiting: bool,
    card_exit_clock_bits: u32,

    pub party_confirm_exiting: bool,
    party_confirm_exit_choice: u8,
    party_confirm_exit_clock_bits: u32,

    pub idle_runs: u32,
    /// Port-only: the policy supplied the card's skip button.
    pub closed_by_policy: bool,

    pub item: u16,

    pub count: u8,

    pub event_items: [(u16, u8); 5],
    pub event_items_len: u8,
    pub event_items_cursor: u8,
    pub event_item_parameter: Option<(u16, u8)>,
    pub event_item_grant_pending: bool,
    pub event_item_grant_inflight: bool,
    pub event_item_refused: bool,
    pub event_item_replacement: Option<super::event_item_replace::Replacement>,

    pub character: u16,

    pub chr_flags: [bool; 3],
    pub event_party: super::event_party::EventParty,

    pub warp_point: u16,

    pub warp_location_code: u32,
    pub warp_region: Option<u8>,
    /// USA3A7F90 base display ownership for town/castle. The world Warp
    /// variant has its separate admitted-icon controller below.
    pub warp_base: Option<crate::world::game_mode::MapCamp>,
    pub warp_base_seed: Option<crate::world::game_mode::MapCamp>,
    pub warp_cursor: u8,

    pub warp_target: u8,
    pub warp_move_remaining_bits: u32,
    pub warp_selected: [u16; 24],
    pub warp_selected_len: u8,

    pub warp_navigable: [bool; 24],
    pub warp_blocked: bool,
    pub warp_fade_working: bool,
    /// Source `(x, y, radius)` of each admitted point, parallel to
    /// `warp_selected`.
    pub warp_geometry: [[i16; 3]; 24],

    warp_cursor_position_bits: Option<[u32; 2]>,
    pub warp_orbit: crate::cursor_orbit::CampOrbit,
    pub warp_animation_clock_bits: u32,
    pub warp_name_probe: Option<[i16; 2]>,
    pub warp_name_map: Option<u16>,

    warp_move_from_bits: [u32; 2],
    warp_move_frames_bits: u32,

    pub warp_table_index: i8,
    /// World display `+0x1FC`: the live selection-ring child. Its creation,
    /// not a held hover or a raw cursor change, owns the point sound.
    pub warp_ring_active: bool,
    /// The session's calibrated left-stick words and whether the pad reports
    /// an analog position, refreshed before each Run.
    pub warp_axis: [i16; 2],
    pub warp_analog: bool,

    pub variant: u8,

    pub arm: Option<super::camp_windows::ChrInOutArm>,

    pub money_shown: i64,
    money_roll_phase: u8,

    pub money_target: i64,

    pub money_status: i32,

    pub party: [u16; super::camp_windows::PARTY_SLOTS],
    /// `[manager+0x115C]`, how many of those four slots are filled.
    pub party_len: u8,

    pub cursor_row: u8,
    /// The four selected ids as `manager+0x1138 + 8i` holds them for window
    /// 13. This remains separate from the four-row page currently drawn.
    pub selected_party: [u16; super::camp_windows::PARTY_SLOTS],

    party_protected: [bool; super::camp_windows::PARTY_SLOTS],

    pub original_party: [u16; super::camp_windows::PARTY_SLOTS],
    /// Config's fifth party word is outside the retail selector's four rows.
    pub party_extra: u16,

    #[serde_as(as = "[_; 305]")]
    pub recruited: [u16; 305],

    #[serde_as(as = "[_; 305]")]
    pub recruited_raw: [u16; 305],
    pub recruited_len: u16,
    /// Live drawn values and native non-drawn sort keys, indexed by character.
    #[serde_as(as = "[_; 305]")]
    pub party_roster: [super::camp_windows::PartyRosterEntry; 305],
    /// Absolute cursor index in the candidate list, including Remove at zero.
    pub selector_index: u16,
    /// Absolute index of the first visible friends-list row. The native
    /// scroll manager changes it only when the cursor crosses a page edge.
    pub selector_first: u16,
    /// Which of the two main list cursors or the confirmation prompt owns input.
    pub party_focus: super::camp_windows::PartyFocus,
    /// Current-party row: slots 0..3, then End at 4.
    pub party_cursor: u8,
    /// `manager+0x1168`, cycled modulo eight by L1/R1.
    pub party_sort_mode: u8,
    /// Confirmation row: Yes at zero, No at one.
    pub party_confirm_cursor: u8,
    /// Slot selected before focus transfers to the friends list.
    pub party_edit_slot: u8,

    pub party_info_character: u16,
    party_info_clock_bits: u32,
    party_confirm_clock_bits: u32,
    party_focus_turn: i8,
    party_focus_turn_clock_bits: u32,
    party_sort_press: i8,
    party_sort_press_clock_bits: u32,
    party_cursor_clock_bits: u32,
    /// `CPartySelectSortTypeWindow` (manager `+0x1184`)'s two
    /// `CCampDispChangeIcon`s (`+0xD0`/`+0xD4`): the clock since its Run
    /// (USA39CF44..39D000) created them, `None` while they are deleted.
    #[serde(default)]
    party_sort_icon_bits: Option<u32>,
    /// The sort-type window's entry 0x186 and exit 0x188 durations.
    #[serde(default)]
    pub party_sort_type_paf: Option<CampPafDuration>,
    pub current_character: u16,
    pub selector_seeded: bool,
    pub party_change_taken: bool,
    /// What this Run answered (USA `CCampStyleWindowBase::Run` 3175F0):
    /// `CRadiSceneAfter::Run` (2C4CF8..2C4D44) deletes a window whose Run
    /// answers non-zero. Reset at the start of every Run.
    #[serde(default)]
    pub run_answer: bool,
    /// `CMoneyWindowManager+0x2AC`: set by winFrameOut (USA393700..393708),
    /// cleared by winFrameIn (3937B0).
    #[serde(default)]
    pub money_frame_out: bool,
    /// `CEventChrInOutWindowManager+0x11E3`: set only by winFrameIn's two
    /// abort arms (USA3A0030, 3A0090).
    #[serde(default)]
    pub chr_abort: bool,
    /// `CEvItemGetWindowManager+0x60C` while its state `+0x5FC` is 4:
    /// winFrameIn stores 2 for an empty list (USA3976DC..3976E4).
    #[serde(default)]
    pub event_item_empty_count: Option<i8>,
    /// The select arm's two `CPartyChrParamWindow` cards (USA3A0300,
    /// 3A04C0) and its `CPartyArrow` (3A0418), with their clocks.
    #[serde(default)]
    pub chr_select_children: Option<ChrSelectChildren>,
    /// The party-select managers' `CCharaFaceIcon` at `+0x1188` (windows 13
    /// and 20), constructed with the manager (3A26F0).
    #[serde(default)]
    pub face_sheet: FaceIconSheet,
    /// Window 13's `CPartyChrParamWindow` (`+0x1180`): its face sprite and
    /// its `+0xF0` AttatchFaceIcon delay (Update 39DE94, Run 39DA7C..39DAB4).
    #[serde(default)]
    pub party_info_face: FaceSprite,
    #[serde(default)]
    pub party_info_face_delay: u16,
}

/// The event character in/out select arm's children beside the list and the
/// prompt (USA `CEventChrInOutWindowManager::winFrameIn` 3A0300..3A052C):
/// the member's parameter card (`+0xF8 = 0`, `+0xEC` the member under the
/// list cursor), the arrow (`+0xD0 = 0`, `+0xD1 = 1`) and the joiner's
/// parameter card (`+0xF8 = 1`, `+0xEC` = `manager+0x1160`). The face icons
/// (`InitFaceIcon(0xC0, 0x40, 0x10)` 3A015C, the joiner and every member,
/// 3A01E4..3A02D4) are what both cards draw their portraits from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChrSelectChildren {
    /// The joiner, `manager+0x1160`.
    pub joiner: u16,
    /// The member the left card shows (`+0xEC`).
    pub member: u16,
    member_clock_bits: u32,
    joiner_clock_bits: u32,
    arrow_clock_bits: u32,
    prompt_clock_bits: u32,
    /// Set once state_select (3A0AE0..3A0B68) or winFrameOut (39FE78)
    /// deleted them: the prompt's DeleteThis and DeleteSelectWindows 39FD90
    /// start every exit together. The arrow's DeleteThis (39E590) only
    /// hides it.
    exit_clock_bits: Option<u32>,
    /// Which children are still manager elements: bit 0 the prompt, 1 the
    /// member card, 2 the joiner card, 3 the arrow. CCampWindow::Run 320960
    /// destroys a deleted child (+0xB8 bit 1) in the first Run its animation
    /// no longer moves (320BA4..320BC8).
    pub alive: u8,
    /// The member card's +0xF0: Update stores 2 after UpdateFaceIcon
    /// (39DE80..39DE9C); Run counts it down and at 0 calls the manager's
    /// AttatchFaceIcon (39DA7C..39DAB4), which is empty for this manager
    /// (39FC80).
    pub member_face_delay: u16,
    /// The member card's and the joiner card's face sprites on the
    /// manager's sheet ([`CampStyleWindow::face_sheet`]).
    pub member_face: FaceSprite,
    pub joiner_face: FaceSprite,
}

/// CPartyChrParamWindow::Update USA39DCAC..39DE9C: a member with a personal
/// record (GetAbstractionCharacterNumber below 0x131, 39DC6C) and not 0 gets
/// UpdateFaceIcon and `+0xF0 = 2`.
fn member_face_delay(member: u16) -> Option<u16> {
    (1..0x131).contains(&member).then_some(2)
}

/// [`ChrSelectChildren::alive`] bits.
pub mod chr_select_child {
    pub const PROMPT: u8 = 1;
    pub const MEMBER: u8 = 2;
    pub const JOINER: u8 = 4;
    pub const ARROW: u8 = 8;
    pub const ALL: u8 = PROMPT | MEMBER | JOINER | ARROW;
}

impl ChrSelectChildren {
    /// The exit clock once the children are being deleted.
    #[must_use]
    pub fn exit_clock(&self) -> Option<f32> {
        self.exit_clock_bits.map(f32::from_bits)
    }

    /// DeleteSelectWindows and the prompt's DeleteThis.
    fn delete(&mut self) {
        if self.exit_clock_bits.is_none() {
            self.exit_clock_bits = Some(0.0f32.to_bits());
        }
    }

    /// One Run of the children's own CCampWindow::Run clocks.
    fn advance(&mut self, sync: f32) {
        // CPartyChrParamWindow::Run 39DA7C..39DAB8 (member card, +0xF8 0).
        if self.alive & chr_select_child::MEMBER != 0 && self.member_face_delay != 0 {
            self.member_face_delay -= 1;
        }
        let step = sync.max(0.0);
        let add = |bits: &mut u32| *bits = (f32::from_bits(*bits) + step).to_bits();
        match &mut self.exit_clock_bits {
            Some(bits) => add(bits),
            None => {
                add(&mut self.member_clock_bits);
                add(&mut self.joiner_clock_bits);
                add(&mut self.arrow_clock_bits);
                add(&mut self.prompt_clock_bits);
            }
        }
    }

    #[must_use]
    pub fn member_clock(&self) -> f32 {
        f32::from_bits(self.member_clock_bits)
    }

    #[must_use]
    pub fn joiner_clock(&self) -> f32 {
        f32::from_bits(self.joiner_clock_bits)
    }

    #[must_use]
    pub fn arrow_clock(&self) -> f32 {
        f32::from_bits(self.arrow_clock_bits)
    }

    #[must_use]
    pub fn prompt_clock(&self) -> f32 {
        f32::from_bits(self.prompt_clock_bits)
    }
}

impl Default for CampStyleWindow {
    fn default() -> Self {
        Self::new(None, true)
    }
}

impl CampStyleWindow {
    #[must_use]
    pub const fn new(program: Option<&'static CampProgram>, has_manager: bool) -> Self {
        Self {
            show: camp_state::ON,
            frame: camp_state::IDLE,
            result: CAMP_RESULT_IDLE,
            index_number: 0,
            item_num: -1,
            emotion_num: -1,
            item: 0,
            count: 0,
            event_items: [(0, 0); 5],
            event_items_len: 0,
            event_items_cursor: 0,
            event_item_parameter: None,
            event_item_grant_pending: false,
            event_item_grant_inflight: false,
            event_item_refused: false,
            event_item_replacement: None,
            peak: 0,
            flags: 0,
            state: BaseState::Init,
            manager_elements: 0,
            manager_retiring: 0,
            program,
            has_manager,
            card: None,
            paf_durations: [None; super::camp_windows::CAMP_CARD_VARIANTS],
            card_exiting: false,
            card_exit_clock_bits: 0.0f32.to_bits(),
            party_confirm_exiting: false,
            party_confirm_exit_choice: 0,
            party_confirm_exit_clock_bits: 0.0f32.to_bits(),
            idle_runs: 0,
            closed_by_policy: false,
            character: 0,
            chr_flags: [false; 3],
            event_party: super::event_party::EventParty {
                phase: super::event_party::Phase::Idle,
                incoming: 0,
                outgoing: 0,
                settled: None,
                pending: None,
            },
            warp_point: 0,
            warp_location_code: 0,
            warp_region: None,
            warp_base: None,
            warp_base_seed: None,
            warp_cursor: 0,
            warp_target: u8::MAX,
            warp_move_remaining_bits: 0,
            warp_selected: [0; 24],
            warp_selected_len: 0,
            warp_navigable: [false; 24],
            warp_blocked: false,
            warp_fade_working: false,
            warp_geometry: [[0; 3]; 24],
            warp_cursor_position_bits: None,
            warp_orbit: crate::cursor_orbit::CampOrbit::EMPTY,
            warp_move_from_bits: [0; 2],
            warp_move_frames_bits: 0,
            warp_animation_clock_bits: 0,
            warp_name_probe: None,
            warp_name_map: None,
            warp_table_index: -1,
            warp_ring_active: false,
            warp_axis: [0; 2],
            warp_analog: false,
            variant: 0,
            arm: None,
            money_shown: 0,
            money_roll_phase: 0,
            money_target: 0,
            money_status: super::camp_windows::money_status::ENTERING,
            party: [0; super::camp_windows::PARTY_SLOTS],
            party_len: 0,
            cursor_row: 0,
            selected_party: [0; super::camp_windows::PARTY_SLOTS],
            party_protected: [false; super::camp_windows::PARTY_SLOTS],
            original_party: [0; super::camp_windows::PARTY_SLOTS],
            party_extra: 0,
            recruited: [0; 305],
            recruited_raw: [0; 305],
            recruited_len: 0,
            party_roster: [super::camp_windows::PartyRosterEntry {
                info: super::camp_windows::PartyCharacterInfo {
                    character: 0,
                    level: 0,
                    experience_left: 0,
                    hp: 0,
                    max_hp: 0,
                    strength: 0,
                    defense: 0,
                    evasion: 0,
                    luck: 0,
                    skill: 0,
                    skill_rank: 0,
                    skill_known: false,
                    face_variant: 0,
                },
                race_sort: 0,
                name_sort: 0,
            }; 305],
            selector_index: 0,
            selector_first: 0,
            party_focus: super::camp_windows::PartyFocus::CurrentParty,
            party_cursor: 0,
            party_sort_mode: 0,
            party_confirm_cursor: 0,
            party_edit_slot: 0,
            party_info_character: 0,
            party_info_clock_bits: 0,
            party_confirm_clock_bits: 0,
            party_focus_turn: 0,
            party_focus_turn_clock_bits: 0,
            party_sort_press: 0,
            party_sort_press_clock_bits: 0,
            party_cursor_clock_bits: 0,
            party_sort_icon_bits: None,
            party_sort_type_paf: None,
            current_character: 0,
            selector_seeded: false,
            party_change_taken: false,
            run_answer: false,
            money_frame_out: false,
            chr_abort: false,
            event_item_empty_count: None,
            chr_select_children: None,
            face_sheet: FaceIconSheet::EMPTY,
            party_info_face: FaceSprite { cell: None },
            party_info_face_delay: 0,
        }
    }

    /// The `+0x77` face selector of `character`'s personal record, when it
    /// has one (GetAbstractionCharacterNumber below 0x131, as the card's
    /// Update reads it at 39DC6C and SetFaceIcon at 32596C).
    fn face_record(&self, character: u16) -> Option<u8> {
        (1..0x131).contains(&character).then(|| {
            self.party_character_info(character)
                .map_or(0, |info| info.face_variant)
        })
    }

    /// The face part of `CPartyChrParamWindow::Update` USA39DB10 for a card
    /// on `character`: a member card (`+0xF8 == 0`) calls the manager's
    /// UpdateFaceIcon (vt+0x1C0 = 3A1750: ResetUsedFlag, DrawFaceIcon) and
    /// stores `+0xF0 = 2` (39DE78..39DE9C); every card then calls
    /// SetFaceIcon(character, 0) (39E01C). A card with no record or with
    /// character 0 takes the other arm (39DCC0) and neither. Answers the new
    /// `+0xF0` for a member card.
    fn chr_param_update_face(
        sheet: &mut FaceIconSheet,
        sprite: &mut FaceSprite,
        member_card: bool,
        character: u16,
        variant: Option<u8>,
    ) -> Option<u16> {
        let variant = variant.filter(|_| character != 0)?;
        let delay = member_card.then(|| {
            sheet.reset_used_flag();
            sheet.draw(character, variant);
            2
        });
        sprite.set_face_icon(sheet, character, variant);
        delay
    }

    pub fn install_paf_archive(
        &mut self,
        archive: &lycoris_formats::paf::PafArchive,
        widescreen: bool,
    ) -> std::io::Result<()> {
        let Some(program) = self.program else {
            return Ok(());
        };
        for art in super::camp_windows::CAMP_CARDS
            .iter()
            .filter(|art| art.window == program.window)
        {
            let read_duration = |base: u16| -> std::io::Result<Option<u16>> {
                let limits = lycoris_formats::paf::Limits::default();
                let mut member = archive.member(usize::from(base), &limits)?;
                if widescreen {
                    if let Some(wide) =
                        archive.member(usize::from(base.saturating_add(1)), &limits)?
                        && wide.duration != u16::MAX
                    {
                        member = Some(wide);
                    }
                }
                Ok(member
                    .map(|paf| paf.duration)
                    .filter(|duration| *duration > 0 && *duration != u16::MAX))
            };
            if let (Some(entry), Some(exit)) =
                (read_duration(art.entry_paf)?, read_duration(art.exit_paf)?)
            {
                if let Some(slot) = self.paf_durations.get_mut(usize::from(art.variant)) {
                    *slot = Some(CampPafDuration { entry, exit });
                }
            }
        }
        // CPartySelectSortTypeWindow::Init 39D140 (setup 0x184, entry 0x186)
        // and DeleteThis 39D040 (exit 0x188), made by window 13's winFrameIn.
        if program.window == 13 {
            let read_duration = |base: u16| -> std::io::Result<Option<u16>> {
                let limits = lycoris_formats::paf::Limits::default();
                let mut member = archive.member(usize::from(base), &limits)?;
                if widescreen {
                    if let Some(wide) =
                        archive.member(usize::from(base.saturating_add(1)), &limits)?
                        && wide.duration != u16::MAX
                    {
                        member = Some(wide);
                    }
                }
                Ok(member
                    .map(|paf| paf.duration)
                    .filter(|duration| *duration > 0 && *duration != u16::MAX))
            };
            if let (Some(entry), Some(exit)) = (
                read_duration(super::camp_windows::PARTY_SORT_TYPE_PAFS[1])?,
                read_duration(super::camp_windows::PARTY_SORT_TYPE_PAFS[2])?,
            ) {
                self.party_sort_type_paf = Some(CampPafDuration { entry, exit });
            }
        }
        Ok(())
    }

    /// `CPartySelectSortTypeWindow` (window 13's manager `+0x1184`): made by
    /// winFrameIn (USA3A1E68..3A1EE0, `+0xDC` = 1, then `+0xD8` = the sort
    /// mode and Update) beside the other party-select windows, deleted by
    /// winFrameOut (3A1BF0..3A1C0C; DeleteThis 39D040 plays exit 0x188 and
    /// stops its change icons at once). Its clock is the manager's.
    #[must_use]
    pub fn party_sort_type(&self) -> Option<super::camp_windows::PartySortTypeSnapshot> {
        let row = self.program?;
        if row.window != 13 {
            return None;
        }
        let card = self.card?;
        if !((card.working && self.show == camp_state::ON) || self.card_exiting) {
            return None;
        }
        let clock = if self.card_exiting {
            f32::from_bits(self.card_exit_clock_bits)
        } else {
            card.clock()
        };
        Some(super::camp_windows::PartySortTypeSnapshot::new(
            self.party_sort_mode,
            clock,
            self.card_exiting,
            if self.card_exiting {
                None
            } else {
                self.party_sort_icon_bits.map(f32::from_bits)
            },
        ))
    }

    /// winRun USA3A2158..3A21C4: while the drop ask (now list `+0x110`) is
    /// live the sort window's change icons are deleted (`+0xD0`/`+0xD4`
    /// DeleteThis, stopped at once); otherwise `+0xDC` = 1 and the window's
    /// Run (39CEE0..39D000) creates the missing ones once no animation of
    /// its own moves (CheckAnimMoving(-1), `+0x94` == `+0x98`): its entry
    /// 0x186 has ended.
    fn run_party_sort_icons(&mut self, sync: f32) {
        if self.party_focus == super::camp_windows::PartyFocus::Confirm || self.card_exiting {
            self.party_sort_icon_bits = None;
            return;
        }
        if let Some(bits) = self.party_sort_icon_bits {
            self.party_sort_icon_bits = Some((f32::from_bits(bits) + sync).to_bits());
            return;
        }
        let clock = self.card.map_or(0.0, |card| card.clock());
        if self
            .party_sort_type_paf
            .is_none_or(|paf| clock >= f32::from(paf.entry))
        {
            self.party_sort_icon_bits = Some(0.0f32.to_bits());
        }
    }

    #[must_use]
    pub fn active_paf_duration(&self) -> Option<CampPafDuration> {
        self.paf_durations
            .get(usize::from(self.variant))
            .copied()
            .flatten()
    }

    pub fn set_session(&mut self, party_words: &[u16], money: i64) {
        let live = super::camp_windows::party_list(party_words);
        if self.is_party_select() || self.is_event_party() {
            if !self.selector_seeded || (self.is_event_party() && self.frame != camp_state::ON) {
                self.party = [0; super::camp_windows::PARTY_SLOTS];
                for (slot, member) in self.party.iter_mut().zip(live.iter()) {
                    *slot = *member;
                }
                self.selected_party = self.party;
                self.original_party = self.party;
                self.party_len = u8::try_from(live.len().min(self.party.len())).unwrap_or(0);
                self.party_extra = party_words.get(4).copied().unwrap_or(0);
                self.selector_seeded = true;
            }
        } else {
            self.party = [0; super::camp_windows::PARTY_SLOTS];
            for (slot, member) in self.party.iter_mut().zip(live.iter()) {
                *slot = *member;
            }
            self.party_len = u8::try_from(live.len()).unwrap_or(0);
        }
        self.money_target = money;
    }

    pub fn set_party_protection(&mut self, protected: [bool; super::camp_windows::PARTY_SLOTS]) {
        if (self.is_party_select() || self.is_event_party())
            && (!self.selector_seeded || (self.is_event_party() && self.frame != camp_state::ON))
        {
            self.party_protected = protected;
        }
    }

    pub fn set_party_roster(&mut self, recruited: &[u16], current_character: u16) {
        let entries: Vec<super::camp_windows::PartyRosterEntry> = recruited
            .iter()
            .copied()
            .map(|character| super::camp_windows::PartyRosterEntry {
                info: super::camp_windows::PartyCharacterInfo {
                    character,
                    ..super::camp_windows::PartyCharacterInfo::default()
                },
                ..super::camp_windows::PartyRosterEntry::default()
            })
            .collect();
        self.set_party_roster_entries(&entries, &[], current_character);
    }

    /// `entries` are the friends list in CreatePartyList 3A1900 order;
    /// `members` only give current-party members off that list an info row,
    /// since CPartyChrParamWindow::Update 39DB10 reads any personal record.
    pub fn set_party_roster_entries(
        &mut self,
        entries: &[super::camp_windows::PartyRosterEntry],
        members: &[super::camp_windows::PartyRosterEntry],
        current_character: u16,
    ) {
        self.recruited = [0; 305];
        self.recruited_raw = [0; 305];
        self.party_roster = [super::camp_windows::PartyRosterEntry::default(); 305];

        for member in members {
            if let Some(slot) = self
                .party_roster
                .get_mut(usize::from(member.info.character))
            {
                *slot = *member;
            }
        }
        let count = entries.len().saturating_add(1).min(self.recruited.len());
        for (index, entry) in entries.iter().take(count.saturating_sub(1)).enumerate() {
            let character = entry.info.character;
            self.recruited_raw[index + 1] = character;
            if let Some(slot) = self.party_roster.get_mut(usize::from(character)) {
                *slot = *entry;
            }
        }
        self.recruited_len = u16::try_from(count).unwrap_or(0);
        self.current_character = current_character;
        self.sort_party_roster();
        if usize::from(self.selector_index) >= count {
            self.selector_index = 0;
            self.selector_first = 0;
        }
        self.keep_selector_visible();
    }

    fn sort_party_roster(&mut self) {
        let count = usize::from(self.recruited_len).min(self.recruited.len());
        self.recruited[..count].copy_from_slice(&self.recruited_raw[..count]);
        let entries = self.party_roster;
        let mode = self.party_sort_mode;
        let key = |character: u16| -> u32 {
            let entry = entries[usize::from(character)];
            match mode {
                0 => u32::from(entry.info.level),
                1 => entry.info.max_hp,
                2 => entry.info.strength,
                3 => entry.info.defense,
                4 => entry.info.evasion,
                5 => entry.info.luck,
                6 => entry.race_sort,
                7 => u32::from(entry.name_sort),
                _ => 0,
            }
        };

        let rows = &mut self.recruited[1..count];
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let ascending = mode >= 6;
        let mut gap = rows.len() >> 1;
        while gap != 0 {
            for index in gap..=last {
                let mut lower = index - gap;
                loop {
                    let upper = lower + gap;
                    let should_swap = if ascending {
                        key(rows[upper]) < key(rows[lower])
                    } else {
                        key(rows[lower]) < key(rows[upper])
                    };
                    if !should_swap {
                        break;
                    }
                    rows.swap(lower, upper);
                    let Some(next) = lower.checked_sub(gap) else {
                        break;
                    };
                    lower = next;
                }
            }
            gap >>= 1;
        }
    }

    fn party_character_info(
        &self,
        character: u16,
    ) -> Option<super::camp_windows::PartyCharacterInfo> {
        (character != 0)
            .then(|| self.party_roster.get(usize::from(character)).copied())
            .flatten()
            .map(|entry| entry.info)
            .filter(|info| info.character == character)
    }

    #[must_use]
    pub fn is_party_select(&self) -> bool {
        self.program.is_some_and(|row| row.window == 13)
    }

    fn selector_page(&self) -> ([u16; super::camp_windows::PARTY_SELECT_ROWS], usize) {
        let mut page = [0; super::camp_windows::PARTY_SELECT_ROWS];
        let count = usize::from(self.recruited_len);
        let start = usize::from(self.selector_first).min(count.saturating_sub(page.len()));
        let end = (start + page.len()).min(count);
        if start < end {
            page[..end - start].copy_from_slice(&self.recruited[start..end]);
        }
        (page, start)
    }

    fn keep_selector_visible(&mut self) {
        let count = usize::from(self.recruited_len);
        if count == 0 {
            self.selector_index = 0;
            self.selector_first = 0;
            return;
        }
        let index = usize::from(self.selector_index).min(count - 1);
        let mut first = usize::from(self.selector_first).min(count.saturating_sub(1));
        if index < first {
            first = index;
        } else if index >= first.saturating_add(super::camp_windows::PARTY_SELECT_ROWS) {
            first = index + 1 - super::camp_windows::PARTY_SELECT_ROWS;
        }
        first = first.min(count.saturating_sub(super::camp_windows::PARTY_SELECT_ROWS));
        self.selector_index = u16::try_from(index).unwrap_or(0);
        self.selector_first = u16::try_from(first).unwrap_or(0);
    }

    fn apply_friend_candidate(&mut self) -> bool {
        let Some(&candidate) = self.recruited.get(usize::from(self.selector_index)) else {
            return false;
        };
        if candidate != 0 && self.selected_party.contains(&candidate) {
            return false;
        }
        let slot = usize::from(self.party_edit_slot).min(self.selected_party.len() - 1);
        let old = self.selected_party[slot];
        if candidate == old {
            return true;
        }
        if candidate == 0 {
            if old != 0 {
                for index in slot..self.selected_party.len() - 1 {
                    self.selected_party[index] = self.selected_party[index + 1];
                    self.party_protected[index] = self.party_protected[index + 1];
                }
                self.selected_party[self.selected_party.len() - 1] = 0;
                self.party_protected[self.party_protected.len() - 1] = false;
            }
        } else if old == 0 {
            if let Some(empty) = self.selected_party.iter_mut().find(|member| **member == 0) {
                *empty = candidate;
            }
        } else {
            self.selected_party[slot] = candidate;
        }
        self.party = self.selected_party;
        self.party_len =
            u8::try_from(self.party.iter().take_while(|member| **member != 0).count()).unwrap_or(0);
        true
    }

    fn party_slot_removable(&self, slot: usize) -> bool {
        self.selected_party
            .get(slot)
            .copied()
            .is_some_and(|member| {
                member != 0
                    && member != self.current_character
                    && !self.party_protected.get(slot).copied().unwrap_or(true)
            })
    }

    fn selected_info_character(&self) -> u16 {
        match self.party_focus {
            super::camp_windows::PartyFocus::CurrentParty => self
                .selected_party
                .get(usize::from(self.party_cursor))
                .copied()
                .unwrap_or(0),
            super::camp_windows::PartyFocus::Friends => self
                .recruited
                .get(usize::from(self.selector_index))
                .copied()
                .unwrap_or(0),
            super::camp_windows::PartyFocus::Confirm => 0,
        }
    }

    fn party_info_clock(&self) -> f32 {
        f32::from_bits(self.party_info_clock_bits)
    }

    fn party_confirm_clock(&self) -> f32 {
        f32::from_bits(self.party_confirm_clock_bits)
    }

    fn party_focus_turn_clock(&self) -> f32 {
        f32::from_bits(self.party_focus_turn_clock_bits)
    }

    fn party_sort_press_clock(&self) -> f32 {
        f32::from_bits(self.party_sort_press_clock_bits)
    }

    fn party_cursor_clock(&self) -> f32 {
        f32::from_bits(self.party_cursor_clock_bits)
    }

    fn party_cursor_target(&self) -> (super::camp_windows::PartyFocus, u16) {
        use super::camp_windows::PartyFocus;
        (
            self.party_focus,
            match self.party_focus {
                PartyFocus::CurrentParty => u16::from(self.party_cursor),
                PartyFocus::Friends => self.selector_index,
                PartyFocus::Confirm => u16::from(self.party_confirm_cursor),
            },
        )
    }

    /// Consume the party mutation after the selector has published result 1.
    pub fn take_party_change(&mut self) -> Option<[u16; 5]> {
        if !self.is_party_select() || self.result != 1 || self.party_change_taken {
            return None;
        }
        self.party_change_taken = true;
        let mut party = [0; 5];
        party[..self.selected_party.len()].copy_from_slice(&self.selected_party);
        party[4] = self.party_extra;
        Some(party)
    }

    /// The live four-slot party, truncated at the first empty slot.
    #[must_use]
    pub fn party(&self) -> &[u16] {
        &self.party[..usize::from(self.party_len).min(self.party.len())]
    }

    #[must_use]
    pub fn for_window(id: u32) -> Self {
        Self::new(program(id), true)
    }

    #[must_use]
    pub const fn data_loaded(&self) -> bool {
        self.flags & 1 != 0
    }

    #[must_use]
    pub const fn suspended(&self) -> bool {
        self.flags & 2 != 0
    }

    #[must_use]
    pub const fn load_check(&self) -> bool {
        self.flags & 4 != 0
    }

    /// Whether the window has been framed in and not yet answered.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.result == CAMP_RESULT_RUNNING
    }

    /// Whether the window has published an answer other than "running".
    #[must_use]
    pub const fn answered(&self) -> bool {
        self.frame == camp_state::ON && self.result != CAMP_RESULT_RUNNING
    }

    #[must_use]
    pub const fn window_result(&self) -> i32 {
        self.result
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        let visible = if self.show > 0 { 1 } else { 0 };
        let suspended = if self.suspended() { 2 } else { 0 };
        visible | suspended
    }

    pub fn send(&mut self, message: i32) -> bool {
        match message {
            2 => {
                self.flags &= !4;
                true
            }

            3 => {
                self.on_show();
                true
            }

            4 => {
                self.on_hide();
                true
            }
            // `+0x3C`, `+0x44`, `+0x40`, `+0x50`, `+0x48`, `+0x4C`: readers and
            // the per-class parameter, none of which moves the base's state.
            5 | 6 | 7 | 13 | 1000 | 1001 => true,

            8 => {
                self.flags |= 2;
                true
            }

            9 => {
                self.flags &= !2;
                true
            }

            10 => true,

            11 => {
                self.on_frame_in();
                true
            }

            12 => {
                self.on_frame_out();
                true
            }
            _ => false,
        }
    }

    fn on_show(&mut self) {
        self.show = camp_state::ON;
    }

    fn on_hide(&mut self) {
        self.show = camp_state::OFF;
    }

    fn on_frame_in(&mut self) {
        if self.result == CAMP_RESULT_IDLE {
            self.result = CAMP_RESULT_RUNNING;
        }
        if self.frame == camp_state::ON {
            return;
        }

        if !self.has_manager || !self.data_loaded() {
            self.frame = camp_state::PENDING_ON;
            return;
        }

        self.frame = camp_state::ON;
        self.card_exiting = false;
        self.card_exit_clock_bits = 0.0f32.to_bits();
        self.party_confirm_exiting = false;
        self.party_confirm_exit_choice = 0;
        self.party_confirm_exit_clock_bits = 0.0f32.to_bits();
        let Some(row) = self.program else {
            return;
        };
        if row.window == 2 {
            // CMoneyWindowManager::winFrameIn USA3937B0.
            self.money_frame_out = false;
        }
        if row.window == 18 {
            self.warp_region = super::warp::region(self.warp_location_code);
            self.warp_base = self.warp_base_seed;
            let default = self.warp_selected[..usize::from(self.warp_selected_len)]
                .iter()
                .position(|id| *id == self.warp_point)
                .and_then(|index| u8::try_from(index).ok());
            self.warp_table_index = default.map_or(-1, |index| index as i8);
            // CRadiMapDispBase::Init 3A8410 runs SetSpriteStatus before
            // SetCursorPoints (3A8444). SetSpriteStatus (3A6CBC..3A6DEC)
            // clears the free cursor's hold, builds the ring at the current
            // point's icon with no sound call and places the cursor there, so
            // SetCursorPoints' SetMove(current, 0) settles it. Work then finds
            // the ring already built: opening the map makes no snap sound.
            // A current point SetCursorPoints does not add loses the ring on
            // the first Work, silently, as the hover branch below does.
            self.warp_ring_active = default.is_some();

            self.warp_cursor_position_bits = None;
            self.warp_orbit = crate::cursor_orbit::CampOrbit::default();
            self.warp_animation_clock_bits = 0;
            self.warp_name_map = None;
            self.warp_cursor = u8::MAX;
            if let Some(index) = default.filter(|index| self.warp_navigable[usize::from(*index)]) {
                self.warp_cursor = index;
                self.place_warp_cursor_at_point(index);
            }
            self.warp_target = u8::MAX;
            self.warp_move_remaining_bits = 0;
            self.warp_move_frames_bits = 0;
            self.manager_elements = 1 + i32::from(self.warp_region.is_some());
            return;
        }
        if row.window == 24 {
            self.manager_elements = self.manager_elements.saturating_add(1);

            self.result = if self.event_items_len == 0 {
                CAMP_RESULT_DONE
            } else {
                CAMP_RESULT_RUNNING
            };
            // CEvItemGetWindowManager::winFrameIn USA3976D0..397700: an empty
            // list takes state 4 with +0x60C = 2 and result 1; otherwise
            // state 0 (397708).
            self.event_item_empty_count = (self.event_items_len == 0).then_some(2);
            return;
        }

        if row.window == 13 {
            self.variant = super::camp_windows::PARTY_LIST_VARIANT;
            // winFrameIn 3A1D9C..3A1E04 adds a fresh CPartyNowListWindow
            // after the friends list and selects it. CCampWindowManager::Add
            // 38D5D8 runs its Init, which stores point id 2 at +0xD4
            // (39F318..39F324) before SetCursorPoints 39EDF0 adds slots 0..3
            // as ids 1..4, so ReflectCursorPointID 31DD00 settles on the
            // second slot whatever the party size, and OnCursorMoveStart
            // 39ED90 shows that slot's member. SetWorking(true) 39E7F0 would
            // aim at the first empty slot (End when full), but it returns
            // early: the CCampCursorStopWindow ctor already set +0xD8
            // (31DF54).
            self.party_focus = super::camp_windows::PartyFocus::CurrentParty;
            self.party_cursor = 1;
            // The info card (3A1CA0..3A1D10) is added before the lists. Its
            // Init 39E3D0 calls CreateFaceIcon (3A1820: InitFaceIcon(0x80,
            // 0x40, 0x10), four entries, and the sheet's first DrawFaceIcon,
            // which only starts the face file's load) and AttatchFaceIcon
            // (3A1730: UpdateIcon). The character that first draw names
            // (`+0xEC` or 1, 39E428..39E474) only matters for the request.
            // Init's own Update on that `+0xEC` (`+0x1158 ? [+0x2EC +
            // 4*[+0x7B0]] : 0`, 3A1CB0..3A1CCC) is not modelled: it draws a
            // face the next Update replaces before any UpdateIcon. SetSelect
            // 3A1E04 then reaches Update for the slot's member.
            self.face_sheet.init(0x80, 0x40);
            self.face_sheet.draw(1, self.face_record(1).unwrap_or(0));
            self.face_sheet.update_icon();
            self.party_info_face = FaceSprite::default();
            self.party_info_face_delay = 0;
            let info = self.selected_info_character();
            let record = self.face_record(info);
            if let Some(delay) = Self::chr_param_update_face(
                &mut self.face_sheet,
                &mut self.party_info_face,
                true,
                info,
                record,
            ) {
                self.party_info_face_delay = delay;
            }
        }
        if row.window == 20 {
            let arm = super::camp_windows::chr_in_out_arm(
                self.chr_flags[2],
                self.chr_flags[1],
                self.character,
                self.party(),
            );
            self.arm = Some(arm);
            use super::camp_windows::ChrInOutArm;
            use super::event_party::{EventParty, Phase};
            self.event_party = EventParty {
                phase: match arm {
                    ChrInOutArm::Abort => Phase::End,
                    ChrInOutArm::Select => Phase::Select,
                    ChrInOutArm::InChrDisp => Phase::In,
                    ChrInOutArm::OutChrDisp => Phase::Out,
                    ChrInOutArm::PartyBreakup => Phase::Breakup,
                },
                incoming: if self.chr_flags[1] || self.chr_flags[2] {
                    0
                } else {
                    self.character
                },
                outgoing: if self.chr_flags[1] && !self.chr_flags[2] {
                    self.character
                } else {
                    0
                },
                ..EventParty::default()
            };

            self.variant = match arm {
                super::camp_windows::ChrInOutArm::Select => super::camp_windows::PARTY_LIST_VARIANT,
                other => other.card_variant().unwrap_or(0),
            };
            self.chr_select_children = None;
            if arm == ChrInOutArm::Select {
                // The select arm (USA3A0140..3A055C) adds the member's
                // CPartyChrParamWindow, the CPartyNowListWindow, the
                // CPartyArrow, the prompt CEventChrInOutCmt(0, 0) and the
                // joiner's CPartyChrParamWindow, all at once. The list's Init
                // (39F318) puts its cursor on point id 2, the second slot,
                // and SetSelect(true) 3A040C reaches OnCursorMoveStart
                // 39ED90, whose SwitchChrParam 39E700 shows that slot's
                // member (SwitchChrParamWindow 3A16BC: +0xEC).
                self.party_focus = super::camp_windows::PartyFocus::CurrentParty;
                self.party_cursor = 1;
                let member = self.selected_party[usize::from(self.party_cursor)];
                // winFrameIn 3A0150..3A02F4, before the children: the sheet
                // (InitFaceIcon(0xC0, 0x40, 0x10) 3A015C, six entries), the
                // joiner's face (3A01E4: the sheet's first DrawFaceIcon, so it
                // only starts the face file's load), each member of Radi's
                // party table up to +0x115C (3A0200..3A02D4) and UpdateIcon
                // (3A02F0), which copies their colours.
                let joiner_variant = self.face_record(self.character).unwrap_or(0);
                let members: Vec<(u16, u8)> = self
                    .party()
                    .iter()
                    .take(5)
                    .filter_map(|&member| self.face_record(member).map(|variant| (member, variant)))
                    .collect();
                self.face_sheet.init(0xC0, 0x40);
                self.face_sheet.draw(self.character, joiner_variant);
                for (member, variant) in members {
                    self.face_sheet.draw(member, variant);
                }
                self.face_sheet.update_icon();
                // The member card's Init (CreateFaceIcon / AttatchFaceIcon
                // are empty for this manager, 39FC90 / 39FC80) and the Update
                // SetSelect(true) 3A040C reaches for the slot's member; the
                // joiner card (+0xF8 = 1) only calls SetFaceIcon.
                let mut member_face = FaceSprite::default();
                let mut joiner_face = FaceSprite::default();
                let member_record = self.face_record(member);
                let joiner_record = self.face_record(self.character);
                Self::chr_param_update_face(
                    &mut self.face_sheet,
                    &mut member_face,
                    true,
                    member,
                    member_record,
                );
                Self::chr_param_update_face(
                    &mut self.face_sheet,
                    &mut joiner_face,
                    false,
                    self.character,
                    joiner_record,
                );
                self.chr_select_children = Some(ChrSelectChildren {
                    joiner: self.character,
                    member,
                    alive: chr_select_child::ALL,
                    member_face_delay: member_face_delay(member).unwrap_or(0),
                    member_face,
                    joiner_face,
                    ..ChrSelectChildren::default()
                });
                // CCampWindowManager::Add 38D550 for each of the four. The
                // cursor CreateCursor 3A02F8 adds (38D4B0) and its orbit
                // (CCampCursor::Init 31FF98) stay elements for good
                // (DeleteCursor 38D6E0 only plays PAF 0x168), and
                // CCampStyleWindowBase::Run 317760..31776C raises the finish
                // threshold to 2 while the manager has that cursor (+0x2A4),
                // so the port counts neither and keeps the threshold at 0.
                self.manager_elements = self.manager_elements.saturating_add(4);
            }
            if arm == super::camp_windows::ChrInOutArm::Abort {
                self.result = CAMP_RESULT_RUNNING;
                // USA3A0030 / 3A0090: +0x11E3 = 1 beside state_end.
                self.chr_abort = true;
                return;
            }
        }

        if matches!(row.finish, CampFinish::MoneyRoll) {
            self.money_shown = self.money_target;
            self.money_roll_phase = 0;
            self.money_status = super::camp_windows::money_status::ENTERING;
        }
        if self.card.is_none() {
            self.card = Some(CampCard::default());

            self.manager_elements = self.manager_elements.saturating_add(1);
        }
    }

    #[must_use]
    pub const fn list_open(&self) -> bool {
        self.variant == super::camp_windows::PARTY_LIST_VARIANT && self.card.is_some()
    }

    pub fn queue_event_item(&mut self, item: u16, count: u8, individual: bool) {
        if !individual {
            for row in &mut self.event_items[..usize::from(self.event_items_len)] {
                if row.0 == item {
                    row.1 = row.1.wrapping_add(count).min(99);
                    return;
                }
            }
        }
        let rows = if individual {
            count
        } else {
            u8::from(count != 0)
        };
        for _ in 0..rows {
            if self.event_items_len == 5 {
                break;
            }
            self.event_items[usize::from(self.event_items_len)] =
                (item, if individual { 1 } else { count });
            self.event_items_len += 1;
        }
    }

    pub fn take_event_item_grant(&mut self) -> Option<(u16, u8)> {
        if !self.event_item_grant_pending || self.event_item_grant_inflight {
            return None;
        }
        self.event_item_grant_pending = false;
        self.event_item_grant_inflight = true;
        Some(self.event_items[usize::from(self.event_items_cursor)])
    }

    pub fn resolve_event_item_grant(&mut self, accepted: bool) {
        if !self.event_item_grant_inflight {
            return;
        }
        self.event_item_grant_inflight = false;
        if !accepted {
            self.event_items_cursor += 1;
            return;
        }
        (self.item, self.count) = self.event_items[usize::from(self.event_items_cursor)];
        self.event_items[usize::from(self.event_items_cursor)].1 = 0;
        self.event_items_cursor += 1;
        self.card = Some(CampCard::default());
        self.manager_elements = self.manager_elements.saturating_add(1);
        self.result = CAMP_RESULT_RUNNING;
    }

    #[must_use]
    pub fn is_event_party(&self) -> bool {
        self.program.is_some_and(|row| row.window == 20)
    }

    pub fn fold_event_party_digest(&self, mut word: impl FnMut(u32)) {
        self.event_party.fold_digest(&mut word);
        for id in self.selected_party {
            word(u32::from(id));
        }
        for flag in self.party_protected {
            word(u32::from(flag));
        }
        for flag in self.chr_flags {
            word(u32::from(flag));
        }
        for byte in [
            self.party_cursor,
            self.party_confirm_cursor,
            self.party_edit_slot,
        ] {
            word(u32::from(byte));
        }
        word(u32::from(self.current_character));
        word(u32::from(self.selector_seeded));
        word(u32::from(self.party_confirm_exiting));
        word(u32::from(self.party_confirm_exit_choice));
        word(self.party_confirm_exit_clock_bits);
        if let Some(card) = self.card {
            word(1);
            word(card.clock_bits);
            word(u32::from(card.animation_current));
            word(u32::from(card.animation_target));
        } else {
            word(0);
        }
        for duration in self.paf_durations {
            word(u32::from(duration.is_some()));
            word(duration.map_or(0, |paf| u32::from(paf.entry)));
            word(duration.map_or(0, |paf| u32::from(paf.exit)));
        }
    }

    pub fn event_party_needs_animation(&self) -> bool {
        use super::event_party::Phase;
        self.is_event_party()
            && self.state == BaseState::Run
            && self.frame == camp_state::ON
            && self.card.is_some()
            && ((self.active_paf_duration().is_none()
                && matches!(
                    self.event_party.phase,
                    Phase::In | Phase::Out | Phase::Breakup
                ))
                || (self.party_confirm_exiting
                    && self.paf_durations
                        [usize::from(super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)]
                    .is_none()))
    }

    /// Called only after the world commits the requested native mutation.
    pub fn resolve_event_party(&mut self) {
        if self.event_party.pending.take().is_some() {
            self.event_party.phase = super::event_party::Phase::End;
        }
    }

    #[must_use]
    pub fn list_decided(&self) -> Option<u16> {
        (self.event_party.outgoing != 0
            && self.arm == Some(super::camp_windows::ChrInOutArm::Select))
        .then_some(self.event_party.outgoing)
    }

    /// CPartyNowListWindow::OnCursorMoveStart USA39ED90 -> SwitchChrParam
    /// 39E700: the member card shows the slot's `+0x1138` member, or 0 past
    /// `+0x115C` (39E710..39E72C); SwitchChrParamWindow 3A16BC stores it at
    /// the card's +0xEC and re-runs its Update (no new animation).
    fn switch_chr_param(&mut self) {
        let slot = usize::from(self.party_cursor);
        let member = if slot < usize::from(self.party_len) {
            self.selected_party.get(slot).copied().unwrap_or(0)
        } else {
            0
        };
        let record = self.face_record(member);
        if let Some(children) = &mut self.chr_select_children {
            children.member = member;
            // SwitchChrParamWindow 3A16BC runs Update again.
            if let Some(delay) = member_face_delay(member) {
                children.member_face_delay = delay;
            }
            Self::chr_param_update_face(
                &mut self.face_sheet,
                &mut children.member_face,
                true,
                member,
                record,
            );
        }
    }

    /// Window 13's info card Run, after the cursor element's (CreateCursor
    /// 3A1C8C adds the cursor before the card, and CCampWindowManager::Run
    /// 38DA30 runs the elements in that order): `CPartyChrParamWindow::Run`
    /// 39DA7C..39DAB4 counts `+0xF0` down and at 0 calls the manager's
    /// AttatchFaceIcon (3A1730: UpdateIcon), so a face Update drew is shown
    /// from the Run after it.
    fn run_party_info_face(&mut self) {
        if self.party_info_face_delay == 0 {
            return;
        }
        self.party_info_face_delay -= 1;
        if self.party_info_face_delay == 0 {
            self.face_sheet.update_icon();
        }
    }

    /// The select arm's children run every Run. Once deleted, each leaves
    /// the manager (and its element count) in the first Run its own exit no
    /// longer moves (CCampWindow::Run 320A90..320BC8): the prompt after PAF
    /// 374, the cards after 258 and 386, the arrow (no exit) at once.
    fn run_chr_select_children(&mut self, sync: f32) {
        use super::camp_windows::{
            CHR_SELECT_JOINER_INFO_VARIANT, CHR_SELECT_MEMBER_INFO_VARIANT,
            CHR_SELECT_PROMPT_VARIANT,
        };
        let exits: [(u8, u8); 3] = [
            (chr_select_child::PROMPT, CHR_SELECT_PROMPT_VARIANT),
            (chr_select_child::MEMBER, CHR_SELECT_MEMBER_INFO_VARIANT),
            (chr_select_child::JOINER, CHR_SELECT_JOINER_INFO_VARIANT),
        ];
        let durations = exits.map(|(_, variant)| {
            self.paf_durations
                .get(usize::from(variant))
                .copied()
                .flatten()
                .map_or(0, |paf| paf.exit)
        });
        let Some(children) = &mut self.chr_select_children else {
            return;
        };
        let deleted = children.exit_clock().is_some();
        children.advance(sync);
        let mut retired = 0;
        if let Some(clock) = children.exit_clock().filter(|_| deleted) {
            if children.alive & chr_select_child::ARROW != 0 {
                children.alive &= !chr_select_child::ARROW;
                retired += 1;
            }
            for ((bit, _), duration) in exits.into_iter().zip(durations) {
                if children.alive & bit != 0 && clock >= f32::from(duration) {
                    children.alive &= !bit;
                    retired += 1;
                }
            }
        }
        let gone = children.alive == 0;
        self.manager_elements = self.manager_elements.saturating_sub(retired);
        if gone {
            self.chr_select_children = None;
        }
    }

    fn run_event_party(&mut self, sync: f32, input: Option<WindowInput>, se: &mut Vec<WindowSe>) {
        use super::camp_windows::PartyFocus;
        use super::event_party::{Action, Phase};
        // CEventChrInOutWindowManager::winRun USA3A0BCC..3A0BFC: with no
        // state member (state_end 3A0610 nulled it) the window answers
        // +0x11E3, which only the abort arms set. So an abort answers 1 one
        // Run after the Run whose state_end published result 1.
        if self.event_party.phase == Phase::Done && self.chr_abort {
            self.run_answer = true;
            return;
        }
        if self.frame != camp_state::ON {
            return;
        }
        let entry_duration = self.active_paf_duration().map(|paf| paf.entry);
        if let Some(card) = self.card.as_mut() {
            if matches!(
                self.event_party.phase,
                Phase::In | Phase::Out | Phase::Breakup
            ) {
                self.event_party.settled = entry_duration.map(|duration| {
                    card.clock() >= f32::from(duration)
                        && card.animation_current == card.animation_target
                });
            }
            if card.clock() == 0.0 {
                if let Some(sound) =
                    super::camp_windows::card(20, self.variant).and_then(|art| art.se)
                {
                    se.push(WindowSe {
                        bank: sound.bank,
                        id: sound.id,
                        reason: WindowSeReason::Open,
                    });
                }
            }
            card.accumulate(sync);
        }
        let mut sound = None;
        match self.event_party.phase {
            Phase::Select => match input {
                // CPartyNowListWindow::SetCursorPoints 39EE48..39EE98 links
                // the points without a wrap: at an end there is no
                // neighbour, the cursor does not move, and no move start
                // (OnCursorMoveStart 39ED90 → SwitchChrParam) or sound runs.
                Some(WindowInput::Up) if self.party_cursor > 0 => {
                    self.party_cursor -= 1;
                    self.switch_chr_param();
                    sound = Some(0);
                }
                Some(WindowInput::Down) if self.party_cursor + 1 < self.party_len => {
                    self.party_cursor += 1;
                    self.switch_chr_param();
                    sound = Some(0);
                }
                Some(WindowInput::Up | WindowInput::Down) => {}
                Some(WindowInput::Confirm) => {
                    if self.party_slot_removable(usize::from(self.party_cursor)) {
                        self.party_edit_slot = self.party_cursor;
                        self.party_confirm_cursor = 0;
                        self.party_focus = PartyFocus::Confirm;
                        self.party_confirm_clock_bits = 0;
                        self.event_party.phase = Phase::Confirm;
                        sound = Some(1);
                    } else {
                        sound = Some(3);
                    }
                }
                Some(WindowInput::Cancel) => sound = Some(3),
                _ => {}
            },
            Phase::Confirm => {
                if self.party_confirm_exiting {
                    let clock = f32::from_bits(self.party_confirm_exit_clock_bits) + sync.max(0.0);
                    self.party_confirm_exit_clock_bits = clock.to_bits();

                    let duration = self.paf_durations
                        [usize::from(super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)]
                    .map(|paf| paf.exit);
                    if duration.is_some_and(|duration| clock >= f32::from(duration)) {
                        self.party_confirm_exiting = false;
                        if self.party_confirm_exit_choice == 1 {
                            self.event_party.outgoing =
                                self.selected_party[usize::from(self.party_edit_slot)];
                            // state_select 3A0AE0..3A0B68: the prompt's
                            // DeleteThis and DeleteSelectWindows.
                            if let Some(children) = &mut self.chr_select_children {
                                children.delete();
                            }
                            self.event_party.phase = Phase::Out;
                            self.event_party.settled = None;
                            self.variant = 1;
                            self.card = Some(CampCard::default());
                            self.party_focus = PartyFocus::CurrentParty;
                        } else {
                            self.event_party.phase = Phase::Select;
                            self.party_focus = PartyFocus::CurrentParty;
                        }
                        self.party_confirm_exit_choice = 0;
                    }
                } else {
                    self.party_confirm_clock_bits =
                        (self.party_confirm_clock() + sync.max(0.0)).to_bits();
                    match input {
                        Some(WindowInput::Up) => {
                            self.party_confirm_cursor = 0;
                            sound = Some(0);
                        }
                        Some(WindowInput::Down) => {
                            self.party_confirm_cursor = 1;
                            sound = Some(0);
                        }
                        // CPartyDropAskWindow::OnPush USA39D738..39D7A4: Cross
                        // answers 1 on point 1, else 2, and plays OK unless
                        // +0xE8 (IsChrInOutWindow, 1 for this manager at
                        // 3A2BD0) is set and the answer is 1: the event
                        // window's Yes is silent.
                        Some(WindowInput::Confirm) if self.party_confirm_cursor == 0 => {
                            self.party_confirm_exiting = true;
                            self.party_confirm_exit_choice = 1;
                            self.party_confirm_exit_clock_bits = 0.0f32.to_bits();
                        }
                        // Cross on No (39D780) plays OK; Circle (39D7B0..39D7DC)
                        // answers 2 with the Cancel sound.
                        Some(choice @ (WindowInput::Confirm | WindowInput::Cancel)) => {
                            self.party_confirm_exiting = true;
                            self.party_confirm_exit_choice = 2;
                            self.party_confirm_exit_clock_bits = 0.0f32.to_bits();
                            sound = Some(if choice == WindowInput::Confirm { 1 } else { 2 });
                        }
                        _ => {}
                    }
                }
            }
            Phase::In | Phase::Out | Phase::Breakup => {
                // The native branch requires BOTH settled animation and Cross.
                let has_notice = self.card.is_some()
                    && !(self.event_party.phase == Phase::In
                        && self.event_party.incoming == 0
                        && self.event_party.outgoing != 0);
                if has_notice
                    && (self.event_party.settled != Some(true)
                        || input != Some(WindowInput::Confirm))
                {
                    return;
                }
                if self.event_party.phase == Phase::Out {
                    if self.event_party.incoming != 0 {
                        self.card = Some(CampCard::default());
                        self.variant = 2;
                    }
                    self.event_party.settled = None;
                    self.event_party.phase = Phase::In;
                } else {
                    self.event_party.pending = Some(if self.event_party.phase == Phase::Breakup {
                        Action::Breakup {
                            force: self.chr_flags[0],
                        }
                    } else {
                        Action::InOut {
                            incoming: self.event_party.incoming,
                            outgoing: self.event_party.outgoing,
                            force: self.chr_flags[0],
                        }
                    });
                    self.event_party.phase = Phase::Pending;
                }
            }
            Phase::End => {
                self.result = CAMP_RESULT_DONE;
                self.event_party.phase = Phase::Done;
                // The answer is visible while the notice plays its exit. The
                // base publishes idle only after the last child has retired.
                if self.card.is_some() {
                    self.card_exiting = true;
                    self.card_exit_clock_bits = 0.0f32.to_bits();
                }
            }
            Phase::Idle | Phase::Pending | Phase::Done => {}
        }
        self.cursor_row = self.party_cursor;
        if let Some(id) = sound {
            se.push(WindowSe {
                bank: 0,
                id,
                reason: WindowSeReason::Open,
            });
        }
    }

    fn on_frame_out(&mut self) {
        if self.frame == camp_state::OFF {
            return;
        }
        if !self.data_loaded() {
            self.frame = camp_state::PENDING_OFF;
            return;
        }
        if !self.has_manager {
            return;
        }
        self.frame = camp_state::OFF;
        if self.program.is_some_and(|row| row.window == 2) {
            // CMoneyWindowManager::winFrameOut USA393700..393708.
            self.money_frame_out = true;
        }
        if self.program.is_some_and(|row| row.window == 18) {
            self.manager_elements = self.manager_elements.saturating_sub(1);
            self.manager_retiring = u8::from(self.warp_region.is_some());
            self.warp_ring_active = false;
            self.warp_cursor_position_bits = None;
            self.warp_cursor = u8::MAX;
            self.warp_target = u8::MAX;
            self.warp_move_remaining_bits = 0;
        }
        if self.program.is_some_and(|row| row.window == 24) {
            self.manager_elements = self.manager_elements.saturating_sub(1);
        }
        // CEventChrInOutWindowManager::winFrameOut USA39FE78..39FE9C:
        // DeleteSelectWindows and the prompt's DeleteThis.
        if let Some(children) = &mut self.chr_select_children {
            children.delete();
        }

        if self.card.is_some() && !self.card_exiting {
            self.card_exiting = true;
            self.card_exit_clock_bits = 0.0f32.to_bits();
        }
    }

    pub fn run_input(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
    ) -> bool {
        self.run_input_with_pad(sync, input, se, u16::MAX)
    }

    pub fn run_input_with_pad(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
        pressed: u16,
    ) -> bool {
        self.run_input_with_pads(sync, input, se, pressed, (0, 0))
    }

    /// `list_pad` is the cursor's real (new-press, repeat) pair, which the
    /// party friends list pages with; `pressed` may be the all-fresh MAX.
    pub fn run_input_with_pads(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
        pressed: u16,
        list_pad: (u16, u16),
    ) -> bool {
        self.run_input_with_card_pad(sync, input, se, pressed, list_pad, CardPad::default())
    }

    /// [`Self::run_input_with_pads`] with the Run's real held and new-press
    /// words for the cards that read Radi directly (windows 24, 23 and 2).
    pub fn run_input_with_card_pad(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
        pressed: u16,
        list_pad: (u16, u16),
        card_pad: CardPad,
    ) -> bool {
        // CCampStyleWindowBase::Run USA3175F0: a suspended window (+0x34
        // bit 1, 317690..3176A4) answers 0; the rest is set below.
        self.run_answer = false;
        let before = *self;

        if self.show == camp_state::PENDING_ON {
            self.on_show();
        } else if self.show == camp_state::PENDING_OFF {
            self.on_hide();
        }
        if self.frame == camp_state::PENDING_ON {
            self.on_frame_in();
        } else if self.frame == camp_state::PENDING_OFF {
            self.on_frame_out();
        }
        let mut reward_exit_completed = false;
        if self.card_exiting {
            let clock = f32::from_bits(self.card_exit_clock_bits) + sync.max(0.0);
            self.card_exit_clock_bits = clock.to_bits();
            if self
                .active_paf_duration()
                .is_some_and(|paf| clock >= f32::from(paf.exit))
            {
                self.card = None;
                self.card_exiting = false;
                self.manager_elements = self.manager_elements.saturating_sub(1);
                // USA391800..58: a recruitment card publishes its answer
                // after its exit settles. The base sees the retired child
                // and publishes idle on the following Run.
                if let Some(row) = self.program
                    && row.finish == CampFinish::CardDwell
                    && row.window != 24
                {
                    if let Some(value) = row.run_result {
                        self.result = value;
                    }
                    reward_exit_completed = true;
                }
            }
        }

        if self.suspended() {
            return *self != before;
        }
        if let Some(replacement) = &mut self.event_item_replacement {
            replacement.advance(sync);
            // `pressed` (maybe the all-fresh MAX) only gives the directions'
            // freshness; the owned list's L2/R2 and Square come from the
            // cursor's real (new-press, repeat) words, with CCampCursor::Run's
            // direction mask (USA31EF60..31EF78).
            let pad = super::list_navigation::camp_cursor_words(
                (pressed & 0x00f0) | list_pad.0,
                list_pad.1,
            );
            for id in replacement.input_with_pads(input, pad) {
                se.push(WindowSe {
                    bank: 0,
                    id,
                    reason: match id {
                        0 => WindowSeReason::CampCursor,
                        1 => WindowSeReason::CampDecide,
                        2 => WindowSeReason::CampCancel,
                        _ => WindowSeReason::CampWarning,
                    },
                });
            }
            return *self != before;
        }

        if self.result != CAMP_RESULT_IDLE && self.has_manager && !reward_exit_completed {
            let elements = self.manager_elements;
            if self.peak < elements {
                self.peak = elements;
            }

            let threshold = 0;
            if threshold < self.peak && elements == threshold {
                self.peak = 0;
                self.result = CAMP_RESULT_IDLE;
            }
        }
        // Icon PAFs belong to manager children, which keep running while
        // winRun is gated by a fade or an accepted answer. They retire only
        // at frame-out (USA3A4E80,3A6AB0,3A4F10).
        if self.program.is_some_and(|row| row.window == 18)
            && self.state == BaseState::Run
            && self.frame == camp_state::ON
        {
            self.warp_animation_clock_bits =
                (f32::from_bits(self.warp_animation_clock_bits) + sync.max(0.0)).to_bits();
            if let Some(base) = &mut self.warp_base {
                base.anim_clock_bits = self.warp_animation_clock_bits;
            }
        }
        self.step_state(sync, input, list_pad, card_pad, se);
        // The select arm's children are manager elements too: they run on
        // through a fade or a frame-out (CCampWindowManager::Run 38DA10).
        if self.is_event_party() && self.state == BaseState::Run {
            self.run_chr_select_children(sync);
        }
        // CRadiCastleFloorNumberDisp::Run 0x3A56F0, a manager child like the icons.
        if self.program.is_some_and(|row| row.window == 18)
            && self.state == BaseState::Run
            && self.frame == camp_state::ON
            && let Some(base) = &mut self.warp_base
        {
            base.run_floor_number(sync);
        }
        if self.state == BaseState::Run && self.manager_retiring != 0 {
            self.manager_elements = self
                .manager_elements
                .saturating_sub(i32::from(self.manager_retiring));
            self.manager_retiring = 0;
        }
        if self.state == BaseState::Run && self.running() {
            self.idle_runs = self.idle_runs.saturating_add(1);
        }
        *self != before
    }

    /// Compatibility entry for the single-button camp classes. Interactive
    /// cursors use [`Self::run_input`] so Up/Down are preserved.
    pub fn run(&mut self, sync: f32, skip: bool, se: &mut Vec<WindowSe>) -> bool {
        let input = skip.then(|| self.session_input()).flatten();
        self.run_input(sync, input, se)
    }

    fn step_state(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        list_pad: (u16, u16),
        card_pad: CardPad,
        se: &mut Vec<WindowSe>,
    ) {
        match self.state {
            BaseState::Init => {
                if !self.has_manager {
                    // basestate_Init USA3178CC..3178EC: SettingManager
                    // fails, the state answers -1 and the list deletes it.
                    self.run_answer = true;
                    return;
                }

                if let Some(value) = self.program.and_then(|row| row.init_result) {
                    self.result = value;
                }
                self.state = BaseState::Loading;
            }
            BaseState::Loading => {
                if let Some(value) = self.program.and_then(|row| row.loading_result) {
                    self.result = value;
                }
                self.state = BaseState::Run;

                self.flags |= 1;
                self.flags |= 4;
            }
            BaseState::Run => {
                self.win_run_with_pad(sync, input, list_pad, card_pad, se);
            }
        }
    }

    fn win_run(&mut self, sync: f32, input: Option<WindowInput>, se: &mut Vec<WindowSe>) {
        self.win_run_with_pad(sync, input, (0, 0), CardPad::default(), se);
    }

    /// The per-class `winRun`, dispatched on [`CampProgram::finish`].
    fn win_run_with_pad(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        list_pad: (u16, u16),
        card_pad: CardPad,
        se: &mut Vec<WindowSe>,
    ) {
        let Some(row) = self.program else {
            return;
        };
        // CMoneyWindowManager::winRun USA3937E0..3937F8: once winFrameOut
        // latched +0x2AC the card is not run; the window answers 1 when the
        // manager's element count (+8) is back at 0.
        if row.window == 2 && self.money_frame_out {
            self.run_answer = self.manager_elements == 0;
            return;
        }
        // CEvItemGetWindowManager::winRun USA397734 / 397A78..397A90: state
        // 4 counts +0x60C down and answers 1 once it is negative.
        if row.window == 24
            && let Some(count) = self.event_item_empty_count.as_mut()
        {
            *count -= 1;
            self.run_answer = *count < 0;
            return;
        }
        // A completed dwell owns its authored exit until the animation
        // finishes. Do not re-run Work or advance the next reward row.
        if self.card_exiting {
            return;
        }
        if row.window == 20 {
            self.run_event_party(sync, input, se);
            return;
        }
        if row.window == 18 {
            self.run_warp(sync, input, list_pad, se);
            if self.warp_base.is_none() {
                self.warp_orbit.run(
                    self.warp_cursor_draw_position(),
                    self.warp_cursor != u8::MAX || self.warp_target != u8::MAX,
                );
            }
            return;
        }
        let skip = input == Some(row.finish.input());
        if row.finish == CampFinish::PartySelect {
            self.run_party_select(sync, input, list_pad, se);
            if row.window == 13 {
                self.run_party_info_face();
            }
            return;
        }
        if row.window == 24 && self.frame == camp_state::ON && self.card.is_none() {
            if self.event_item_grant_inflight || self.event_item_refused {
                return;
            }
            if self.event_items_cursor < self.event_items_len {
                self.event_item_grant_pending = true;
            } else {
                // winRun stage0 retries every queued row before presenting
                // the remaining rewards in the replacement list.
                let mut remaining = 0usize;
                for index in 0..usize::from(self.event_items_len) {
                    if self.event_items[index].1 != 0 {
                        self.event_items[remaining] = self.event_items[index];
                        remaining += 1;
                    }
                }
                self.event_items_len = remaining as u8;
                self.event_items_cursor = 0;
                self.event_item_refused = remaining != 0;
                // CEvItemGetWindowManager::winRun USA3977A0..3977B8: the
                // leftover rewards open the replacement lists
                // (CreateListWindow) with PlayWinMoveSound (+0x2A8 vt+0x4C).
                if remaining != 0 {
                    se.push(WindowSe {
                        bank: 0,
                        id: 15,
                        reason: WindowSeReason::CampWindowMove,
                    });
                }
                self.result = if remaining == 0 {
                    CAMP_RESULT_DONE
                } else {
                    CAMP_RESULT_RUNNING
                };
            }
            return;
        }
        let entry_duration = self.active_paf_duration().map(|paf| paf.entry);
        let Some(card) = self.card.as_mut() else {
            return;
        };

        if let Some(sound) =
            super::camp_windows::card(row.window, self.variant).and_then(|art| art.se)
            && card.working
            && card.clock() == 0.0
            && !card.skipped
        {
            se.push(WindowSe {
                bank: sound.bank,
                id: sound.id,
                reason: WindowSeReason::Open,
            });
        }
        match row.finish {
            CampFinish::CardDwell => {
                // CheckAnimMoving and card+0x94 == +0x98 (USA394AE0..394B0C,
                // 3913A0..3913CC): the entry has run out and no animation
                // change is pending. A card with no source duration has no
                // entry to wait for.
                let settled = entry_duration
                    .is_none_or(|duration| card.clock() >= f32::from(duration))
                    && card.animation_current == card.animation_target;
                // Radi+0x528 & 0x4000 (USA394B14, 3913D4), read by the card
                // itself. `skip` is the queued or policy press.
                let close = skip || card_pad.held & CARD_SKIP_PAD_BIT != 0;
                card.work(sync, settled, close);
            }
            // Window20 has its native phase owner above. The remaining
            // point-cursor preview still waits on its policy/session button.
            CampFinish::CardAnimation | CampFinish::PointCursor => {
                card.accumulate(sync);
                if skip {
                    card.working = false;
                    card.skipped = true;
                }
            }

            CampFinish::MoneyRoll => {
                let entry_settled = entry_duration.is_some_and(|duration| {
                    card.clock() >= f32::from(duration)
                        && card.animation_current == card.animation_target
                });
                card.accumulate(sync);
                if self.money_status == super::camp_windows::money_status::ENTERING {
                    if entry_settled {
                        self.money_status = super::camp_windows::money_status::SETTLED_ANIMATION;
                        self.result = self.money_status;
                    }
                    return;
                }
                // CMoneyWindowBase::Work USA38CE9C..38CEB4: only while the
                // shown amount differs from the party's, new-press Cross
                // (Radi+0x54E & 0x4000) snaps the roll. The word is read
                // directly and nothing is consumed. `skip` is the queued or
                // policy press.
                if self.money_shown != self.money_target
                    && (skip || card_pad.pressed & CARD_SKIP_PAD_BIT != 0)
                {
                    self.money_shown = self.money_target;
                }
                if self.money_shown == self.money_target {
                    self.money_roll_phase = 0;
                    self.money_status = super::camp_windows::money_status::DONE;
                } else if super::camp_windows::money_roll_due(&mut self.money_roll_phase) {
                    let step = super::camp_windows::money_step(self.money_shown, self.money_target);
                    self.money_shown = step.shown;
                    if let Some(sound) = step.se {
                        se.push(WindowSe {
                            bank: sound.bank,
                            id: sound.id,
                            reason: WindowSeReason::Open,
                        });
                    }
                    self.money_status = super::camp_windows::money_status::ROLLING;
                } else {
                    self.money_status = super::camp_windows::money_status::ROLLING;
                }
                self.result = self.money_status;
                return;
            }
            // Handled before the card borrow so its cursor can mutate the
            // selected-party array.
            CampFinish::PartySelect => unreachable!(),
        }
        if card.working {
            return;
        }
        if row.finish == CampFinish::CardDwell {
            // CEvItemGetCard::DeleteThis selects PAF184 (USA394BC0), and
            // CFrendGetCard exits with PAF424 (USA391800). Both keep their
            // child in the manager while that animation is drawing.
            self.card_exiting = true;
            self.card_exit_clock_bits = 0.0f32.to_bits();
            return;
        }
        // The class publishes its result and drops its live object;
        // `manager->Run()` then retires it, and the next field's finish rule
        // sees the count back at the threshold.
        if row.window != 24 {
            if let Some(value) = row.run_result {
                self.result = value;
            }
        }
        self.card = None;
        self.manager_elements = self.manager_elements.saturating_sub(1);
    }

    /// `pad` is the Run's live (new-press, repeat) pair, `(0, 0)` when the
    /// input is the queue's or the policy's.
    fn run_warp(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        pad: (u16, u16),
        se: &mut Vec<WindowSe>,
    ) {
        self.warp_name_probe = None;
        if self.frame != camp_state::ON
            || self.warp_region.is_none()
            || self.warp_fade_working
            || self.result != CAMP_RESULT_RUNNING
        {
            return;
        }
        if self.warp_blocked {
            self.result = CAMP_RESULT_DONE;
            return;
        }
        if let Some(base) = &mut self.warp_base {
            let axis = if self.warp_analog {
                self.warp_axis
            } else {
                [0; 2]
            };
            // CRadiCastleMapDisp::OnPush USA3A5CF4..3A5D2C: while the floor
            // number display (+0x12C) still plays its slide (CheckAnimMoving,
            // or +0x94 != +0x98 with the next one queued) the castle takes no
            // push at all: no floor step and none of the base display's
            // Circle, R1 or L1 (3A7D10).
            let floor_moving = self.warp_region == Some(2)
                && base.floor_number.as_ref().is_some_and(|number| {
                    number.slide().is_some_and(|(_, clock)| {
                        clock < crate::world::game_mode::FLOOR_SLIDE_FRAMES
                    })
                });
            if base.run_cursor(axis, sync) && !floor_moving {
                // USA3A7D10: Circle or R1 exits; L1 returns to userdata1.
                // Cross has no base-display arm.
                match input {
                    Some(WindowInput::Cancel | WindowInput::NextTab) => {
                        base.working = false;
                        self.result = CAMP_RESULT_DONE;
                        se.push(WindowSe {
                            bank: 0,
                            id: 2,
                            reason: WindowSeReason::Cancel,
                        });
                    }
                    Some(WindowInput::PreviousTab) => base.shortcut_move(),
                    // CRadiCastleMapDisp::OnPush 0x3A5CC0 (the field copy of
                    // camp 0x4158D0): Up/Down step the shown floor; the push
                    // plays CCampSound PlayWinMoveSound (vt+0x4C, id 15).
                    // A new-press step wraps (3A5D34..3A5DB0), a repeat step
                    // clamps (3A5DB8..); a queued press counts as new.
                    Some(direction @ (WindowInput::Up | WindowInput::Down))
                        if self.warp_region == Some(2)
                            && base.step_floor(
                                direction == WindowInput::Up,
                                pad == (0, 0) || pad.0 & direction.pad_bit() != 0,
                            ) =>
                    {
                        se.push(WindowSe {
                            bank: 0,
                            id: 15,
                            reason: WindowSeReason::CampWindowMove,
                        });
                    }
                    _ => {}
                }
            }
            return;
        }
        let remaining = self.warp_move_remaining();
        if remaining > 0.0 {
            if let (Some(current), Some(target)) = (
                self.warp_cursor_position(),
                self.warp_point_position(self.warp_target),
            ) {
                self.warp_cursor_position_bits = Some(
                    crate::cursor_orbit::moving_position(current, target, remaining, sync)
                        .map(f32::to_bits),
                );
            }
            let next = (remaining - sync.max(0.0)).max(0.0);
            self.warp_move_remaining_bits = next.to_bits();
            if next == 0.0 {
                self.warp_cursor = self.warp_target;
                self.warp_target = u8::MAX;
                self.place_warp_cursor_at_point(self.warp_cursor);
            }
        } else {
            if let Some(position) = self.warp_cursor_position() {
                let next =
                    super::warp::free_cursor_step(position, self.warp_axis, self.warp_analog, sync);
                self.warp_cursor_position_bits = Some(next.map(f32::to_bits));
            }

            self.warp_on_push(input, se);
        }
        if self.warp_region == Some(1) {
            if self.warp_move_remaining() == 0.0 {
                self.warp_name_probe = self
                    .warp_cursor_position()
                    .map(|position| position.map(|v| v.round_ties_even() as i32 as i16));
            }
            self.warp_display_work(se);
        }
    }

    fn warp_on_push(&mut self, input: Option<WindowInput>, se: &mut Vec<WindowSe>) {
        match input {
            Some(WindowInput::Up | WindowInput::Down) => {}
            Some(WindowInput::PreviousTab | WindowInput::NextTab)
                if self.warp_region == Some(1) =>
            {
                let count = usize::from(self.warp_selected_len);
                if count != 0 {
                    let step: isize = if input == Some(WindowInput::NextTab) {
                        1
                    } else {
                        -1
                    };
                    let mut index = isize::from(self.warp_table_index);
                    for _ in 0..count {
                        let candidate = index + step;
                        index = if candidate < 0 {
                            count as isize - 1
                        } else if candidate >= count as isize {
                            0
                        } else {
                            candidate
                        };
                        if self.warp_navigable[index as usize] {
                            self.start_warp_move(index as u8, super::warp::SHOULDER_MOVE_FRAMES);
                            break;
                        }
                    }
                }
            }
            Some(WindowInput::Cancel) => {
                self.result = CAMP_RESULT_DONE;
                // USA3A6830 vtable15D5AC+0x0C ->38C6D0, bank0/id2.
                se.push(WindowSe {
                    bank: 0,
                    id: 2,
                    reason: WindowSeReason::Cancel,
                });
            }

            Some(WindowInput::Confirm) if self.warp_region == Some(1) => {
                if let Ok(index) = usize::try_from(self.warp_table_index)
                    && index < usize::from(self.warp_selected_len)
                {
                    self.result = super::warp::result_for_point(self.warp_selected[index]);
                    // USA3A6888, sound vtable+8 ->38C690, bank0/id1.
                    se.push(WindowSe {
                        bank: 0,
                        id: 1,
                        reason: WindowSeReason::Confirm,
                    });
                } else {
                    // USA3A6864, sound vtable+0x10 ->38C710, bank0/id3.
                    se.push(WindowSe {
                        bank: 0,
                        id: 3,
                        reason: WindowSeReason::Open,
                    });
                }
            }
            _ => {}
        }
    }

    fn warp_display_work(&mut self, se: &mut Vec<WindowSe>) {
        let moving = self.warp_move_remaining() > 0.0;
        self.warp_table_index = if !moving && self.warp_cursor < self.warp_selected_len {
            self.warp_cursor as i8
        } else {
            -1
        };
        // USA3A6300..6444 constructs the ring once while +0x1F8 is valid,
        // and deletes it when the settled point disappears. The sound call
        // at3A6400 dispatches vtable15D5AC+38 ->38C990: bank0/id0 with the
        // ordinary window operands (0, NULL, 0, 112, 64, 0).
        if self.warp_table_index >= 0 {
            if !self.warp_ring_active {
                self.warp_ring_active = true;
                se.push(WindowSe {
                    bank: 0,
                    id: 0,
                    reason: WindowSeReason::CampCursor,
                });
            }
        } else {
            self.warp_ring_active = false;
        }
        if moving {
            return;
        }
        let Some(position) = self.warp_cursor_position() else {
            return;
        };
        let points: Vec<_> = (0..usize::from(self.warp_selected_len))
            .filter(|index| self.warp_navigable[*index])
            .map(|index| {
                let [x, y, radius] = self.warp_geometry[index];
                (self.warp_selected[index], x, y, radius as u16)
            })
            .collect();
        let current = (self.warp_cursor < self.warp_selected_len)
            .then(|| self.warp_selected[usize::from(self.warp_cursor)]);
        match super::warp::hovered_point(&points, position) {
            Some(id) if Some(id) != current => {
                if let Some(index) = self.warp_selected[..usize::from(self.warp_selected_len)]
                    .iter()
                    .position(|selected| *selected == id)
                {
                    self.start_warp_move(index as u8, super::warp::HOVER_MOVE_FRAMES);
                }
            }
            Some(_) => {}
            None => self.warp_cursor = u8::MAX,
        }
    }

    fn start_warp_move(&mut self, index: u8, frames: f32) {
        let target = self.warp_point_position(index);
        let from = self.warp_cursor_position().or(target).unwrap_or([0.0; 2]);
        self.warp_move_from_bits = from.map(f32::to_bits);
        self.warp_move_frames_bits = frames.to_bits();
        self.warp_move_remaining_bits = frames.to_bits();
        self.warp_target = index;
        self.warp_cursor = u8::MAX;
    }

    fn warp_point_position(&self, index: u8) -> Option<[f32; 2]> {
        (index < self.warp_selected_len).then(|| {
            let [x, y, _] = self.warp_geometry[usize::from(index)];
            [f32::from(x), f32::from(y)]
        })
    }

    fn place_warp_cursor_at_point(&mut self, index: u8) {
        if let Some(position) = self.warp_point_position(index) {
            self.warp_cursor_position_bits = Some(position.map(f32::to_bits));
        }
    }

    #[must_use]
    pub fn warp_move_remaining(&self) -> f32 {
        self.warp_base.as_ref().map_or_else(
            || f32::from_bits(self.warp_move_remaining_bits),
            |base| base.move_remaining(),
        )
    }

    /// The settled free-cursor floats, or `None` while native memory has not
    /// been written.
    #[must_use]
    pub fn warp_cursor_position(&self) -> Option<[f32; 2]> {
        if let Some(base) = &self.warp_base {
            return base.cursor();
        }
        self.warp_cursor_position_bits
            .map(|bits| bits.map(f32::from_bits))
    }

    /// Where the cursor sprite is drawn this frame, including a running move.
    #[must_use]
    pub fn warp_cursor_draw_position(&self) -> Option<[f32; 2]> {
        self.warp_cursor_position()
    }

    fn run_party_select(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        (pressed, repeated): (u16, u16),
        se: &mut Vec<WindowSe>,
    ) {
        use super::camp_windows::{PARTY_SELECT_ROWS, PartyFocus};

        let count = usize::from(self.recruited_len);
        self.party_cursor_clock_bits = (self.party_cursor_clock() + sync).to_bits();
        let previous_cursor_target = self.party_cursor_target();
        if self.party_focus == PartyFocus::Confirm {
            self.party_confirm_clock_bits = (self.party_confirm_clock() + sync).to_bits();
        } else {
            self.party_info_clock_bits = (self.party_info_clock() + sync).to_bits();
        }
        if self.party_focus_turn != 0 {
            self.party_focus_turn_clock_bits = (self.party_focus_turn_clock() + sync).to_bits();
        }
        if self.party_sort_press != 0 {
            self.party_sort_press_clock_bits = (self.party_sort_press_clock() + sync).to_bits();
        }
        let previous_info = self.selected_info_character();
        let previous_focus = self.party_focus;

        let mut input_se = None;
        // CPartySelectList::OnPush USA39F4F0 is an else-if chain on the new
        // press: Cross 39F520 and Circle 39F610 return before the fits guard
        // 39F660 and L2/R2 39F670/39F6B0. Past ten rows SetCursorPoints binds
        // the ICampScroll (39F818) and CCampCursor::Run 31F1A0/31F238 pages on
        // the repeat word after OnPush, unless an accepted Cross or Circle
        // stopped the window (SetWorking(false)); a warning Cross keeps the
        // page. L1/R1 sort in the manager's winRun (3A21CC), which precedes
        // the cursor, so a sort and a page share the Run. Pages play the
        // cursor sound (+14).
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        // CCampCursor::Run's direction mask (USA31EF60..31EF78) on the live
        // words; L1/R1 and L2/R2 survive it.
        let (pressed, repeated) = super::list_navigation::camp_cursor_words(pressed, repeated);
        // winRun copies Radi+0x54E to +0x2C8 (USA3A1F28) and sorts on its L1
        // (3A21E8), else R1 (3A2218), before the cursors run, so a sort and a
        // cursor push from one Run's words both act. A queued tab stands for
        // the same press.
        let sort = if pressed & crate::pad::L1 != 0 || input == Some(WindowInput::PreviousTab) {
            Some(false)
        } else if pressed & crate::pad::R1 != 0 || input == Some(WindowInput::NextTab) {
            Some(true)
        } else {
            None
        };
        if let Some(next) = sort
            && matches!(
                self.party_focus,
                PartyFocus::CurrentParty | PartyFocus::Friends
            )
        {
            self.party_sort_mode = if next {
                (self.party_sort_mode + 1) % 8
            } else {
                self.party_sort_mode.checked_sub(1).unwrap_or(7)
            };
            self.sort_party_roster();
            self.party_sort_press = if next { 1 } else { -1 };
            self.party_sort_press_clock_bits = 0.0f32.to_bits();
            se.push(WindowSe {
                bank: 0,
                id: 0,
                reason: WindowSeReason::Move,
            });
        }
        self.run_party_sort_icons(sync);
        let input = match input {
            Some(WindowInput::PreviousTab | WindowInput::NextTab) => None,
            other => other,
        };
        let bound = count > PARTY_SELECT_ROWS;
        let slot =
            usize::from(self.selector_index).saturating_sub(usize::from(self.selector_first));
        let page = if self.party_focus != PartyFocus::Friends
            || scroll_edge(bound, input, slot, PARTY_SELECT_ROWS)
        {
            None
        } else {
            shoulder_page_bound(bound, pressed, repeated)
        };
        // A page takes the Run's directions (31EF78, 31F1C8).
        let input = match input {
            Some(WindowInput::Up | WindowInput::Down) if page.is_some() => None,
            other => other,
        };
        let pushed = self.party_focus == PartyFocus::Friends
            && matches!(input, Some(WindowInput::Confirm | WindowInput::Cancel));
        match (self.party_focus, input) {
            (PartyFocus::CurrentParty, Some(WindowInput::Up)) => {
                self.party_cursor = if self.party_cursor == 0 {
                    4
                } else {
                    self.party_cursor - 1
                };
                input_se = Some((0, WindowSeReason::Move));
            }
            (PartyFocus::CurrentParty, Some(WindowInput::Down)) => {
                self.party_cursor = (self.party_cursor + 1) % 5;
                input_se = Some((0, WindowSeReason::Move));
            }
            (PartyFocus::CurrentParty, Some(WindowInput::Confirm)) => {
                if self.party_cursor == 4 {
                    self.party_confirm_cursor = 0;
                    self.party_focus = PartyFocus::Confirm;
                    input_se = Some((1, WindowSeReason::Confirm));
                } else {
                    let slot = usize::from(self.party_cursor);
                    let member = self.selected_party.get(slot).copied().unwrap_or(0);
                    if member == 0 || self.party_slot_removable(slot) {
                        self.party_edit_slot = self.party_cursor;
                        self.party_focus = PartyFocus::Friends;
                        self.party_focus_turn = -1;
                        self.party_focus_turn_clock_bits = 0.0f32.to_bits();
                        input_se = Some((1, WindowSeReason::Confirm));
                    } else {
                        input_se = Some((3, WindowSeReason::Open));
                    }
                }
            }
            (PartyFocus::CurrentParty, Some(WindowInput::Cancel)) => {
                self.party_confirm_cursor = 0;
                self.party_focus = PartyFocus::Confirm;
                input_se = Some((2, WindowSeReason::Cancel));
            }
            (PartyFocus::Friends, Some(WindowInput::Up)) if count != 0 => {
                let index = usize::from(self.selector_index);
                self.selector_index =
                    u16::try_from(if index == 0 { count - 1 } else { index - 1 }).unwrap_or(0);
                self.keep_selector_visible();
                if usize::from(self.selector_index) != index {
                    input_se = Some((0, WindowSeReason::Move));
                }
            }
            (PartyFocus::Friends, Some(WindowInput::Down)) if count != 0 => {
                let index = usize::from(self.selector_index);
                self.selector_index = u16::try_from((index + 1) % count).unwrap_or(0);
                self.keep_selector_visible();
                if usize::from(self.selector_index) != index {
                    input_se = Some((0, WindowSeReason::Move));
                }
            }
            (PartyFocus::Friends, Some(WindowInput::Confirm)) => {
                if self.apply_friend_candidate() {
                    self.party_cursor = self.party_edit_slot;
                    self.party_focus = PartyFocus::CurrentParty;
                    self.party_focus_turn = 1;
                    self.party_focus_turn_clock_bits = 0.0f32.to_bits();
                    input_se = Some((1, WindowSeReason::Confirm));
                } else {
                    input_se = Some((3, WindowSeReason::Open));
                }
            }
            (PartyFocus::Friends, Some(WindowInput::Cancel)) => {
                self.party_cursor = self.party_edit_slot;
                self.party_focus = PartyFocus::CurrentParty;
                self.party_focus_turn = 1;
                self.party_focus_turn_clock_bits = 0.0f32.to_bits();
                input_se = Some((2, WindowSeReason::Cancel));
            }
            (PartyFocus::Confirm, Some(WindowInput::Up | WindowInput::Down)) => {
                self.party_confirm_cursor ^= 1;
                input_se = Some((0, WindowSeReason::Move));
            }
            (PartyFocus::Confirm, Some(WindowInput::Confirm)) if self.party_confirm_cursor == 0 => {
                se.push(WindowSe {
                    bank: 0,
                    id: 1,
                    reason: WindowSeReason::Confirm,
                });
                self.result = if self.selected_party == self.original_party {
                    2
                } else {
                    1
                };
                if let Some(card) = self.card.as_mut() {
                    card.working = false;
                    card.skipped = true;
                }
                self.card = None;
                self.manager_elements = self.manager_elements.saturating_sub(1);
                return;
            }
            (PartyFocus::Confirm, Some(choice @ (WindowInput::Confirm | WindowInput::Cancel))) => {
                self.party_cursor = 4;
                self.party_focus = PartyFocus::CurrentParty;
                input_se = Some(match choice {
                    WindowInput::Confirm => (1, WindowSeReason::Confirm),
                    WindowInput::Cancel => (2, WindowSeReason::Cancel),
                    _ => unreachable!(),
                });
            }
            _ => {}
        }
        if let Some((id, reason)) = input_se {
            se.push(WindowSe {
                bank: 0,
                id,
                reason,
            });
        }
        // Only the warning Cross (IsNowJoint or out of range) keeps the list.
        let kept = !pushed || matches!(input_se, Some((3, _)));
        if let Some((next, fresh)) = page
            && page_survives(bound, pushed, kept)
            && let Some((first, index)) = super::list_navigation::scroll_page(
                usize::from(self.selector_first),
                usize::from(self.selector_index),
                count,
                PARTY_SELECT_ROWS,
                next,
                fresh,
            )
        {
            self.selector_first = u16::try_from(first).unwrap_or(0);
            self.selector_index = u16::try_from(index).unwrap_or(0);
            se.push(WindowSe {
                bank: 0,
                id: 0,
                reason: WindowSeReason::Move,
            });
        }
        if self.party_cursor_target() != previous_cursor_target {
            self.party_cursor_clock_bits = 0.0f32.to_bits();
        }
        let info_character = self.selected_info_character();
        if info_character != previous_info {
            self.party_info_character = info_character;
            self.party_info_clock_bits = 0.0f32.to_bits();
            // SwitchChrParamWindow 3A16B8..3A16C8 / 3A16F8..3A1708: the info
            // card's Update on the new character.
            let record = self.face_record(info_character);
            if let Some(delay) = Self::chr_param_update_face(
                &mut self.face_sheet,
                &mut self.party_info_face,
                true,
                info_character,
                record,
            ) {
                self.party_info_face_delay = delay;
            }
        }
        if self.party_focus == PartyFocus::Confirm && previous_focus != PartyFocus::Confirm {
            self.party_confirm_clock_bits = 0.0f32.to_bits();
        }
        let (_, first_visible) = self.selector_page();
        self.cursor_row = match self.party_focus {
            PartyFocus::CurrentParty => self.party_cursor,
            PartyFocus::Friends => {
                u8::try_from(usize::from(self.selector_index).saturating_sub(first_visible))
                    .unwrap_or(0)
            }
            PartyFocus::Confirm => self.party_confirm_cursor,
        };
        if let Some(card) = self.card.as_mut() {
            if card.clock() == 0.0 && !card.skipped {
                se.push(WindowSe {
                    bank: 0,
                    id: 15,
                    reason: WindowSeReason::Open,
                });
            }
            card.accumulate(sync);
        }
    }

    pub fn set_parameter(&mut self, param: Option<&super::window::WindowParam>) {
        match param {
            Some(super::window::WindowParam::EventItemGet { item, field_06 }) => {
                self.item = *item;
                self.count = *field_06;
                self.event_item_parameter = Some((*item, *field_06));
            }

            Some(super::window::WindowParam::FriendGet { character }) => {
                self.character = *character;
            }

            Some(super::window::WindowParam::EventChrInOut { character, flags }) => {
                self.character = *character;
                self.chr_flags = *flags;
            }

            Some(super::window::WindowParam::Warp { point }) => {
                self.warp_point = *point;
            }
            _ => {}
        }
    }

    pub fn set_warp_session(&mut self, location_code: u32, blocked: bool, fade: bool) {
        self.warp_location_code = location_code;
        self.warp_blocked = blocked;
        self.warp_fade_working = fade;
    }

    /// Install native map-disp selected point IDs, in source record order.
    pub fn set_warp_selected(&mut self, ids: &[u16]) {
        self.warp_selected = [0; 24];
        let len = ids.len().min(24);
        self.warp_selected[..len].copy_from_slice(&ids[..len]);
        self.warp_selected_len = len as u8;
        self.warp_navigable = [false; 24];
        if self.warp_cursor != u8::MAX && self.warp_cursor >= self.warp_selected_len {
            self.warp_cursor = u8::MAX;
        }
    }

    /// Source record `(x, y, radius)` for each admitted point, in
    /// `warp_selected` order.
    pub fn set_warp_geometry(&mut self, geometry: &[[i16; 3]]) {
        self.warp_geometry = [[0; 3]; 24];
        for (slot, point) in self.warp_geometry.iter_mut().zip(geometry) {
            *slot = *point;
        }
    }

    pub fn set_warp_navigable(&mut self, ids: &[u16]) {
        self.warp_navigable = std::array::from_fn(|index| {
            index < usize::from(self.warp_selected_len) && ids.contains(&self.warp_selected[index])
        });
    }

    #[must_use]
    pub fn warp_points(&self) -> Option<&[u16]> {
        self.warp_region
            .map(|_| &self.warp_selected[..usize::from(self.warp_selected_len)])
    }

    fn camp_card_for(
        &self,
        variant: u8,
        panel: Option<super::camp_windows::PartyPanel>,
        character: u16,
        cursor_row: u8,
    ) -> Option<super::camp_windows::CampCardState> {
        let row = self.program?;
        let card = self.card?;
        let art = super::camp_windows::card(row.window, variant)?;
        let component_clock = if self.card_exiting {
            f32::from_bits(self.card_exit_clock_bits)
        } else {
            match panel {
                Some(super::camp_windows::PartyPanel::Info) => self.party_info_clock(),
                Some(super::camp_windows::PartyPanel::Confirm) if self.party_confirm_exiting => {
                    f32::from_bits(self.party_confirm_exit_clock_bits)
                }
                Some(super::camp_windows::PartyPanel::Confirm) => self.party_confirm_clock(),
                _ => card.clock(),
            }
        };
        let mut state = super::camp_windows::CampCardState::new(
            row.window,
            variant,
            art.class,
            (card.working && self.show == camp_state::ON) || self.card_exiting,
            component_clock,
            self.item,
            self.count,
            character,
            self.money_shown,
            self.party,
            self.party_len,
            cursor_row,
        );
        state.exiting = self.card_exiting
            || (panel == Some(super::camp_windows::PartyPanel::Confirm)
                && self.party_confirm_exiting);
        if row.window == 13 || row.window == 20 {
            let (page, first) = self.selector_page();
            state.selector_candidate_len = u8::try_from(
                usize::from(self.recruited_len)
                    .saturating_sub(first)
                    .min(page.len()),
            )
            .unwrap_or(0);
            state.selector_candidates = page;
            state.selected_party = self.selected_party;
            state.party_removable = std::array::from_fn(|slot| self.party_slot_removable(slot));
            state.party_panel = panel;
            state.party_focus = self.party_focus;
            state.party_cursor = self.party_cursor;
            state.friend_cursor = self.selector_index;
            state.friend_first = u16::try_from(first).unwrap_or(0);
            state.sort_mode = self.party_sort_mode;
            state.confirm_cursor = self.party_confirm_cursor;
            state.current_character = self.current_character;
            state.set_party_transients(
                self.party_focus_turn,
                self.party_focus_turn_clock(),
                self.party_sort_press,
                self.party_sort_press_clock(),
            );
            state.set_party_cursor_clock(self.party_cursor_clock());
            state.info = self.party_character_info(self.selected_info_character());
            if panel == Some(super::camp_windows::PartyPanel::Confirm) {
                state.visible &= self.party_focus == super::camp_windows::PartyFocus::Confirm;
            }
        }
        Some(state)
    }

    /// The one card published by ordinary camp windows. For window 13 this
    /// compatibility accessor returns the friends-list component; callers
    /// rendering a complete selector use [`Self::camp_cards`].
    #[must_use]
    pub fn camp_card(&self) -> Option<super::camp_windows::CampCardState> {
        let row = self.program?;
        let (variant, panel, character, cursor) = if row.window == 13 {
            let (_, first) = self.selector_page();
            (
                super::camp_windows::PARTY_SELECT_FRIENDS_VARIANT,
                Some(super::camp_windows::PartyPanel::Friends),
                self.recruited
                    .get(usize::from(self.selector_index))
                    .copied()
                    .unwrap_or(0),
                u8::try_from(usize::from(self.selector_index).saturating_sub(first)).unwrap_or(0),
            )
        } else {
            (
                self.variant,
                if self.is_event_party() && self.list_open() {
                    Some(super::camp_windows::PartyPanel::CurrentParty)
                } else {
                    None
                },
                if self.is_event_party() && self.variant == 1 {
                    self.event_party.outgoing
                } else {
                    self.character
                },
                self.cursor_row,
            )
        };
        self.camp_card_for(variant, panel, character, cursor)
    }

    /// One of window 20's select-arm children as a card, on its own clock.
    fn chr_select_child_card(
        &self,
        variant: u8,
        panel: Option<super::camp_windows::PartyPanel>,
        character: u16,
        clock: f32,
        exiting: bool,
    ) -> Option<super::camp_windows::CampCardState> {
        let art = super::camp_windows::card(20, variant)?;
        let mut state = super::camp_windows::CampCardState::new(
            20,
            variant,
            art.class,
            self.show == camp_state::ON || exiting,
            clock,
            self.item,
            self.count,
            character,
            self.money_shown,
            self.party,
            self.party_len,
            self.cursor_row,
        );
        state.exiting = exiting;
        state.selected_party = self.selected_party;
        state.party_removable = std::array::from_fn(|slot| self.party_slot_removable(slot));
        state.party_panel = panel;
        state.party_focus = self.party_focus;
        state.party_cursor = self.party_cursor;
        state.current_character = self.current_character;
        if panel == Some(super::camp_windows::PartyPanel::Info) {
            // CPartyChrParamWindow::Update 39DB10 fills from +0xEC.
            state.info = self.party_character_info(character);
        }
        Some(state)
    }

    /// The select arm's children (USA3A0300..3A052C): the prompt (PAF 370),
    /// the member's and the joiner's CPartyChrParamWindow and the arrow. The
    /// arrow is hidden at once when deleted (CPartyArrow::DeleteThis 39E5C8).
    fn chr_select_cards(&self) -> [Option<super::camp_windows::CampCardState>; 4] {
        use super::camp_windows::{
            CHR_SELECT_ARROW_VARIANT, CHR_SELECT_JOINER_INFO_VARIANT,
            CHR_SELECT_MEMBER_INFO_VARIANT, CHR_SELECT_PROMPT_VARIANT, PartyPanel,
        };
        let Some(children) = self.chr_select_children else {
            return [None; 4];
        };
        let exit = children.exit_clock();
        let exiting = exit.is_some();
        let pick = |own: f32| exit.unwrap_or(own);
        let live = |bit: u8| children.alive & bit != 0;
        let from_sheet = |card: Option<super::camp_windows::CampCardState>, sprite: FaceSprite| {
            card.map(|mut card| {
                card.face_from_sheet = true;
                card.face = sprite.shown(&self.face_sheet);
                card
            })
        };
        let [prompt, member, joiner, arrow] = [
            live(chr_select_child::PROMPT)
                .then(|| {
                    self.chr_select_child_card(
                        CHR_SELECT_PROMPT_VARIANT,
                        None,
                        0,
                        pick(children.prompt_clock()),
                        exiting,
                    )
                })
                .flatten(),
            live(chr_select_child::MEMBER)
                .then(|| {
                    self.chr_select_child_card(
                        CHR_SELECT_MEMBER_INFO_VARIANT,
                        Some(PartyPanel::Info),
                        children.member,
                        pick(children.member_clock()),
                        exiting,
                    )
                })
                .flatten(),
            live(chr_select_child::JOINER)
                .then(|| {
                    self.chr_select_child_card(
                        CHR_SELECT_JOINER_INFO_VARIANT,
                        Some(PartyPanel::Info),
                        children.joiner,
                        pick(children.joiner_clock()),
                        exiting,
                    )
                })
                .flatten(),
            // CPartyArrow::DeleteThis 39E5C8 hides it at once.
            (live(chr_select_child::ARROW) && !exiting)
                .then(|| {
                    self.chr_select_child_card(
                        CHR_SELECT_ARROW_VARIANT,
                        None,
                        0,
                        children.arrow_clock(),
                        false,
                    )
                })
                .flatten(),
        ];
        [
            prompt,
            from_sheet(member, children.member_face),
            from_sheet(joiner, children.joiner_face),
            arrow,
        ]
    }

    /// Every card this window publishes. Window 20 also publishes its select
    /// arm's children ([`Self::chr_select_cards`]).
    #[must_use]
    pub fn camp_cards(&self) -> [Option<super::camp_windows::CampCardState>; 6] {
        use super::camp_windows::{
            PARTY_SELECT_CONFIRM_VARIANT, PARTY_SELECT_CURRENT_PARTY_VARIANT,
            PARTY_SELECT_FRIENDS_VARIANT, PARTY_SELECT_INFO_VARIANT, PartyPanel,
        };

        if self.is_event_party() {
            let [prompt, member, joiner, arrow] = self.chr_select_cards();
            let confirm = if self.list_open() {
                self.camp_card_for(
                    PARTY_SELECT_CONFIRM_VARIANT,
                    Some(PartyPanel::Confirm),
                    self.selected_party[usize::from(self.party_edit_slot)],
                    self.party_confirm_cursor,
                )
            } else {
                None
            };
            return [self.camp_card(), confirm, prompt, member, joiner, arrow];
        }
        if !self.is_party_select() {
            return [self.camp_card(), None, None, None, None, None];
        }
        let (_, first) = self.selector_page();
        let friend_row =
            u8::try_from(usize::from(self.selector_index).saturating_sub(first)).unwrap_or(0);
        let party_character = self
            .selected_party
            .get(usize::from(self.party_cursor))
            .copied()
            .unwrap_or(0);
        let info_character = self.selected_info_character();
        [
            self.camp_card_for(
                PARTY_SELECT_CURRENT_PARTY_VARIANT,
                Some(PartyPanel::CurrentParty),
                party_character,
                self.party_cursor,
            ),
            self.camp_card_for(
                PARTY_SELECT_FRIENDS_VARIANT,
                Some(PartyPanel::Friends),
                self.recruited
                    .get(usize::from(self.selector_index))
                    .copied()
                    .unwrap_or(0),
                friend_row,
            ),
            self.camp_card_for(
                PARTY_SELECT_INFO_VARIANT,
                Some(PartyPanel::Info),
                info_character,
                0,
            )
            .map(|mut card| {
                // CPartyChrParamWindow::Update 39E01C: the portrait is the
                // manager's sheet cell SetFaceIcon last chose.
                card.face_from_sheet = true;
                card.face = self.party_info_face.shown(&self.face_sheet);
                card
            }),
            self.camp_card_for(
                PARTY_SELECT_CONFIRM_VARIANT,
                Some(PartyPanel::Confirm),
                0,
                self.party_confirm_cursor,
            ),
            None,
            None,
        ]
    }

    /// The live card, for the overlay. `None` while no card exists.
    #[must_use]
    pub fn item_get(&self) -> Option<super::item_window::ItemGetSnapshot> {
        let row = self.program?;
        if row.window != super::window::EVENT_ITEM_GET_ID {
            return None;
        }
        let card = self.card?;
        let mut snapshot = super::item_window::ItemGetSnapshot::default();
        snapshot.item = self.item;
        snapshot.count = self.count;
        snapshot.visible = card.working && self.show == camp_state::ON;
        snapshot.set_clocks(card.clock(), card.clock());
        Some(snapshot)
    }

    #[must_use]
    pub fn policy_input(&self) -> Option<WindowInput> {
        if self.is_event_party() {
            return None;
        }
        self.program
            .filter(|row| row.finish.presses_for_policy())
            .map(|row| row.finish.input())
    }

    /// The button this class's own `winRun` reads, whether or not the policy
    /// may supply it. A **session** press always reaches the window.
    #[must_use]
    pub fn session_input(&self) -> Option<WindowInput> {
        self.program.map(|row| row.finish.input())
    }

    /// Whether this class reads the supplied pad edge this field.
    #[must_use]
    pub fn accepts_input(&self, input: WindowInput) -> bool {
        if self.event_item_replacement.is_some() {
            return matches!(
                input,
                WindowInput::Up
                    | WindowInput::Down
                    | WindowInput::PreviousTab
                    | WindowInput::NextTab
                    | WindowInput::Confirm
                    | WindowInput::Cancel
            );
        }
        if self.is_event_party() {
            return matches!(
                input,
                WindowInput::Up | WindowInput::Down | WindowInput::Confirm | WindowInput::Cancel
            );
        }
        if self.program.is_some_and(|row| row.window == 18) {
            return matches!(
                input,
                WindowInput::Up
                    | WindowInput::Down
                    | WindowInput::PreviousTab
                    | WindowInput::NextTab
                    | WindowInput::Confirm
                    | WindowInput::Cancel
            );
        }
        if self.is_party_select() {
            matches!(
                input,
                WindowInput::Up
                    | WindowInput::Down
                    | WindowInput::PreviousTab
                    | WindowInput::NextTab
                    | WindowInput::Confirm
                    | WindowInput::Cancel
            )
        } else {
            self.session_input() == Some(input)
        }
    }

    /// The push this class makes of the Run's real (new-press, repeat) words,
    /// which it reads from Radi itself and does not consume. The cursor
    /// windows (party select 13, the event chr in/out list and confirm 20,
    /// the event item lists 24) go through CCampCursor::Run
    /// ([`super::list_navigation::camp_cursor_input`]); window 20's notices
    /// test the +0x2C8 copy of Radi+0x54E & 0x4000 that winRun makes
    /// (USA3A0BC0..3A0BC8; state_inchrdisp 3A0884, state_outchrdisp 3A099C,
    /// state_partybreakup 3A06CC), the same Cross that push names. The warp
    /// window takes CCampFreeCursor::Run's unmasked words (31C674..31C6A8).
    /// The cards read the words in their own `Work` ([`CardPad`]), so they
    /// get no push here.
    #[must_use]
    pub fn pad_input(&self, pressed: u16, repeated: u16) -> Option<WindowInput> {
        if self.program.is_some_and(|row| row.window == 18) {
            return self.warp_pad_input(pressed, repeated);
        }
        if self.event_item_replacement.is_some() || self.is_event_party() || self.is_party_select()
        {
            return super::list_navigation::camp_cursor_input(pressed, repeated);
        }
        None
    }

    /// The warp OnPush chains on CCampFreeCursor::Run's words. A town or
    /// castle base: CRadiCastleMapDisp::OnPush (castle, region 2) tests the
    /// new-press Up (USA3A5D38), new-press Down (3A5D78), then the repeat
    /// Up/Down (3A5DB8..), and only otherwise reaches CRadiMapDispBase::OnPush
    /// (3A7D2C: Circle or R1 leaves, else 3A7D68 L1 snaps home). The world
    /// display: CRadiWarpMapDisp::OnPush tests Circle (3A6810), else Cross
    /// (3A6848), else R1 (3A68D4) or L1 (3A68DC), R1 first (3A6940).
    fn warp_pad_input(&self, pressed: u16, repeated: u16) -> Option<WindowInput> {
        use crate::pad::{CIRCLE, CROSS, DOWN, L1, R1, UP};
        if self.warp_base.is_some() {
            if self.warp_region == Some(2) {
                for word in [pressed, repeated] {
                    if word & UP != 0 {
                        return Some(WindowInput::Up);
                    }
                    if word & DOWN != 0 {
                        return Some(WindowInput::Down);
                    }
                }
            }
            return if pressed & (CIRCLE | R1) != 0 {
                Some(WindowInput::Cancel)
            } else if pressed & L1 != 0 {
                Some(WindowInput::PreviousTab)
            } else {
                None
            };
        }
        if pressed & CIRCLE != 0 {
            Some(WindowInput::Cancel)
        } else if pressed & CROSS != 0 {
            Some(WindowInput::Confirm)
        } else if pressed & R1 != 0 {
            Some(WindowInput::NextTab)
        } else if pressed & L1 != 0 {
            Some(WindowInput::PreviousTab)
        } else {
            None
        }
    }

    /// Whether this class's card reads the pad words from Radi itself and so
    /// leaves the Run's input for the windows after it: CEvItemGetCard::Work
    /// (USA394B14), CFrendGetCard::Work (USA3913D4) and CMoneyWindowBase::Work
    /// (USA38CEAC) test the global words and clear nothing.
    #[must_use]
    pub fn card_reads_pad_words(&self) -> bool {
        match self.program {
            Some(row) if self.event_item_replacement.is_none() => {
                matches!(row.finish, CampFinish::CardDwell | CampFinish::MoneyRoll)
            }
            _ => false,
        }
    }

    pub fn press_skip(&mut self, sync: f32, se: &mut Vec<WindowSe>) -> bool {
        if !self.close_due(0) {
            return false;
        }
        self.closed_by_policy = true;
        // Eligibility is decided before this helper is called. Once due,
        // press the button the class itself reads. This also preserves direct
        // skip-button probes for card dwell classes, whose real Cross shortcut
        // exists even though auto-confirm does not target them.
        self.win_run(sync, self.session_input(), se);
        self.closed_by_policy = true;
        true
    }

    /// Whether the policy's press is due after `after` Runs in
    /// [`BaseState::Run`] with a live card.
    #[must_use]
    pub fn close_due(&self, after: u32) -> bool {
        self.running()
            && matches!(self.state, BaseState::Run)
            && self.accepting_input()
            && self.idle_runs >= after
    }

    #[must_use]
    pub fn accepting_input(&self) -> bool {
        // USA397720's replacement children own their cursor and input after
        // the transient reward card retires; card.working is no longer the gate.
        if let Some(replacement) = &self.event_item_replacement {
            return !self.suspended() && replacement.accepting_input();
        }
        if self.program.is_some_and(|row| row.window == 18) {
            return self.state == BaseState::Run
                && self.frame == camp_state::ON
                && self.warp_region.is_some()
                && self.result == CAMP_RESULT_RUNNING
                && !self.warp_fade_working;
        }
        if self.is_event_party()
            && matches!(
                self.event_party.phase,
                super::event_party::Phase::Pending
                    | super::event_party::Phase::End
                    | super::event_party::Phase::Done
            )
        {
            return false;
        }
        self.card.is_some_and(|card| card.working)
    }

    /// A published stage number for the transition log: the state function, the
    /// frame state and the answer folded into one byte, so a report can show
    /// the window walking Init -> Loading -> Run -> framed in -> answered.
    #[must_use]
    pub const fn stage(&self) -> u32 {
        let state = match self.state {
            BaseState::Init => 1,
            BaseState::Loading => 2,
            BaseState::Run => 3,
        };
        let framed = if self.frame == camp_state::ON { 4 } else { 0 };
        let answered = if framed != 0 && self.result != CAMP_RESULT_RUNNING {
            8
        } else {
            0
        };
        state | framed | answered
    }
}

pub const MAP_NAME_RUN: u32 = 0x003C_52C0;

pub const MAP_NAME_SEND_MESSAGE: u32 = 0x003C_54A0;

pub const MAP_NAME_SHOW: u32 = 0x003C_53A0;

pub const MAP_NAME_HIDE: u32 = 0x003C_5350;

pub const MAP_NAME_PROCESS_NUMBER: u32 = 0x003C_52A0;

pub const MAP_NAME_TABLE: u32 = 0x003F_7560;

pub const MAP_NAME_MAX_MAP: u32 = 1000;

pub const MAP_NAME_DEFAULT_X: i16 = -300;

pub const MAP_NAME_WIDESCREEN_X_BIAS: i16 = -107;

pub const MAP_NAME_DEFAULT_Y: i16 = -208;

pub const MAP_NAME_DEFAULT_FRAMES: u32 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapNameWindow {
    pub visible: bool,

    pub hidden: bool,

    pub suspended: bool,
    /// Runs since the window was shown.
    pub runs: u64,

    pub map: u32,

    pub countdown: i32,

    pub control: u32,

    pub characters: [u16; 2],
    /// `+0x1C4`, the plate X `Show` resolved.
    pub plate_x: i16,

    pub plate_y: i16,

    pub mirror: bool,

    pub frames: u32,

    pub packet: u16,
    /// A kind-5 parameter has supplied the native position sentinels.
    pub parameter_set: bool,

    pub phase: NamePlatePhase,

    wipe_bits: u32,
    /// `prim+0x16C` chasing `prim+0x170`, the plate's alpha ramp.
    plate_ramp_bits: u32,
    /// `prim+0x174` chasing `prim+0x178`, the text's.
    text_ramp_bits: u32,
    /// `prim+0x1AC`, the hold countdown.
    hold_bits: u32,

    /// The exit pause this window counted in `gfSyncCount` units before the
    /// audit; no longer read (`exit_delay` is retail's call count). Kept so
    /// states saved before the change still name every field.
    pause_bits: u32,

    pub live_map: u32,

    pub widescreen: bool,
    /// `prim+0x198`: the `Process` calls `Disappear` (USA 2F54B8) waits
    /// before the exit ramps are armed.
    exit_delay: u32,
    /// `prim+0x170`, the plate ramp's target; 0 once it is reached.
    plate_target_bits: u32,
    /// `prim+0x178`, the text ramp's.
    text_target_bits: u32,
    /// The sprite's `+0x38`, written only while the wipe is short of 12.
    width: u16,
    /// The alphas `Process` last wrote to the sprite's left and right corners.
    plate_alpha: [u8; 2],
    /// The alphas `Process` last wrote to the glyph sprites and their shadows.
    text_alpha: u8,
    shadow_alpha: u8,
    /// `prim+0x17C`/`+0x180`, `SetPosition` 2F5870 from `Disp`.
    anchor: [i16; 2],
    /// `prim+0x1B1` bit 0, latched by `Init` 2F6218 from `param+7`.
    anchor_mirror: bool,
    /// `prim+0x1B1` bit 3, `SetShow` 2F5370; message 0x0D answers it.
    show_bit: bool,
    /// The rest of the kind-5 parameter message 7 copies to `+0x1BC`.
    pub text: MapNameText,
    /// The text the last `Disp` (USA 2F6554..2F65A0) set on the primitive.
    drawn_text: MapNameText,
}

/// Who sent window 5 its kind-5 parameter. Retail keeps no such word: both
/// senders name a message-data slot. The port resolves the two slots through
/// different assets, so the plate carries which one it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MapNameSource {
    /// `CRadiScript::Command_1b` (USA 2CA858..2CA990): always a simple
    /// packet of the slot `AttachMessageData` 2C7B80 answered.
    #[default]
    Script,
    /// `CTalk::_CbNameWindow` (USA 2F2814, `cmd[4]` bit 3): the speaker's
    /// name, or packet `cmd[8]` of the talk's own slot (`CTalk+0xB5`).
    Talk,
}

/// What `CNameWindowPrimitive::Disp` (USA 2F6554..2F65A0) draws window 5's
/// text from: `SetTextSimple(param+0x12, param+0x14)` when `param+0x10` is
/// set, else `SetTextCharaName(param+0x04, param+0x06)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapNameText {
    pub source: MapNameSource,
    /// `param+0x10`.
    pub simple: bool,
    /// `param+0x12`, the message-data slot.
    pub simple_file: u16,
    /// `param+0x14`.
    pub packet: u16,
    /// `param+0x04`/`+0x06`.
    pub character: u16,
    pub variant: u8,
    /// `param+0x16`: `_SetText` 2F5A30 replaces the name with three
    /// Shift-JIS 81 48 marks.
    pub anonymous: bool,
    /// The words `SetTextCharaName` 2F5DB0 reads from the speaker's personal
    /// record, copied when the talk command ran.
    pub name: Option<[u16; 16]>,
}

pub mod name_plate {
    /// `+0x170`'s entry target and the wipe's length in `gfSyncCount` units.
    pub const WIPE_UNITS: f32 = 12.0;

    pub const WIDTH_PER_UNIT: f32 = 21.333334;

    pub const FULL_WIDTH: i32 = 256;

    pub const HEIGHT: i32 = 30;

    pub const PLATE_ALPHA: [u8; 2] = [120, 24];

    pub const PLATE_ALPHA_SLOPE: [f32; 2] = [-8.0, 8.0];

    pub const TEXT_RAMP_START: f32 = -8.0;
    /// Its target.
    pub const TEXT_RAMP_END: f32 = 24.0;

    pub const TEXT_ALPHA: f32 = 128.0;

    pub const TEXT_SHADOW_SHARE: f32 = 0.4;

    /// The old exit pause in `gfSyncCount` units; retail counts `Process`
    /// calls instead ([`EXIT_DELAY`]).
    pub const EXIT_PAUSE: f32 = 4.0;
    /// USA `Disappear` 2F54B8 (`+0x198 = 4`): `Process` calls before the
    /// exit ramps are armed; the fourth call arms them and takes their
    /// first step.
    pub const EXIT_DELAY: u32 = 4;
    /// USA `CFieldMapNameDispWindow::Show` 390780 (`lui 0x4270`, `param+0x28`
    /// -> `prim+0x1A0`): the plate and text exit ramps' length.
    pub const EXIT_UNITS: f32 = 60.0;

    pub const TEXT_OFFSET: [i32; 2] = [20, -6];

    pub const TEXTURE_SLOT: u32 = 1;

    pub const TEXTURE_PAGE: (u8, u8, u8, u8) = (1, 0, 1, 36);

    pub const PRIORITY: (u16, u16) = (97, 95);

    pub const TEXT_COLOUR: u32 = 0x0021_6353;

    pub const TEXT_MESSAGE_ID: u8 = 12;

    pub const TEXT_CLUT_BANK: usize = 1;

    pub const TEXT_BOX: (u16, u16) = (0x0B33, 0x1666);

    pub const TALK_SLOT: u16 = 3;
    /// The disc-file base that accessor adds.
    pub const MAP_FILE_BASE: u32 = 206;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NamePlatePhase {
    #[default]
    Dead,
    /// 1, `Init` has run.
    Created,

    Entering,

    Holding,

    Leaving,
}

impl NamePlatePhase {
    /// The word `+0x1C` holds, which `Run` and message 5 read.
    #[must_use]
    pub const fn word(self) -> i32 {
        match self {
            Self::Dead => 0,
            Self::Created => 1,
            Self::Entering => 2,
            Self::Holding => 3,
            Self::Leaving => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapNameSnapshot {
    pub map: u32,
    pub phase: NamePlatePhase,
    /// `+0x1C4`/`+0x1C6` — the plate's fixed origin.
    pub x: i16,
    pub y: i16,
    /// Whether `+0x1C3` mirrored it.
    pub mirror: bool,
    /// The wipe's current width in plane units, `0..=256`.
    pub width: i32,
    /// The two corner alphas the gradient runs between.
    pub plate_alpha: [u8; 2],
    /// The glyph run's alpha, `0..=128`, held as bits so the snapshot is `Eq`.
    text_alpha_bits: u32,
    /// The packet the script's kind-5 parameter named (`param+0x14`).
    pub packet: u16,
    /// The shadow sprites' alpha, 0.4 of the glyphs' (USA 2F4EF8).
    #[serde(default)]
    pub shadow_alpha: u8,
    /// What `Disp` drew the text from; a talk-routed name is not the map's.
    #[serde(default)]
    pub text: MapNameText,
}

impl MapNameSnapshot {
    #[must_use]
    pub fn text_alpha(&self) -> f32 {
        f32::from_bits(self.text_alpha_bits)
    }
}

impl MapNameWindow {
    /// A script's kind-5 parameter (USA `CRadiScript::Command_1b`
    /// 2CA858..2CA95C), copied whole by message 7.
    pub fn set_parameter(&mut self, parameter: Option<&super::window::WindowParam>) {
        if let Some(param) = parameter.and_then(super::window::NameDispParam::from_script) {
            self.set_name_parameter(&param, MapNameSource::Script);
        }
    }

    /// Message 7 (USA `SendMessage` 390820..3908C0): a kind-5 parameter is
    /// copied whole to `+0x1BC`. `source` says whose slot `param+0x12` names:
    /// a script's attached data, or the talk's own file when
    /// `CTalk::_CbNameWindow` (USA 2F2814) picked window 5.
    pub fn set_name_parameter(
        &mut self,
        param: &super::window::NameDispParam,
        source: MapNameSource,
    ) {
        self.characters = [param.character, u16::from(param.variant)];
        self.mirror = param.mirror;
        self.plate_x = param.x;
        self.plate_y = param.y;
        self.frames = param.frames;
        self.packet = param.simple_packet;
        self.text = MapNameText {
            source,
            simple: param.simple,
            simple_file: param.simple_file,
            packet: param.simple_packet,
            character: param.character,
            variant: param.variant,
            anonymous: param.anonymous,
            name: param.name,
        };
        self.parameter_set = true;
    }

    /// The parameter `CTalk::_CbNameWindow` sends window 5 (USA 2F2814,
    /// `cmd[4]` bit 3): `param` is the one it builds for either window
    /// (2F282C..2F299C), and for window 5 its y is -0x8000, `Show`'s default
    /// (2F2940..2F295C), unless the Voice Only arm already put the plate at
    /// 0xB8 (2F292C).
    pub fn set_talk_name_parameter(
        &mut self,
        name: &super::NameWindow,
        mut param: super::window::NameDispParam,
    ) {
        if !name.flipped {
            param.y = i16::MIN;
        }
        self.set_name_parameter(&param, MapNameSource::Talk);
    }

    #[must_use]
    pub const fn countdown_owned(&self) -> bool {
        true
    }

    /// USA `CFieldMapNameDispWindow::Show` 3906A0. The displayed map must be
    /// in 1..=999 (3906B4..3906C0). Only the sentinels take defaults: x
    /// -0x8000 becomes -300, 107 further out in widescreen, negated by the
    /// side flag (3906D4..390720); y -0x8000 becomes -208 (390728..390738);
    /// frames 0xFFFF become 120 (390740..390750). The constructor
    /// (301604..30160C) zeroes all three, so a window shown with no
    /// parameter sits at (0, 0) and holds until it is hidden. Every Show
    /// redraws through `Disp`.
    pub fn show(&mut self, map: u32, widescreen: bool, mirror: bool) -> bool {
        if map == 0 || map >= MAP_NAME_MAX_MAP {
            return false;
        }
        self.map = map;
        self.mirror = mirror;
        if self.plate_x == i16::MIN {
            let mut x = MAP_NAME_DEFAULT_X;
            if widescreen {
                x = x.saturating_add(MAP_NAME_WIDESCREEN_X_BIAS);
            }
            self.plate_x = if mirror { -x } else { x };
        }
        if self.plate_y == i16::MIN {
            self.plate_y = MAP_NAME_DEFAULT_Y;
        }
        if self.frames == u32::from(u16::MAX) {
            self.frames = MAP_NAME_DEFAULT_FRAMES;
        }
        self.visible = true;
        self.disp();
        true
    }

    /// USA `CNameWindowPrimitive::Clear` 2F65D0: `SetShow(false)`, the helper
    /// and the text are released, the anchor, both targets, the state word
    /// and the exit delay are zeroed (2F6680..2F669C).
    fn clear_plate(&mut self) {
        self.show_bit = false;
        self.hidden = true;
        self.anchor = [0, 0];
        self.plate_target_bits = 0f32.to_bits();
        self.text_target_bits = 0f32.to_bits();
        self.phase = NamePlatePhase::Dead;
        self.exit_delay = 0;
        self.countdown = self.phase.word();
    }

    /// USA `CNameWindowPrimitive::SetShow` 2F5370: `+0x1B1` bit 3, and the
    /// helper's and the text's visible bits while they exist.
    fn set_show(&mut self, show: bool) {
        self.show_bit = show;
        if self.phase != NamePlatePhase::Dead {
            self.hidden = !show;
        }
    }

    /// USA `CNameWindowPrimitive::Disp` 2F64D0 as `Show` 390758..390788
    /// calls it: `Init` 2F6180 (`Clear`, the side's alpha base and slope, the
    /// hold `+0x1AC` = the parameter's frames, a zero-width sprite with
    /// alpha-0 corners, a fresh helper that is born visible (`CPrimitiveHelper`
    /// ctor 30E1BC..30E1D4), state 1), the text ramp's end 24.0 and the
    /// exit ramp 60.0, `SetPosition`, the text, then `Appear` 2F54D0 from
    /// state 1: targets 12.0 and 24.0, wipe and plate ramp 0, text ramp
    /// -8.0, state 2, no delay.
    fn disp(&mut self) {
        self.clear_plate();
        self.anchor_mirror = self.mirror;
        self.hold_bits = (self.frames as f32).to_bits();
        self.width = 0;
        self.plate_alpha = [0; 2];
        self.text_alpha = 0;
        self.shadow_alpha = 0;
        self.hidden = false;
        self.phase = NamePlatePhase::Created;
        self.anchor = [self.plate_x, self.plate_y];
        self.drawn_text = self.text;
        self.plate_target_bits = name_plate::WIPE_UNITS.to_bits();
        self.text_target_bits = name_plate::TEXT_RAMP_END.to_bits();
        self.wipe_bits = 0f32.to_bits();
        self.plate_ramp_bits = 0f32.to_bits();
        self.text_ramp_bits = name_plate::TEXT_RAMP_START.to_bits();
        self.phase = NamePlatePhase::Entering;
        self.exit_delay = 0;
        self.countdown = self.phase.word();
    }

    /// USA `CNameWindowPrimitive::Disappear` 2F54A0: states 2 and 3 become
    /// state 4 with a four-call delay; any other state is left alone.
    fn disappear(&mut self) {
        if matches!(
            self.phase,
            NamePlatePhase::Entering | NamePlatePhase::Holding
        ) {
            self.phase = NamePlatePhase::Leaving;
            self.exit_delay = name_plate::EXIT_DELAY;
            self.countdown = self.phase.word();
        }
    }

    /// USA `CFieldMapNameDispWindow::Hide` 390650: an appearing or shown
    /// plate leaves through `Disappear`; any other state is `Clear`ed.
    pub fn hide(&mut self) {
        if matches!(
            self.phase,
            NamePlatePhase::Entering | NamePlatePhase::Holding
        ) {
            self.disappear();
        } else {
            self.clear_plate();
        }
    }

    /// One ramp of USA `CNameWindowPrimitive::Process` (the plate's at
    /// 2F4BA0, the text's at 2F4E18): a positive target is climbed to and a
    /// negative one is its span counted down to zero; reaching either end
    /// zeroes the target. The count-down ends only once the ramp has gone
    /// below zero (`c.lt.s`, 2F4BFC / 2F4E6C), one call after it reads 0.
    /// Returns the ramp and the span its alpha divides by.
    fn chase(ramp_bits: &mut u32, target_bits: &mut u32, sync: f32) -> (f32, f32) {
        use crate::camera_runtime::r5900;
        let target = f32::from_bits(*target_bits);
        let mut ramp = f32::from_bits(*ramp_bits);
        let span = if target > 0.0 {
            ramp = r5900::add(ramp, sync);
            if ramp >= target {
                ramp = target;
                *target_bits = 0f32.to_bits();
            }
            target
        } else {
            ramp = r5900::sub(ramp, sync);
            if ramp < 0.0 {
                ramp = 0.0;
                *target_bits = 0f32.to_bits();
            }
            -target
        };
        *ramp_bits = ramp.to_bits();
        (ramp, span)
    }

    /// USA `CNameWindowPrimitive::Process` 2F4A70, one Run; `sync` is
    /// `gfSyncCount`. The arithmetic is the EE's: `mul.s` truncates toward
    /// zero and `div.s` rounds to nearest (the console dumps'
    /// model, `findings/ee-division-rounding.md`), so 128 / 24 is 0x40AAAAAB
    /// and the text settles at alpha 128.
    pub fn process(&mut self, sync: f32) {
        use crate::camera_runtime::r5900;
        // 2F4A84..2F4AD8: the exit delay counts calls, not `gfSyncCount`,
        // and nothing else runs until it ends. Its last call sets the wipe
        // to 12.0, both ramps to the exit length (`+0x1A0`, 60.0) and both
        // targets to its negative, then falls into the ramps below.
        if self.exit_delay != 0 {
            self.exit_delay -= 1;
            if self.exit_delay != 0 {
                return;
            }
            self.wipe_bits = name_plate::WIPE_UNITS.to_bits();
            self.plate_ramp_bits = name_plate::EXIT_UNITS.to_bits();
            self.text_ramp_bits = name_plate::EXIT_UNITS.to_bits();
            self.plate_target_bits = (-name_plate::EXIT_UNITS).to_bits();
            self.text_target_bits = (-name_plate::EXIT_UNITS).to_bits();
        }
        // 2F4AE0..2F4DFC: the wipe, then the plate's corner alphas. The
        // sprite's width is written only while the wipe is short of 12.0
        // (2F4B08..2F4B94), so a plate hidden mid-wipe keeps the width it
        // had reached.
        if f32::from_bits(self.plate_target_bits) != 0.0 {
            let mut wipe = f32::from_bits(self.wipe_bits);
            if wipe < name_plate::WIPE_UNITS {
                wipe = r5900::add(wipe, sync);
                if wipe >= name_plate::WIPE_UNITS {
                    wipe = name_plate::WIPE_UNITS;
                }
                self.width = r5900::mul(name_plate::WIDTH_PER_UNIT, wipe) as i32 as u16;
            } else {
                wipe = name_plate::WIPE_UNITS;
            }
            self.wipe_bits = wipe.to_bits();
            let (ramp, span) =
                Self::chase(&mut self.plate_ramp_bits, &mut self.plate_target_bits, sync);
            // 2F4C10..2F4D20: corners 0 and 2 take `ramp * (base / span)`;
            // corners 1 and 3 `ramp * ((base + slope * wipe) / span)`.
            let side = usize::from(self.anchor_mirror);
            let base = f32::from(name_plate::PLATE_ALPHA[side]);
            let slope = name_plate::PLATE_ALPHA_SLOPE[side];
            let left = r5900::mul(ramp, r5900::div(base, span));
            let right = r5900::mul(
                ramp,
                r5900::div(r5900::add(base, r5900::mul(slope, wipe)), span),
            );
            self.plate_alpha = [left as i32 as u8, right as i32 as u8];
        }
        // 2F4E00..2F519C: the glyph sprites' alpha `(128 / span) * max(ramp,
        // 0)` and their shadows' 0.4 of it (2F4EF8, `0x3ECCCCCD`).
        if f32::from_bits(self.text_target_bits) != 0.0 {
            let (ramp, span) =
                Self::chase(&mut self.text_ramp_bits, &mut self.text_target_bits, sync);
            let level = if ramp < 0.0 { 0.0 } else { ramp };
            let alpha = r5900::mul(r5900::div(name_plate::TEXT_ALPHA, span), level) as i32;
            self.text_alpha = alpha as u8;
            self.shadow_alpha =
                r5900::mul(name_plate::TEXT_SHADOW_SHARE, alpha as f32) as i32 as u8;
        }
        // 2F5248..2F5328.
        let settled = f32::from_bits(self.plate_target_bits) == 0.0
            && f32::from_bits(self.text_target_bits) == 0.0;
        match self.phase {
            // 2F5270..2F52A0: both ramps home; `SetShow(true)`.
            NamePlatePhase::Entering if settled => {
                self.phase = NamePlatePhase::Holding;
                self.set_show(true);
            }
            // 2F52B0..2F52DC: a hold of zero or less never leaves by itself
            // (`c.le.s`, 2F52BC); a positive one counts `gfSyncCount` down
            // and calls `Disappear` once it is spent.
            NamePlatePhase::Holding => {
                let hold = f32::from_bits(self.hold_bits);
                if hold > 0.0 {
                    let hold = r5900::sub(hold, sync);
                    self.hold_bits = hold.to_bits();
                    if hold <= 0.0 {
                        self.disappear();
                    }
                }
            }
            // 2F52F0..2F5320: `SetShow(false)` and `Clear`.
            NamePlatePhase::Leaving if settled => self.clear_plate(),
            _ => {}
        }
        self.countdown = self.phase.word();
    }

    /// The plate as the overlay consumes it: the primitive's own anchor,
    /// side and text as `Disp` latched them, and the width and alphas the
    /// last `Process` wrote. Nothing while the helper is released or hidden.
    #[must_use]
    pub fn snapshot(&self) -> Option<MapNameSnapshot> {
        if self.phase == NamePlatePhase::Dead || self.hidden {
            return None;
        }
        Some(MapNameSnapshot {
            map: self.map,
            phase: self.phase,
            x: self.anchor[0],
            y: self.anchor[1],
            mirror: self.anchor_mirror,
            width: i32::from(self.width),
            plate_alpha: self.plate_alpha,
            text_alpha_bits: f32::from(self.text_alpha).to_bits(),
            packet: self.drawn_text.packet,
            shadow_alpha: self.shadow_alpha,
            text: self.drawn_text,
        })
    }

    /// One Run at `gfSyncCount` 1.0; see [`Self::run_sync`].
    pub fn run(&mut self) -> i32 {
        self.run_sync(1.0)
    }

    /// USA `CFieldMapNameDispWindow::Run` 3905C0: a suspended window
    /// (`+0x1F0` bit 0) and one whose primitive is at state 0 answer 0;
    /// otherwise `Process` runs, whether or not `SetShow` hid the plate, and
    /// the window answers 1 once the state word is back at 0. `sync` is
    /// `gfSyncCount`.
    ///
    /// The map-change answer, 3905F4..390600 (1 without `Process` once the
    /// displayed map `gpBackGround+4` differs from the one `Show` stored at
    /// `+0x1EC`), is taken by the window manager's Run before it calls this;
    /// `CRadiSceneAfter::Run` (USA2C4CF8..2C4D44) deletes a window whose Run
    /// answers non-zero.
    pub fn run_sync(&mut self, sync: f32) -> i32 {
        if self.suspended {
            return 0;
        }
        if self.phase == NamePlatePhase::Dead {
            self.countdown = self.phase.word();
            return 0;
        }
        self.runs = self.runs.saturating_add(1);
        self.process(sync);
        i32::from(self.phase == NamePlatePhase::Dead)
    }

    /// USA `CFieldMapNameDispWindow::SendMessage` 3907A0 (jump table
    /// 3C04B0): 3 and 4 are `SetShow`, 5 publishes the result, 7 stores the
    /// parameter, 8 and 9 set and clear the suspend bit, 0x0B is `Show`,
    /// 0x0C `Hide`, 0x0D the status; 6, 10 and anything else answer 0.
    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => {
                self.set_show(true);
                true
            }

            4 => {
                self.set_show(false);
                true
            }

            5 => true,

            7 => true,

            8 => {
                self.suspended = true;
                true
            }

            9 => {
                self.suspended = false;
                true
            }

            11 => {
                self.show(self.live_map, self.widescreen, self.mirror);
                true
            }
            12 => {
                self.hide();
                true
            }
            13 => true,
            _ => false,
        }
    }

    /// Message 0x0D (USA 390928..390998): bit 0 is the primitive's shown bit
    /// (`+0x1B9` bit 3), bit 1 the suspend bit.
    #[must_use]
    pub const fn window_status(&self) -> i32 {
        (self.show_bit as i32) | ((self.suspended as i32) << 1)
    }

    #[must_use]
    pub const fn window_result(&self) -> i32 {
        if self.countdown > 0 {
            self.countdown - 1
        } else {
            self.countdown
        }
    }
}

#[must_use]
pub fn camp_takes_input(program: Option<&'static CampProgram>, input: WindowInput) -> bool {
    program.is_some_and(|row| row.finish.input() == input)
}

#[cfg(test)]
#[path = "../../tests/unit/message/window_camp/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_camp/pad_word_tests.rs"]
mod pad_word_tests;
