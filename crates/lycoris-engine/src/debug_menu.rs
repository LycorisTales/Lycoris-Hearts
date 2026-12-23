//! The requested subset of the game's debug menu. Navigation is an update
//! input, so menu edits are replayed from the same pad journal.
use crate::{
    debug_actions::{DebugClockComponent, DebugMenuCommand, DebugRuntimeSnapshot},
    debug_editors::{DebugEditorFrame, DebugEditorKind},
    interpreter::{Interpreter, SlotQuery, search_script_slot},
    pad::{self, Ps2PadState},
    world::{EventAssets, World, clock::TimeParts, system_parameters::SystemParameterState},
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DebugMenuItem {
    ProcessingStatus,
    ChangeMap,
    HeroSpeed,
    StandPositions,
    FreeCamera,
    WalkFreely,
    AvoidEnemies,
    Day,
    Hour,
    Minute,
    Second,
    StartNewDay,
    StopTime,
    ShowAllFriends,
    /// Battle quick exit: pick a result and the battle ends on it. Only offered
    /// while a battle runs.
    EndBattle,
    BattleParameters,
    LoadScript,
    ExecuteScript,
    CharacterParameters,
    FriendList,
    EventFlags,
    EventValues,
    /// Not in the game's menu: gives an item through the item-get message, as a
    /// field pickup does.
    AddItem,
    /// Not in the game's menu: Add Item for a Keyblade, by its number among
    /// the Keyblade rows (mod feature `kh2-combo`).
    AddKeyblade,
    /// Not in the game's menu (mod feature `kh2-combo`): sets every story
    /// beat's grant record.
    Kh2SetRecords,
    /// Clears every story beat's grant record.
    Kh2ClearRecords,
    /// Turns the Strong from Start marker on or off.
    Kh2ToggleStrong,
    /// Sets Jack's EXP total to the cap with his level kept, so the next
    /// battle's results level him to 99.
    Kh2MaxExperience,
}
impl DebugMenuItem {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ProcessingStatus => "Show Processing Status",
            Self::ChangeMap => "Change Map",
            Self::HeroSpeed => "Change Hero Speed",
            Self::StandPositions => "StandPos List",
            Self::FreeCamera => "Change Free Camera",
            Self::WalkFreely => "Walk Freely",
            Self::AvoidEnemies => "Avoid Enemies",
            Self::Day => "DAY",
            Self::Hour => "HOUR",
            Self::Minute => "MIN",
            Self::Second => "SEC",
            Self::StartNewDay => "Start Newday",
            Self::StopTime => "Stop time",
            Self::ShowAllFriends => "Show All Friends",
            Self::EndBattle => "End Battle",
            Self::BattleParameters => "Edit Battle Parameters",
            Self::LoadScript => "Load Script",
            Self::ExecuteScript => "Execute Script",
            Self::CharacterParameters => "Edit Character Parameters",
            Self::FriendList => "Edit Friend List",
            Self::EventFlags => "イベントフラグチェック",
            Self::EventValues => "イベントへんすうチェック",
            Self::AddItem => "Add Item",
            Self::AddKeyblade => "Add Keyblade",
            Self::Kh2SetRecords => "Set All Grant Records",
            Self::Kh2ClearRecords => "Clear Grant Records",
            Self::Kh2ToggleStrong => "Toggle Strong from Start",
            Self::Kh2MaxExperience => "Max Jack EXP (Keep Level)",
        }
    }
    /// The menu's Shift-JIS label pairs (records 95 and 96).
    pub const fn label_shift_jis(self) -> Option<&'static [u16]> {
        match self {
            Self::EventFlags => Some(&[
                0x4383, 0x7883, 0x9383, 0x6783, 0x7483, 0x8983, 0x4f83, 0x6083, 0x4683, 0x6283,
                0x4e83,
            ]),
            Self::EventValues => Some(&[
                0x4383, 0x7883, 0x9383, 0x6783, 0xd682, 0xf182, 0xb782, 0xa482, 0x6083, 0x4683,
                0x6283, 0x4e83,
            ]),
            _ => None,
        }
    }
    const fn number(self) -> Option<(i32, i32, u8)> {
        match self {
            Self::ChangeMap | Self::LoadScript | Self::ExecuteScript => Some((0, 999, 3)),
            // The item parameter table stays under 1024 records; 2000-4999
            // are the KH2 grants' show-only card numbers.
            Self::AddItem => Some((1, 4999, 4)),
            Self::AddKeyblade => Some((1, 48, 2)),
            Self::Day => Some((0, 364, 3)),
            Self::Hour => Some((0, 23, 2)),
            Self::Minute | Self::Second => Some((0, 59, 2)),
            _ => None,
        }
    }
    const fn clock(self) -> Option<DebugClockComponent> {
        match self {
            Self::Day => Some(DebugClockComponent::Day),
            Self::Hour => Some(DebugClockComponent::Hour),
            Self::Minute => Some(DebugClockComponent::Minute),
            Self::Second => Some(DebugClockComponent::Second),
            _ => None,
        }
    }
}

// Keep the original relative order and fill the fourteen-row page
// before starting the next. Omitted handlers have no placeholder rows.
pub const DEBUG_MENU_ROWS_PER_PAGE: usize = 14;
pub const DEBUG_MENU_PAGES: [&[DebugMenuItem]; 2] = [
    &[
        DebugMenuItem::ProcessingStatus,
        DebugMenuItem::ChangeMap,
        DebugMenuItem::HeroSpeed,
        DebugMenuItem::StandPositions,
        DebugMenuItem::FreeCamera,
        DebugMenuItem::WalkFreely,
        DebugMenuItem::AvoidEnemies,
        DebugMenuItem::Day,
        DebugMenuItem::Hour,
        DebugMenuItem::Minute,
        DebugMenuItem::Second,
        DebugMenuItem::StartNewDay,
        DebugMenuItem::StopTime,
        DebugMenuItem::ShowAllFriends,
    ],
    // TaskStart's table has the battle quick exit just before the Yoko flag
    // editor (Edit Battle Parameters).
    &[
        DebugMenuItem::EndBattle,
        DebugMenuItem::BattleParameters,
        DebugMenuItem::LoadScript,
        DebugMenuItem::ExecuteScript,
        DebugMenuItem::CharacterParameters,
        DebugMenuItem::FriendList,
        DebugMenuItem::EventFlags,
        DebugMenuItem::EventValues,
        DebugMenuItem::Kh2SetRecords,
        DebugMenuItem::Kh2ClearRecords,
        DebugMenuItem::Kh2ToggleStrong,
        DebugMenuItem::Kh2MaxExperience,
        DebugMenuItem::AddItem,
        DebugMenuItem::AddKeyblade,
    ],
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Mode {
    #[default]
    Closed,
    Main,
    Number(DebugMenuItem),
    Action(DebugMenuItem),
    StandPositions,
    Editor,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Repeat {
    held: u16,
    delay: u8,
    interval: u8,
}
impl Repeat {
    fn sample(&mut self, held: u16, edge: u16) -> u16 {
        if held == 0 || held != self.held {
            self.held = held;
            self.delay = if held == 0 { 0 } else { 12 };
            return edge;
        }
        if self.delay != 0 {
            self.delay -= 1;
            return edge;
        }
        if self.interval != 0 {
            self.interval -= 1;
            return edge;
        }
        self.interval = 3;
        held | edge
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugMenuState {
    mode: Mode,
    page: u8,
    row: u8,
    cursor_row: u8,
    cursor_lag: bool,
    map_number: i32,
    script_file: i32,
    script_number: i32,
    /// Add Item's last item id. States saved before the field existed load
    /// with the menu's opening id.
    #[serde(default = "opening_item_number")]
    item_number: i32,
    /// Add Keyblade's last number.
    #[serde(default = "opening_item_number")]
    keyblade_number: i32,
    number: i32,
    clock_numbers: [i32; 4],
    stand: u8,
    repeat: Repeat,
    /// The debug character number, also updated by the character editor.
    pub selected_character: u32,
    processing_script: Option<u32>,
    processing_map_location: Option<u32>,
    processing_field_step: Option<(u32, u32)>,
    pending_close: bool,
}
const fn opening_item_number() -> i32 {
    1
}

impl Default for DebugMenuState {
    fn default() -> Self {
        Self {
            mode: Mode::Closed,
            page: 0,
            row: 0,
            cursor_row: 0,
            cursor_lag: false,
            map_number: 0,
            script_file: 0,
            script_number: 0,
            item_number: opening_item_number(),
            keyblade_number: opening_item_number(),
            number: 0,
            clock_numbers: [0; 4],
            stand: 0,
            repeat: Repeat::default(),
            selected_character: 1,
            processing_script: None,
            processing_map_location: None,
            processing_field_step: None,
            pending_close: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Action {
    Runtime(DebugMenuCommand),
    Editor(DebugEditorKind),
    EditorPad { held: u16, edge: u16, repeat: u16 },
}
#[derive(Debug, Default)]
struct Step {
    frozen: bool,
    actions: Vec<Action>,
}

impl DebugMenuState {
    pub fn is_open(&self) -> bool {
        self.mode != Mode::Closed
    }
    pub(crate) fn clears_input_pulses(&self) -> bool {
        self.pending_close
    }
    pub fn is_pristine(&self) -> bool {
        let mut state = self.clone();
        // Diagnostic projections are live owners, not navigation state.
        state.processing_script = None;
        state.processing_map_location = None;
        state.processing_field_step = None;
        state == Self::default()
    }
    pub fn retained_bytes(&self) -> usize {
        0
    }
    pub fn fold_digest(&self, fold: &mut dyn FnMut(u32)) {
        let (mode, item) = match self.mode {
            Mode::Closed => (0, 0),
            Mode::Main => (1, 0),
            Mode::Number(item) => (2, item as u32),
            Mode::Action(item) => (3, item as u32),
            Mode::StandPositions => (4, 0),
            Mode::Editor => (5, 0),
        };
        for word in [
            mode,
            item,
            self.page.into(),
            self.row.into(),
            self.cursor_row.into(),
            self.cursor_lag.into(),
            self.map_number as u32,
            self.script_file as u32,
            self.script_number as u32,
            self.item_number as u32,
            self.keyblade_number as u32,
            self.number as u32,
            self.stand.into(),
            self.repeat.held.into(),
            self.repeat.delay.into(),
            self.repeat.interval.into(),
            self.selected_character,
            self.pending_close.into(),
        ] {
            fold(word);
        }
        for number in self.clock_numbers {
            fold(number as u32);
        }
    }
    fn selected(&self) -> DebugMenuItem {
        DEBUG_MENU_PAGES[self.page as usize][self.row as usize]
    }
    pub(crate) fn debug_script_selection(&self) -> (i32, u32) {
        (self.script_file, self.script_number as u32)
    }
    pub(crate) fn set_debug_script_selection(&mut self, file: i32, script: Option<u32>) {
        self.script_file = file;
        if let Some(script) = script {
            self.script_number = script as i32;
        }
    }
    fn draft(&self, item: DebugMenuItem, _live: &DebugRuntimeSnapshot) -> i32 {
        match item {
            DebugMenuItem::ChangeMap => self.map_number,
            DebugMenuItem::LoadScript => self.script_file,
            DebugMenuItem::ExecuteScript => self.script_number,
            DebugMenuItem::AddItem => self.item_number,
            DebugMenuItem::AddKeyblade => self.keyblade_number,
            DebugMenuItem::Day => self.clock_numbers[0],
            DebugMenuItem::Hour => self.clock_numbers[1],
            DebugMenuItem::Minute => self.clock_numbers[2],
            DebugMenuItem::Second => self.clock_numbers[3],
            _ => 0,
        }
    }
    fn store_number(&mut self, item: DebugMenuItem) {
        if let Some(component) = item.clock() {
            self.clock_numbers[component as usize] = self.number;
        }
        match item {
            DebugMenuItem::ChangeMap => self.map_number = self.number,
            DebugMenuItem::LoadScript => self.script_file = self.number,
            DebugMenuItem::ExecuteScript => self.script_number = self.number,
            DebugMenuItem::AddItem => self.item_number = self.number,
            DebugMenuItem::AddKeyblade => self.keyblade_number = self.number,
            _ => {}
        }
    }
    fn run(&mut self, pad: Ps2PadState, can_open: bool, live: &DebugRuntimeSnapshot) -> Step {
        let held = if pad.connected { pad.held } else { 0 };
        let edge = if pad.connected { pad.pressed } else { 0 };
        let mut result = Step {
            frozen: self.is_open(),
            actions: Vec::new(),
        };
        if self.mode == Mode::Closed {
            if can_open && edge & pad::SELECT != 0 {
                self.mode = Mode::Main;
                self.page = 0;
                self.row = 0;
                self.cursor_row = 0;
                self.cursor_lag = false;
                self.repeat = Repeat::default();
                self.clock_numbers = [
                    live.time.day,
                    live.time.hour,
                    live.time.minute,
                    live.time.second,
                ];
                result.frozen = true;
            }
            return result;
        }
        let repeat = self.repeat.sample(held, edge);
        match self.mode {
            Mode::Main => {
                if self.cursor_lag {
                    self.cursor_row = self.row;
                    self.cursor_lag = false;
                } else {
                    let count = DEBUG_MENU_PAGES[self.page as usize].len() as u8;
                    if repeat & pad::UP != 0 {
                        self.row = if self.row == 0 {
                            count - 1
                        } else {
                            self.row - 1
                        };
                        self.cursor_lag = true;
                    } else if repeat & pad::DOWN != 0 {
                        self.row = (self.row + 1) % count;
                        self.cursor_lag = true;
                    }
                }
                let pages = DEBUG_MENU_PAGES.len() as u8;
                if edge & (pad::LEFT | pad::L1) != 0 {
                    self.page = (self.page + pages - 1) % pages;
                    self.row = 0;
                    self.cursor_row = 0;
                    self.cursor_lag = false;
                } else if edge & (pad::RIGHT | pad::R1) != 0 {
                    self.page = (self.page + 1) % pages;
                    self.row = 0;
                    self.cursor_row = 0;
                    self.cursor_lag = false;
                }
                if edge & pad::CROSS != 0 {
                    let item = self.selected();
                    if item.number().is_some() {
                        if item.clock().is_some() {
                            self.clock_numbers = [
                                live.time.day,
                                live.time.hour,
                                live.time.minute,
                                live.time.second,
                            ];
                        }
                        self.number = self.draft(item, live);
                        self.mode = Mode::Number(item);
                    } else {
                        self.mode = Mode::Action(item);
                    }
                }
                if edge & pad::SELECT != 0 {
                    self.mode = Mode::Closed;
                }
            }
            Mode::Number(item) => {
                let Some((min, max, _)) = item.number() else {
                    self.mode = Mode::Main;
                    return result;
                };
                let amount = if held & pad::R1 != 0 {
                    10
                } else if held & pad::R2 != 0 {
                    100
                } else {
                    1
                };
                if repeat & pad::UP != 0 {
                    self.number += amount;
                } else if repeat & pad::DOWN != 0 {
                    self.number -= amount;
                }
                if self.number > max {
                    self.number = min;
                } else if self.number < min {
                    self.number = max;
                }
                self.store_number(item);
                if edge & pad::CROSS != 0 {
                    let command = if let Some(component) = item.clock() {
                        DebugMenuCommand::SetClockComponent {
                            component,
                            value: self.number,
                        }
                    } else {
                        match item {
                            DebugMenuItem::ChangeMap => {
                                DebugMenuCommand::ChangeMap(self.number as u16)
                            }
                            DebugMenuItem::LoadScript => DebugMenuCommand::LoadScript {
                                file: self.script_file,
                            },
                            DebugMenuItem::ExecuteScript => DebugMenuCommand::ExecuteScript {
                                file: self.script_file,
                                script: self.script_number as u32,
                            },
                            DebugMenuItem::AddItem => {
                                DebugMenuCommand::AddItem(self.item_number as u32)
                            }
                            DebugMenuItem::AddKeyblade => {
                                DebugMenuCommand::AddKeyblade(self.keyblade_number as u32)
                            }
                            _ => unreachable!(),
                        }
                    };
                    result.actions.push(Action::Runtime(command));
                    // Add Item closes too, so its window shows over the field.
                    self.mode = if matches!(
                        item,
                        DebugMenuItem::ChangeMap
                            | DebugMenuItem::ExecuteScript
                            | DebugMenuItem::AddItem
                            | DebugMenuItem::AddKeyblade
                    ) {
                        Mode::Closed
                    } else {
                        Mode::Main
                    };
                } else if edge & pad::CIRCLE != 0 {
                    self.mode = Mode::Main;
                } else if edge & pad::SELECT != 0 {
                    self.mode = Mode::Closed;
                }
            }
            Mode::Action(item) => {
                let command = match item {
                    DebugMenuItem::ProcessingStatus => {
                        Some(DebugMenuCommand::ToggleProcessingStatus)
                    }
                    DebugMenuItem::HeroSpeed => Some(DebugMenuCommand::ToggleHeroSpeed),
                    DebugMenuItem::StandPositions => Some(DebugMenuCommand::BeginStandPositions),
                    DebugMenuItem::FreeCamera => Some(DebugMenuCommand::ToggleFreeCamera),
                    DebugMenuItem::WalkFreely => Some(DebugMenuCommand::ToggleWalkFreely),
                    DebugMenuItem::AvoidEnemies => Some(DebugMenuCommand::ToggleAvoidEnemies),
                    DebugMenuItem::StartNewDay => Some(DebugMenuCommand::StartNewDay),
                    DebugMenuItem::StopTime => Some(DebugMenuCommand::SetTimeRunning(false)),
                    DebugMenuItem::ShowAllFriends => Some(DebugMenuCommand::ToggleShowAllFriends),
                    DebugMenuItem::Kh2SetRecords => Some(DebugMenuCommand::Kh2GrantRecords(true)),
                    DebugMenuItem::Kh2ClearRecords => {
                        Some(DebugMenuCommand::Kh2GrantRecords(false))
                    }
                    DebugMenuItem::Kh2ToggleStrong => Some(DebugMenuCommand::Kh2ToggleStrong),
                    DebugMenuItem::Kh2MaxExperience => Some(DebugMenuCommand::Kh2MaxExperience),
                    _ => None,
                };
                if let Some(command) = command {
                    result.actions.push(Action::Runtime(command));
                }
                self.mode = Mode::Main;
                if matches!(
                    item,
                    DebugMenuItem::HeroSpeed
                        | DebugMenuItem::FreeCamera
                        | DebugMenuItem::StartNewDay
                        | DebugMenuItem::StopTime
                ) {
                    self.mode = Mode::Closed;
                }
                if item == DebugMenuItem::StandPositions {
                    self.stand = 0;
                    self.mode = Mode::StandPositions;
                }
                let kind = match item {
                    DebugMenuItem::BattleParameters => Some(DebugEditorKind::BattleParameters),
                    DebugMenuItem::CharacterParameters => {
                        Some(DebugEditorKind::CharacterParameters)
                    }
                    DebugMenuItem::FriendList => Some(DebugEditorKind::FriendList),
                    DebugMenuItem::EventFlags => Some(DebugEditorKind::EventFlags),
                    DebugMenuItem::EventValues => Some(DebugEditorKind::EventValues),
                    DebugMenuItem::EndBattle => Some(DebugEditorKind::BattleResult),
                    _ => None,
                };
                if let Some(kind) = kind {
                    result.actions.push(Action::Editor(kind));
                    self.mode = Mode::Editor;
                }
            }
            Mode::StandPositions => {
                if repeat & pad::LEFT != 0 {
                    self.stand = self.stand.wrapping_sub(16);
                } else if repeat & pad::RIGHT != 0 {
                    self.stand = self.stand.wrapping_add(16);
                }
                if repeat & pad::UP != 0 {
                    self.stand = self.stand.wrapping_sub(1);
                } else if repeat & pad::DOWN != 0 {
                    self.stand = self.stand.wrapping_add(1);
                }
                result
                    .actions
                    .push(Action::Runtime(DebugMenuCommand::PreviewStandPosition(
                        self.stand,
                    )));
                if edge & (pad::CROSS | pad::CIRCLE | pad::SELECT) != 0 {
                    result
                        .actions
                        .push(Action::Runtime(DebugMenuCommand::EndStandPositions {
                            restore: edge & (pad::CIRCLE | pad::SELECT) != 0,
                        }));
                    self.mode = Mode::Closed;
                }
            }
            Mode::Editor => result
                .actions
                .push(Action::EditorPad { held, edge, repeat }),
            Mode::Closed => {}
        }
        result
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugMenuRow {
    pub item: DebugMenuItem,
    pub value: String,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugMenuPage {
    pub page: u8,
    pub pages: u8,
    pub row: u8,
    pub cursor_row: u8,
    pub editing_number: bool,
    pub digits: u8,
    pub rows: Vec<DebugMenuRow>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugStandFrame {
    pub selected: u8,
    pub arrow_offset: u8,
    pub positions: Vec<Option<([f32; 3], f32)>>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugProcessingStatus {
    pub map: Option<u32>,
    pub map_location: Option<u32>,
    pub event_file: Option<i32>,
    pub event_script: Option<u32>,
    pub talk_packet: Option<u16>,
    pub field_step: Option<(u32, u32)>,
    pub time: TimeParts,
}
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DebugMenuFrame {
    pub page: Option<DebugMenuPage>,
    pub stand: Option<DebugStandFrame>,
    pub editor: Option<DebugEditorFrame>,
    pub processing: Option<DebugProcessingStatus>,
}
impl DebugMenuFrame {
    pub fn retained_bytes(&self) -> usize {
        self.page.as_ref().map_or(0, |page| {
            page.rows.len() * std::mem::size_of::<DebugMenuRow>()
                + page.rows.iter().map(|r| r.value.len()).sum::<usize>()
        }) + self.stand.as_ref().map_or(0, |s| {
            s.positions.len() * std::mem::size_of::<Option<([f32; 3], f32)>>()
        }) + self.editor.as_ref().map_or(0, |e| {
            e.texts
                .iter()
                .map(|t| {
                    std::mem::size_of_val(t)
                        + t.text.len()
                        + t.name_words.len() * 2
                        + t.native_sjis_words.len() * 2
                })
                .sum::<usize>()
                + e.rects.len() * std::mem::size_of::<crate::debug_editors::DebugEditorRect>()
        })
    }
    pub fn fold_digest(&self, fold: &mut dyn FnMut(u32)) {
        let text = |s: &str, fold: &mut dyn FnMut(u32)| {
            fold(s.len() as u32);
            for byte in s.bytes() {
                fold(byte.into());
            }
        };
        fold(self.page.is_some().into());
        if let Some(page) = &self.page {
            for word in [
                page.page.into(),
                page.pages.into(),
                page.row.into(),
                page.cursor_row.into(),
                page.editing_number.into(),
                page.digits.into(),
                page.rows.len() as u32,
            ] {
                fold(word);
            }
            for row in &page.rows {
                fold(row.item as u32);
                text(&row.value, fold);
            }
        }
        fold(self.stand.is_some().into());
        if let Some(stand) = &self.stand {
            fold(stand.selected.into());
            fold(stand.arrow_offset.into());
            for p in &stand.positions {
                fold(p.is_some().into());
                if let Some((p, yaw)) = p {
                    for v in p {
                        fold(v.to_bits());
                    }
                    fold(yaw.to_bits());
                }
            }
        }
        fold(self.editor.is_some().into());
        if let Some(editor) = &self.editor {
            fold(editor.kind as u32);
            fold(editor.texts.len() as u32);
            for t in &editor.texts {
                fold(t.x.into());
                fold(t.y.into());
                fold(t.color);
                text(&t.text, fold);
                fold(t.name_words.len() as u32);
                for &w in &t.name_words {
                    fold(w.into());
                }
                fold(t.native_name_position.is_some().into());
                if let Some(position) = t.native_name_position {
                    for v in position {
                        fold(v as u32);
                    }
                }
                fold(t.name_scale.to_bits());
                fold(t.shadow_color.is_some().into());
                fold(t.shadow_color.unwrap_or(0));
                fold(t.native_dimensions.is_some().into());
                if let Some(dimensions) = t.native_dimensions {
                    fold(dimensions[0].into());
                    fold(dimensions[1].into());
                }
                fold(t.native_sjis_words.len() as u32);
                for &word in &t.native_sjis_words {
                    fold(word.into());
                }
            }
            fold(editor.rects.len() as u32);
            for rect in &editor.rects {
                for word in [
                    rect.x as u32,
                    rect.y as u32,
                    rect.width as u32,
                    rect.height as u32,
                    rect.color,
                    rect.outline.into(),
                    rect.priority.into(),
                ] {
                    fold(word);
                }
            }
        }
        fold(self.processing.is_some().into());
        if let Some(p) = &self.processing {
            for value in [
                p.map,
                p.map_location,
                p.event_file.map(|v| v as u32),
                p.event_script,
                p.talk_packet.map(u32::from),
            ] {
                fold(value.is_some().into());
                fold(value.unwrap_or(0));
            }
            fold(p.field_step.is_some().into());
            if let Some((step, detail)) = p.field_step {
                fold(step);
                fold(detail);
            }
            for v in [
                p.time.day,
                p.time.hour,
                p.time.minute,
                p.time.second,
                p.time.frame,
            ] {
                fold(v as u32);
            }
        }
    }
}

impl World {
    /// Called before ordinary scene phases, including on opening/closing Runs.
    pub fn debug_menu_run_pad(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        pad: Ps2PadState,
        can_open: bool,
    ) -> io::Result<bool> {
        if self.debug_menu.pending_close {
            self.debug_menu.pending_close = false;
            self.debug_editor_finish_close();
            self.system_parameters = SystemParameterState::from_app_flags_177(
                self.system_parameters.app_flags_177() & !0xc0,
            );
            self.pad.edge = 0;
            self.debug_menu_refresh_processing(interpreter);
            return Ok(false);
        }
        let was_open = self.debug_menu.is_open();
        let step = self
            .debug_menu
            .run(pad, can_open, &self.debug_runtime_snapshot());
        if !was_open && self.debug_menu.is_open() {
            self.system_parameters = SystemParameterState::from_app_flags_177(
                self.system_parameters.app_flags_177() | 0xc0,
            );
        }
        for action in step.actions {
            match action {
                Action::Runtime(command) => {
                    self.apply_debug_menu_command(assets, interpreter, command)?
                }
                Action::Editor(kind) => {
                    // Battle quick exit returns to the main menu when config
                    // flag 0xDC (in battle) is clear or a result is already
                    // set.
                    if kind == DebugEditorKind::BattleResult
                        && (!interpreter.flags.get(0xDC) || self.battle.result_word != 0)
                    {
                        self.debug_menu.mode = Mode::Main;
                        continue;
                    }
                    if matches!(
                        kind,
                        DebugEditorKind::BattleParameters
                            | DebugEditorKind::CharacterParameters
                            | DebugEditorKind::FriendList
                    ) && !self.debug_editor_source_ready()
                    {
                        let source = assets.debug_editor_source()?.ok_or_else(|| {
                            io::Error::other("debug editor source tables are unavailable")
                        })?;
                        self.debug_editor_install_source(source)?;
                    }
                    if !self.debug_editor_open(kind, self.debug_menu.selected_character) {
                        return Err(io::Error::other(
                            "debug editor requires an installed live game profile",
                        ));
                    }
                }
                Action::EditorPad { held, edge, repeat } => {
                    // The editor writes a person's record itself; a battle
                    // reads a party member's record live (see
                    // battle_reflect_person_life).
                    let shared = self.debug_editor_person_prefix();
                    let closed = self.debug_editor_run_pad(interpreter, held, edge, repeat);
                    self.run_experience(assets, 0.0)?;
                    if let Some((character, before)) = shared {
                        self.battle_reflect_person_life(character, &before);
                    }
                    if closed {
                        self.debug_menu.mode = Mode::Closed;
                    }
                }
            }
        }
        if was_open && !self.debug_menu.is_open() {
            // The scene already saw cause 9 on this update. The menu's watcher
            // ends the task and unpauses before the following scene boundary.
            self.debug_menu.pending_close = true;
        }
        self.debug_menu_refresh_processing(interpreter);
        Ok(step.frozen)
    }

    /// Refresh after the script phase, immediately before a TickSnapshot is
    /// published. The game's producer exists only during field gameplay.
    pub fn debug_menu_refresh_processing(&mut self, interpreter: &Interpreter) {
        if self.field_active && self.debug_runtime_snapshot().show_processing_status {
            self.debug_menu.processing_map_location = Some(interpreter.values.global[35]);
            self.debug_menu.processing_script = search_script_slot(
                interpreter.slots(),
                SlotQuery {
                    mode: Some(1),
                    ..SlotQuery::default()
                },
                -1,
            )
            .and_then(|index| interpreter.slot(index))
            .map(|slot| slot.script_number);
        }
    }

    /// The game prints this before dispatching its field step. Capture after the
    /// script phase and before transition owners run, or on a held Sync Run.
    pub(crate) fn debug_menu_latch_field_step(&mut self) {
        self.debug_menu.processing_field_step = self.debug_processing_field_step();
    }

    pub fn debug_menu_frame(&self) -> Option<DebugMenuFrame> {
        if !self.debug_menu_enabled {
            return None;
        }
        let live = self.debug_runtime_snapshot();
        let show_processing = self.field_active
            && live.show_processing_status
            && self.system_parameters.app_flags_177() & 0x80 == 0;
        if !self.debug_menu.is_open() && !show_processing {
            return None;
        }
        let state = &self.debug_menu;
        let page =
            matches!(state.mode, Mode::Main | Mode::Number(_) | Mode::Action(_)).then(|| {
                let numeric_item = if let Mode::Number(item) = state.mode {
                    Some(item)
                } else {
                    None
                };
                let rows = DEBUG_MENU_PAGES[state.page as usize]
                    .iter()
                    .map(|&item| {
                        let number = numeric_item
                            .filter(|&current| current == item)
                            .map_or_else(|| state.draft(item, &live), |_| state.number);
                        let value = if let Some((_, _, digits)) = item.number() {
                            format!("{number:0width$}", width = digits as usize)
                        } else {
                            match item {
                                DebugMenuItem::ProcessingStatus => {
                                    if live.show_processing_status {
                                        "ON"
                                    } else {
                                        "OFF"
                                    }
                                }
                                DebugMenuItem::WalkFreely => {
                                    if live.walk_freely {
                                        "ON"
                                    } else {
                                        "OFF"
                                    }
                                }
                                DebugMenuItem::AvoidEnemies => {
                                    if live.avoid_enemies {
                                        "ON"
                                    } else {
                                        "OFF"
                                    }
                                }
                                DebugMenuItem::ShowAllFriends => {
                                    if live.show_all_friends {
                                        "ON"
                                    } else {
                                        "OFF"
                                    }
                                }
                                _ => "",
                            }
                            .to_owned()
                        };
                        DebugMenuRow { item, value }
                    })
                    .collect();
                DebugMenuPage {
                    page: state.page + 1,
                    pages: DEBUG_MENU_PAGES.len() as u8,
                    row: state.row,
                    cursor_row: if numeric_item.is_some() {
                        state.row
                    } else {
                        state.cursor_row
                    },
                    editing_number: numeric_item.is_some(),
                    digits: numeric_item
                        .and_then(DebugMenuItem::number)
                        .map_or(0, |n| n.2),
                    rows,
                }
            });
        let stand = (state.mode == Mode::StandPositions).then(|| DebugStandFrame {
            selected: state.stand,
            arrow_offset: ((self.tick() >> 3) & 3) as u8,
            positions: live.stand_positions.as_ref().map_or_else(Vec::new, |s| {
                s.poses
                    .iter()
                    .map(|p| p.as_ref().map(|p| (p.authored, p.rotation[1])))
                    .collect()
            }),
        });
        let processing = show_processing.then(|| DebugProcessingStatus {
            map: self.map.displayed,
            map_location: state.processing_map_location,
            event_file: self.script_files.loaded[usize::from(self.script_files.selected & 1)],
            event_script: state.processing_script,
            talk_packet: (self.talk.snapshot.file_slot != -1).then_some(self.talk.packet_index),
            field_step: state.processing_field_step,
            time: TimeParts::split(self.map.world_clock.current()),
        });
        Some(DebugMenuFrame {
            page,
            stand,
            editor: self.debug_editor_frame(),
            processing,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/debug_menu/tests.rs"]
mod tests;
