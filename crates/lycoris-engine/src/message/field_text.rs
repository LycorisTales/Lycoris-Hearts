//! The field's camp-style windows (overlay `step1_01`) on the shared text
//! pool.
//!
//! Every field window class is a `CCampStyleWindowBase` whose
//! `basestate_Init` (USA3178C0) calls vtable +0x20, `SettingManager`
//! (USA390120 in step1_01, the same body as step0_00's 3025A0, for every
//! field class: mission, clock, friend get, lottery, item get, money, event
//! item get, item select, event character in/out, party select, warp). It
//! makes the window's own `CCampWindowManager` (vtable +0x1C, the class's
//! `CreateManager`) once, stores the window at the manager's `+0x2A0`
//! (3901..) and sets the manager's `CCampMsgIDManager` (`+0x18`): any old
//! bits freed, 8 ids (`+0x18` = 8, one 64-bit word), first id 0x30
//! (`+0x2C`), all clear, set up (`+0x30` = 1). The window's destructor
//! (`~CCampStyleWindowBase` 317B80) clears the manager (vtable +0x10C) and
//! deletes it, which deletes every `CCampWindow` it holds
//! (`~CCampWindow` 3219A0 -> `ClearObjects` 321880: ClearMsgCache, then
//! each `CCampMsgObject`'s ClearMsg).
//!
//! The port keeps, per live window process, that bitmap and each
//! `CCampWindow` the port draws that makes `CCampMsgObject` text, and runs
//! each class's `Update` (the `GetMsgID` / setter calls, in retail order)
//! when a window appears or what it shows changes. The drawing reads the
//! published slots and dropped glyphs and leaves out what the pool refused.

use crate::message::camp_windows::{CampCardState, PersonalNames};
use crate::message::text_pool::{
    CampMsgIds, CampMsgOp, CampMsgText, CampPackets, CampTextSource, CampTextSources,
    CampWindowText, SjisToken, TextPool,
};
use crate::message::window::{WindowProcess, WindowProcessState};

/// `SettingManager` USA390120 (step1_01) / 3025A0: `+0x18` = 8.
pub const FIELD_MSG_ID_COUNT: i32 = 8;
/// `SettingManager` USA3901D4..3901E0: `+0x2C` = 0x30.
pub const FIELD_MSG_ID_BASE: i32 = 0x30;

/// The field managers' Camp message (`GetCampMsg`), message data 7, as the
/// app's camp card page reads it (`camp_windows::CAMP_MESSAGE_DATA`).
pub const FIELD_CAMP_MESSAGE: CampTextSource =
    CampTextSource::MessageData(crate::message::camp_windows::CAMP_MESSAGE_DATA);
/// `CMissionManager::GetMissionMsg` USA38FF20 (`+0x2A8`): message data 1,
/// as the app's mission drawing reads it.
pub const MISSION_MESSAGE: CampTextSource = CampTextSource::MessageData(1);
/// `CPartySelectWindowManager::GetSkillNameMsg` USA3A2BE0: the manager's
/// OtherData member 2; the party OtherData container 7 the app reads
/// (`item_window::PARTY_OTHER_DATA`, `SKILL_MESSAGE_MEMBER`).
pub const PARTY_SKILL_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 7,
    member: 2,
};

/// `GetItemMsg` (the item descriptions, OtherData member 3) as the app
/// reads them (`ItemDescriptions::load`: OtherData container 3, member 3).
pub const ITEM_DESCRIPTIONS: CampTextSource = CampTextSource::OtherData {
    container: 3,
    member: 3,
};

/// A fresh field manager's id bitmap.
#[must_use]
pub fn field_msg_ids() -> CampMsgIds {
    CampMsgIds::with(FIELD_MSG_ID_COUNT, FIELD_MSG_ID_BASE)
}

/// One `CCampWindow` of a field manager that makes text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FieldWindowKey {
    /// A camp card the window publishes (`CampCardState`), by its variant.
    Card(u8),
    /// `CItemGetWindowManager::CItemGetCard`.
    ItemGetCard,
    /// `CMissionSelectList`.
    MissionList,
    /// `CMissionDetailWindow`.
    MissionDetail,
    /// `CTakeAskWindow`.
    MissionTakeAsk,
    /// `CEndAskWindow`.
    MissionEndAsk,
    /// `CTraningMenuList`.
    TrainingList,
    /// `CDictionaryTopWindow`.
    DictionaryTop,
    /// `CDictionaryListWindow`.
    DictionaryList,
    /// `CDictionaryDetailWindow`.
    DictionaryDetail,
    /// `CEvItemGet_NewItemList` (the incoming items).
    EvNewItemList,
    /// `CEvItemGet_MyItemList` (the owned items).
    EvMyItemList,
    /// `CEvItemGetSInfo`.
    EvSInfo,
    /// `CEvItemGetComment`.
    EvComment,
    /// `CEvItemGetCaution`.
    EvCaution,
    /// `CEvLastAskWindow`.
    EvLastAsk,
    /// The warp window's world display
    /// (`CampStyleWindow::CRadiWarpMapDisp::DrawMapName` USA3A6150).
    WarpPointName,
    /// The warp window's town/castle base display
    /// (`CampStyleWindow::CRadiMapDispBase::DrawMapName` USA3A7480).
    WarpMapName,
    /// Window 13's `CPartySelectSortTypeWindow` (USA39D0B0).
    PartySortType,
    /// Window 7's list: `CPresentItemList` (USA39AE00) or `CShopItemList`
    /// (2F92E0).
    ItemList,
    /// Window 7's simple info: `CPersentSInfo` (399EB0) or `CShopSInfo`
    /// (2F81E0).
    ItemSInfo,
    /// `CShopChrParamWindow` (2F6EE0).
    ShopChrParam,
    /// A `CPresentDtlCmtWindow` (399360) / `CShopDtlCmtWindow` (2F76A0), by
    /// its serial.
    ItemDetail(u32),
    /// `CPresentAskWindow` (399BD0) / `CShopPriceAskWindow` (2F7D50).
    ItemAsk,
    /// `CPresentSelectAskWindow` (`CPresentSel2AskWindow::Update` 3994A0).
    ItemLeaveAsk,
    /// `CShopEquipAskWindow` (2F7A00).
    ShopEquipAsk,
    /// `CShopSubTotalWindow` (2F6C90).
    ShopSubTotal,
    /// `CPresentWarningWindow` (399D80), the present's or the shop's.
    ItemWarning,
}

/// One window the text step wants live, with its `Update`'s steps in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldWindowDesired {
    pub key: FieldWindowKey,
    pub ops: Vec<CampMsgOp>,
    /// Steps a per-row Draw makes after that Update without ClearMsgCache
    /// (a scrolling list's `DrawScrlItem`), run again when they change.
    pub draws: Vec<CampMsgOp>,
}

/// A live window's text and the `Update` it last ran.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldWindowState {
    pub key: FieldWindowKey,
    pub ops: Vec<CampMsgOp>,
    #[serde(default)]
    pub draws: Vec<CampMsgOp>,
    pub window: CampWindowText,
    /// Objects whose text the engine resolved (the drawing applies the
    /// pool's answer only to these).
    pub published: Vec<u8>,
}

/// One field window process's manager: its id bitmap and its windows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldManagerText {
    /// The window process id and the tick it opened (its identity).
    pub window: u32,
    pub opened_tick: u64,
    pub ids: CampMsgIds,
    /// Live windows in the order they were added to the manager.
    pub windows: Vec<FieldWindowState>,
}

impl Default for FieldManagerText {
    fn default() -> Self {
        Self {
            window: 0,
            opened_tick: 0,
            ids: field_msg_ids(),
            windows: Vec::new(),
        }
    }
}

impl FieldManagerText {
    /// Every window going at once (the manager's destruction).
    fn release_all(&mut self, pool: &mut TextPool) {
        for mut state in std::mem::take(&mut self.windows) {
            state.window.release(&mut self.ids, pool);
        }
    }

    /// Deleted windows release; each wanted window runs its `Update` when it
    /// is new (the manager's Add -> Init -> Update) or when what it shows
    /// changed (the class's Update callers), in the order given.
    fn apply(
        &mut self,
        desired: &[FieldWindowDesired],
        sources: &CampTextSources,
        pool: &mut TextPool,
    ) {
        let mut index = 0;
        while index < self.windows.len() {
            if desired
                .iter()
                .any(|want| want.key == self.windows[index].key)
            {
                index += 1;
            } else {
                let mut state = self.windows.remove(index);
                state.window.release(&mut self.ids, pool);
            }
        }
        for want in desired {
            let all = || [want.ops.as_slice(), want.draws.as_slice()].concat();
            if let Some(state) = self.windows.iter_mut().find(|state| state.key == want.key) {
                if state.ops != want.ops {
                    state.window.update(&want.ops, sources, &mut self.ids, pool);
                    state
                        .window
                        .run_steps(&want.draws, sources, &mut self.ids, pool);
                } else if state.draws != want.draws {
                    state
                        .window
                        .run_steps(&want.draws, sources, &mut self.ids, pool);
                } else {
                    continue;
                }
                state.ops = want.ops.clone();
                state.draws = want.draws.clone();
                // An object no step of this Update touches keeps its message
                // (ClearMsgCache frees ids only), so it stays published.
                let steps = all();
                let mut next = published(&steps, sources);
                for object in &state.published {
                    if !touched(&steps).contains(object) && !next.contains(object) {
                        next.push(*object);
                    }
                }
                state.published = next;
                continue;
            }
            let mut window = CampWindowText::new(0);
            window.update(&want.ops, sources, &mut self.ids, pool);
            window.run_steps(&want.draws, sources, &mut self.ids, pool);
            self.windows.push(FieldWindowState {
                key: want.key,
                ops: want.ops.clone(),
                draws: want.draws.clone(),
                window,
                published: published(&all(), sources),
            });
        }
    }
}

/// The message objects a list of steps sets or clears.
fn touched(ops: &[CampMsgOp]) -> Vec<u8> {
    ops.iter()
        .filter_map(|op| match op {
            CampMsgOp::Id { .. } => None,
            CampMsgOp::Words { object, .. }
            | CampMsgOp::Packet { object, .. }
            | CampMsgOp::Clear { object }
            | CampMsgOp::Questions { object, .. }
            | CampMsgOp::ItemName { object, .. }
            | CampMsgOp::Sjis { object, .. } => Some(*object),
        })
        .collect()
}

/// The objects whose last step the engine could resolve: a name it holds,
/// a loaded file, an item name it read, a ClearMsg or an SJIS text.
fn published(ops: &[CampMsgOp], sources: &CampTextSources) -> Vec<u8> {
    let mut objects: Vec<(u8, bool)> = Vec::new();
    for op in ops {
        let (object, known) = match op {
            CampMsgOp::Id { .. } => continue,
            CampMsgOp::Words { object, words, .. } => (*object, words.is_some()),
            CampMsgOp::Packet { object, source, .. } => {
                (*object, sources.files.contains_key(source))
            }
            CampMsgOp::Clear { object } => (*object, true),
            CampMsgOp::Questions { object, .. } => (*object, sources.question.is_some()),
            CampMsgOp::ItemName { object, item, .. } => {
                (*object, *item == 0 || sources.item_names.contains_key(item))
            }
            CampMsgOp::Sjis { object, .. } => (*object, true),
        };
        match objects.iter_mut().find(|(held, _)| *held == object) {
            Some(entry) => entry.1 = known,
            None => objects.push((object, known)),
        }
    }
    objects
        .into_iter()
        .filter_map(|(object, known)| known.then_some(object))
        .collect()
}

/// The field windows' message bookkeeping, per live window process.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldText {
    pub managers: Vec<FieldManagerText>,
    /// The message files the port has loaded for the field windows (filled
    /// between the window Runs and the text step; a restored state reloads
    /// them).
    #[serde(skip)]
    pub sources: CampTextSources,
    /// Sources and item names a provider could not give (not asked again).
    #[serde(skip)]
    pub missing: std::collections::BTreeSet<CampTextSource>,
    #[serde(skip)]
    pub missing_items: std::collections::BTreeSet<u16>,
    /// The font's glyph words for the full-width digits 0..9 (SJIS 0x824F +
    /// digit), for `NumberToWideText` + `SetSJISMsg`.
    #[serde(skip)]
    pub digits: [Option<u16>; 10],
}

impl FieldText {
    /// The text step for every live field window process, in list order:
    /// a manager whose process is gone releases its windows (the window's
    /// destructor), a new process gets its bitmap (`SettingManager`), and
    /// each process's windows run their Updates.
    pub fn apply(&mut self, live: &[(u32, u64, Vec<FieldWindowDesired>)], pool: &mut TextPool) {
        let mut index = 0;
        while index < self.managers.len() {
            let manager = &self.managers[index];
            if live
                .iter()
                .any(|(window, tick, _)| *window == manager.window && *tick == manager.opened_tick)
            {
                index += 1;
            } else {
                let mut manager = self.managers.remove(index);
                manager.release_all(pool);
            }
        }
        for (window, tick, desired) in live {
            let at = match self
                .managers
                .iter()
                .position(|manager| manager.window == *window && manager.opened_tick == *tick)
            {
                Some(at) => at,
                None => {
                    if desired.is_empty() {
                        continue;
                    }
                    self.managers.push(FieldManagerText {
                        window: *window,
                        opened_tick: *tick,
                        ..FieldManagerText::default()
                    });
                    self.managers.len() - 1
                }
            };
            self.managers[at].apply(desired, &self.sources, pool);
        }
    }

    /// What the drawing reads.
    #[must_use]
    pub fn snapshot(&self) -> FieldTextSnapshot {
        let mut windows = Vec::new();
        for manager in &self.managers {
            for state in &manager.windows {
                windows.push(FieldWindowTextView {
                    window: manager.window,
                    key: state.key,
                    objects: state
                        .published
                        .iter()
                        .map(|object| (*object, state.window.message(usize::from(*object))))
                        .collect(),
                });
            }
        }
        FieldTextSnapshot { windows }
    }

    /// The training event's packets as a Camp message file (`GetTrainingMsg`).
    pub fn set_training_packets(
        &mut self,
        packets: &std::collections::BTreeMap<u16, crate::message::MessageAsset>,
    ) {
        if packets.is_empty() {
            self.sources.files.remove(&CampTextSource::TrainingEvent);
            return;
        }
        let count = packets
            .keys()
            .max()
            .map_or(0, |last| usize::from(*last) + 1);
        let mut file = CampPackets {
            packets: vec![None; count],
        };
        for (id, asset) in packets {
            file.packets[usize::from(*id)] = Some(asset.packet.clone());
        }
        let changed = self
            .sources
            .files
            .get(&CampTextSource::TrainingEvent)
            .is_none_or(|held| **held != file);
        if changed {
            self.sources
                .files
                .insert(CampTextSource::TrainingEvent, std::sync::Arc::new(file));
        }
    }
}

/// One live field window's published text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldWindowTextView {
    pub window: u32,
    pub key: FieldWindowKey,
    pub objects: Vec<(u8, CampMsgText)>,
}

/// The field windows' text as a Run publishes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FieldTextSnapshot {
    pub windows: Vec<FieldWindowTextView>,
}

impl FieldTextSnapshot {
    /// The pool's answer for object `object` of window process `window`'s
    /// `key` window, when the engine resolved that text; `None` leaves the
    /// drawing to its own reading.
    #[must_use]
    pub fn message(&self, window: u32, key: FieldWindowKey, object: u8) -> Option<&CampMsgText> {
        self.windows
            .iter()
            .find(|view| view.window == window && view.key == key)?
            .objects
            .iter()
            .find(|(held, _)| *held == object)
            .map(|(_, text)| text)
    }

    /// [`Self::message`] for a key only one window class uses (every key
    /// but [`FieldWindowKey::Card`]), whatever its process id.
    #[must_use]
    pub fn find(&self, key: FieldWindowKey, object: u8) -> Option<&CampMsgText> {
        self.windows
            .iter()
            .find(|view| view.key == key)?
            .objects
            .iter()
            .find(|(held, _)| *held == object)
            .map(|(_, text)| text)
    }
}

fn camp(object: u8, index: u8, packet: u16) -> CampMsgOp {
    packet_op(object, index, FIELD_CAMP_MESSAGE, packet)
}

fn packet_op(object: u8, index: u8, source: CampTextSource, packet: u16) -> CampMsgOp {
    CampMsgOp::Packet {
        object,
        index,
        source,
        packet,
    }
}

/// `SetCharaName` USA3238D0 for characters 1..0x130: the live personal
/// record's words (323A58..323A88, at most 16); none -> no message.
fn chara_name(object: u8, index: u8, names: &PersonalNames, character: u16) -> CampMsgOp {
    CampMsgOp::Words {
        object,
        index,
        words: names.words(character).map(<[u16]>::to_vec),
        limit: 16,
    }
}

/// Each camp card's `Update`, by window id and variant.
fn card_ops(card: &CampCardState, names: &PersonalNames) -> Option<Vec<CampMsgOp>> {
    use crate::message::camp_windows as law;
    let ops = match (card.window, card.variant) {
        // CEvItemGetCard::Update USA394BE0: object 5 GetMsgID(0) SetItemMsg
        // (item +0xDC, type 0 -> SetItemMsg2, 324378..324388), object 6
        // GetMsgID(1) SetCampMsg 0x17 (394C74).
        (24, 0) => vec![
            CampMsgOp::ItemName {
                object: 5,
                index: 0,
                item: card.item,
            },
            camp(6, 1, 0x17),
        ],
        // CFrendGetCard::Update USA3914A0: object 3 GetMsgID(0) SetCharaName
        // (+0x3C), object 4 GetMsgID(1) SetCampMsg 0x3E.
        (23, 0) => vec![chara_name(3, 0, names, card.character), camp(4, 1, 0x3E)],
        // CEventChrInOutCmt::Update USA39D3D0 on +0xD4: 0 -> object 3
        // GetMsgID(0) SetCampMsg 0x2C, object 4 ClearMsg; 1/2 -> object 3
        // GetMsgID(0) SetCharaName(+0xD0), object 4 GetMsgID(0) SetCampMsg
        // 0x2D/0x2E; 3 -> object 3 GetMsgID(0) SetCampMsg(+0xD0), object 4
        // ClearMsg.
        (20, 0) => vec![camp(3, 0, 0x2C), CampMsgOp::Clear { object: 4 }],
        (20, 1) => vec![chara_name(3, 0, names, card.character), camp(4, 0, 0x2D)],
        (20, 2) => vec![chara_name(3, 0, names, card.character), camp(4, 0, 0x2E)],
        (20, 3) => vec![
            camp(3, 0, card.breakup_packet),
            CampMsgOp::Clear { object: 4 },
        ],
        // CPartySelectList::Update USA39F920: object 0x1A GetMsgID(1)
        // SetCampMsg 0x1B; then DrawItem 39F9B0 for rows 0..9 (object 3 +
        // row, index first + row): a candidate -> GetMsgID(0) SetCharaName;
        // none at index 0 -> GetMsgID(2) SetCampMsg 0x38; none elsewhere ->
        // ClearMsg.
        (13, law::PARTY_SELECT_FRIENDS_VARIANT) => {
            let mut ops = vec![camp(0x1A, 1, 0x1B)];
            for row in 0..law::PARTY_SELECT_ROWS as u8 {
                let object = law::PARTY_SELECT_FIRST_ROW + row;
                let candidate = (row < card.selector_candidate_len)
                    .then(|| card.selector_candidates[usize::from(row)]);
                match candidate {
                    Some(character) if character != 0 => {
                        ops.push(chara_name(object, 0, names, character));
                    }
                    Some(_) if card.friend_first + u16::from(row) == 0 => {
                        ops.push(camp(object, 2, 0x38));
                    }
                    _ => ops.push(CampMsgOp::Clear { object }),
                }
            }
            ops
        }
        // CPartyNowListWindow::Update USA39EF20: object 4 GetMsgID(1)
        // SetCampMsg 0x1F; rows 0..3 (object 5 + row): a member -> GetMsgID(0)
        // SetCharaName, none -> ClearMsg; then the manager's vtable +0x1B8
        // (the event manager answers set): clear -> object 0xD GetMsgID(1)
        // SetCampMsg 0x39, set -> ClearMsg (39F170..39F1E0).
        (13, law::PARTY_SELECT_CURRENT_PARTY_VARIANT) | (20, law::PARTY_LIST_VARIANT) => {
            let mut ops = vec![camp(4, 1, 0x1F)];
            let party = card.party();
            for row in 0..law::PARTY_LIST_ROWS {
                let object = law::PARTY_LIST_FIRST_ROW + row;
                match party
                    .get(usize::from(row))
                    .copied()
                    .filter(|member| *member != 0)
                {
                    Some(member) => ops.push(chara_name(object, 0, names, member)),
                    None => ops.push(CampMsgOp::Clear { object }),
                }
            }
            if card.window == 13 {
                ops.push(camp(0xD, 1, 0x39));
            } else {
                ops.push(CampMsgOp::Clear { object: 0xD });
            }
            ops
        }
        // CPartyChrParamWindow::Update USA39DB10: objects 0x14..0x17
        // GetMsgID(0) SetCampMsg 0x11..0x14; no character or no personal
        // record -> objects 3 and 0xB ClearMsg (list 3B5540); else object 3
        // GetMsgID(1) SetCharaName (39E034), object 0xB GetMsgID(2)
        // SetSkillNameMsg(+0x58) (39E234: 1..0x27 -> packet skill - 1, else
        // ClearMsg, 323650).
        (13 | 20, law::PARTY_SELECT_INFO_VARIANT) | (20, law::CHR_SELECT_JOINER_INFO_VARIANT) => {
            let mut ops = vec![
                camp(0x14, 0, 0x11),
                camp(0x15, 0, 0x12),
                camp(0x16, 0, 0x13),
                camp(0x17, 0, 0x14),
            ];
            match card.info.filter(|info| info.character != 0) {
                Some(info) => {
                    ops.push(chara_name(3, 1, names, info.character));
                    if (1..=0x27).contains(&info.skill) {
                        ops.push(packet_op(0xB, 2, PARTY_SKILL_NAMES, info.skill - 1));
                    } else {
                        ops.push(CampMsgOp::Id { index: 2 });
                        ops.push(CampMsgOp::Clear { object: 0xB });
                    }
                }
                None => {
                    ops.push(CampMsgOp::Clear { object: 3 });
                    ops.push(CampMsgOp::Clear { object: 0xB });
                }
            }
            ops
        }
        // CPartyDropAskWindow::Update USA39D8A0: object 4 GetMsgID(0)
        // SetCampMsg 0x1C when +0xE8 is set, else 0x37 (39D8BC..39D8C8);
        // +0xE8 is the manager's IsChrInOutWindow (stored at creation,
        // 39EAE8): 1 for window 20 (3A2BD0), 0 for window 13 (39ED80).
        // Objects 5/6 GetMsgID(0) 0x1D/0x1E.
        (13 | 20, law::PARTY_SELECT_CONFIRM_VARIANT) => {
            let question = if card.window == 20 { 0x1C } else { 0x37 };
            vec![camp(4, 0, question), camp(5, 0, 0x1D), camp(6, 0, 0x1E)]
        }
        // The money card (SetNumber only) and the party arrow make no text.
        _ => return None,
    };
    Some(ops)
}

/// The friend dictionary's Camp message: message data 5, as the app's
/// dictionary page reads its labels.
pub const DICTIONARY_MESSAGE: CampTextSource = CampTextSource::MessageData(5);
/// `GetFrendProfileMsg` (vtable +0x68): message data 60, as the app's
/// dictionary page reads the profiles.
pub const DICTIONARY_PROFILES: CampTextSource = CampTextSource::MessageData(60);

/// The friend dictionary's windows (window 22's
/// `CFrendDictionaryWindowManager`), from the port's views: the live phase
/// and the one playing its exit.
fn dictionary_windows(
    state: &crate::message::friend_dictionary_window::FriendDictionarySnapshot,
    names: &PersonalNames,
) -> Vec<FieldWindowDesired> {
    use crate::message::friend_dictionary_window::DictionaryPhase;
    let mut out: Vec<FieldWindowDesired> = Vec::new();
    if matches!(
        state.phase,
        DictionaryPhase::WaitingFrame | DictionaryPhase::Loading | DictionaryPhase::Complete
    ) {
        return out;
    }
    let label =
        |object: u8, index: u8, packet: u16| packet_op(object, index, DICTIONARY_MESSAGE, packet);
    let views = [
        (state.phase != DictionaryPhase::Exiting).then_some((
            state.phase,
            state.selected_character,
            false,
        )),
        state
            .outgoing_phase
            .map(|phase| (phase, state.outgoing_character, true)),
    ];
    for (phase, character, departing) in views.into_iter().flatten() {
        match phase {
            DictionaryPhase::Entering | DictionaryPhase::List => {
                if !out
                    .iter()
                    .any(|want| want.key == FieldWindowKey::DictionaryTop)
                {
                    // CDictionaryTopWindow::Update USA3AAE70: object 3
                    // GetMsgID(0) SetCampMsg 0x2E (object 2 is a number).
                    out.push(FieldWindowDesired {
                        key: FieldWindowKey::DictionaryTop,
                        ops: vec![label(3, 0, 0x2E)],
                        draws: Vec::new(),
                    });
                }
                if out
                    .iter()
                    .any(|want| want.key == FieldWindowKey::DictionaryList)
                {
                    continue;
                }
                // CDictionaryListWindow::Update USA3A9A30: object 4
                // GetMsgID(0) SetCampMsg 0x2F; object 5 GetMsgID(0)
                // SetCampMsg table 3B5750[+0x1144] (0x33, 0x34) and
                // ChangeCenter; DrawItem 3A9BA0 for the visible rows (text
                // object 8 + row): no record -> ClearMsg; a character not
                // 0xFE -> GetMsgID(1) SetCharaName and, unmet (+2 == 0),
                // GetMsgID(2) ChangeQuestions; else GetMsgID(3) SetCampMsg
                // 0x35.
                let mut ops = vec![
                    label(4, 0, 0x2F),
                    label(5, 0, if state.sort_mode == 0 { 0x33 } else { 0x34 }),
                ];
                for row in 0..10u8 {
                    let object = 8 + row;
                    match state.rows.get(state.first + usize::from(row)) {
                        None => ops.push(CampMsgOp::Clear { object }),
                        Some(entry) if entry.character != 0 && entry.state != 0xFE => {
                            ops.push(chara_name(object, 1, names, entry.character));
                            if entry.state == 0 {
                                ops.push(CampMsgOp::Questions { object, index: 2 });
                            }
                        }
                        Some(_) => ops.push(label(object, 3, 0x35)),
                    }
                }
                out.push(FieldWindowDesired {
                    key: FieldWindowKey::DictionaryList,
                    ops,
                    draws: Vec::new(),
                });
            }
            DictionaryPhase::Detail => {
                if out
                    .iter()
                    .any(|want| want.key == FieldWindowKey::DictionaryDetail)
                {
                    continue;
                }
                // CDictionaryDetailWindow::Update USA3AA740: objects 1/2/3
                // GetMsgID(0) SetCampMsg 0x30..0x32; object 4 GetMsgID(1)
                // SetCharaName; objects 5/6/7 GetMsgID(2)
                // SetFrendProfileMsg(character, 0..2) (323250: character 0
                // or part >= 3 -> ClearMsg; else packet 3 * character +
                // part); object 7 ChangeLinesPitch 0x1C.
                let character = character.unwrap_or(0);
                let mut ops = vec![label(1, 0, 0x30), label(2, 0, 0x31), label(3, 0, 0x32)];
                ops.push(chara_name(4, 1, names, character));
                for part in 0..3u8 {
                    if character == 0 {
                        ops.push(CampMsgOp::Id { index: 2 });
                        ops.push(CampMsgOp::Clear { object: 5 + part });
                    } else {
                        ops.push(packet_op(
                            5 + part,
                            2,
                            DICTIONARY_PROFILES,
                            character.wrapping_mul(3).wrapping_add(u16::from(part)),
                        ));
                    }
                }
                // ClearChangeMsg 3AA680 (Work 3AA198): CCampWindow::Update
                // (ClearMsgCache: every id freed, the slots kept), ClearMsg on
                // objects 4..7, ClearNumber on 0xB, `+0xEA` = 2; objects 1..3
                // keep their messages until the Run's Update (+0xEA) sets the
                // next character. Run as its own Update whose only steps are
                // those ClearMsgs.
                if state.detail_message_hidden && !departing {
                    ops = (4..=7).map(|object| CampMsgOp::Clear { object }).collect();
                }
                out.push(FieldWindowDesired {
                    key: FieldWindowKey::DictionaryDetail,
                    ops,
                    draws: Vec::new(),
                });
            }
            _ => {}
        }
    }
    out
}

/// The event item replacement's windows (window 24's
/// `CEvItemGetWindowManager`, the port's `event_item_replace::Replacement`).
fn event_item_windows(
    state: &crate::message::event_item_replace::Replacement,
) -> Vec<FieldWindowDesired> {
    use crate::message::event_item_replace::Phase;
    let mut out = Vec::new();
    // CEvItemGet_NewItemList::Update USA395970: object 3 GetMsgID(0)
    // SetCampMsg 0x43; object 0xA GetMsgID(0) SetCampMsg 0x39 (colour from
    // IsCanEnd); rows 0..4: SetItemNameAndIcon (324020) on object 5 + row
    // with GetMsgID(1), the item for a row below the count (+0x5F8), item
    // 0 (icon off, ClearMsg) past it (395B50..395B98).
    let mut ops = vec![camp(3, 0, 0x43), camp(0xA, 0, 0x39)];
    for row in 0..5u8 {
        let item = (row < state.incoming_len)
            .then(|| state.incoming[usize::from(row)].0)
            .unwrap_or(0);
        ops.push(CampMsgOp::ItemName {
            object: 5 + row,
            index: 1,
            item,
        });
    }
    out.push(FieldWindowDesired {
        key: FieldWindowKey::EvNewItemList,
        ops,
        draws: Vec::new(),
    });
    // CEvItemGet_MyItemList::Update USA396770: object 0x31 GetMsgID(1)
    // SetCampMsg 0x42; DrawItem 396810 for rows 0..7 (text 0xC + row,
    // index first + row): an item -> GetMsgID(0) SetItemNameAndIcon(item),
    // none -> item 0. A scroll runs DrawScrlItem 3966A0 -> DrawItem(0x14,
    // 0xB, 0x26, 0x2F, index) for the arriving row, no Update.
    let owned_row = |object: u8, index: usize| CampMsgOp::ItemName {
        object,
        index: 0,
        item: (index < usize::from(state.owned_len))
            .then(|| state.owned.get(index).map_or(0, |row| row.item))
            .unwrap_or(0),
    };
    let first = usize::from(state.scroll_from.unwrap_or(state.owned_first));
    let mut ops = vec![camp(0x31, 1, 0x42)];
    for row in 0..8u8 {
        ops.push(owned_row(0xC + row, first + usize::from(row)));
    }
    let draws = match state.scroll_from {
        Some(old) => {
            let index = if state.owned_first > old {
                usize::from(old) + 8
            } else {
                usize::from(state.owned_first)
            };
            vec![owned_row(0x14, index)]
        }
        None => Vec::new(),
    };
    out.push(FieldWindowDesired {
        key: FieldWindowKey::EvMyItemList,
        ops,
        draws,
    });
    // CEvItemGetSInfo::Update USA3945B0: +0xD0 set -> object 3 GetMsgID(0)
    // SetItemMsg(item, type 1 -> GetItemMsg, the manager's OtherData member
    // 3, 39C5B0) and ChangeLinesPitch 0x1C; clear -> ClearMsg.
    let item = if state.phase == Phase::Owned {
        (state.owned_len > 0)
            .then(|| {
                state
                    .owned
                    .get(usize::from(state.owned_cursor))
                    .map(|row| row.item)
            })
            .flatten()
    } else {
        (state.incoming_cursor < state.incoming_len)
            .then(|| state.incoming[usize::from(state.incoming_cursor)].0)
    }
    .unwrap_or(0);
    out.push(FieldWindowDesired {
        key: FieldWindowKey::EvSInfo,
        ops: if item == 0 {
            vec![CampMsgOp::Clear { object: 3 }]
        } else {
            vec![packet_op(3, 0, ITEM_DESCRIPTIONS, item)]
        },
        draws: Vec::new(),
    });
    // CEvItemGetComment::Update USA3946A0: object 3 GetMsgID(0) SetCampMsg
    // 0x44.
    out.push(FieldWindowDesired {
        key: FieldWindowKey::EvComment,
        ops: vec![camp(3, 0, 0x44)],
        draws: Vec::new(),
    });
    // CEvItemGetCaution::Update USA394760: object 3 GetMsgID(0) 0x45.
    if state.caution().is_some() {
        out.push(FieldWindowDesired {
            key: FieldWindowKey::EvCaution,
            ops: vec![camp(3, 0, 0x45)],
            draws: Vec::new(),
        });
    }
    // CEvLastAskWindow::Update USA3943F0: objects 3/5/6 GetMsgID(0)
    // SetCampMsg 0x46/0x1D/0x1E.
    if state.phase == Phase::ConfirmLeave || state.confirm_closing {
        out.push(FieldWindowDesired {
            key: FieldWindowKey::EvLastAsk,
            ops: vec![camp(3, 0, 0x46), camp(5, 0, 0x1D), camp(6, 0, 0x1E)],
            draws: Vec::new(),
        });
    }
    out
}

/// `GetItemDInfoMsg` of the present and shop managers
/// (`CPresentWindowManagerBase` USA39C7A0, `CShopWindowBase` 2FD0A0): member
/// 2 of their `CPresentOtherData`, whose GetOtherDataID answers 3 (39C100,
/// 2FC430).
pub const ITEM_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 3,
    member: 2,
};

/// `CPresentWindowManagerBase::UpdateItemData` USA39B660's `+0x438` word for
/// list index `index`: window type 6's first row (the "stop" entry, item 0)
/// stores 0x001A0019 (39B7A0..39B7B8), every other row its possession index
/// (39B850). Only the rows below the count are written.
fn present_label_word(
    state: &crate::message::item_select_window::ItemSelectSnapshot,
    index: usize,
) -> u32 {
    if state.subtype == 6 && index == 0 {
        return 0x001A_0019;
    }
    state.rows.get(index).map_or(0, |row| row.source_slot)
}

/// `SetItemMsg(item, 2)` USA324340 for a detail window: item 0 -> ClearMsg
/// after the GetMsgID (3243F0..324408); else SetRmfMsg on GetItemDInfoMsg.
fn item_details(object: u8, index: u8, item: u16) -> Vec<CampMsgOp> {
    if item == 0 {
        vec![CampMsgOp::Id { index }, CampMsgOp::Clear { object }]
    } else {
        vec![packet_op(object, index, ITEM_DETAILS, item)]
    }
}

/// Window 7's windows (`CItemSelectWindow::CreateManager` USA39BF00: types
/// 0..7 a `CPresentWindowManagerBase`, 8/9 a `CShopWindowBase`).
fn item_select_windows(
    state: &crate::message::item_select_window::ItemSelectSnapshot,
) -> Vec<FieldWindowDesired> {
    use crate::message::item_select_window::{
        ItemSelectFocus, ItemSelectKind, ItemSelectPhase, VISIBLE_ROWS,
    };
    let mut out = Vec::new();
    if matches!(
        state.phase,
        ItemSelectPhase::WaitingParameter | ItemSelectPhase::Finished
    ) || state.kind == ItemSelectKind::Invalid
    {
        return out;
    }
    let shop = state.kind == ItemSelectKind::Shop;
    let window = |key: FieldWindowKey, ops: Vec<CampMsgOp>| FieldWindowDesired {
        key,
        ops,
        draws: Vec::new(),
    };
    // The list (created first: CreateListWindow 39B4E8 / CreateShopWindow
    // 2FB420).
    let mut ops = Vec::new();
    if shop {
        // CShopItemList::Update 2F92E0: objects 0x43/0x44/0x45 GetMsgID(1)
        // SetCampMsg 0x3D (a sale, +0x350 == 9) or 0x3A, then 0x3B, 0x3C;
        // DrawItemData 2F9430 for rows 0..7 (index top + row): past the count
        // (+0xDAC) SetItemNameAndIcon(item 0) on object 0xC + row, else the
        // row's item, both with GetMsgID(0).
        ops.push(camp(0x43, 1, if state.subtype == 9 { 0x3D } else { 0x3A }));
        ops.push(camp(0x44, 1, 0x3B));
        ops.push(camp(0x45, 1, 0x3C));
        for row in 0..VISIBLE_ROWS as u8 {
            let item = state
                .rows
                .get(state.first + usize::from(row))
                .map_or(0, |entry| entry.item);
            ops.push(CampMsgOp::ItemName {
                object: 0xC + row,
                index: 0,
                item,
            });
        }
    } else {
        // CPresentItemList::Update 39AE00: object 0x28 GetMsgID(1) SetCampMsg
        // by window type (jump table 3C04E0: 9, 0xA, 7, 8, 0xB, 0xC, 0xD, 6);
        // rows 0..7 (index top + row): past the count (+0xEC) ->
        // SetItemNameAndIcon(item 0); an item 0 row -> item 0, then
        // GetMsgID(1) SetCampMsg(low half of +0x438[row], indexed by the
        // screen row, 39AFE8..39B004); else SetItemNameAndIcon(item), all
        // with GetMsgID(0) on object 0xC + row.
        const HEADERS: [u16; 8] = [9, 0xA, 7, 8, 0xB, 0xC, 0xD, 6];
        match HEADERS.get(usize::from(state.subtype)) {
            Some(packet) => ops.push(camp(0x28, 1, *packet)),
            None => ops.push(CampMsgOp::Id { index: 1 }),
        }
        for row in 0..VISIBLE_ROWS as u8 {
            let object = 0xC + row;
            match state.rows.get(state.first + usize::from(row)) {
                Some(entry) if entry.item == 0 => {
                    ops.push(CampMsgOp::ItemName {
                        object,
                        index: 0,
                        item: 0,
                    });
                    let label = present_label_word(state, usize::from(row)) & 0xFFFF;
                    ops.push(camp(object, 1, label as u16));
                }
                entry => ops.push(CampMsgOp::ItemName {
                    object,
                    index: 0,
                    item: entry.map_or(0, |entry| entry.item),
                }),
            }
        }
    }
    out.push(window(FieldWindowKey::ItemList, ops));
    // The simple info (made second) runs Update on every SetSelectItemIndex.
    let cursor_item = state.rows.get(state.cursor).map(|entry| entry.item);
    let sinfo = if shop {
        // CShopItemList::SetSelectItemIndex 2F9180: +0xD0 = the row's item;
        // CShopSInfo::Update 2F81E0: object 3 GetMsgID(0) SetItemMsg(+0xD0,
        // 1) (item 0 -> ClearMsg).
        match cursor_item.unwrap_or(0) {
            0 => vec![CampMsgOp::Id { index: 0 }, CampMsgOp::Clear { object: 3 }],
            item => vec![packet_op(3, 0, ITEM_DESCRIPTIONS, item)],
        }
    } else {
        // CPresentItemList::SetSelectItemIndex 39ACF0: past the count ->
        // +0xD0 0, +0xD4 0; an item -> +0xD0 item, +0xD4 0; item 0 -> +0xD0
        // the high half of +0x438[index], +0xD4 1. CPersentSInfo::Update
        // 399EB0: +0xD4 -> object 3 GetMsgID(0) SetCampMsg(+0xD0); else an
        // item -> GetMsgID(0) SetItemMsg(item, 1); else ClearMsg.
        match cursor_item {
            None => vec![CampMsgOp::Clear { object: 3 }],
            Some(0) => vec![camp(
                3,
                0,
                (present_label_word(state, state.cursor) >> 16) as u16,
            )],
            Some(item) => vec![packet_op(3, 0, ITEM_DESCRIPTIONS, item)],
        }
    };
    // CShopWindowBase::SwitchParamWindow 2FA360 swaps the CShopSInfo and
    // the CShopChrParamWindow; the replaced one plays its exit.
    let param_live = |panel: Option<crate::message::item_select_window::ShopPanel>| {
        panel.is_some_and(|panel| panel.param)
    };
    let sinfo_live =
        !shop || !param_live(state.panel) || state.panel_exit.is_some_and(|panel| !panel.param);
    if sinfo_live {
        out.push(window(FieldWindowKey::ItemSInfo, sinfo));
    }
    if shop && (param_live(state.panel) || param_live(state.panel_exit)) {
        // CShopChrParamWindow::Update 2F6EE0: with the customer's records
        // (else it returns at 2F6F84 / 2F70B0) objects 5..8 GetMsgID(1)
        // SetCampMsg 0x11..0x14; the rest are numbers and a gauge.
        let ops = if state.param_facts.is_some() {
            vec![
                camp(5, 1, 0x11),
                camp(6, 1, 0x12),
                camp(7, 1, 0x13),
                camp(8, 1, 0x14),
            ]
        } else {
            Vec::new()
        };
        out.push(window(FieldWindowKey::ShopChrParam, ops));
    }
    // CPresentDtlCmtWindow::Update 399360 / CShopDtlCmtWindow::Update
    // 2F76A0: object 3 GetMsgID(0) SetItemMsg(+0xE8, 0) (the name), object 5
    // GetMsgID(1) SetItemMsg(+0xE8, 2) (the details).
    for detail in [state.detail_exit_older, state.detail_exit, state.detail]
        .into_iter()
        .flatten()
    {
        let mut ops = vec![CampMsgOp::ItemName {
            object: 3,
            index: 0,
            item: detail.item,
        }];
        ops.extend(item_details(5, 1, detail.item));
        out.push(window(FieldWindowKey::ItemDetail(detail.serial), ops));
    }
    let live = |focus: ItemSelectFocus| state.focus == focus || state.outgoing_focus == Some(focus);
    if shop
        && (matches!(
            state.focus,
            ItemSelectFocus::Quantity | ItemSelectFocus::Confirm
        ) || state
            .outgoing_values
            .is_some_and(|values| values.closing_quantity))
    {
        // CShopSubTotalWindow::Update 2F6C90: objects 5/8 GetMsgID(0)
        // SetCampMsg 0x15/0x16 (the count window, CItemCountWindowBase::
        // Update 31B2A0, only sets a number).
        out.push(window(
            FieldWindowKey::ShopSubTotal,
            vec![camp(5, 0, 0x15), camp(8, 0, 0x16)],
        ));
    }
    if live(ItemSelectFocus::Confirm) {
        // CShopPriceAskWindow::Update 2F7D50: objects 4/5/6 GetMsgID(0)
        // SetCampMsg 3/4/5. CPresentAskWindow::Update 399BD0: objects 3/5/6
        // GetMsgID(0) SetCampMsg 0/1/2.
        let ops = if shop {
            vec![camp(4, 0, 3), camp(5, 0, 4), camp(6, 0, 5)]
        } else {
            vec![camp(3, 0, 0), camp(5, 0, 1), camp(6, 0, 2)]
        };
        out.push(window(FieldWindowKey::ItemAsk, ops));
    }
    if !shop && live(ItemSelectFocus::Leave) {
        // CPresentSel2AskWindow::Update 3994A0: window type 7 -> 0xE/0xF/
        // 0x10 on objects 3/5/6, any other type packet 0 on all three.
        let (a, b, c) = if state.subtype == 7 {
            (0xE, 0xF, 0x10)
        } else {
            (0, 0, 0)
        };
        out.push(window(
            FieldWindowKey::ItemLeaveAsk,
            vec![camp(3, 0, a), camp(5, 0, b), camp(6, 0, c)],
        ));
    }
    if shop && live(ItemSelectFocus::Equip) {
        // CShopEquipAskWindow::Update 2F7A00: objects 4/5/6 GetMsgID(0)
        // SetCampMsg 0x3F/0x40/0x41.
        out.push(window(
            FieldWindowKey::ShopEquipAsk,
            vec![camp(4, 0, 0x3F), camp(5, 0, 0x40), camp(6, 0, 0x41)],
        ));
    }
    if let Some((packet, _, _)) = state.warning {
        // CPresentWarningWindow::Update 399D80: object 3 GetMsgID(0)
        // SetCampMsg(+0xD0), then ChangeCenter.
        out.push(window(
            FieldWindowKey::ItemWarning,
            vec![camp(3, 0, packet)],
        ));
    }
    out
}

/// `CItemGetCard::Update` USA392B30: manager `+0x40` clear -> object 5
/// GetMsgID(0) SetItemMsg(item, type 0); set (money) -> object 3 SetNumber,
/// object 5 ClearMsg; then object 6 GetMsgID(1) SetCampMsg 0x17 (392D14).
fn item_get_ops(state: &crate::message::field_item_get::ItemGetSnapshot) -> Vec<CampMsgOp> {
    let mut ops = Vec::new();
    if state.abstraction == 0 {
        ops.push(CampMsgOp::ItemName {
            object: 5,
            index: 0,
            item: u16::try_from(state.item).unwrap_or(0),
        });
    } else {
        ops.push(CampMsgOp::Clear { object: 5 });
    }
    ops.push(camp(6, 1, 0x17));
    ops
}

/// `CMissionSelectList::Update` USA38ECF0 and `CMissionDetailWindow::Update`
/// 38E220, `CTakeAskWindow::Update` 38E060, `CEndAskWindow::Update` 38DD30.
fn mission_windows(
    state: &crate::message::mission_window::MissionSnapshot,
) -> Vec<FieldWindowDesired> {
    use crate::message::mission_window::{MissionFocus, MissionPhase};
    let mut out = Vec::new();
    if matches!(state.phase, MissionPhase::Waiting | MissionPhase::Finished) {
        return out;
    }
    if state.focus != MissionFocus::CurrentDetail {
        // Object 0x25 GetMsgID(1) SetCampMsg 0x20; DrawData 38ED90 for rows
        // 0..9 (object 3 + row): a mission -> GetMsgID(0) SetMissionMsg(id,
        // 0) (packet 4 * id + 0, 323840); none (-1) -> ClearMsg.
        //
        // A scroll (CCampItemScrollWindow 31D710..31D758 up, 31D868..31D8BC
        // down) runs no Update: the rows keep the old page's messages and
        // DrawScrlItem 38ECB0 draws the arriving item, DrawData(0xD, 0x23,
        // index), on object 0xD; OnScrollEnd 31D040 then runs Update.
        let row_op = |object: u8, index: usize| match state.rows.get(index) {
            Some(row) if row.mission != 0 => {
                packet_op(object, 0, MISSION_MESSAGE, 4 * u16::from(row.mission - 1))
            }
            _ => CampMsgOp::Clear { object },
        };
        let first = state.scroll_from.unwrap_or(state.first);
        let mut ops = vec![camp(0x25, 1, 0x20)];
        for row in 0..10u8 {
            ops.push(row_op(3 + row, first + usize::from(row)));
        }
        let draws = match state.scroll_from {
            Some(old) => vec![row_op(
                0xD,
                if state.first > old {
                    state.first + 9
                } else {
                    state.first
                },
            )],
            None => Vec::new(),
        };
        out.push(FieldWindowDesired {
            key: FieldWindowKey::MissionList,
            ops,
            draws,
        });
    }
    let current = (state.focus != MissionFocus::List).then_some((state.focus, false));
    let outgoing = state.outgoing_focus.map(|focus| (focus, true));
    for (focus, departing) in current.into_iter().chain(outgoing) {
        if matches!(focus, MissionFocus::TakeAsk | MissionFocus::CurrentDetail) {
            let mission = if departing {
                state.outgoing_mission
            } else if focus == MissionFocus::CurrentDetail {
                Some(state.current_mission)
            } else {
                state.selected_mission
            };
            if let Some(mission) = mission.filter(|id| (1..=50).contains(id))
                && !out
                    .iter()
                    .any(|want| want.key == FieldWindowKey::MissionDetail)
            {
                // Objects 3/5/7/9 GetMsgID(0) SetMissionMsg(+0xEC, 0..3);
                // objects 4/6/8 GetMsgID(1) SetCampMsg 0x21..0x23.
                let base = 4 * u16::from(mission - 1);
                out.push(FieldWindowDesired {
                    draws: Vec::new(),
                    key: FieldWindowKey::MissionDetail,
                    ops: vec![
                        packet_op(3, 0, MISSION_MESSAGE, base),
                        packet_op(5, 0, MISSION_MESSAGE, base + 1),
                        packet_op(7, 0, MISSION_MESSAGE, base + 2),
                        packet_op(9, 0, MISSION_MESSAGE, base + 3),
                        camp(4, 1, 0x21),
                        camp(6, 1, 0x22),
                        camp(8, 1, 0x23),
                    ],
                });
            }
        }
        let ask = match focus {
            MissionFocus::TakeAsk => Some((FieldWindowKey::MissionTakeAsk, 0x24)),
            MissionFocus::EndAsk => Some((FieldWindowKey::MissionEndAsk, 0x27)),
            _ => None,
        };
        if let Some((key, first)) = ask
            && !out.iter().any(|want| want.key == key)
        {
            // Objects 4/5/6 GetMsgID(0) SetCampMsg first..first + 2.
            out.push(FieldWindowDesired {
                draws: Vec::new(),
                key,
                ops: vec![
                    camp(4, 0, first),
                    camp(5, 0, first + 1),
                    camp(6, 0, first + 2),
                ],
            });
        }
    }
    out
}

/// `CTraningMenuList::Update` USA3A3310: object 0x34 GetMsgID(0)
/// SetTrainingCommentMsg(weapon), object 0x35 GetMsgID(0)
/// SetTrainingCommentMsg(0) (323700: packet n for n < 5, else nothing), then
/// DrawListItem 3A33E0 for rows 0..9 (lesson first + row): object 8 + row
/// GetMsgID(0) SetNumberMsg(lesson + 1, 2 digits, fill '0') (3A3440 ->
/// NumberToWideText + SetSJISMsg); object 0x1E + row GetMsgID(0)
/// SetTrainingMenuMsg(weapon, lesson) (323790: weapon 1..4 -> packet
/// 5 + lesson + 20 * (weapon - 1), else nothing); a lesson whose two config
/// flags read below 2 -> GetMsgID(1) ChangeQuestions on that object.
fn training_ops(
    state: &crate::message::training_window::TrainingSnapshot,
    digits: &[Option<u16>; 10],
) -> Vec<CampMsgOp> {
    let source = CampTextSource::TrainingEvent;
    let mut ops = Vec::new();
    for (object, comment) in [(0x34u8, u16::from(state.weapon)), (0x35, 0)] {
        if comment < 5 {
            ops.push(packet_op(object, 0, source, comment));
        } else {
            ops.push(CampMsgOp::Id { index: 0 });
        }
    }
    // A scroll runs no Update: the rows keep the old page (DrawScrlItem
    // 3A32E0 -> DrawListItem(10, index) for the arriving lesson, see
    // `mission_windows`).
    let first = state.scroll_from.unwrap_or(state.first);
    for row in 0..10u8 {
        ops.extend(training_row(state, row, first + usize::from(row), digits));
    }
    ops
}

/// The training window's scroll item (`DrawScrlItem` 3A32E0: row 10).
fn training_draws(
    state: &crate::message::training_window::TrainingSnapshot,
    digits: &[Option<u16>; 10],
) -> Vec<CampMsgOp> {
    match state.scroll_from {
        Some(old) => {
            let index = if state.first > old {
                state.first + 9
            } else {
                state.first
            };
            training_row(state, 10, index, digits)
        }
        None => Vec::new(),
    }
}

/// `CTraningMenuList::DrawListItem(row, lesson)` USA3A33E0.
fn training_row(
    state: &crate::message::training_window::TrainingSnapshot,
    row: u8,
    lesson: usize,
    digits: &[Option<u16>; 10],
) -> Vec<CampMsgOp> {
    let source = CampTextSource::TrainingEvent;
    let mut ops = Vec::new();
    {
        // SetNumberMsg(lesson + 1, 2, -1, '0') (3A342C..3A3444).
        let tokens = wide_number_tokens(lesson as i32 + 1, 2, b'0', digits, None);
        ops.push(CampMsgOp::Sjis {
            object: 8 + row,
            index: 0,
            tokens,
        });
        let object = 0x1E + row;
        if (1..=4).contains(&state.weapon) {
            ops.push(packet_op(
                object,
                0,
                source,
                5 + lesson as u16 + 20 * u16::from(state.weapon - 1),
            ));
        } else {
            ops.push(CampMsgOp::Id { index: 0 });
        }
        let flags = if (1..=4).contains(&state.weapon) {
            state.states.get(lesson).copied().unwrap_or(0)
        } else {
            0
        };
        if flags < 2 {
            ops.push(CampMsgOp::Questions { object, index: 1 });
        }
    }
    ops
}

/// `NumberToText` USA123EE0 (main): a negative value writes `-` and goes on
/// with its negation (123EE4..123EF8); `digits > 0` writes exactly `digits`
/// characters, the low decimal digits right-aligned (stopping once the value
/// reaches 0, 123F28..123F70) and `fill` before them (123F80..123F98); else
/// every digit (123FC0..1240A8).
#[must_use]
pub fn number_to_text(value: i32, digits: i32, fill: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut value = value;
    if value < 0 {
        out.push(b'-');
        value = value.wrapping_neg();
    }
    let mut reversed = Vec::new();
    if digits > 0 {
        let mut written = 0;
        while written < digits {
            reversed.push((value.wrapping_rem(10) as u8).wrapping_add(b'0'));
            value = value.wrapping_div(10);
            written += 1;
            if value == 0 {
                break;
            }
        }
        while written < digits {
            reversed.push(fill);
            written += 1;
        }
    } else {
        loop {
            reversed.push((value.wrapping_rem(10) as u8).wrapping_add(b'0'));
            value = value.wrapping_div(10);
            if value <= 0 {
                break;
            }
        }
    }
    out.extend(reversed.into_iter().rev());
    out
}

/// `NumberToWideText` USA2A8830: `NumberToText`, then per character `' '` ->
/// 81 40, `'-'` -> 81 7C, else 82 (c + 0x1F) (2A8878..2A88B8).
#[must_use]
pub fn number_to_wide_text(value: i32, digits: i32, fill: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for byte in number_to_text(value, digits, fill) {
        match byte {
            b' ' => out.extend_from_slice(&[0x81, 0x40]),
            b'-' => out.extend_from_slice(&[0x81, 0x7C]),
            other => out.extend_from_slice(&[0x82, other.wrapping_add(0x1F)]),
        }
    }
    out
}

/// `SetNumberMsg` 3245F0's tokens: `NumberToWideText` converted by
/// `ConvetStringFromSJIS` with the font's full-width digit words (SJIS
/// 0x824F + digit) and minus (0x817C).
#[must_use]
pub fn wide_number_tokens(
    value: i32,
    digits: i32,
    fill: u8,
    digit_words: &[Option<u16>; 10],
    minus: Option<u16>,
) -> Vec<SjisToken> {
    let bytes = number_to_wide_text(value, digits, fill);
    crate::message::text_pool::convert_sjis(&bytes, |code| {
        let [lead, second] = code.to_le_bytes();
        match (lead, second) {
            (0x82, 0x4F..=0x58) => digit_words[usize::from(second - 0x4F)],
            (0x81, 0x7C) => minus,
            _ => None,
        }
    })
}

/// `CampStyleWindow::CRadiMapDispBase::DrawMapName` USA3A7480 (object 2):
/// no map (`+0xFA` 0) -> ClearMsg (3A74A0..3A74B4); a point name
/// (`+0x104` set, `+0xE8` clear) -> GetMsgID(1) SetMapPointNameMsg(map)
/// (3A75A8..3A75D8: map 1..0xBB7 -> packet map % 1000 of the region's point
/// names, 3233B4..3233DC, else ClearMsg); else the map's name RMF attached
/// to the talk (AttachData 3A7514; a failure returns, 3A7520) ->
/// GetMsgID(0) SetRmfMsg packet 0 (3A7570..3A7590).
fn warp_map_name_ops(
    map: &crate::world::game_mode::MapCamp,
    held: Option<&FieldWindowState>,
    sources: &CampTextSources,
) -> Option<Vec<CampMsgOp>> {
    use crate::world::game_mode::MapName;
    Some(match map.name() {
        None => vec![CampMsgOp::Clear { object: 2 }],
        Some(MapName::Point(point)) => {
            if (1..0xBB8).contains(&point) {
                vec![packet_op(
                    2,
                    1,
                    CampTextSource::MapPointNames(map.region.unwrap_or(0)),
                    crate::message::warp::name_packet(point),
                )]
            } else {
                vec![CampMsgOp::Id { index: 1 }, CampMsgOp::Clear { object: 2 }]
            }
        }
        Some(MapName::Field(field)) => {
            let source = CampTextSource::MapNames(field);
            if !sources.files.contains_key(&source) {
                // AttachData failed: the window keeps what it had.
                return held.map(|state| state.ops.clone());
            }
            vec![packet_op(2, 0, source, 0)]
        }
    })
}

/// The windows one field process wants live this Run.
#[must_use]
pub fn desired(
    process: &WindowProcess,
    names: &PersonalNames,
    held: Option<&FieldManagerText>,
    sources: &CampTextSources,
    digits: &[Option<u16>; 10],
) -> Vec<FieldWindowDesired> {
    let mut out = Vec::new();
    match &process.state {
        WindowProcessState::CampStyle(window) => {
            if let Some(state) = window.event_item_replacement.as_ref() {
                out.extend(event_item_windows(state));
            }
            let mut cards: Vec<CampCardState> = window.camp_cards().into_iter().flatten().collect();
            if process.id == 13 {
                // CPartySelectWindowManager::winFrameIn USA3A1C94..3A1EC8
                // adds CPartyChrParamWindow, CPartySelectList,
                // CPartyNowListWindow, CPartyArrow and then the sort-type
                // window, in that order (the drop ask comes later, from
                // OnPush).
                use crate::message::camp_windows as law;
                let rank = |variant: u8| match variant {
                    law::PARTY_SELECT_INFO_VARIANT => 0,
                    law::PARTY_SELECT_FRIENDS_VARIANT => 1,
                    law::PARTY_SELECT_CURRENT_PARTY_VARIANT => 2,
                    _ => 3,
                };
                cards.sort_by_key(|card| rank(card.variant));
            }
            for card in cards {
                let key = FieldWindowKey::Card(card.variant);
                if out.iter().any(|want: &FieldWindowDesired| want.key == key) {
                    continue;
                }
                if let Some(ops) = card_ops(&card, names) {
                    out.push(FieldWindowDesired {
                        key,
                        ops,
                        draws: Vec::new(),
                    });
                }
            }
            // CPartySelectSortTypeWindow::Update USA39D0B0: object 1
            // GetMsgID(0) SetCampMsg(+0xD8 + 0x2F), ChangeCenter; run at Init
            // and on every L1/R1 (winRun 3A2248..3A2264).
            if let Some(sort) = window.party_sort_type() {
                out.push(FieldWindowDesired {
                    key: FieldWindowKey::PartySortType,
                    ops: vec![camp(1, 0, sort.packet())],
                    draws: Vec::new(),
                });
            }
            // CRadiWarpMapDisp::DrawMapName USA3A6150 on object 2: the
            // hovered point record (`+0xFA`, 16 bytes copied by the base
            // Work 3A7704..3A770C; `+0x104` is its kind byte) of kind 2 or 3
            // -> GetMsgID(0) SetMapPointNameMsg(map) (3A6180..3A61B0), else
            // ClearMsg (3A61C0). The port's world display keeps that hover
            // as `warp_name_map` (`warp::hovered_name`: kind 2/3 points).
            if process.id == 18 && window.warp_base.is_none() && window.warp_region.is_some() {
                let ops = match window.warp_name_map {
                    Some(map) if (1..0xBB8).contains(&map) => vec![packet_op(
                        2,
                        0,
                        CampTextSource::MapPointNames(window.warp_region.unwrap_or(0)),
                        crate::message::warp::name_packet(map),
                    )],
                    Some(_) => vec![CampMsgOp::Id { index: 0 }, CampMsgOp::Clear { object: 2 }],
                    None => vec![CampMsgOp::Clear { object: 2 }],
                };
                out.push(FieldWindowDesired {
                    key: FieldWindowKey::WarpPointName,
                    ops,
                    draws: Vec::new(),
                });
            }
            if process.id == 18
                && let Some(base) = window.warp_base.as_ref()
            {
                let state = held.and_then(|manager| {
                    manager
                        .windows
                        .iter()
                        .find(|state| state.key == FieldWindowKey::WarpMapName)
                });
                if let Some(ops) = warp_map_name_ops(base, state, sources) {
                    out.push(FieldWindowDesired {
                        draws: Vec::new(),
                        key: FieldWindowKey::WarpMapName,
                        ops,
                    });
                }
            }
        }
        WindowProcessState::ItemSelect(window) => {
            out.extend(item_select_windows(&window.publish()));
        }
        WindowProcessState::FriendDictionary(window) => {
            if window.has_drawable() {
                out.extend(dictionary_windows(&window.publish(), names));
            }
        }
        WindowProcessState::FieldItemGet(window) => {
            if let Some(state) = window.snapshot() {
                out.push(FieldWindowDesired {
                    draws: Vec::new(),
                    key: FieldWindowKey::ItemGetCard,
                    ops: item_get_ops(&state),
                });
            }
        }
        WindowProcessState::Mission(window) => {
            if let Some(state) = window.snapshot() {
                out.extend(mission_windows(&state));
            }
        }
        WindowProcessState::Training(window) => {
            if window.has_drawable() {
                let state = window.snapshot();
                out.push(FieldWindowDesired {
                    draws: training_draws(&state, digits),
                    key: FieldWindowKey::TrainingList,
                    ops: training_ops(&state, digits),
                });
            }
        }
        _ => {}
    }
    out
}

/// The sources and item names `desired` steps read.
pub fn wanted(
    windows: &[FieldWindowDesired],
    sources: &mut std::collections::BTreeSet<CampTextSource>,
    items: &mut std::collections::BTreeSet<u16>,
) {
    for want in windows {
        for op in want.ops.iter().chain(&want.draws) {
            match op {
                CampMsgOp::Packet { source, .. } => {
                    sources.insert(*source);
                }
                CampMsgOp::ItemName { item, .. } if *item != 0 => {
                    items.insert(*item);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/field_text_tests.rs"]
mod tests;
