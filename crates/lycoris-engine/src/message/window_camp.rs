use super::window::{WindowInput, WindowSe, WindowSeReason};

/// The party-select managers' face-icon sheet (declared here so the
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
            // The money card's own step never ends it either: the script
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

/// The camp-style classes the game's data reaches.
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
        content: "the candidate list is character ids 1..304 whose character record has bit 4 of its flags set; the selected four are reflected through release party, add party and swap party",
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
        content: "the party's money is [chara record + 0x68] of the 880-byte record the abstracted character number selects, rolled onto the card eight digits wide",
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
        content: "the friend's name is the character parameter record's name for the chara id the window was given, and the caption is camp message 62 from message data 7 (shop messages)",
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

/// The program for a window id, when one is implemented.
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
    /// The dwell timer. It counts only once the card has settled.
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

    /// The dwell timer.
    #[must_use]
    pub fn dwell(&self) -> f32 {
        f32::from_bits(self.dwell_bits)
    }

    /// The item-get and friend-get cards' shared step. While an animation
    /// moves nothing is read and the timer does not count. Settled, held confirm
    /// closes; otherwise a timer below 600 adds the sync count and one at 600
    /// closes. `close` is that held confirm, or the queued or policy press.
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
    /// is decided elsewhere.
    fn accumulate(&mut self, sync: f32) {
        if !self.working {
            return;
        }
        self.clock_bits = (self.clock() + sync).to_bits();
    }
}

/// The Run's pad words a card reads itself: held and new-press. The manager
/// passes them every Run; nothing reading them consumes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CardPad {
    pub held: u16,
    pub pressed: u16,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampStyleWindow {
    /// The show state.
    pub show: i32,
    /// The frame state.
    pub frame: i32,

    pub result: i32,
    /// The window's index number.
    pub index_number: i32,
    /// The window's item number.
    pub item_num: i32,
    /// The window's emotion number.
    pub emotion_num: i32,
    /// The running maximum of the manager's element count.
    pub peak: i32,
    /// Bit 0 data loaded, bit 1 suspended, bit 2 load check armed.
    pub flags: u8,
    /// The base state machine's current state.
    pub state: BaseState,

    pub manager_elements: i32,

    pub(super) manager_retiring: u8,
    /// The manager program, when one is implemented for the id.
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
    /// The town or castle base display. The world Warp variant has its
    /// separate icon controller below.
    pub warp_base: Option<crate::world::game_mode::MapCamp>,
    pub warp_base_seed: Option<crate::world::game_mode::MapCamp>,
    /// The world display's base and goal icons, adopted at frame-in.
    pub warp_icons: super::warp::WarpIcons,
    pub warp_icons_seed: super::warp::WarpIcons,
    pub warp_cursor: u8,

    pub warp_target: u8,
    pub warp_move_remaining_bits: u32,
    pub warp_selected: [u16; 24],
    pub warp_selected_len: u8,

    pub warp_navigable: [bool; 24],
    pub warp_blocked: bool,
    pub warp_fade_working: bool,
    /// Source `(x, y, radius)` of each selected point, parallel to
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
    /// The world display's live selection-ring child. Its creation, not a
    /// held hover or a raw cursor change, owns the point sound.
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
    /// How many of those four slots are filled.
    pub party_len: u8,

    pub cursor_row: u8,
    /// The four selected ids as the manager holds them for window 13. This
    /// remains separate from the four-row page currently drawn.
    pub selected_party: [u16; super::camp_windows::PARTY_SLOTS],

    party_protected: [bool; super::camp_windows::PARTY_SLOTS],

    pub original_party: [u16; super::camp_windows::PARTY_SLOTS],
    /// Config's fifth party word is outside the selector's four rows.
    pub party_extra: u16,

    #[serde_as(as = "[_; 305]")]
    pub recruited: [u16; 305],

    #[serde_as(as = "[_; 305]")]
    pub recruited_raw: [u16; 305],
    pub recruited_len: u16,
    /// The friends list's scroll hand: rows 0x0E..0x17 of PAF 210 travel 288.
    #[serde(default = "friends_hand")]
    friends_hand: crate::world::camp_equipment::EquipmentScrollHand,
    /// Live drawn values and the game's non-drawn sort keys, indexed by character.
    #[serde_as(as = "[_; 305]")]
    pub party_roster: [super::camp_windows::PartyRosterEntry; 305],
    /// Each character's live face selector, indexed by character. The face
    /// sheet reads it, so the frame-in draws the faces the cards look up.
    #[serde_as(as = "[_; 305]")]
    #[serde(default = "no_face_selectors")]
    pub face_selectors: [u8; 305],
    /// Absolute cursor index in the candidate list, including Remove at zero.
    pub selector_index: u16,
    /// Absolute index of the first visible friends-list row. The
    /// scroll manager changes it only when the cursor crosses a page edge.
    pub selector_first: u16,
    /// Which of the two main list cursors or the confirmation prompt owns input.
    pub party_focus: super::camp_windows::PartyFocus,
    /// Current-party row: slots 0..3, then End at 4.
    pub party_cursor: u8,
    /// The party sort mode, cycled modulo eight by L1/R1.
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
    /// The sort-type window's two change icons: the clock since its Run
    /// created them, `None` while they are deleted.
    #[serde(default)]
    party_sort_icon_bits: Option<u32>,
    /// The sort-type window's entry 0x186 and exit 0x188 durations.
    #[serde(default)]
    pub party_sort_type_paf: Option<CampPafDuration>,
    pub current_character: u16,
    pub selector_seeded: bool,
    pub party_change_taken: bool,
    /// What this Run answered: the scene deletes a window whose Run answers
    /// non-zero. Reset at the start of every Run.
    #[serde(default)]
    pub run_answer: bool,
    /// The money window's frame-out latch: set by its frame-out, cleared by
    /// its frame-in.
    #[serde(default)]
    pub money_frame_out: bool,
    /// The event character in/out abort flag, set only by the frame-in's two
    /// abort arms.
    #[serde(default)]
    pub chr_abort: bool,
    /// The event item-get manager's countdown while its state is 4: the
    /// frame-in stores 2 for an empty list.
    #[serde(default)]
    pub event_item_empty_count: Option<i8>,
    /// The select arm's two character parameter cards and its arrow, with
    /// their clocks.
    #[serde(default)]
    pub chr_select_children: Option<ChrSelectChildren>,
    /// The party-select managers' face-icon sheet (windows 13 and 20),
    /// constructed with the manager.
    #[serde(default)]
    pub face_sheet: FaceIconSheet,
    /// Window 13's character parameter card: its face sprite and its
    /// face-attach delay.
    #[serde(default)]
    pub party_info_face: FaceSprite,
    #[serde(default)]
    pub party_info_face_delay: u16,
    /// The current-party list's select and deselect PAF plays.
    #[serde(default)]
    pub now_list_select: super::camp_windows::CampPafQueue,
    /// The select and deselect PAFs' durations.
    #[serde(default)]
    pub now_list_select_durations: [Option<u16>; 2],
    /// Window 13's friends list's select and deselect PAF plays.
    #[serde(default)]
    pub friends_select: super::camp_windows::CampPafQueue,
    /// Their durations.
    #[serde(default)]
    pub friends_select_durations: [Option<u16>; 2],
    /// A list push the manager's next Run acts on.
    #[serde(default)]
    party_handoff: Option<PartyHandoff>,
    /// Window 13's two lists once deleted: the entry clock they stopped at
    /// and their exit clock, as bits.
    #[serde(default)]
    party_lists_exit: Option<(u32, u32)>,
    /// Window 13's deleted leave prompts, oldest first, while their exits
    /// play; after Yes the last one stays the camp cursor's point.
    #[serde(default)]
    party_prompt_exits: [Option<PromptExit>; PROMPT_EXITS],
    /// The manager's calls on its field window cursor (windows 13, 20, 24).
    #[serde(default)]
    pub cursor_calls: crate::cursor_orbit::CursorCalls,
    /// The party panels as they stood the Run a panel holding the cursor's
    /// point was destroyed: the cursor follows them once more.
    #[serde(default)]
    pub cleared_cards: Option<[Option<super::camp_windows::CampCardState>; 6]>,
}

const PROMPT_EXITS: usize = 8;

/// A deleted window 13 leave prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PromptExit {
    /// Where its entry stood, as bits.
    entry_bits: u32,
    /// Its exit clock, as bits.
    exit_bits: u32,
    /// Its Yes/No point.
    cursor: u8,
    /// Deleted by Yes: the camp cursor keeps its point on it until it is
    /// gone, then stays where it last stood.
    held: bool,
    /// Its exit has ended and it is gone.
    ended: bool,
    /// Its exit ended this Run.
    #[serde(default)]
    just_ended: bool,
}

/// A party-select list push, taken by the manager's next Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum PartyHandoff {
    /// A slot push: the friends list takes the cursor.
    ToFriends,
    /// A friend push: the friend joins, then the current-party list takes
    /// the cursor back.
    Join,
    /// The friends list's cancel: the current-party list takes it back.
    Back,
    /// Yes on the leave prompt: the manager answers and deletes the lists.
    Finish,
}

/// One of the party-select managers' two lists that take the cursor in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectList {
    /// The current-party list (windows 13 and 20).
    Now,
    /// Window 13's friends list.
    Friends,
}

impl SelectList {
    /// Its select and deselect PAFs.
    const fn pafs(self) -> [u16; 2] {
        use super::camp_windows::{
            FRIENDS_DESELECT_PAF, FRIENDS_SELECT_PAF, NOW_LIST_DESELECT_PAF, NOW_LIST_SELECT_PAF,
        };
        match self {
            Self::Now => [NOW_LIST_SELECT_PAF, NOW_LIST_DESELECT_PAF],
            Self::Friends => [FRIENDS_SELECT_PAF, FRIENDS_DESELECT_PAF],
        }
    }
}

/// The event character in/out select arm's children beside the list and the
/// prompt: the member's parameter card (showing the member under the list
/// cursor), the arrow and the joiner's parameter card. Both cards draw their
/// portraits from the face-icon sheet (0xC0, 0x40, 0x10), which holds the
/// joiner and every member.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChrSelectChildren {
    /// The joiner.
    pub joiner: u16,
    /// The member the left card shows.
    pub member: u16,
    member_clock_bits: u32,
    joiner_clock_bits: u32,
    arrow_clock_bits: u32,
    prompt_clock_bits: u32,
    /// Set once the select state or the frame-out deleted them: every exit
    /// starts together. Deleting the arrow only hides it.
    exit_clock_bits: Option<u32>,
    /// Which children are still manager elements: bit 0 the prompt, 1 the
    /// member card, 2 the joiner card, 3 the arrow. A deleted child is
    /// destroyed in the first Run its animation no longer moves.
    pub alive: u8,
    /// The member card's face-attach delay: an update with a new face stores
    /// 2; each Run counts it down, and at 0 the manager attaches the face
    /// (which does nothing for this manager).
    pub member_face_delay: u16,
    /// The member card's and the joiner card's face sprites on the
    /// manager's sheet ([`CampStyleWindow::face_sheet`]).
    pub member_face: FaceSprite,
    pub joiner_face: FaceSprite,
}

/// A member with a personal record (character number below 0x131) and not 0
/// redraws its face and takes a face-attach delay of 2.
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

    /// Start every child's exit.
    fn delete(&mut self) {
        if self.exit_clock_bits.is_none() {
            self.exit_clock_bits = Some(0.0f32.to_bits());
        }
    }

    /// One Run of the children's own clocks.
    fn advance(&mut self, sync: f32) {
        // The member card counts its face-attach delay down.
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
            warp_icons: super::warp::WarpIcons::EMPTY,
            warp_icons_seed: super::warp::WarpIcons::EMPTY,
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
            friends_hand: friends_hand(),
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
            face_selectors: no_face_selectors(),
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
            now_list_select: super::camp_windows::CampPafQueue::EMPTY,
            now_list_select_durations: [None; 2],
            friends_select: super::camp_windows::CampPafQueue::EMPTY,
            friends_select_durations: [None; 2],
            party_handoff: None,
            party_lists_exit: None,
            party_prompt_exits: [None; PROMPT_EXITS],
            cursor_calls: crate::cursor_orbit::CursorCalls::NONE,
            cleared_cards: None,
        }
    }

    /// The face selector of `character`'s personal record, when it has one
    /// (character number below 0x131).
    fn face_record(&self, character: u16) -> Option<u8> {
        (1..0x131)
            .contains(&character)
            .then(|| self.face_selectors[usize::from(character)])
    }

    /// The person manager's live face selectors, indexed by character.
    pub fn set_face_selectors(&mut self, selectors: &[u8]) {
        self.face_selectors = [0; 305];
        let count = selectors.len().min(self.face_selectors.len());
        self.face_selectors[..count].copy_from_slice(&selectors[..count]);
    }

    /// The face part of a parameter card's update on `character`: a member
    /// card resets the sheet's used flags, draws the face and takes a
    /// face-attach delay of 2; every card then sets its face icon. A card
    /// with no record or with character 0 does neither. Answers the new delay
    /// for a member card.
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
        // Window 13's sort-type window: setup 0x184, entry 0x186, exit 0x188.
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
        // Both party-select managers' current-party lists, and window 13's
        // friends list, play select and deselect PAFs.
        if matches!(program.window, 13 | 20) {
            let limits = lycoris_formats::paf::Limits::default();
            let read_duration = |base: u16| -> std::io::Result<Option<u16>> {
                let mut member = archive.member(usize::from(base), &limits)?;
                if widescreen
                    && let Some(wide) =
                        archive.member(usize::from(base.saturating_add(1)), &limits)?
                    && wide.duration != u16::MAX
                {
                    member = Some(wide);
                }
                Ok(member
                    .map(|paf| paf.duration)
                    .filter(|duration| *duration > 0 && *duration != u16::MAX))
            };
            let [select, deselect] = SelectList::Now.pafs();
            self.now_list_select_durations = [read_duration(select)?, read_duration(deselect)?];
            if program.window == 13 {
                let [select, deselect] = SelectList::Friends.pafs();
                self.friends_select_durations = [read_duration(select)?, read_duration(deselect)?];
            }
        }
        Ok(())
    }

    /// The card variant of one of this window's two cursor lists while it
    /// has it.
    fn select_list_variant(&self, list: SelectList) -> Option<u8> {
        use super::camp_windows::{
            PARTY_LIST_VARIANT, PARTY_SELECT_CURRENT_PARTY_VARIANT, PARTY_SELECT_FRIENDS_VARIANT,
        };
        self.card?;
        match (list, self.program?.window) {
            (SelectList::Now, 13) => Some(PARTY_SELECT_CURRENT_PARTY_VARIANT),
            (SelectList::Now, 20) if self.variant == PARTY_LIST_VARIANT => Some(PARTY_LIST_VARIANT),
            (SelectList::Friends, 13) => Some(PARTY_SELECT_FRIENDS_VARIANT),
            _ => None,
        }
    }

    fn select_queue(&self, list: SelectList) -> &super::camp_windows::CampPafQueue {
        match list {
            SelectList::Now => &self.now_list_select,
            SelectList::Friends => &self.friends_select,
        }
    }

    fn select_queue_mut(&mut self, list: SelectList) -> &mut super::camp_windows::CampPafQueue {
        match list {
            SelectList::Now => &mut self.now_list_select,
            SelectList::Friends => &mut self.friends_select,
        }
    }

    fn select_duration(&self, list: SelectList, id: u16) -> Option<u16> {
        let durations = match list {
            SelectList::Now => self.now_list_select_durations,
            SelectList::Friends => self.friends_select_durations,
        };
        let [select, deselect] = list.pafs();
        if id == select {
            durations[0]
        } else if id == deselect {
            durations[1]
        } else {
            None
        }
    }

    /// Whether any of a list's animations moves: its entry, its exit or the
    /// select PAF last started.
    fn select_list_moving(&self, list: SelectList, variant: u8) -> bool {
        let durations = self
            .paf_durations
            .get(usize::from(variant))
            .copied()
            .flatten();
        let entry = self
            .card
            .is_some_and(|card| durations.is_some_and(|paf| card.clock() < f32::from(paf.entry)));
        let exit = self.card_exiting
            && durations
                .is_some_and(|paf| f32::from_bits(self.card_exit_clock_bits) < f32::from(paf.exit));
        entry
            || exit
            || self
                .select_queue(list)
                .moving(|id| self.select_duration(list, id))
    }

    /// Selecting a list plays its select PAF, deselecting it the deselect
    /// PAF; either waits behind whatever of the list still moves. Selecting
    /// also sets the list working, which the focus change itself stands for.
    fn set_list_select(&mut self, list: SelectList, select: bool) {
        let Some(variant) = self.select_list_variant(list) else {
            return;
        };
        let moving = self.select_list_moving(list, variant);
        let [on, off] = list.pafs();
        self.select_queue_mut(list)
            .play(if select { on } else { off }, true, moving);
    }

    /// A list's Run: with nothing of it moving, its oldest waiting PAF
    /// starts.
    fn run_select_list(&mut self, list: SelectList) {
        let Some(variant) = self.select_list_variant(list) else {
            return;
        };
        let moving = self.select_list_moving(list, variant);
        self.select_queue_mut(list).run(moving);
    }

    /// The manager's Run takes the push a list took in the Run before: a
    /// friend joins, the cursor changes lists, the current-party list's
    /// selection changes, then the friends list's, then the arrow turns.
    /// After Yes it answers 1 for a changed party (2 otherwise) and deletes
    /// both lists, whose exits play from where their entries stood.
    fn take_party_handoff(&mut self) {
        let Some(handoff) = self.party_handoff.take() else {
            return;
        };
        match handoff {
            PartyHandoff::ToFriends => {
                self.party_focus = super::camp_windows::PartyFocus::Friends;
            }
            PartyHandoff::Join => {
                self.apply_friend_candidate();
                self.return_to_current_party();
            }
            PartyHandoff::Back => self.return_to_current_party(),
            PartyHandoff::Finish => {
                self.result = if self.selected_party == self.original_party {
                    2
                } else {
                    1
                };
                let entry = self.card.map_or(0.0, |card| card.clock());
                self.party_lists_exit = Some((entry.to_bits(), 0.0f32.to_bits()));
                return;
            }
        }
        let to_friends = handoff == PartyHandoff::ToFriends;
        self.set_list_select(SelectList::Now, !to_friends);
        self.set_list_select(SelectList::Friends, to_friends);
        self.party_focus_turn = if to_friends { -1 } else { 1 };
        self.party_focus_turn_clock_bits = 0.0f32.to_bits();
    }

    /// Window 13's sort-type window: made by the frame-in with the current
    /// sort mode beside the other party-select windows, deleted by the
    /// frame-out (which plays exit 0x188 and stops its change icons at once).
    /// Its clock is the manager's.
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
        let sort = super::camp_windows::PartySortTypeSnapshot::new(
            self.party_sort_mode,
            clock,
            self.card_exiting,
            if self.card_exiting {
                None
            } else {
                self.party_sort_icon_bits.map(f32::from_bits)
            },
        );
        // Deleted, its exit plays on from where its entry stood.
        Some(if self.card_exiting {
            sort.with_entry(card.clock())
        } else {
            sort
        })
    }

    /// While the drop prompt is live the sort window's change icons are
    /// deleted (stopped at once); otherwise the window creates the missing
    /// ones once no animation of its own moves, that is once its entry 0x186
    /// has ended.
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

    /// `entries` are the friends list in party-list order; `members` only
    /// give current-party members off that list an info row, since the
    /// parameter card reads any personal record.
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

    /// Whether the friends list takes a push on its cursor row: Remove, or a
    /// friend not in the party.
    fn friend_candidate_joinable(&self) -> bool {
        self.recruited
            .get(usize::from(self.selector_index))
            .is_some_and(|&candidate| candidate == 0 || !self.selected_party.contains(&candidate))
    }

    fn apply_friend_candidate(&mut self) -> bool {
        if !self.friend_candidate_joinable() {
            return false;
        }
        let candidate = self.recruited[usize::from(self.selector_index)];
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

    /// Window 13's leave prompt is deleted: its exit plays from where its
    /// entry stood, beside any prompt made after it.
    fn delete_party_confirm(&mut self, held: bool) {
        let exit = PromptExit {
            entry_bits: self.party_confirm_clock_bits,
            exit_bits: 0.0f32.to_bits(),
            cursor: self.party_confirm_cursor,
            held,
            ended: false,
            just_ended: false,
        };
        if self.party_prompt_exits.iter().all(Option::is_some) {
            self.party_prompt_exits.rotate_left(1);
            self.party_prompt_exits[PROMPT_EXITS - 1] = None;
        }
        if let Some(slot) = self
            .party_prompt_exits
            .iter_mut()
            .find(|slot| slot.is_none())
        {
            *slot = Some(exit);
        }
    }

    /// The exits of window 13's deleted prompts and lists run on, also
    /// through the frame-out. A prompt is gone once its exit ends, except
    /// that the one Yes deleted stays as the cursor's last position.
    fn run_party_deleted_exits(&mut self, sync: f32) {
        if !self.is_party_select() {
            return;
        }
        let step = |bits: u32| (f32::from_bits(bits) + sync.max(0.0)).to_bits();
        let duration = self.paf_durations
            [usize::from(super::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)]
        .map(|paf| f32::from(paf.exit));
        let mut kept = [None; PROMPT_EXITS];
        let mut next = 0;
        for mut exit in self.party_prompt_exits.into_iter().flatten() {
            exit.just_ended = false;
            if !exit.ended {
                exit.exit_bits = step(exit.exit_bits);
                exit.ended = duration.is_none_or(|frames| f32::from_bits(exit.exit_bits) >= frames);
                exit.just_ended = exit.ended;
            }
            if !exit.ended || exit.held {
                kept[next] = Some(exit);
                next += 1;
            }
        }
        self.party_prompt_exits = kept;
        if let Some((_, exit)) = self.party_lists_exit.as_mut() {
            *exit = step(*exit);
        }
    }

    /// A deleted leave prompt's card: its own exit, with the cursor's point
    /// on it only when Yes deleted it.
    fn party_prompt_exit_card(
        &self,
        exit: PromptExit,
    ) -> Option<super::camp_windows::CampCardState> {
        use super::camp_windows::{PARTY_SELECT_CONFIRM_VARIANT, PartyPanel};
        let mut state = self.camp_card_for(
            PARTY_SELECT_CONFIRM_VARIANT,
            Some(PartyPanel::Confirm),
            0,
            exit.cursor,
        )?;
        state.visible = self
            .card
            .is_some_and(|card| card.working && self.show == camp_state::ON)
            || self.card_exiting;
        state.exiting = true;
        state.prompt_deleted = true;
        state.set_clock(f32::from_bits(exit.exit_bits));
        state.set_entry_clock(f32::from_bits(exit.entry_bits));
        state.confirm_cursor = exit.cursor;
        state.prompt_held = exit.held;
        state.cursor_only = exit.ended;
        state.cursor_cleared = exit.just_ended && exit.held;
        Some(state)
    }

    /// A window 13 list deleted before the frame-out: its exit clock and the
    /// entry clock it stopped at.
    fn party_deleted_clocks(
        &self,
        panel: Option<super::camp_windows::PartyPanel>,
    ) -> Option<(f32, f32)> {
        use super::camp_windows::PartyPanel;
        if !self.is_party_select() {
            return None;
        }
        match panel? {
            PartyPanel::CurrentParty | PartyPanel::Friends => self
                .party_lists_exit
                .map(|(entry, exit)| (f32::from_bits(exit), f32::from_bits(entry))),
            _ => None,
        }
    }

    /// The friends list hands the cursor back: it stands on the first empty
    /// slot, or on End with a full party, where the list's slot index is 0.
    fn return_to_current_party(&mut self) {
        let filled = self
            .selected_party
            .iter()
            .take_while(|member| **member != 0)
            .count();
        let full = filled >= self.selected_party.len();
        let filled = u8::try_from(filled).unwrap_or(0);
        self.party_cursor = filled;
        self.party_edit_slot = if full { 0 } else { filled };
        self.party_focus = super::camp_windows::PartyFocus::CurrentParty;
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
            // Readers and the per-class parameter, none of which moves the
            // base's state.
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
        // The party select and character in/out frame-ins make the cursor.
        if self
            .program
            .is_some_and(|row| matches!(row.window, 13 | 20))
        {
            self.cursor_calls.create();
        }
        self.card_exiting = false;
        self.card_exit_clock_bits = 0.0f32.to_bits();
        self.party_confirm_exiting = false;
        self.party_confirm_exit_choice = 0;
        self.party_confirm_exit_clock_bits = 0.0f32.to_bits();
        let Some(row) = self.program else {
            return;
        };
        if row.window == 2 {
            // The money window's frame-in clears its frame-out latch.
            self.money_frame_out = false;
        }
        if row.window == 18 {
            self.warp_region = super::warp::region(self.warp_location_code);
            self.warp_base = self.warp_base_seed;
            self.warp_icons = self.warp_icons_seed;
            let default = self.warp_selected[..usize::from(self.warp_selected_len)]
                .iter()
                .position(|id| *id == self.warp_point)
                .and_then(|index| u8::try_from(index).ok());
            self.warp_table_index = default.map_or(-1, |index| index as i8);
            // Opening the map builds the ring at the current point's icon
            // with no sound and places the cursor there before the cursor
            // points are set, so the first step finds the ring already built:
            // opening the map makes no snap sound. A current point that is not
            // a cursor point loses the ring on the first step, silently, as
            // the hover branch below does.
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
            // An empty list takes state 4 with a countdown of 2 and result 1;
            // otherwise state 0.
            self.event_item_empty_count = (self.event_items_len == 0).then_some(2);
            return;
        }

        if row.window == 13 {
            self.variant = super::camp_windows::PARTY_LIST_VARIANT;
            // The frame-in adds a fresh current-party list after the friends
            // list and selects it. Its cursor starts on point id 2 before
            // slots 0..3 become ids 1..4, so it settles on the second slot
            // whatever the party size and shows that slot's member; it does
            // not aim at the first empty slot.
            self.party_focus = super::camp_windows::PartyFocus::CurrentParty;
            self.party_cursor = 1;
            // The new list's slot index starts at 0.
            self.party_edit_slot = 0;
            self.party_handoff = None;
            self.party_lists_exit = None;
            self.party_prompt_exits = [None; PROMPT_EXITS];
            // The info card is added before the lists, with no character, so
            // it sets up the face sheet (0x80, 0x40, 0x10; four entries),
            // draws character 1's face and attaches it. The card's own first
            // update is not modelled: it draws a face the next update
            // replaces before any attach. Selecting the list then updates the
            // card for the slot's member.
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
                // The select arm adds the member's parameter card, the
                // current-party list, the arrow, the prompt and the joiner's
                // parameter card, all at once. The list's cursor starts on
                // point id 2, the second slot, and selecting the list shows
                // that slot's member on the member card.
                self.party_focus = super::camp_windows::PartyFocus::CurrentParty;
                self.party_cursor = 1;
                let member = self.selected_party[usize::from(self.party_cursor)];
                // Before the children: the face sheet (0xC0, 0x40, 0x10; six
                // entries), the joiner's face, each party member's face, and
                // the attach that copies their colours.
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
                // The member card's update for the slot's member (its own
                // face set-up does nothing for this manager); the joiner card
                // only sets its face icon.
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
                // One manager element for each of the four. The cursor and
                // its orbit stay elements for good (deleting the cursor only
                // plays PAF 0x168), and the finish threshold rises to 2 while
                // the manager has that cursor, so neither is counted here and
                // keeps the threshold at 0.
                self.manager_elements = self.manager_elements.saturating_add(4);
            }
            if arm == super::camp_windows::ChrInOutArm::Abort {
                self.result = CAMP_RESULT_RUNNING;
                // The abort flag is set beside the end state.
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
        if self.select_list_variant(SelectList::Now).is_some() {
            // The current-party list's Init plays its entry; the manager then
            // selects it, so its select PAF waits behind that entry. The
            // friends list is not selected here.
            self.now_list_select = super::camp_windows::CampPafQueue::EMPTY;
            self.friends_select = super::camp_windows::CampPafQueue::EMPTY;
            self.set_list_select(SelectList::Now, true);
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

    /// The window asks the player to pick: who leaves a full party, or
    /// which item makes room.
    #[must_use]
    pub fn asks_choice(&self) -> bool {
        use super::event_party::Phase;
        self.event_item_replacement.is_some()
            || (self.is_event_party()
                && matches!(self.event_party.phase, Phase::Select | Phase::Confirm))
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

    /// Called only after the world commits the requested mutation.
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

    /// A cursor move on the current-party list: the member card shows the
    /// slot's member, or 0 past the filled slots, and re-runs its update (no
    /// new animation).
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
            // The card runs its update again.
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

    /// Window 13's info card Run, after the cursor element's (the cursor is
    /// added first, and elements run in order): the card counts its
    /// face-attach delay down and at 0 attaches the sheet, so a face an
    /// update drew is shown from the Run after it.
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
    /// longer moves: the prompt after PAF 374, the cards after 258 and 386,
    /// the arrow (no exit) at once.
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
        // With no state left (the end state cleared it) the window answers
        // its abort flag, which only the abort arms set. So an abort answers
        // 1 one Run after the Run whose end state published result 1.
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
        self.now_list_select.advance(sync);
        self.run_select_list(SelectList::Now);
        let mut sound = None;
        match self.event_party.phase {
            Phase::Select => match input {
                // The list's points do not wrap: at an end there is no
                // neighbour, the cursor does not move, and no card switch or
                // sound runs.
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
                        // Yes destroys the prompt holding the cursor's point.
                        if self.party_confirm_exit_choice == 1 {
                            self.cleared_cards = Some(self.camp_cards());
                        }
                        self.party_confirm_exiting = false;
                        if self.party_confirm_exit_choice == 1 {
                            self.event_party.outgoing =
                                self.selected_party[usize::from(self.party_edit_slot)];
                            // The select state deletes the prompt and the
                            // select windows, and with them the cursor.
                            if let Some(children) = &mut self.chr_select_children {
                                children.delete();
                            }
                            self.cursor_calls.delete();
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
                        // Confirm answers 1 on point 1, else 2, and plays OK
                        // unless this is the character in/out window and the
                        // answer is 1: the event window's Yes is silent.
                        Some(WindowInput::Confirm) if self.party_confirm_cursor == 0 => {
                            self.party_confirm_exiting = true;
                            self.party_confirm_exit_choice = 1;
                            self.party_confirm_exit_clock_bits = 0.0f32.to_bits();
                        }
                        // Confirm on No plays OK; cancel answers 2 with the
                        // Cancel sound.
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
                // This branch requires BOTH settled animation and confirm.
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
        self.cursor_calls.delete();
        if self.program.is_some_and(|row| row.window == 2) {
            // The money window's frame-out sets its latch.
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
        // The event character in/out frame-out deletes the select windows
        // and the prompt.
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
    /// words for the cards that read the pad directly (windows 24, 23 and 2).
    pub fn run_input_with_card_pad(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
        pressed: u16,
        list_pad: (u16, u16),
        card_pad: CardPad,
    ) -> bool {
        // A suspended window (flags bit 1) answers 0; the rest is set below.
        self.run_answer = false;
        let before = *self;
        self.cleared_cards = None;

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
        self.run_party_deleted_exits(sync);
        let mut reward_exit_completed = false;
        if self.card_exiting {
            let clock = f32::from_bits(self.card_exit_clock_bits) + sync.max(0.0);
            self.card_exit_clock_bits = clock.to_bits();
            if self
                .active_paf_duration()
                .is_some_and(|paf| clock >= f32::from(paf.exit))
            {
                if self.is_party_select() || self.is_event_party() {
                    self.cleared_cards = Some(self.camp_cards());
                }
                self.card = None;
                self.card_exiting = false;
                self.manager_elements = self.manager_elements.saturating_sub(1);
                // A recruitment card publishes its answer after its exit
                // settles. The base sees the retired child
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
            // cursor's real (new-press, repeat) words, with the camp cursor's
            // direction mask.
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
        // the manager is gated by a fade or an accepted answer. They retire
        // only at frame-out.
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
        // through a fade or a frame-out.
        if self.is_event_party() && self.state == BaseState::Run {
            self.run_chr_select_children(sync);
        }
        // The castle floor-number display, a manager child like the icons.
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
                    // Setting the manager up fails: the state answers -1 and
                    // the list deletes it.
                    self.run_answer = true;
                    return;
                }

                if let Some(value) = self.program.and_then(|row| row.init_result) {
                    self.result = value;
                }
                // The party-select managers ask for the face file here and
                // wait for it before they can frame in.
                if self
                    .program
                    .is_some_and(|row| matches!(row.window, 13 | 20))
                {
                    self.face_sheet.request_load();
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

    /// The per-class manager step, dispatched on [`CampProgram::finish`].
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
        // Once the frame-out latch is set the card is not run; the window
        // answers 1 when the manager's element count is back at 0.
        if row.window == 2 && self.money_frame_out {
            self.run_answer = self.manager_elements == 0;
            return;
        }
        // State 4 counts the empty-list countdown down and answers 1 once it
        // is negative.
        if row.window == 24
            && let Some(count) = self.event_item_empty_count.as_mut()
        {
            *count -= 1;
            self.run_answer = *count < 0;
            return;
        }
        // A completed dwell owns its authored exit until the animation
        // finishes. Do not re-run the card or advance the next reward row.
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
                // Stage 0 retries every queued row before presenting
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
                // The leftover rewards open the replacement lists with the
                // window-move sound.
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
                // Settled: the entry has run out and no animation change is
                // pending. A card with no source duration has no
                // entry to wait for.
                let settled = entry_duration
                    .is_none_or(|duration| card.clock() >= f32::from(duration))
                    && card.animation_current == card.animation_target;
                // Held confirm, read by the card itself. `skip` is the
                // queued or policy press.
                let close = skip || card_pad.held & crate::pad::confirm_button() != 0;
                card.work(sync, settled, close);
            }
            // Window 20 has its own phase handling above. The remaining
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
                // Only while the shown amount differs from the party's,
                // new-press confirm snaps the roll. The word is read
                // directly and nothing is consumed. `skip` is the queued or
                // policy press.
                if self.money_shown != self.money_target
                    && (skip || card_pad.pressed & crate::pad::confirm_button() != 0)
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
            // The item-get card exits with PAF 184 and the friend-get card
            // with PAF 424. Both keep their child in the manager while that
            // animation is drawing.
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
            // While the floor-number display still plays its slide (or has
            // the next one queued) the castle takes no push at all: no floor
            // step and none of the base display's close or shortcut buttons.
            let floor_moving = self.warp_region == Some(2)
                && base.floor_number.as_ref().is_some_and(|number| {
                    number.slide().is_some_and(|(_, clock)| {
                        clock < crate::world::game_mode::FLOOR_SLIDE_FRAMES
                    })
                });
            if base.run_cursor(axis, sync) && !floor_moving {
                // The close buttons exit; the shortcut returns to the first user
                // point ([`crate::pad::map_buttons`]). Confirm has no
                // base-display arm.
                let closes = input == Some(WindowInput::Cancel)
                    || input == Some(WindowInput::NextTab) && !crate::pad::circle_confirms();
                match input {
                    _ if closes => {
                        base.working = false;
                        self.result = CAMP_RESULT_DONE;
                        se.push(WindowSe {
                            bank: 0,
                            id: 2,
                            reason: WindowSeReason::Cancel,
                        });
                    }
                    Some(WindowInput::PreviousTab | WindowInput::NextTab) => base.shortcut_move(),
                    // Up/Down step the shown floor; the push plays the
                    // window-move sound (id 15). A new-press step wraps, a
                    // repeat step clamps; a queued press counts as new.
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
                // The cancel sound, bank 0 id 2.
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
                    // The confirm sound, bank 0 id 1.
                    se.push(WindowSe {
                        bank: 0,
                        id: 1,
                        reason: WindowSeReason::Confirm,
                    });
                } else {
                    // The open sound, bank 0 id 3.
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
        // The ring is built once while a point is settled, and deleted when
        // the settled point disappears. Building it plays bank 0 id 0 with
        // the ordinary window operands (0, NULL, 0, 112, 64, 0).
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

    /// The settled free-cursor floats, or `None` while they have not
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
        self.now_list_select.advance(sync);
        self.friends_select.advance(sync);
        {
            use super::camp_windows::{FRIENDS_DESELECT_PAF, FRIENDS_SELECT_PAF};
            let durations = self.friends_select_durations;
            let moving = self.friends_select.moving(|id| match id {
                FRIENDS_SELECT_PAF => durations[0],
                FRIENDS_DESELECT_PAF => durations[1],
                _ => None,
            });
            self.friends_hand.tick(
                u8::try_from(count).unwrap_or(u8::MAX),
                u8::try_from(self.selector_index).unwrap_or(u8::MAX),
                moving,
                self.party_focus == PartyFocus::Friends,
                sync.max(0.0),
            );
        }
        let previous_info = self.selected_info_character();
        let previous_focus = self.party_focus;
        // The lists' pushes run after the manager in a Run, so the manager
        // takes a push in the Run after it, before its sort and the cursors.
        self.take_party_handoff();
        // With the lists deleted nothing takes input.
        let (input, pressed, repeated) = if self.party_lists_exit.is_some() {
            (None, 0, 0)
        } else {
            (input, pressed, repeated)
        };

        let mut input_se = None;
        // The new press is an else-if chain: Confirm and cancel return before
        // the fits guard and L2/R2. Past ten rows the cursor's scroller pages
        // on the repeat word afterwards, unless an accepted confirm or cancel
        // stopped the window; a warning confirm keeps the page. L1/R1 sort in
        // the manager, which runs before the cursor, so a sort and a page
        // share the Run. Pages play the cursor sound.
        use super::list_navigation::{page_survives, scroll_edge, shoulder_page_bound};
        // The camp cursor's direction mask on the live words; L1/R1 and L2/R2
        // survive it.
        let (pressed, repeated) = super::list_navigation::camp_cursor_words(pressed, repeated);
        // The manager copies the new-press word and sorts on its L1, else R1,
        // before the cursors run, so a sort and a cursor push from one Run's
        // words both act. A queued tab stands for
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
        // A page takes the Run's directions.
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
                    // A slot push records the slot even when it is refused.
                    self.party_edit_slot = self.party_cursor;
                    if member == 0 || self.party_slot_removable(slot) {
                        self.party_handoff = Some(PartyHandoff::ToFriends);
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
                if self.friend_candidate_joinable() {
                    self.party_handoff = Some(PartyHandoff::Join);
                    input_se = Some((1, WindowSeReason::Confirm));
                } else {
                    input_se = Some((3, WindowSeReason::Open));
                }
            }
            (PartyFocus::Friends, Some(WindowInput::Cancel)) => {
                self.party_handoff = Some(PartyHandoff::Back);
                input_se = Some((2, WindowSeReason::Cancel));
            }
            (PartyFocus::Confirm, Some(WindowInput::Up | WindowInput::Down)) => {
                self.party_confirm_cursor ^= 1;
                input_se = Some((0, WindowSeReason::Move));
            }
            // Yes stops the current-party list; the prompt is deleted at
            // once and the manager answers in the next Run.
            (PartyFocus::Confirm, Some(WindowInput::Confirm)) if self.party_confirm_cursor == 0 => {
                self.delete_party_confirm(true);
                self.party_handoff = Some(PartyHandoff::Finish);
                input_se = Some((1, WindowSeReason::Confirm));
            }
            (PartyFocus::Confirm, Some(choice @ (WindowInput::Confirm | WindowInput::Cancel))) => {
                // No deletes the prompt and puts the cursor back on the
                // list's slot index.
                self.delete_party_confirm(false);
                self.party_cursor = self.party_edit_slot;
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
        // Only the warning confirm (already joined or out of range) keeps the list.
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
            // The info card's update on the new character.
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
        self.run_select_list(SelectList::Now);
        self.run_select_list(SelectList::Friends);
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

    /// Install the map display's selected point IDs, in source record order.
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

    /// Source record `(x, y, radius)` for each selected point, in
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
        let deleted = self.party_deleted_clocks(panel);
        // A deleted list is gone once its exit ends.
        if let Some((exit, _)) = deleted
            && self
                .paf_durations
                .get(usize::from(variant))
                .copied()
                .flatten()
                .is_none_or(|paf| exit >= f32::from(paf.exit))
        {
            return None;
        }
        let component_clock = if let Some((exit, _)) = deleted {
            exit
        } else if self.card_exiting {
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
        state.exiting = deleted.is_some()
            || self.card_exiting
            || (panel == Some(super::camp_windows::PartyPanel::Confirm)
                && self.party_confirm_exiting);
        // A deleted card's entry clock stops where it stood; its exit plays
        // on from there.
        if let Some((_, entry)) = deleted {
            state.set_entry_clock(entry);
        } else if state.exiting {
            state.set_entry_clock(match panel {
                Some(super::camp_windows::PartyPanel::Info) => self.party_info_clock(),
                Some(super::camp_windows::PartyPanel::Confirm) => self.party_confirm_clock(),
                _ => card.clock(),
            });
        }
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
            state.set_party_arrow_clock(if self.card_exiting {
                f32::from_bits(self.card_exit_clock_bits)
            } else {
                card.clock()
            });
            if super::camp_windows::now_list_card(row.window, variant) {
                state.set_select_paf(self.now_list_select.started());
            } else if super::camp_windows::friends_list_card(row.window, variant) {
                state.set_select_paf(self.friends_select.started());
                state.list_hand = Some(self.friends_hand);
            }
            state.info = self.party_character_info(self.selected_info_character());
            if panel == Some(super::camp_windows::PartyPanel::Confirm) {
                // After Yes no live prompt is left.
                state.visible &= self.party_focus == super::camp_windows::PartyFocus::Confirm
                    && self.party_handoff != Some(PartyHandoff::Finish)
                    && self.party_lists_exit.is_none();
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
            // The card fills from its character.
            state.info = self.party_character_info(character);
        }
        Some(state)
    }

    /// The select arm's children: the prompt (PAF 370), the member's and the
    /// joiner's parameter cards and the arrow. The arrow is hidden at once
    /// when deleted.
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
            // Deleting the arrow hides it at once.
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
        // Deleted, each child's exit plays on from where its entry stood.
        let entered = |card: Option<super::camp_windows::CampCardState>, own: f32| {
            card.map(|mut card| {
                if card.exiting {
                    card.set_entry_clock(own);
                }
                card
            })
        };
        [
            entered(prompt, children.prompt_clock()),
            entered(
                from_sheet(member, children.member_face),
                children.member_clock(),
            ),
            entered(
                from_sheet(joiner, children.joiner_face),
                children.joiner_clock(),
            ),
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
        // The deleted prompts still exiting, oldest first, then the live one,
        // in the order they were made.
        let exits: Vec<_> = self
            .party_prompt_exits
            .iter()
            .flatten()
            .filter_map(|exit| self.party_prompt_exit_card(*exit))
            .collect();
        let skip = exits.len().saturating_sub(2);
        let live = self.camp_card_for(
            PARTY_SELECT_CONFIRM_VARIANT,
            Some(PartyPanel::Confirm),
            0,
            self.party_confirm_cursor,
        );
        let mut prompts = exits.into_iter().skip(skip).map(Some).chain([live]);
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
                // The portrait is the manager's sheet cell the card's face
                // icon last chose.
                card.face_from_sheet = true;
                card.face = self.party_info_face.shown(&self.face_sheet);
                card
            }),
            prompts.next().flatten(),
            prompts.next().flatten(),
            prompts.next().flatten(),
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

    /// The button this class's own manager step reads, whether or not the policy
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
    /// which it reads itself and does not consume. The cursor windows (party
    /// select 13, the event chr in/out list and confirm 20, the event item
    /// lists 24) go through the camp cursor
    /// ([`super::list_navigation::camp_cursor_input`]); window 20's notices
    /// test the manager's copy of new-press confirm, the same confirm
    /// that push names. The warp window takes the free cursor's unmasked
    /// words. The cards read the words themselves ([`CardPad`]), so they get
    /// no push here.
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

    /// The warp push chains on the free cursor's words. A town or castle base:
    /// the castle (region 2) tests new-press Up, new-press Down, then the
    /// repeat Up/Down, and only otherwise reaches the base display (its close
    /// buttons leave, else its shortcut snaps home, [`crate::pad::map_buttons`]).
    /// The world display tests cancel, else confirm, else R1 or L1, R1 first.
    fn warp_pad_input(&self, pressed: u16, repeated: u16) -> Option<WindowInput> {
        use crate::pad::{DOWN, L1, R1, UP};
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
            let (close, jump) = crate::pad::map_buttons();
            return if pressed & close != 0 {
                Some(WindowInput::Cancel)
            } else if pressed & jump != 0 {
                Some(WindowInput::PreviousTab)
            } else {
                None
            };
        }
        if pressed & crate::pad::cancel_button() != 0 {
            Some(WindowInput::Cancel)
        } else if pressed & crate::pad::confirm_button() != 0 {
            Some(WindowInput::Confirm)
        } else if pressed & R1 != 0 {
            Some(WindowInput::NextTab)
        } else if pressed & L1 != 0 {
            Some(WindowInput::PreviousTab)
        } else {
            None
        }
    }

    /// Whether this class's card reads the pad words itself and so leaves the
    /// Run's input for the windows after it: the item-get, friend-get and
    /// money cards test the global words and clear nothing.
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
        // The caller decides whether this applies. Once due,
        // press the button the class itself reads. This also preserves direct
        // skip-button probes for card dwell classes, whose real confirm shortcut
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
        // The replacement children own their cursor and input after the
        // transient reward card retires; card.working is no longer the gate.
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
    /// The plate X that showing the window resolved.
    pub plate_x: i16,

    pub plate_y: i16,

    pub mirror: bool,

    pub frames: u32,

    pub packet: u16,
    /// A kind-5 parameter has supplied the position sentinels.
    pub parameter_set: bool,

    pub phase: NamePlatePhase,

    wipe_bits: u32,
    /// The plate's alpha ramp, chasing its target.
    plate_ramp_bits: u32,
    /// The text's alpha ramp, chasing its target.
    text_ramp_bits: u32,
    /// The hold countdown.
    hold_bits: u32,

    /// Unused (the exit waits `exit_delay` steps); kept so saved states still
    /// name every field.
    pause_bits: u32,

    pub live_map: u32,

    pub widescreen: bool,
    /// The plate steps the exit waits before its ramps are armed.
    exit_delay: u32,
    /// The plate ramp's target; 0 once it is reached.
    plate_target_bits: u32,
    /// The text ramp's target.
    text_target_bits: u32,
    /// The sprite's width, written only while the wipe is short of 12.
    width: u16,
    /// The alphas the plate step last wrote to the sprite's left and right corners.
    plate_alpha: [u8; 2],
    /// The alphas the plate step last wrote to the glyph sprites and their
    /// shadows.
    text_alpha: u8,
    shadow_alpha: u8,
    /// The plate's position, set when it is drawn.
    anchor: [i16; 2],
    /// The plate's side, latched from the parameter when it is drawn.
    anchor_mirror: bool,
    /// The plate's shown bit; message 0x0D answers it.
    show_bit: bool,
    /// The rest of the kind-5 parameter that message 7 copies.
    pub text: MapNameText,
    /// The text the last draw set on the plate.
    drawn_text: MapNameText,
    pub(super) text_wanted: bool,
    pub(super) text_slot: i32,
    pub(super) text_release: Option<i32>,
    pub(super) dropped_glyphs: u32,
}

/// Who sent window 5 its kind-5 parameter. Both senders name a message-data
/// slot, but the two slots resolve through different assets here, so
/// the plate carries which one it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MapNameSource {
    /// Script command 0x1B: always a simple packet of the script's attached
    /// message data.
    #[default]
    Script,
    /// A talk name window (talk command byte 4 bit 3): the speaker's name, or
    /// packet `cmd[8]` of the talk's own message slot.
    Talk,
}

/// What window 5 draws its text from: a simple packet (slot and packet) when
/// `simple` is set, else the character's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapNameText {
    pub source: MapNameSource,
    /// Draw a simple packet rather than a character name.
    pub simple: bool,
    /// The message-data slot of the simple packet.
    pub simple_file: u16,
    /// The simple packet.
    pub packet: u16,
    /// The character whose name is drawn.
    pub character: u16,
    pub variant: u8,
    /// Replace the name with three Shift-JIS 81 48 marks.
    pub anonymous: bool,
    /// The name words read from the speaker's personal record, copied when
    /// the talk command ran.
    pub name: Option<[u16; 16]>,
}

pub mod name_plate {
    /// The plate ramp's entry target and the wipe's length in sync units.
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

    /// An exit pause in sync units; unused, the exit waits [`EXIT_DELAY`]
    /// steps instead.
    pub const EXIT_PAUSE: f32 = 4.0;
    /// Plate steps before the exit ramps are armed; the fourth step arms
    /// them and takes their first step.
    pub const EXIT_DELAY: u32 = 4;
    /// The plate and text exit ramps' length (60.0).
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
    /// 1, the plate has been set up.
    Created,

    Entering,

    Holding,

    Leaving,
}

impl NamePlatePhase {
    /// The state word, which the window's Run and message 5 read.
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
    /// The plate's fixed origin.
    pub x: i16,
    pub y: i16,
    /// Whether the side flag mirrored it.
    pub mirror: bool,
    /// The wipe's current width in plane units, `0..=256`.
    pub width: i32,
    /// The two corner alphas the gradient runs between.
    pub plate_alpha: [u8; 2],
    /// The glyph run's alpha, `0..=128`, held as bits so the snapshot is `Eq`.
    text_alpha_bits: u32,
    /// The packet the script's kind-5 parameter named.
    pub packet: u16,
    /// The shadow sprites' alpha, 0.4 of the glyphs'.
    #[serde(default)]
    pub shadow_alpha: u8,
    /// What the plate drew the text from; a talk-routed name is not the map's.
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
    /// A script's kind-5 parameter (command 0x1B), copied whole by message 7.
    pub fn set_parameter(&mut self, parameter: Option<&super::window::WindowParam>) {
        if let Some(param) = parameter.and_then(super::window::NameDispParam::from_script) {
            self.set_name_parameter(&param, MapNameSource::Script);
        }
    }

    /// Message 7: a kind-5 parameter is copied whole. `source` says whose
    /// slot the parameter names: a script's attached data, or the talk's own
    /// file when a talk name window picked window 5.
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

    /// The parameter a talk name window sends window 5 (talk command byte 4
    /// bit 3): `param` is the one it builds for either window, and for window
    /// 5 its y is -0x8000, the default position, unless the Voice Only arm
    /// already put the plate at 0xB8.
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

    /// Shows the plate. The displayed map must be in 1..=999. Only the
    /// sentinels take defaults: x -0x8000 becomes -300, 107 further out in
    /// widescreen, negated by the side flag; y -0x8000 becomes -208; frames
    /// 0xFFFF become 120. A new window holds zeros in all three, so one shown
    /// with no parameter sits at (0, 0) and holds until it is hidden. Every
    /// show redraws the plate.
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

    /// Hides the plate, releases the helper and the text, and zeroes the
    /// anchor, both targets, the state word and the exit delay.
    pub(super) fn clear_plate(&mut self) {
        if self.text_slot > 0 {
            self.text_release = Some(self.text_slot);
        }
        self.text_slot = 0;
        self.text_wanted = false;
        self.dropped_glyphs = 0;
        self.show_bit = false;
        self.hidden = true;
        self.anchor = [0, 0];
        self.plate_target_bits = 0f32.to_bits();
        self.text_target_bits = 0f32.to_bits();
        self.phase = NamePlatePhase::Dead;
        self.exit_delay = 0;
        self.countdown = self.phase.word();
    }

    /// Sets the plate's shown bit, and the helper's and the text's visible
    /// bits while they exist.
    fn set_show(&mut self, show: bool) {
        self.show_bit = show;
        if self.phase != NamePlatePhase::Dead {
            self.hidden = !show;
        }
    }

    /// Draws the plate as showing does: set-up (clear, the side's alpha base
    /// and slope, the hold = the parameter's frames, a zero-width sprite with
    /// alpha-0 corners, a fresh helper that is born visible, state 1), the
    /// text ramp's end 24.0 and the exit ramp 60.0, the position, the text,
    /// then the appear step from state 1: targets 12.0 and 24.0, wipe and
    /// plate ramp 0, text ramp -8.0, state 2, no delay.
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
        self.text_wanted = true;
        self.plate_target_bits = name_plate::WIPE_UNITS.to_bits();
        self.text_target_bits = name_plate::TEXT_RAMP_END.to_bits();
        self.wipe_bits = 0f32.to_bits();
        self.plate_ramp_bits = 0f32.to_bits();
        self.text_ramp_bits = name_plate::TEXT_RAMP_START.to_bits();
        self.phase = NamePlatePhase::Entering;
        self.exit_delay = 0;
        self.countdown = self.phase.word();
    }

    /// States 2 and 3 become state 4 with a four-step delay; any other state
    /// is left alone.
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

    /// An appearing or shown plate leaves through the exit delay; any other
    /// state is cleared.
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

    /// One ramp of the plate step (the plate's or the text's): a positive
    /// target is climbed to and a negative one is its span counted down to
    /// zero; reaching either end zeroes the target. The count-down ends only
    /// once the ramp has gone below zero, one step after it reads 0.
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

    /// One plate step per Run; `sync` is the sync count. The arithmetic is
    /// the EE's: `mul.s` truncates toward zero and `div.s` rounds to nearest,
    /// so 128 / 24 is 0x40AAAAAB and the text settles at alpha 128.
    pub fn process(&mut self, sync: f32) {
        use crate::camera_runtime::r5900;
        // The exit delay counts steps, not sync units, and nothing else runs
        // until it ends. Its last step sets the wipe to 12.0, both ramps to
        // the exit length (60.0) and both targets to its negative, then falls
        // into the ramps below.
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
        // The wipe, then the plate's corner alphas. The sprite's width is
        // written only while the wipe is short of 12.0, so a plate hidden
        // mid-wipe keeps the width it had reached.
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
            // Corners 0 and 2 take `ramp * (base / span)`;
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
        // The glyph sprites' alpha `(128 / span) * max(ramp, 0)` and their
        // shadows' 0.4 of it (`0x3ECCCCCD`).
        if f32::from_bits(self.text_target_bits) != 0.0 {
            let (ramp, span) =
                Self::chase(&mut self.text_ramp_bits, &mut self.text_target_bits, sync);
            let level = if ramp < 0.0 { 0.0 } else { ramp };
            let alpha = r5900::mul(r5900::div(name_plate::TEXT_ALPHA, span), level) as i32;
            self.text_alpha = alpha as u8;
            self.shadow_alpha =
                r5900::mul(name_plate::TEXT_SHADOW_SHARE, alpha as f32) as i32 as u8;
        }
        // The state step.
        let settled = f32::from_bits(self.plate_target_bits) == 0.0
            && f32::from_bits(self.text_target_bits) == 0.0;
        match self.phase {
            // Both ramps home: shown.
            NamePlatePhase::Entering if settled => {
                self.phase = NamePlatePhase::Holding;
                self.set_show(true);
            }
            // A hold of zero or less never leaves by itself; a positive one
            // counts the sync count down and starts the exit once spent.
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
            // Hidden and cleared.
            NamePlatePhase::Leaving if settled => self.clear_plate(),
            _ => {}
        }
        self.countdown = self.phase.word();
    }

    pub(super) fn drawn_parameter(&self) -> super::window::NameDispParam {
        let text = self.drawn_text;
        super::window::NameDispParam {
            character: text.character,
            variant: text.variant,
            simple: text.simple,
            simple_file: text.simple_file,
            simple_packet: text.packet,
            anonymous: text.anonymous,
            name: text.name,
            ..Default::default()
        }
    }

    /// The plate as the overlay consumes it: the plate's own anchor, side and
    /// text as the draw latched them, and the width and alphas the last step
    /// wrote. Nothing while the helper is released or hidden.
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

    /// One Run at sync count 1.0; see [`Self::run_sync`].
    pub fn run(&mut self) -> i32 {
        self.run_sync(1.0)
    }

    /// A suspended window and one whose plate is at state 0 answer 0;
    /// otherwise the plate steps, whether or not it is hidden, and the window
    /// answers 1 once the state word is back at 0. `sync` is the sync count.
    ///
    /// The map-change answer (1 without a step once the displayed map differs
    /// from the one shown) is taken by the window manager's Run before it
    /// calls this; the scene deletes a window whose Run answers non-zero.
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

    /// Window messages: 3 and 4 set the shown bit, 5 publishes the result, 7
    /// stores the parameter, 8 and 9 set and clear the suspend bit, 0x0B
    /// shows, 0x0C hides, 0x0D answers the status; 6, 10 and anything else
    /// answer 0.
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

    /// Message 0x0D: bit 0 is the plate's shown bit, bit 1 the suspend bit.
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

const fn no_face_selectors() -> [u8; 305] {
    [0; 305]
}

const fn friends_hand() -> crate::world::camp_equipment::EquipmentScrollHand {
    crate::world::camp_equipment::EquipmentScrollHand::with_span(288)
}
