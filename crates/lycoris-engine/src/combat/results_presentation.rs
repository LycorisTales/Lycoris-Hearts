//! The battle-results manager.
//! Settlement is complete before the results open. This manager animates the
//! stored reflection records and performs only explicit inventory swaps.
use super::{
    presentation::BattlePafWindow,
    reward_results::{ReflectionRecord, ResultInventoryRow},
    rewards::{DroppedItem, MAX_DROPS, SkillLevelUp},
    window_frame::BattleWindowTexture,
};
use crate::{
    actors::ActorId,
    cursor_orbit::{CampCursor, native_cursor_halfword},
    inventory::ItemInfo,
    pad,
};
use lycoris_formats::paf::{Paf, Primitive};
use std::{collections::BTreeMap, io, mem::size_of, sync::Arc};

pub const RESULTS_NATIVE_BASE: u32 = 0x401480;
pub const SKILL_TEXT: u32 = 0x40002;
pub const TECHNIQUE_TEXT_BASE: u32 = 0x10000;
/// The battle window manager's texture slots.
pub const RESULTS_ITEM_TEXTURE_SLOT: u32 = 0x27;
pub const RESULTS_FACE_TEXTURE_SLOT: u32 = 0x19;

fn texture_bytes(textures: &[BattleWindowTexture]) -> usize {
    std::mem::size_of_val(textures)
        + textures
            .iter()
            .map(|texture| texture.image.bytes().len())
            .sum::<usize>()
}
fn fold_textures(textures: &[BattleWindowTexture], fold: &mut impl FnMut(u32)) {
    fold(textures.len() as u32);
    for texture in textures {
        fold(u32::from(texture.slot));
        fold(texture.identity);
        fold(texture.image.bytes().len() as u32);
        fold_bytes(texture.image.bytes(), fold);
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ResultsPanel {
    Experience,
    Items,
    Party(u8),
    Level(u8),
    Growth(u8, u8),
    Ailment(u8),
    SkillLevel(u8),
    /// The skill level-up window's new star effect (PAF 0xD2).
    SkillStar(u8),
    Link,
    Skill,
    Technique,
    Volty,
    Caution,
    Comment,
    Discard,
    Inventory,
    ItemInfo,
    Ask,
    LearnMarkers,
    Cursor,
    CursorLine(u8),
    ScrollBar(u8),
    Up(u8),
    Down(u8),
}
impl ResultsPanel {
    fn exit_member(self) -> Option<u16> {
        Some(match self {
            Self::Experience => 0x68,
            Self::Items => 0x6e,
            Self::Party(_) => 0x76,
            Self::Level(_) => 0x7c,
            Self::SkillLevel(_) => 0xa0,
            Self::Link => 0xe0,
            Self::Skill => 0x88,
            Self::Technique => 0x82,
            Self::Volty => 0x108,
            Self::Caution => 0xce,
            Self::Comment => 0xc8,
            Self::Discard => 0xae,
            Self::Inventory => 0x94,
            Self::ItemInfo => 0xc2,
            Self::Ask => 0x102,
            // Deleted PAF animations and ailment icons stop their tracks and
            // mark deletion immediately.
            _ => return None,
        })
    }
    pub fn key(self) -> u32 {
        match self {
            Self::Experience => 0,
            Self::Items => 1,
            Self::Party(n) => 0x100 + u32::from(n),
            Self::Level(n) => 0x200 + u32::from(n),
            Self::Growth(n, lane) => 0x400 + u32::from(n) * 8 + u32::from(lane),
            Self::Ailment(n) => 0x500 + u32::from(n),
            Self::SkillLevel(n) => 0x300 + u32::from(n),
            Self::SkillStar(n) => 0x380 + u32::from(n),
            Self::Link => 4,
            Self::Skill => 5,
            Self::Technique => 6,
            Self::Volty => 7,
            Self::Caution => 8,
            Self::Comment => 9,
            Self::Discard => 10,
            Self::Inventory => 11,
            Self::ItemInfo => 12,
            Self::Ask => 13,
            Self::LearnMarkers => 19,
            Self::Cursor => 14,
            Self::CursorLine(n) => 0x620 + u32::from(n),
            Self::ScrollBar(n) => 0x630 + u32::from(n),
            Self::Up(b) => 0x600 + u32::from(b),
            Self::Down(b) => 0x610 + u32::from(b),
        }
    }
    pub fn descriptor_address(self) -> Option<u32> {
        Some(match self {
            Self::Experience => 0x401580,
            Self::Items => 0x401560,
            Self::Party(_) => 0x401550,
            Self::Level(_) => 0x401530,
            Self::SkillLevel(_) => 0x401500,
            Self::Link => 0x401508,
            Self::Skill => 0x401510,
            Self::Technique => 0x401518,
            Self::Volty => 0x401520,
            Self::Caution => 0x401490,
            Self::Comment => 0x401498,
            Self::Discard => 0x4014e0,
            Self::Inventory => 0x4014b0,
            Self::ItemInfo => 0x4014a0,
            Self::Ask => 0x401480,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResultDrawValue {
    Packet {
        source: u32,
        packet: u16,
        centre: bool,
    },
    Words(Vec<u16>),
    Number {
        value: i32,
        digits: u8,
    },
    Health {
        value: i32,
        maximum: i32,
    },
    Item {
        number: u16,
    },
    ItemIcon {
        number: u16,
    },
    Description {
        number: u16,
    },
    Face {
        character: u16,
        variant: u8,
    },
    Weapon(u8),
    /// Mod feature `kh2-combo`: a line of the mod's KH2 text, by key.
    Kh2Text(String),
    /// Mod feature `kh2-combo`: the icon the mod's KH2 text names for
    /// `card_icon_<kind>` (a tile of the item icon page).
    Kh2Icon(String),
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResultDraw {
    pub object: u16,
    pub value: ResultDrawValue,
    pub colour: Option<u32>,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResultsMenuFrame {
    pub panel: ResultsPanel,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pose: Arc<Paf>,
    pub draws: Vec<ResultDraw>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub native: Arc<[u8]>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    pub text: BTreeMap<u32, Arc<[u8]>>,
    pub cursor_position: Option<[i16; 2]>,
}
impl ResultsMenuFrame {
    pub fn retained_bytes(&self) -> usize {
        super::window_frame::pose_bytes(&self.pose)
            + self.draws.capacity() * size_of::<ResultDraw>()
            + self
                .draws
                .iter()
                .map(|draw| {
                    if let ResultDrawValue::Words(words) = &draw.value {
                        words.capacity() * 2
                    } else {
                        0
                    }
                })
                .sum::<usize>()
            + self.native.len()
            + self.text.values().map(|text| text.len()).sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.panel.key());
        super::window_frame::fold_pose(&self.pose, fold);
        fold(u32::from(self.cursor_position.is_some()));
        if let Some(p) = self.cursor_position {
            for lane in p {
                fold(lane as u16 as u32)
            }
        }
        for draw in &self.draws {
            fold(u32::from(draw.object));
            fold(draw.colour.unwrap_or(u32::MAX));
            match &draw.value {
                ResultDrawValue::Packet {
                    source,
                    packet,
                    centre,
                } => {
                    fold(0);
                    fold(*source);
                    fold(u32::from(*packet));
                    fold(u32::from(*centre))
                }
                ResultDrawValue::Words(words) => {
                    fold(1);
                    fold(words.len() as u32);
                    for word in words {
                        fold(u32::from(*word))
                    }
                }
                ResultDrawValue::Number { value, digits } => {
                    fold(2);
                    fold(*value as u32);
                    fold(u32::from(*digits))
                }
                ResultDrawValue::Item { number } => {
                    fold(3);
                    fold(u32::from(*number))
                }
                ResultDrawValue::Face { character, variant } => {
                    fold(4);
                    fold(u32::from(*character));
                    fold(u32::from(*variant))
                }
                ResultDrawValue::Weapon(kind) => {
                    fold(5);
                    fold(u32::from(*kind))
                }
                ResultDrawValue::ItemIcon { number } => {
                    fold(6);
                    fold(u32::from(*number))
                }
                ResultDrawValue::Description { number } => {
                    fold(7);
                    fold(u32::from(*number))
                }
                ResultDrawValue::Health { value, maximum } => {
                    fold(8);
                    fold(*value as u32);
                    fold(*maximum as u32);
                }
                ResultDrawValue::Kh2Text(key) | ResultDrawValue::Kh2Icon(key) => {
                    fold(9);
                    fold(key.len() as u32);
                    key.bytes().for_each(|byte| fold(u32::from(byte)));
                }
            }
        }
        fold_bytes(&self.native, fold);
        for (key, text) in &self.text {
            fold(*key);
            fold_bytes(text, fold)
        }
    }
}
fn fold_bytes(bytes: &[u8], fold: &mut impl FnMut(u32)) {
    fold(bytes.len() as u32);
    for chunk in bytes.chunks(4) {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        fold(u32::from_le_bytes(word))
    }
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResultCharacter {
    pub character: u32,
    pub actor: Option<ActorId>,
    pub name: Vec<u16>,
    pub variant: u8,
    pub level: u8,
    pub stats: [i32; 5],
    pub hp_cap: i32,
    pub experience: u32,
    pub hp: i32,
    pub ailment: u8,
    pub controlled_hero: bool,
    pub party_leader: bool,
    /// Index is the current displayed level: the entry is the experience
    /// threshold for level + 1. Level 99 is always zero.
    #[serde_as(as = "[_; 100]")]
    pub next_experience: [i32; 100],
    pub reflection: Option<ReflectionRecord>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResultDrop {
    pub item: ItemInfo,
    pub unavailable: bool,
    pub caution_eligible: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ResultsWindowFacts {
    pub money: u32,
    pub experience: u32,
    pub characters: Vec<ResultCharacter>,
    pub drops: Vec<DroppedItem>,
    pub obtained_drop_count: usize,
    pub leftovers: Vec<ResultDrop>,
    pub inventory: Vec<ResultInventoryRow>,
    pub skill_levels: Vec<SkillLevelUp>,
    pub learned_link: u8,
    pub learned_skills: Vec<u8>,
    pub learned_attacks: Vec<u8>,
    pub learned_volty: Vec<u8>,
    /// Mod feature `kh2-combo`: after the other learned panels, one panel
    /// for each KH2 ability Jack's level-ups teach him.
    pub kh2_learning: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResultsSound {
    Ok,
    Cancel,
    Cursor,
    Warning,
    Count,
    Learned,
    Level,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResultsCommand {
    PauseByte(u8),
    Recover { character: u32, hp_max: i32 },
    Sound(ResultsSound),
}
pub trait ResultsPresentationHost {
    fn paf(&mut self, member: u16) -> io::Result<Arc<Paf>>;
    /// Playing accepts an absent animation. The results' generic scroll
    /// requests PAF 0, which the slot 24 archive does not populate.
    fn optional_paf(&mut self, member: u16) -> io::Result<Option<Arc<Paf>>> {
        self.paf(member).map(Some)
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16>;
    fn wide(&self) -> bool;
    fn execute(&mut self, command: ResultsCommand) -> io::Result<()>;
    fn swap(&mut self, index: u32, incoming: ItemInfo) -> io::Result<Option<ItemInfo>>;
    fn inventory(&mut self) -> io::Result<Vec<ResultInventoryRow>>;
    /// Liveness uses the current parameter; HP and ailment are the personal
    /// data fields the status window reads.
    fn character_status(
        &mut self,
        character: u32,
        actor: Option<ActorId>,
    ) -> io::Result<(bool, i32, u8)>;
}
/// Mod feature `kh2-combo`: the KH2 learned row that is not an ability but
/// Jack's AP going up.
const KH2_MAX_AP: u8 = u8::MAX;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResultsState {
    #[default]
    Init,
    Experience,
    SkillLevel,
    Link,
    Skill,
    Technique,
    Volty,
    ItemCaution,
    ItemChoice,
    End,
    /// Mod feature `kh2-combo`: after Volty, the KH2 abilities Jack learned,
    /// each on the technique panel (kept last so the others keep their
    /// numbers).
    Kh2Ability,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Card {
    source: ResultCharacter,
    level: i32,
    stats: [i32; 5],
    remaining: i32,
    growth: usize,
    experience: i32,
}
impl Card {
    fn new(source: ResultCharacter, total: i32) -> Self {
        let reflection = source.reflection.as_ref().filter(|r| !r.levels.is_empty());
        let level = reflection.map_or(i32::from(source.level), |r| {
            i32::from(source.level).wrapping_sub(r.levels.len() as i32)
        });
        let stats = reflection.map_or(source.stats, |r| r.initial_stats.map(i32::from));
        let experience = (source.experience as i32).wrapping_sub(total);
        // With a reflection record the remaining is the next threshold minus
        // the total before the battle; with none it is the threshold for the
        // personal level minus the personal total now.
        let base = if source.reflection.is_some() {
            experience
        } else {
            source.experience as i32
        };
        let remaining = if level == 99 {
            0
        } else {
            source
                .next_experience
                .get(level as usize)
                .copied()
                .unwrap_or(0)
                .wrapping_sub(base)
        };
        Self {
            source,
            level,
            stats,
            remaining,
            growth: 0,
            experience,
        }
    }
    fn add_experience(&mut self, delta: i32) -> bool {
        if self.source.actor.is_none() || self.level == 99 {
            return false;
        }
        self.remaining = self.remaining.wrapping_sub(delta);
        self.experience = self.experience.wrapping_add(delta);
        if self.remaining > 0 {
            return false;
        }
        // Without a record the count-down goes on only while the remaining,
        // unsigned, is below the personal total: only exactly 0.
        if self.source.reflection.is_none() && self.remaining as u32 >= self.source.experience {
            return false;
        }
        // Each pass first adds the gap to the next threshold, then returns
        // without a record, applies the next growth row when one is left
        // (level + 1, stats, the HP cap and 999), or with the rows used up
        // passes again at the same level until the remaining is positive.
        while self.remaining <= 0 {
            let current = self.level as usize;
            let thresholds = &self.source.next_experience;
            let span = thresholds
                .get(current + 1)
                .copied()
                .unwrap_or(0)
                .wrapping_sub(thresholds.get(current).copied().unwrap_or(0));
            self.remaining = self.remaining.wrapping_add(span);
            let Some(record) = self.source.reflection.as_ref() else {
                return false;
            };
            let Some(growth) = record.levels.get(self.growth).map(|row| row.growth) else {
                if span <= 0 {
                    // A zero span would loop here for ever; stop instead.
                    break;
                }
                continue;
            };
            self.level = self.level.wrapping_add(1);
            for lane in 0..5 {
                self.stats[lane] = self.stats[lane]
                    .wrapping_add(i32::from(growth[lane]))
                    .min(if lane == 0 { self.source.hp_cap } else { 999 })
            }
            self.growth += 1;
            if self.level == 99 {
                self.remaining = 0;
                break;
            }
        }
        // A record opens the level-up window and the pass ends by setting the
        // level-up data, with or without a level.
        true
    }
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct LevelPanel {
    before_level: i32,
    before: [i32; 5],
    displayed_level: i32,
    displayed: [i32; 5],
    colours: [Option<u32>; 6],
    timer: f32,
    revealed: bool,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Selection {
    selected: usize,
    first: usize,
    display_first: usize,
    incoming: Option<usize>,
    cancel: bool,
    scrolling: bool,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct CursorLine {
    target: Option<usize>,
    held: bool,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct ScrollBar {
    current_x: f32,
    current_y: f32,
    target_y: f32,
    speed: f32,
    hidden_x: f32,
    base_y: i32,
    range_y: u32,
    count: usize,
    index: Option<usize>,
    member: u16,
    once: bool,
    paused: bool,
    // Object 2 is the shared null sprite for PAF 4's one-object pool. Retain
    // those writes without inventing a drawable object.
    null_slider: Primitive,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DisplayItem {
    number: u16,
    quantity: u8,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct ClosingPanel {
    panel: ResultsPanel,
    window: BattlePafWindow,
    draws: Vec<ResultDraw>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum SelectionDecision {
    Inventory,
    CancelInventory,
    Swap,
    Finish,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResultsWindowManager {
    pub shown: bool,
    pub stopped: bool,
    pub pending_frame: bool,
    pub framing: bool,
    pub result: i32,
    pub resume_time: bool,
    pub state: ResultsState,
    pub elapsed_exp: i32,
    pub total_exp: i32,
    timer: f32,
    increment: i32,
    index: usize,
    saved_pause_byte: u8,
    frame_active: bool,
    face_icons_attached: bool,
    last_sync: f32,
    windows: BTreeMap<ResultsPanel, BattlePafWindow>,
    closing: Vec<ClosingPanel>,
    closing_textures: Vec<BattleWindowTexture>,
    cards: Vec<Card>,
    levels: BTreeMap<u8, LevelPanel>,
    skill_timers: BTreeMap<u8, f32>,
    /// Star object 3's colour, captured when the skill level-up window opens.
    skill_colours: BTreeMap<u8, u32>,
    learn_timer: f32,
    learn_id: u8,
    facts: ResultsWindowFacts,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    native: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    ailment_native: Arc<[u8]>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    text: BTreeMap<u32, Arc<[u8]>>,
    display_items: Vec<DisplayItem>,
    item_first: usize,
    item_display_first: usize,
    item_incoming: Option<usize>,
    item_scrolling: bool,
    discard: Selection,
    inventory: Selection,
    inventory_active: bool,
    ask_selection: Option<u8>,
    selection_decision: Option<SelectionDecision>,
    cursor: CampCursor,
    cursor_target: Option<(u8, usize)>,
    cursor_lines: [CursorLine; 3],
    scroll_bars: BTreeMap<u8, ScrollBar>,
}
impl Default for ResultsWindowManager {
    fn default() -> Self {
        Self {
            // A new window stores display mode 2 (show) before
            // initialization; frame state and readiness are separate.
            shown: true,
            stopped: false,
            pending_frame: false,
            framing: false,
            result: -2,
            resume_time: false,
            state: ResultsState::Init,
            elapsed_exp: 0,
            total_exp: 0,
            timer: 0.0,
            increment: 1,
            index: 0,
            saved_pause_byte: 0,
            frame_active: false,
            face_icons_attached: false,
            last_sync: 1.0,
            windows: BTreeMap::new(),
            closing: Vec::new(),
            closing_textures: Vec::new(),
            cards: Vec::new(),
            levels: BTreeMap::new(),
            skill_timers: BTreeMap::new(),
            skill_colours: BTreeMap::new(),
            learn_timer: f32::MAX,
            learn_id: 0,
            facts: ResultsWindowFacts::default(),
            native: Arc::from([]),
            ailment_native: Arc::from([]),
            text: BTreeMap::new(),
            display_items: Vec::new(),
            item_first: 0,
            item_display_first: 0,
            item_incoming: None,
            item_scrolling: false,
            discard: Selection::default(),
            inventory: Selection::default(),
            inventory_active: false,
            ask_selection: None,
            selection_decision: None,
            cursor: CampCursor::default(),
            cursor_target: None,
            cursor_lines: [CursorLine::default(); 3],
            scroll_bars: BTreeMap::new(),
        }
    }
}
impl ResultsWindowManager {
    pub fn admit(&mut self, native: Arc<[u8]>, text: BTreeMap<u32, Arc<[u8]>>) -> io::Result<()> {
        if native.len() != 0x200 {
            return Err(invalid(
                "results native descriptor block is not 0x200 bytes",
            ));
        }
        for panel in [
            ResultsPanel::Experience,
            ResultsPanel::Items,
            ResultsPanel::Party(0),
            ResultsPanel::Level(0),
            ResultsPanel::SkillLevel(0),
            ResultsPanel::Link,
            ResultsPanel::Skill,
            ResultsPanel::Technique,
            ResultsPanel::Volty,
            ResultsPanel::Caution,
            ResultsPanel::Comment,
            ResultsPanel::Discard,
            ResultsPanel::Inventory,
            ResultsPanel::ItemInfo,
            ResultsPanel::Ask,
        ] {
            let at = (panel
                .descriptor_address()
                .ok_or_else(|| invalid("results panel native descriptor absent"))?
                - RESULTS_NATIVE_BASE) as usize;
            if !native[at..]
                .as_chunks::<2>()
                .0
                .iter()
                .any(|record| record[0] == 0)
            {
                return Err(invalid(format!(
                    "results {:?} descriptor lacks terminator",
                    panel
                )));
            }
        }
        self.native = native;
        self.text = text;
        Ok(())
    }
    pub fn admit_ailment_icons(&mut self, native: Arc<[u8]>) -> io::Result<()> {
        if native.len() != 0x10a8 {
            return Err(invalid(
                "results ailment source differs from prepared battle overlay",
            ));
        }
        self.ailment_native = native;
        Ok(())
    }
    /// Loading publishes readiness before the script requests the frame-in.
    /// This does not create children or pause play.
    pub fn finish_loading(&mut self, experience: i32) -> io::Result<()> {
        if self.result != -2 {
            return Ok(());
        }
        if self.native.len() != 0x200 {
            return Err(invalid(
                "results loading completed without its native source",
            ));
        }
        self.total_exp = experience;
        self.increment = experience / 1000;
        if self.increment == 0 {
            self.increment = 1;
        }
        self.result = 0;
        // Loading attaches the generated face atlas in slot 25. Clearing and
        // the frame-out leave it attached; only the window's end detaches it.
        self.face_icons_attached = true;
        Ok(())
    }
    pub fn face_icons_attached(&self) -> bool {
        self.face_icons_attached
    }
    pub fn detach_face_icons(&mut self) -> bool {
        std::mem::replace(&mut self.face_icons_attached, false)
    }
    pub fn frame_in(
        &mut self,
        facts: ResultsWindowFacts,
        pause_byte: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        if facts.characters.len() > 4
            || facts.drops.len() > MAX_DROPS
            || facts.leftovers.len() > MAX_DROPS
            || facts.inventory.len() > crate::inventory::TOTAL_CAPACITY
        {
            return Err(invalid("results rows exceed native allocation"));
        }
        // The acquired-item list groups all acquired records by ID, including
        // the obtained/leftover split, and stores the sum as one byte rather
        // than applying the acquisition cap.
        let mut display_items: Vec<DisplayItem> = Vec::new();
        for row in &facts.drops {
            if let Some(previous) = display_items
                .iter_mut()
                .find(|item| item.number == row.item)
            {
                previous.quantity = previous.quantity.wrapping_add(row.count);
            } else {
                display_items.push(DisplayItem {
                    number: row.item,
                    quantity: row.count,
                });
            }
        }
        let markers = host
            .paf(0x70)?
            .evaluate(0.0, [host.paf_offset(0x70)?, 0])
            .primitives;
        for slot in 0..facts.characters.len() {
            position(&markers, slot + 1)?;
            position(&markers, slot + 5)?;
            position(&markers, slot + 9)?;
        }
        let learn = host
            .paf(0xe6)?
            .evaluate(0.0, [host.paf_offset(0xe6)?, 0])
            .primitives;
        position(&learn, 2)?;
        self.clear();
        self.display_items = display_items;
        self.saved_pause_byte = pause_byte;
        self.last_sync = sync;
        host.execute(ResultsCommand::PauseByte(1))?;
        self.total_exp = facts.experience as i32;
        self.increment = self.total_exp / 1000;
        if self.increment == 0 {
            self.increment = 1
        }
        self.cards = facts
            .characters
            .iter()
            .cloned()
            .map(|source| Card::new(source, self.total_exp))
            .collect();
        self.facts = facts;
        self.open(
            ResultsPanel::Experience,
            0x64,
            Some(0x66),
            [0; 2],
            sync,
            host,
        )?;
        self.open(ResultsPanel::Items, 0x6a, Some(0x6c), [0; 2], sync, host)?;
        self.update_item_icons();
        for slot in 0..self.cards.len() {
            let at = position(&markers, slot + 1)?;
            self.open(
                ResultsPanel::Party(slot as u8),
                0x72,
                Some(0x74),
                at,
                sync,
                host,
            )?
        }
        for slot in 0..self.cards.len() {
            // Initialization runs the update before the entry animation has finished;
            // leader/down visibility must not wait for the first idle Run.
            self.update_card_visuals(slot as u8, sync, host)?;
        }
        self.open(ResultsPanel::LearnMarkers, 0xe6, None, [0; 2], sync, host)?;
        self.timer = 30.0;
        self.state = ResultsState::Init;
        self.result = 0;
        self.frame_active = true;
        self.pending_frame = false;
        self.framing = false;
        Ok(())
    }
    fn clear(&mut self) {
        self.windows.clear();
        self.closing.clear();
        self.closing_textures.clear();
        self.cards.clear();
        self.levels.clear();
        self.skill_timers.clear();
        self.skill_colours.clear();
        self.learn_timer = f32::MAX;
        self.index = 0;
        self.elapsed_exp = 0;
        self.item_first = 0;
        self.item_display_first = 0;
        self.item_incoming = None;
        self.display_items.clear();
        self.item_scrolling = false;
        self.inventory_active = false;
        self.ask_selection = None;
        self.selection_decision = None;
        self.discard = Selection::default();
        self.inventory = Selection::default();
        self.cursor = CampCursor::default();
        self.cursor_target = None;
        self.cursor_lines = [CursorLine::default(); 3];
        self.scroll_bars.clear();
    }
    pub fn clear_window(&mut self) {
        self.clear();
        self.frame_active = false;
        self.pending_frame = false;
        self.framing = false;
    }
    fn close_loaded(
        &mut self,
        panel: ResultsPanel,
        source: Option<Arc<Paf>>,
        sync: f32,
    ) -> io::Result<()> {
        if !self.windows.contains_key(&panel) {
            return Ok(());
        }
        // The owner clears its active pointer immediately, while its
        // linked child still owns its old text and plays its deletion exit.
        let draws = self.draws(panel);
        let mut window = self
            .windows
            .remove(&panel)
            .ok_or_else(|| invalid("results closing panel absent"))?;
        if let Some(key) = selector_key(panel) {
            self.windows.remove(&ResultsPanel::CursorLine(key));
            self.windows.remove(&ResultsPanel::ScrollBar(key));
            self.scroll_bars.remove(&key);
            self.cursor_lines[usize::from(key)] = CursorLine::default();
            self.windows.remove(&ResultsPanel::Up(key + 1));
            self.windows.remove(&ResultsPanel::Down(key + 1));
        }
        if let Some(source) = source {
            window.stop_all();
            window.play(
                panel
                    .exit_member()
                    .ok_or_else(|| invalid("results panel exit member absent"))?,
                source,
                sync,
            );
            self.closing.push(ClosingPanel {
                panel,
                window,
                draws,
            });
        }
        Ok(())
    }
    fn close(
        &mut self,
        panel: ResultsPanel,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let source = if self.windows.contains_key(&panel) {
            panel.exit_member().map(|id| host.paf(id)).transpose()?
        } else {
            None
        };
        self.close_loaded(panel, source, sync)
    }
    fn clear_native(
        &mut self,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        for panel in self.windows.keys().copied().collect::<Vec<_>>() {
            self.close(panel, sync, host)?;
        }
        let closing = std::mem::take(&mut self.closing);
        let textures = std::mem::take(&mut self.closing_textures);
        self.clear();
        self.closing = closing;
        self.closing_textures = textures;
        Ok(())
    }
    pub fn frame_out(
        &mut self,
        mut source: impl FnMut(u16) -> io::Result<Arc<Paf>>,
    ) -> io::Result<()> {
        let panels = self.windows.keys().copied().collect::<Vec<_>>();
        // Resolve every source before changing any stored child.
        let sources = panels
            .iter()
            .map(|panel| panel.exit_member().map(&mut source).transpose())
            .collect::<io::Result<Vec<_>>>()?;
        for (panel, source) in panels.into_iter().zip(sources) {
            self.close_loaded(panel, source, self.last_sync)?;
        }
        let closing = std::mem::take(&mut self.closing);
        let textures = std::mem::take(&mut self.closing_textures);
        self.clear_window();
        self.closing = closing;
        self.closing_textures = textures;
        self.framing = !self.closing.is_empty();
        Ok(())
    }
    /// Detaching a texture releases the source file but leaves the GS texture
    /// page and each child sprite's page word intact, and every results exit
    /// PAF keeps its cached page words. Keep those images until the
    /// last deleting child is removed, without a source read.
    pub fn retain_exit_textures(&mut self, textures: Vec<BattleWindowTexture>) {
        if self.closing.is_empty() {
            return;
        }
        for texture in textures {
            if !self
                .closing_textures
                .iter()
                .any(|old| old.slot == texture.slot)
            {
                self.closing_textures.push(texture);
            }
        }
        self.closing_textures
            .sort_unstable_by_key(|texture| texture.slot);
    }
    pub fn exit_textures(&self) -> &[BattleWindowTexture] {
        &self.closing_textures
    }
    pub fn request_frame_in(&mut self) {
        // The window manager's frame state keeps a repeated frame-in from
        // capturing the shared state after this owner has changed it to one.
        if !self.frame_active && !self.pending_frame && !self.framing {
            self.pending_frame = true;
            self.framing = true;
        }
    }
    pub fn accepting_input(&self) -> bool {
        if !self.frame_active || !self.shown || self.stopped || self.pending_frame {
            return false;
        }
        match self.state {
            ResultsState::Init | ResultsState::End => false,
            ResultsState::Experience => self.elapsed_exp < self.total_exp || self.levels.is_empty(),
            ResultsState::SkillLevel => {
                self.index != 0 && self.skill_timers.values().all(|timer| *timer == f32::MAX)
            }
            ResultsState::Link
            | ResultsState::Skill
            | ResultsState::Technique
            | ResultsState::Volty
            | ResultsState::Kh2Ability => self.learn_timer == f32::MAX && self.index != 0,
            ResultsState::ItemCaution => self.index != 0,
            ResultsState::ItemChoice => {
                let panel = if self.ask_selection.is_some() {
                    ResultsPanel::Ask
                } else if self.inventory_active {
                    ResultsPanel::Inventory
                } else {
                    ResultsPanel::Discard
                };
                self.windows.contains_key(&panel)
                    && self.idle(panel)
                    && !self.cursor.moving()
                    && self.selection_decision.is_none()
            }
        }
    }
    pub fn saved_pause_byte(&self) -> u8 {
        self.saved_pause_byte
    }
    fn open(
        &mut self,
        panel: ResultsPanel,
        layout: u16,
        entry: Option<u16>,
        position: [i16; 2],
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let offset = host.paf_offset(layout)?;
        let source = host.paf(layout)?;
        let mut window = BattlePafWindow::from_sequence_at_wide(
            layout,
            source,
            sync,
            [position[0].wrapping_add(offset), position[1]],
            host.wide(),
        );
        // A PAF animation's single track keeps the stat anchor copied into its
        // sequence when it starts. Later absolute records (growth PAF D2
        // frame 33) still use that per-sequence offset.
        if !matches!(
            panel,
            ResultsPanel::Growth(_, _) | ResultsPanel::SkillStar(_)
        ) {
            window.set_source_offset([offset, 0]);
        }
        if let Some(entry) = entry {
            window.play(entry, host.paf(entry)?, sync);
        }
        self.windows.insert(panel, window);
        if let Some(key) = selector_key(panel) {
            self.open(ResultsPanel::CursorLine(key), 4, None, [0; 2], sync, host)?;
            if let Some(line) = self
                .windows
                .get_mut(&ResultsPanel::CursorLine(key))
                .and_then(|window| window.primitive_mut(0))
            {
                hide(line, true);
            }
            self.cursor_lines[usize::from(key)] = CursorLine::default();
            if key < 2 {
                self.init_scroll_bar(key, sync, host)?;
            }
        }
        Ok(())
    }
    fn play(
        &mut self,
        panel: ResultsPanel,
        id: u16,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        if let Some(window) = self.windows.get_mut(&panel) {
            window.play(id, host.paf(id)?, sync);
        }
        Ok(())
    }
    fn idle(&self, panel: ResultsPanel) -> bool {
        self.windows.get(&panel).is_none_or(BattlePafWindow::idle)
    }
    pub fn run_primitives(&mut self, sync: f32) {
        self.last_sync = sync;
        for (panel, window) in &mut self.windows {
            if !matches!(panel, ResultsPanel::ScrollBar(key)
                if self.scroll_bars.get(key).is_some_and(|bar| bar.paused))
            {
                window.run(sync)
            }
        }
        for closing in &mut self.closing {
            closing.window.run(sync);
        }
    }
    /// Once the skill level-up window's 30-unit wait ends,
    /// stars below the new level take 0x80006480 (0x80053264 at level 5),
    /// the rest keep the original colour, and a 0xD2 effect plays at the
    /// newly gained star (object level+2).
    fn gain_skill_star(
        &mut self,
        slot: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let character = self.cards[usize::from(slot)].source.character;
        let Some(level) = self
            .facts
            .skill_levels
            .iter()
            .rev()
            .find(|row| row.character == character)
            .map(|row| usize::from(row.level))
        else {
            return Ok(());
        };
        let window = self
            .windows
            .get_mut(&ResultsPanel::SkillLevel(slot))
            .ok_or_else(|| invalid("skill level-up window absent"))?;
        let original = self
            .skill_colours
            .get(&slot)
            .copied()
            .ok_or_else(|| invalid("skill level-up star colour absent"))?;
        let gained = if level == 5 { 0x8005_3264 } else { 0x8000_6480 };
        for star in 0..5 {
            if let Some(p) = window.primitive_mut(star + 2) {
                p.colours = Some([if star < level { gained } else { original }; 4]);
            }
        }
        if level == 0 {
            return Ok(());
        }
        let at = position(window.primitives(), level + 2)?;
        if self.windows.contains_key(&ResultsPanel::SkillStar(slot)) {
            return Ok(());
        }
        self.open(ResultsPanel::SkillStar(slot), 0xd2, None, at, sync, host)
    }
    fn recover(&self, slot: u8, host: &mut impl ResultsPresentationHost) -> io::Result<()> {
        let card = &self.cards[usize::from(slot)];
        host.execute(ResultsCommand::Recover {
            character: card.source.character,
            hp_max: card.stats[0],
        })
    }
    fn run_panels(&mut self, sync: f32, host: &mut impl ResultsPresentationHost) -> io::Result<()> {
        let mut ended = Vec::new();
        for slot in self.levels.keys().copied().collect::<Vec<_>>() {
            let idle = self.idle(ResultsPanel::Level(slot));
            let level = self
                .levels
                .get_mut(&slot)
                .ok_or_else(|| invalid("results level panel state absent"))?;
            level.timer -= sync;
            if level.timer < 0.0 {
                ended.push(slot)
            } else if level.timer < 60.0 && !level.revealed && idle {
                level.revealed = true;
                self.update_level_display(slot, sync, host)?;
                self.recover(slot, host)?;
                host.execute(ResultsCommand::Sound(ResultsSound::Level))?
            }
        }
        for slot in ended {
            self.recover(slot, host)?;
            self.close(ResultsPanel::Level(slot), sync, host)?;
            self.levels.remove(&slot);
            self.windows.retain(
                |panel, _| !matches!(panel, ResultsPanel::Growth(owner, _) if *owner == slot),
            );
        }
        for slot in self.skill_timers.keys().copied().collect::<Vec<_>>() {
            if self.idle(ResultsPanel::SkillLevel(slot)) {
                let timer = self
                    .skill_timers
                    .get_mut(&slot)
                    .ok_or_else(|| invalid("results skill level timer absent"))?;
                if *timer != f32::MAX {
                    *timer -= sync;
                    if *timer < 0.0 {
                        *timer = f32::MAX;
                        self.gain_skill_star(slot, sync, host)?;
                    }
                }
            }
        }
        let learn = self.learning_panel();
        if learn.is_none_or(|panel| self.idle(panel)) && self.learn_timer != f32::MAX {
            self.learn_timer -= sync;
            if self.learn_timer < 0.0 {
                self.learn_timer = f32::MAX
            }
        }
        if self.item_scrolling && self.idle(ResultsPanel::Items) {
            self.item_scrolling = false;
            self.play(ResultsPanel::Items, 0x8a, sync, host)?;
            self.item_display_first = self.item_first;
            self.item_incoming = None;
            self.update_item_icons();
        }
        if self.windows.contains_key(&ResultsPanel::Items)
            && self.idle(ResultsPanel::Items)
            && !self.item_scrolling
        {
            self.update_scroll_arrows(
                ResultsPanel::Items,
                0,
                28,
                29,
                self.item_first,
                5,
                self.display_items.len(),
                sync,
                host,
            )?;
        }
        // Growth is a PAF animation with timer FLT_MAX: a finished one is left
        // alone, and the next empty-effect lookup or the level window's
        // deletion owns later retirement. Keep the authored terminal
        // visibility while waiting for that parent cleanup.
        for slot in 0..self.cards.len() {
            let panel = ResultsPanel::Party(slot as u8);
            if self.idle(panel) {
                self.update_card_visuals(slot as u8, sync, host)?;
            }
        }
        Ok(())
    }
    fn update_item_icons(&mut self) {
        if let Some(window) = self.windows.get_mut(&ResultsPanel::Items) {
            for row in 0..5 {
                if let Some(icon) = window.primitive_mut(1 + row) {
                    hide(
                        icon,
                        self.item_display_first + row >= self.display_items.len(),
                    );
                }
            }
            if let Some(icon) = window.primitive_mut(6) {
                hide(icon, self.item_incoming.is_none());
            }
        }
    }
    fn update_selection_icons(&mut self, active: bool) {
        let (panel, selection, count, visible) = if active {
            (
                ResultsPanel::Inventory,
                self.inventory,
                self.facts.inventory.len(),
                8,
            )
        } else {
            (
                ResultsPanel::Discard,
                self.discard,
                self.facts.leftovers.len(),
                5,
            )
        };
        if let Some(window) = self.windows.get_mut(&panel) {
            for row in 0..visible {
                if let Some(icon) = window.primitive_mut(1 + row) {
                    hide(icon, selection.display_first + row >= count);
                }
            }
            if let Some(icon) = window.primitive_mut(1 + visible) {
                hide(icon, selection.incoming.is_none());
            }
        }
    }
    fn init_scroll_bar(
        &mut self,
        key: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let (owner, count, visible, marker) = if key == 0 {
            (ResultsPanel::Discard, self.facts.leftovers.len(), 5, 20)
        } else {
            (ResultsPanel::Inventory, self.facts.inventory.len(), 8, 29)
        };
        if count <= visible {
            return Ok(());
        }
        let primitives = self
            .windows
            .get(&owner)
            .ok_or_else(|| invalid("results scrollbar owner absent"))?
            .primitives();
        let first = primitives
            .get(marker - 1)
            .ok_or_else(|| invalid("Results scrollbar first marker absent"))?;
        let anchor = primitives
            .get(1)
            .ok_or_else(|| invalid("Results scrollbar anchor absent"))?;
        let quarter = native_i32(
            f32::from(first.size.unwrap_or([0; 2])[1]) * first.scale.unwrap_or([1.0; 2])[1],
        )
        .ok_or_else(|| invalid("Results scrollbar marker extent is not finite"))?
            >> 2;
        let first_y = i32::from(position(primitives, marker)?[1]) - quarter;
        let last_y = i32::from(position(primitives, marker + visible - 1)?[1]) - quarter;
        let base_y = first_y - i32::from(anchor.position.unwrap_or([0; 2])[1]);
        let range_y = last_y.wrapping_sub(first_y).wrapping_add(1) as u32;
        self.open(ResultsPanel::ScrollBar(key), 4, None, [0; 2], sync, host)?;
        let null_slider = Primitive {
            position: Some([0; 2]),
            size: Some([0; 2]),
            scale: Some([1.0; 2]),
            depth: Some(0),
            masked_word: 0x8000_0000,
            attribute_mask: u32::MAX,
            masked_word_written: true,
            colours: Some([0; 4]),
            ..Default::default()
        };
        let slider = self
            .windows
            .get_mut(&ResultsPanel::ScrollBar(key))
            .ok_or_else(|| invalid("results scrollbar window absent"))?
            .primitive_mut(1);
        let width = slider.as_ref().map_or(0, |p| p.size.unwrap_or([0; 2])[0]);
        if let Some(slider) = slider {
            hide(slider, true);
        }
        let hidden_x = -10.0 - f32::from(width);
        self.scroll_bars.insert(
            key,
            ScrollBar {
                current_x: hidden_x,
                current_y: 0.0,
                target_y: 0.0,
                speed: 0.0,
                hidden_x,
                base_y,
                range_y,
                count,
                index: None,
                member: 4,
                once: false,
                paused: false,
                null_slider,
            },
        );
        Ok(())
    }
    fn play_scroll_bar(
        &mut self,
        key: u8,
        member: u16,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        if self.scroll_bars[&key].member == member {
            return Ok(());
        }
        let source = host.optional_paf(member)?;
        let window = self
            .windows
            .get_mut(&ResultsPanel::ScrollBar(key))
            .ok_or_else(|| invalid("results scrollbar window absent"))?;
        window.stop_all();
        if let Some(source) = source {
            window.play(member, source, sync);
        }
        let bar = self
            .scroll_bars
            .get_mut(&key)
            .ok_or_else(|| invalid("results scrollbar state absent"))?;
        bar.member = member;
        bar.paused = false;
        Ok(())
    }
    fn run_scroll_bars(
        &mut self,
        active: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        for key in self.scroll_bars.keys().copied().collect::<Vec<_>>() {
            let owner = if key == 0 {
                ResultsPanel::Discard
            } else {
                ResultsPanel::Inventory
            };
            let selection = if key == 0 {
                self.discard
            } else {
                self.inventory
            };
            if key == active && !selection.cancel && !selection.scrolling && !self.cursor.moving() {
                let bar = self
                    .scroll_bars
                    .get_mut(&key)
                    .ok_or_else(|| invalid("results scrollbar state absent"))?;
                let target =
                    (bar.range_y as f32 / (bar.count - 1) as f32) * selection.selected as f32;
                if bar.index != Some(selection.selected) || bar.target_y != target {
                    bar.target_y = target;
                    bar.speed = bar.speed.max((target - bar.current_y).abs() / 10.0);
                    if bar.current_x == bar.hidden_x {
                        bar.current_y = target;
                    }
                    let first = bar.index.is_none();
                    bar.index = Some(selection.selected);
                    bar.once = true;
                    bar.paused = false;
                    if first {
                        self.play_scroll_bar(key, 2, sync, host)?;
                    }
                }
            }
            if self.scroll_bars[&key].index.is_none() {
                continue;
            }
            let owner_idle = self.idle(owner);
            let line_held = self.cursor_lines[usize::from(key)].held;
            let bar = self
                .scroll_bars
                .get_mut(&key)
                .ok_or_else(|| invalid("results scrollbar state absent"))?;
            let target_x = if active == key || line_held {
                0.0
            } else {
                bar.hidden_x
            };
            if bar.current_x < target_x && owner_idle {
                bar.current_x = (bar.current_x + 4.0 * sync).min(target_x);
            } else if bar.current_x > target_x {
                bar.current_x = (bar.current_x - 4.0 * sync).max(target_x);
            }
            let member = if bar.current_y < bar.target_y {
                bar.current_y = (bar.current_y + bar.speed * sync).min(bar.target_y);
                if bar.current_y == bar.target_y {
                    bar.speed = 0.0;
                }
                Some(2)
            } else if bar.current_y > bar.target_y {
                bar.current_y = (bar.current_y - bar.speed * sync).max(bar.target_y);
                if bar.current_y == bar.target_y {
                    bar.speed = 0.0;
                }
                Some(0)
            } else if bar.index == Some(0) || bar.index == Some(bar.count - 1) {
                bar.once = true;
                Some(4)
            } else {
                None
            };
            if let Some(member) = member {
                self.play_scroll_bar(key, member, sync, host)?;
            }
            let bar = self
                .scroll_bars
                .get_mut(&key)
                .ok_or_else(|| invalid("results scrollbar state absent"))?;
            if bar.once {
                bar.once = false;
            } else {
                bar.paused = true;
            }
            let anchor = self.windows[&owner].primitives()[1];
            let at = anchor.position.unwrap_or([0; 2]);
            let base_x = f32::from(at[0])
                + f32::from(anchor.size.unwrap_or([0; 2])[0]) * anchor.scale.unwrap_or([1.0; 2])[0]
                - 10.0;
            let base_x =
                native_i32(base_x).ok_or_else(|| invalid("Results scrollbar X is not finite"))?;
            let location = [
                native_cursor_halfword(base_x as f32 + bar.current_x),
                native_cursor_halfword((i32::from(at[1]) + bar.base_y) as f32 + bar.current_y),
            ];
            let location = [
                location[0].ok_or_else(|| invalid("Results scrollbar X is not finite"))?,
                location[1].ok_or_else(|| invalid("Results scrollbar Y is not finite"))?,
            ];
            let alpha = self
                .windows
                .get(&ResultsPanel::Cursor)
                .and_then(|window| window.primitives().first())
                .and_then(|p| p.colours)
                .unwrap_or([0; 4])[0]
                & 0xff00_0000;
            let slider = self
                .windows
                .get_mut(&ResultsPanel::ScrollBar(key))
                .ok_or_else(|| invalid("results scrollbar window absent"))?
                .primitive_mut(1)
                .unwrap_or(&mut bar.null_slider);
            slider.position = Some(location);
            slider.depth = Some(anchor.depth.unwrap_or(0).wrapping_add(2));
            let mut colours = slider.colours.unwrap_or([0; 4]);
            for colour in &mut colours {
                *colour = (*colour & 0x00ff_ffff) | alpha;
            }
            slider.colours = Some(colours);
            hide(slider, bar.current_x == bar.hidden_x);
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn update_scroll_arrows(
        &mut self,
        owner: ResultsPanel,
        key: u8,
        up: usize,
        down: usize,
        first: usize,
        visible: usize,
        count: usize,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        for (panel, marker, member, needed) in [
            (ResultsPanel::Up(key), up, 0x5a, first != 0),
            (ResultsPanel::Down(key), down, 0x5c, first + visible < count),
        ] {
            if !needed {
                self.windows.remove(&panel);
            } else if !self.windows.contains_key(&panel) {
                let primitives = self
                    .windows
                    .get(&owner)
                    .ok_or_else(|| invalid("results scroll owner absent"))?
                    .primitives();
                self.open(
                    panel,
                    member,
                    None,
                    position(primitives, marker)?,
                    sync,
                    host,
                )?;
            }
        }
        Ok(())
    }
    fn update_level_display(
        &mut self,
        slot: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let card = &self.cards[usize::from(slot)];
        let level = self
            .levels
            .get_mut(&slot)
            .ok_or_else(|| invalid("results level panel state absent"))?;
        let old = [
            level.before_level,
            level.before[0],
            level.before[1],
            level.before[2],
            level.before[3],
            level.before[4],
        ];
        let current = [
            card.level,
            card.stats[0],
            card.stats[1],
            card.stats[2],
            card.stats[3],
            card.stats[4],
        ];
        level.displayed_level = card.level;
        level.displayed = card.stats;
        level.colours = std::array::from_fn(|lane| {
            if current[lane] > old[lane] {
                Some(0x8028_416e)
            } else if current[lane] < old[lane] {
                Some(0x8050_0a00)
            } else {
                None
            }
        });
        let at = self
            .windows
            .get(&ResultsPanel::Level(slot))
            .ok_or_else(|| invalid("level-up window absent"))?
            .primitives()
            .to_vec();
        for lane in 0..6 {
            let panel = ResultsPanel::Growth(slot, lane as u8);
            if current[lane] > old[lane] && !self.windows.contains_key(&panel) {
                self.open(panel, 0xd2, None, position(&at, 14 + lane)?, sync, host)?;
            }
        }
        Ok(())
    }
    fn update_card_visuals(
        &mut self,
        slot: u8,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let card = &mut self.cards[usize::from(slot)];
        let hero = card.source.controlled_hero;
        let leader = card.source.party_leader;
        let (alive, hp, ailment) =
            host.character_status(card.source.character, card.source.actor)?;
        card.source.hp = hp;
        card.source.ailment = ailment;
        let window = self
            .windows
            .get_mut(&ResultsPanel::Party(slot))
            .ok_or_else(|| invalid("results party window absent"))?;
        if let Some(p) = window.primitive_mut(12) {
            hide(p, !leader);
        }
        if let Some(p) = window.primitive_mut(9) {
            hide(p, card.source.actor.is_some() && (alive || hero));
        }
        let anchor = window.primitives().get(13).copied();
        let moving = !window.idle();
        if matches!(ailment, 0 | 10) {
            self.windows.remove(&ResultsPanel::Ailment(slot));
            return Ok(());
        }
        // The update defers the child while the card moves. Object
        // 14's entry pose is still beside the experience row; only its final
        // pose is the portrait's lower-left anchor.
        if moving {
            return Ok(());
        }
        if !self.windows.contains_key(&ResultsPanel::Ailment(slot)) {
            let anchor = anchor.ok_or_else(|| invalid("results ailment anchor absent"))?;
            let at = anchor
                .position
                .ok_or_else(|| invalid("results ailment anchor position absent"))?;
            let depth = anchor
                .depth
                .ok_or_else(|| invalid("results ailment anchor depth absent"))?;
            self.open(
                ResultsPanel::Ailment(slot),
                0xfa,
                Some(0xfc),
                at,
                sync,
                host,
            )?;
            let window = self
                .windows
                .get_mut(&ResultsPanel::Ailment(slot))
                .ok_or_else(|| invalid("results ailment window absent"))?;
            // The ailment icon puts object 2 one priority ahead of object 1,
            // as in the tactics party display.
            for (object, priority) in [(0, depth), (1, depth.wrapping_sub(1))] {
                if let Some(p) = window.primitive_mut(object) {
                    p.depth = Some(priority);
                }
            }
        }
        // The update also refreshes an existing child if the state changes.
        super::tactics_presentation::TacticsWindowManager::set_ailment_icon(
            &self.ailment_native,
            self.windows
                .get_mut(&ResultsPanel::Ailment(slot))
                .ok_or_else(|| invalid("results ailment window absent"))?,
            ailment,
        )?;
        Ok(())
    }
    /// Mod feature `kh2-combo`: the KH2 abilities the levels Jack gained in
    /// this battle teach him, in level order, each as its place in
    /// [`super::kh2_abilities::Ability::ALL`] plus one.
    /// Then, once, [`KH2_MAX_AP`] when any of those levels raised his AP.
    fn kh2_learned(&self) -> Vec<u8> {
        if !self.facts.kh2_learning {
            return Vec::new();
        }
        let levels: Vec<u8> = self
            .cards
            .iter()
            .filter(|card| card.source.character == 1)
            .filter_map(|card| card.source.reflection.as_ref())
            .flat_map(|reflection| reflection.levels.iter().map(|row| row.level))
            .collect();
        let mut rows: Vec<u8> = levels
            .iter()
            .filter_map(|level| super::kh2_progress::level_ability(*level))
            .filter_map(|ability| {
                super::kh2_abilities::Ability::ALL
                    .iter()
                    .position(|a| *a == ability)
                    .map(|at| at as u8 + 1)
            })
            .collect();
        // A level raises AP when it holds more than the one before it (the
        // same on either run type).
        if levels.iter().any(|level| {
            super::kh2_progress::level_ap(*level, false)
                > super::kh2_progress::level_ap(level.saturating_sub(1), false)
        }) {
            rows.push(KH2_MAX_AP);
        }
        rows
    }
    fn learning_panel(&self) -> Option<ResultsPanel> {
        [
            ResultsPanel::Link,
            ResultsPanel::Skill,
            ResultsPanel::Technique,
            ResultsPanel::Volty,
        ]
        .into_iter()
        .find(|panel| self.windows.contains_key(panel))
    }
    fn next(&mut self, state: ResultsState) {
        self.state = state;
        self.index = 0;
    }
    fn clear_learning(
        &mut self,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        for panel in [
            ResultsPanel::Link,
            ResultsPanel::Skill,
            ResultsPanel::Technique,
            ResultsPanel::Volty,
        ] {
            self.close(panel, sync, host)?;
        }
        self.learn_timer = f32::MAX;
        Ok(())
    }
    pub fn run(
        &mut self,
        pressed: u16,
        repeat: u16,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "results sync is invalid",
            ));
        }
        self.last_sync = sync;
        if !self.stopped {
            self.closing.retain(|panel| !panel.window.idle());
            if self.closing.is_empty() {
                self.closing_textures.clear();
            }
            if !self.frame_active && self.closing.is_empty() {
                self.framing = false;
            }
        }
        if self.stopped || self.pending_frame || !self.frame_active {
            return Ok(());
        }
        let confirm = repeat & pad::confirm_button() != 0;
        match self.state {
            ResultsState::Init => {
                if self.timer > 0.0 {
                    self.timer -= sync
                } else {
                    self.state = ResultsState::Experience
                }
            }
            ResultsState::Experience => {
                if self.elapsed_exp < self.total_exp {
                    let delta = if confirm {
                        self.total_exp.wrapping_sub(self.elapsed_exp)
                    } else {
                        self.increment
                            .min(self.total_exp.wrapping_sub(self.elapsed_exp))
                    };
                    self.elapsed_exp = self.elapsed_exp.wrapping_add(delta);
                    host.execute(ResultsCommand::Sound(if confirm {
                        ResultsSound::Ok
                    } else {
                        ResultsSound::Count
                    }))?;
                    for slot in 0..self.cards.len() {
                        let before_level = self.cards[slot].level;
                        let before = self.cards[slot].stats;
                        if self.cards[slot].add_experience(delta) {
                            let key = slot as u8;
                            if !self.levels.contains_key(&key) {
                                let markers = host
                                    .paf(0x70)?
                                    .evaluate(0.0, [host.paf_offset(0x70)?, 0])
                                    .primitives;
                                self.open(
                                    ResultsPanel::Level(key),
                                    0x78,
                                    Some(0x7a),
                                    position(&markers, slot + 5)?,
                                    sync,
                                    host,
                                )?;
                                self.levels.insert(
                                    key,
                                    LevelPanel {
                                        before_level,
                                        before,
                                        displayed_level: before_level,
                                        displayed: before,
                                        colours: [None; 6],
                                        timer: 120.0,
                                        revealed: false,
                                    },
                                );
                            }
                            if confirm {
                                self.levels
                                    .get_mut(&key)
                                    .ok_or_else(|| invalid("results level panel state absent"))?
                                    .timer = 60.0;
                            } else if self.levels[&key].timer < 60.0 {
                                self.update_level_display(key, sync, host)?;
                                let level = self
                                    .levels
                                    .get_mut(&key)
                                    .ok_or_else(|| invalid("results level panel state absent"))?;
                                level.before_level = self.cards[slot].level;
                                level.before = self.cards[slot].stats;
                                level.timer = 60.0;
                            }
                        }
                    }
                } else if confirm && self.levels.is_empty() {
                    self.next(ResultsState::SkillLevel)
                }
            }
            ResultsState::SkillLevel => {
                if self.index == 0 {
                    let rows = self.facts.skill_levels.clone();
                    for row in rows.into_iter().filter(|row| row.level != 1) {
                        if let Some(slot) = self
                            .cards
                            .iter()
                            .position(|card| card.source.character == row.character)
                        {
                            let markers = host
                                .paf(0x70)?
                                .evaluate(0.0, [host.paf_offset(0x70)?, 0])
                                .primitives;
                            self.open(
                                ResultsPanel::SkillLevel(slot as u8),
                                0x9c,
                                Some(0x9e),
                                position(&markers, slot + 9)?,
                                sync,
                                host,
                            )?;
                            self.skill_timers.insert(slot as u8, 30.0);
                            if let Some(window) =
                                self.windows.get_mut(&ResultsPanel::SkillLevel(slot as u8))
                            {
                                let original = window
                                    .primitives()
                                    .get(2)
                                    .and_then(|p| p.colours)
                                    .map_or(0x8080_8080, |c| c[0]);
                                self.skill_colours.insert(slot as u8, original);
                                for star in 0..5 {
                                    if let Some(p) = window.primitive_mut(star + 2) {
                                        p.colours = Some(
                                            [if star < usize::from(row.level.saturating_sub(1)) {
                                                0x8000_6480
                                            } else {
                                                original
                                            }; 4],
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if self.skill_timers.is_empty() {
                        self.next(ResultsState::Link)
                    } else {
                        self.index = 1;
                        host.execute(ResultsCommand::Sound(ResultsSound::Learned))?
                    }
                } else if confirm && self.skill_timers.values().all(|timer| *timer == f32::MAX) {
                    for slot in self.skill_timers.keys().copied().collect::<Vec<_>>() {
                        self.close(ResultsPanel::SkillLevel(slot), sync, host)?;
                        // Deleting the window deletes its star effect.
                        self.close(ResultsPanel::SkillStar(slot), sync, host)?;
                    }
                    self.skill_timers.clear();
                    self.next(ResultsState::Link)
                }
            }
            ResultsState::Link
            | ResultsState::Skill
            | ResultsState::Technique
            | ResultsState::Volty
            | ResultsState::Kh2Ability => self.run_learning(confirm, sync, host)?,
            ResultsState::ItemCaution => {
                if self.index == 0 {
                    if !self.facts.leftovers.iter().any(|row| row.caution_eligible) {
                        self.clear_native(sync, host)?;
                        self.state = ResultsState::End;
                    } else {
                        self.open(ResultsPanel::Caution, 0xca, Some(0xcc), [0; 2], sync, host)?;
                        self.index = 1;
                        host.execute(ResultsCommand::Sound(ResultsSound::Warning))?
                    }
                } else if confirm {
                    self.clear_native(sync, host)?;
                    self.next(ResultsState::ItemChoice)
                }
            }
            ResultsState::ItemChoice => self.run_selection(pressed, repeat, sync, host)?,
            ResultsState::End => {
                host.execute(ResultsCommand::Sound(ResultsSound::Ok))?;
                self.result = 1;
            }
        }
        if self.windows.contains_key(&ResultsPanel::Items)
            && self.idle(ResultsPanel::Items)
            && !self.item_scrolling
        {
            let directions = if repeat & 0xff0f == 0 {
                repeat & 0xf0
            } else {
                0
            };
            if directions & pad::UP != 0 && self.item_first > 0 {
                self.item_scrolling = true;
                self.play(ResultsPanel::Items, 0x8e, sync, host)?;
                self.item_display_first = self.item_first;
                self.item_first -= 1;
                self.item_incoming = Some(self.item_first);
                self.update_item_icons();
            } else if directions & pad::DOWN != 0 && self.item_first + 5 < self.display_items.len()
            {
                self.item_scrolling = true;
                self.play(ResultsPanel::Items, 0x8c, sync, host)?;
                self.item_display_first = self.item_first;
                self.item_incoming = Some(self.item_first + 5);
                self.item_first += 1;
                self.update_item_icons();
            }
        }
        // The manager's state runs before the child window bodies. A hold
        // finishing during this Run can be accepted only by a later Run.
        self.run_panels(sync, host)?;
        Ok(())
    }
    fn run_learning(
        &mut self,
        confirm: bool,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let (panel, layout, entry, next, rows) = match self.state {
            ResultsState::Link => (
                ResultsPanel::Link,
                0xdc,
                0xde,
                ResultsState::Skill,
                if self.facts.learned_link == 0 {
                    Vec::new()
                } else {
                    vec![self.facts.learned_link]
                },
            ),
            ResultsState::Skill => (
                ResultsPanel::Skill,
                0x84,
                0x86,
                ResultsState::Technique,
                self.facts.learned_skills.clone(),
            ),
            ResultsState::Technique => (
                ResultsPanel::Technique,
                0x7e,
                0x80,
                ResultsState::Volty,
                self.facts.learned_attacks.clone(),
            ),
            ResultsState::Volty => (
                ResultsPanel::Volty,
                0x104,
                0x106,
                ResultsState::Kh2Ability,
                self.facts.learned_volty.clone(),
            ),
            ResultsState::Kh2Ability => (
                ResultsPanel::Technique,
                0x7e,
                0x80,
                ResultsState::ItemCaution,
                self.kh2_learned(),
            ),
            _ => return Ok(()),
        };
        if rows.is_empty() {
            self.clear_learning(sync, host)?;
            self.next(next);
            return Ok(());
        }
        if self.index == 0 || (confirm && self.learn_timer == f32::MAX) {
            self.clear_learning(sync, host)?;
            if let Some(id) = rows.get(self.index) {
                self.learn_id = *id;
                let markers = self
                    .windows
                    .get(&ResultsPanel::LearnMarkers)
                    .ok_or_else(|| invalid("results learning marker window absent"))?
                    .primitives();
                let at = position(markers, 2)?;
                self.open(panel, layout, Some(entry), at, sync, host)?;
                self.learn_timer = 30.0;
                self.index += 1;
                host.execute(ResultsCommand::Sound(ResultsSound::Learned))?
            } else {
                self.next(next)
            }
        }
        Ok(())
    }
    fn run_selection(
        &mut self,
        pressed: u16,
        repeat: u16,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        if self.facts.leftovers.is_empty() {
            self.next(ResultsState::End);
            return Ok(());
        }
        if !self.windows.contains_key(&ResultsPanel::Discard) {
            self.open(ResultsPanel::Comment, 0xc4, Some(0xc6), [0; 2], sync, host)?;
            self.open(ResultsPanel::ItemInfo, 0xbe, Some(0xc0), [0; 2], sync, host)?;
            self.open(ResultsPanel::Discard, 0xaa, Some(0xac), [0; 2], sync, host)?;
            self.open(
                ResultsPanel::Inventory,
                0x90,
                Some(0x92),
                [0; 2],
                sync,
                host,
            )?;
            self.open(ResultsPanel::Cursor, 0xe4, None, [0; 2], sync, host)?;
            self.update_selection_icons(false);
            self.update_selection_icons(true);
            return Ok(());
        }
        // The item-choice state precedes the children's push handlers. Decisions made by a child
        // therefore change the owning selector only on the following Run.
        if let Some(decision) = self.selection_decision.take() {
            match decision {
                SelectionDecision::Inventory => {
                    self.inventory_active = true;
                    self.clear_selection_arrows(0);
                    self.play(ResultsPanel::Inventory, 0x98, sync, host)?;
                }
                SelectionDecision::CancelInventory => {
                    self.inventory_active = false;
                    self.clear_selection_arrows(1);
                    self.cursor_lines[0].held = false;
                    self.play(ResultsPanel::Discard, 0xb2, sync, host)?;
                }
                SelectionDecision::Swap => {
                    let row = self.facts.inventory[self.inventory.selected];
                    let incoming = self.facts.leftovers[self.discard.selected].item;
                    if let Some(previous) = host.swap(row.inventory_index, incoming)? {
                        // The inventory list rebuilds its rows after an item
                        // change. The discard row copies only four
                        // possession bytes, preserving its own flags.
                        let rows = host.inventory()?;
                        if rows.len() > crate::inventory::TOTAL_CAPACITY {
                            return Err(invalid(
                                "results inventory exceeds native rows after exchange",
                            ));
                        }
                        self.facts.inventory = rows;
                        self.facts.leftovers[self.discard.selected].item = previous;
                        self.inventory.selected = self
                            .inventory
                            .selected
                            .min(self.facts.inventory.len().saturating_sub(1));
                        self.inventory.first = self
                            .inventory
                            .first
                            .min(self.facts.inventory.len().saturating_sub(8));
                        self.inventory.display_first = self.inventory.first;
                        self.inventory.incoming = None;
                        self.init_scroll_bar(1, sync, host)?;
                        self.update_selection_icons(true);
                        self.update_selection_icons(false);
                    } else {
                        host.execute(ResultsCommand::Sound(ResultsSound::Warning))?;
                    }
                    self.inventory_active = false;
                    self.clear_selection_arrows(1);
                    self.cursor_lines[0].held = false;
                    self.play(ResultsPanel::Discard, 0xb2, sync, host)?;
                }
                SelectionDecision::Finish => self.next(ResultsState::End),
            }
            return Ok(());
        }
        let directions = if repeat & 0xff0f == 0 {
            repeat & 0xf0
        } else {
            0
        };
        if let Some(selection) = self.ask_selection {
            let marker = if selection == 1 { 3 } else { 5 };
            self.run_cursor(ResultsPanel::Ask, marker, false, sync, host)?;
            self.run_scroll_bars(2, sync, host)?;
            if !self.idle(ResultsPanel::Ask) || self.cursor.moving() {
                return Ok(());
            }
            if directions & (pad::UP | pad::DOWN) != 0 {
                self.ask_selection = Some(if selection == 1 { 2 } else { 1 });
                host.execute(ResultsCommand::Sound(ResultsSound::Cursor))?;
            } else if repeat & (pad::cancel_button() | pad::confirm_button()) != 0 {
                let yes = repeat & pad::confirm_button() != 0 && selection == 1;
                self.close(ResultsPanel::Ask, sync, host)?;
                self.ask_selection = None;
                host.execute(ResultsCommand::Sound(if yes {
                    ResultsSound::Ok
                } else {
                    ResultsSound::Cancel
                }))?;
                if yes {
                    self.selection_decision = Some(SelectionDecision::Finish);
                }
            }
            return Ok(());
        }
        let active = self.inventory_active;
        let panel = if active {
            ResultsPanel::Inventory
        } else {
            ResultsPanel::Discard
        };
        let count = if active {
            self.facts.inventory.len()
        } else {
            self.facts.leftovers.len()
        };
        let visible = if active { 8 } else { 5 };
        let mut selection = if active { self.inventory } else { self.discard };
        let marker = if selection.cancel {
            31
        } else {
            (if active { 29 } else { 20 }) + selection.selected.saturating_sub(selection.first)
        };
        self.run_cursor(panel, marker, selection.scrolling, sync, host)?;
        self.run_scroll_bars(u8::from(active), sync, host)?;
        if !self.idle(panel) || self.cursor.moving() {
            return Ok(());
        }
        if selection.scrolling {
            selection.scrolling = false;
            selection.display_first = selection.first;
            selection.incoming = None;
            self.play(panel, if active { 0x96 } else { 0xb0 }, sync, host)?;
            if active {
                self.inventory = selection;
            } else {
                self.discard = selection;
            }
            self.update_selection_icons(active);
            return Ok(());
        }
        self.update_scroll_arrows(
            panel,
            u8::from(active) + 1,
            if active { 40 } else { 28 },
            if active { 41 } else { 29 },
            selection.first,
            visible,
            count,
            sync,
            host,
        )?;
        let old = selection;
        // Neither list's press handler tests L2/R2, so a list that fits has
        // no page. The scroll is bound only past the visible rows; the cursor
        // then pages on the repeat word, after Up at the top row or Down at
        // the bottom row and after the press handler.
        let bound = count > visible;
        let edge = bound
            && !selection.cancel
            && (directions & pad::UP != 0 && selection.selected == selection.first
                || directions & pad::DOWN != 0
                    && selection.selected + 1 == (selection.first + visible).min(count));
        let mut turn = if bound && !edge {
            crate::message::list_navigation::shoulder_page_bound(true, pressed, repeat)
        } else {
            None
        };
        // The press handler acts first. Only its warning confirm (an unavailable
        // row) leaves the cursor point, hold and work flag alone; the
        // other confirm/cancel branches stop the window, move to End or open
        // the caution child, so the page is not taken.
        let mut warned = false;
        if turn.is_some() && repeat & (pad::cancel_button() | pad::confirm_button()) != 0 {
            let unavailable = count != 0
                && if active {
                    self.facts.inventory[selection.selected].unavailable
                } else {
                    self.facts.leftovers[selection.selected].unavailable
                };
            if repeat & pad::cancel_button() == 0 && !(!active && selection.cancel) && unavailable {
                host.execute(ResultsCommand::Sound(ResultsSound::Warning))?;
                warned = true;
            } else {
                turn = None;
            }
        }
        let page = turn.is_some();
        if let Some((next, fresh)) = turn {
            page_selection(&mut selection, count, visible, next, !active, fresh);
        } else if selection.cancel {
            // The fixed cancel point is separate from the current page. UP
            // re-enters the final item/page, DOWN re-enters the first one.
            if directions & pad::UP != 0 && count != 0 {
                selection.first = count.saturating_sub(visible);
                selection.selected = count - 1;
                selection.cancel = false;
            } else if directions & pad::DOWN != 0 && count != 0 {
                selection.first = 0;
                selection.selected = 0;
                selection.cancel = false;
            }
        } else if directions & pad::UP != 0 {
            if selection.selected > selection.first {
                selection.selected -= 1;
            } else if selection.first != 0 {
                selection.first -= 1;
                selection.selected -= 1;
            } else if count <= visible {
                if active {
                    selection.selected = count.saturating_sub(1);
                } else {
                    selection.cancel = true;
                }
            }
        } else if directions & pad::DOWN != 0 {
            if selection.selected + 1 < (selection.first + visible).min(count) {
                selection.selected += 1;
            } else if selection.first + visible < count {
                selection.first += 1;
                selection.selected += 1;
            } else if !active {
                selection.cancel = true;
            } else if count <= visible {
                selection.selected = 0;
            }
        }
        if selection.first != old.first {
            if !old.cancel && !page {
                selection.scrolling = true;
                selection.incoming = Some(if selection.first < old.first {
                    selection.first
                } else {
                    selection.first + visible - 1
                });
                self.play(
                    panel,
                    if selection.first < old.first {
                        if active { 0xbc } else { 0xb8 }
                    } else if active {
                        0xba
                    } else {
                        0xb6
                    },
                    sync,
                    host,
                )?;
            } else {
                selection.display_first = selection.first;
                selection.incoming = None;
            }
        }
        if selection != old {
            host.execute(ResultsCommand::Sound(ResultsSound::Cursor))?;
        }
        if active {
            self.inventory = selection;
        } else {
            self.discard = selection;
        }
        self.update_selection_icons(active);
        if warned {
            // This Run's push handler already played its warning before the page.
        } else if repeat & pad::cancel_button() != 0 {
            if active {
                self.play(ResultsPanel::Inventory, 0x9a, sync, host)?;
                self.selection_decision = Some(SelectionDecision::CancelInventory);
                host.execute(ResultsCommand::Sound(ResultsSound::Cancel))?;
            } else if !selection.cancel {
                // Cancel from a row moves to the End cursor point;
                // only a second decision there opens the caution question.
                self.discard.cancel = true;
                host.execute(ResultsCommand::Sound(ResultsSound::Cancel))?;
            } else {
                self.open(ResultsPanel::Ask, 0xfe, Some(0x100), [0; 2], sync, host)?;
                self.clear_selection_arrows(0);
                self.ask_selection = Some(1);
                host.execute(ResultsCommand::Sound(ResultsSound::Ok))?;
            }
        } else if repeat & pad::confirm_button() != 0 {
            if !active && selection.cancel {
                self.open(ResultsPanel::Ask, 0xfe, Some(0x100), [0; 2], sync, host)?;
                self.clear_selection_arrows(0);
                self.ask_selection = Some(1);
                host.execute(ResultsCommand::Sound(ResultsSound::Ok))?;
            } else if count != 0 {
                let unavailable = if active {
                    self.facts.inventory[selection.selected].unavailable
                } else {
                    self.facts.leftovers[selection.selected].unavailable
                };
                if unavailable {
                    host.execute(ResultsCommand::Sound(ResultsSound::Warning))?;
                } else {
                    if !active {
                        self.cursor_lines[0].held = true;
                    }
                    self.play(panel, if active { 0x9a } else { 0xb4 }, sync, host)?;
                    self.selection_decision = Some(if active {
                        SelectionDecision::Swap
                    } else {
                        SelectionDecision::Inventory
                    });
                    host.execute(ResultsCommand::Sound(ResultsSound::Ok))?;
                }
            }
        }
        Ok(())
    }
    fn run_cursor(
        &mut self,
        panel: ResultsPanel,
        object: usize,
        scrolling: bool,
        sync: f32,
        host: &mut impl ResultsPresentationHost,
    ) -> io::Result<()> {
        let primitives = self
            .windows
            .get(&panel)
            .ok_or_else(|| invalid("results cursor owner absent"))?
            .primitives();
        let at = position(primitives, object)?;
        let key =
            selector_key(panel).ok_or_else(|| invalid("Results cursor has no selector owner"))?;
        let target = primitives[object - 1];
        let previous = self.cursor_target;
        self.cursor.run_scrolling(
            Some(((u32::from(key) << 16) | object as u32, at.map(f32::from))),
            sync,
            scrolling,
        );
        self.cursor_target = Some((key, object));
        let stable = previous == self.cursor_target && !self.cursor.moving() && !scrolling;
        for line_key in 0..3u8 {
            if self.cursor_lines[usize::from(line_key)].held {
                continue;
            }
            let line_panel = ResultsPanel::CursorLine(line_key);
            let Some(window) = self.windows.get_mut(&line_panel) else {
                continue;
            };
            let Some(line) = window.primitive_mut(0) else {
                continue;
            };
            if line_key != key || !stable {
                hide(line, true);
                self.cursor_lines[usize::from(line_key)].target = None;
                continue;
            }
            let changed = self.cursor_lines[usize::from(line_key)].target != Some(object);
            line.position = target.position;
            hide(line, false);
            if changed {
                let size = line
                    .size
                    .ok_or_else(|| invalid("Results cursor-line source extent absent"))?;
                if size.contains(&0) {
                    return Err(invalid("Results cursor-line source extent is zero"));
                }
                let target_size = target.size.unwrap_or([0; 2]);
                let scale = target.scale.unwrap_or([1.0; 2]);
                line.scale = Some(std::array::from_fn(|axis| {
                    f32::from(target_size[axis]) * scale[axis] / f32::from(size[axis])
                }));
                line.depth = Some(target.depth.unwrap_or(0).wrapping_sub(1));
                self.cursor_lines[usize::from(line_key)].target = Some(object);
                window.stop(8);
                window.play(8, host.paf(8)?, sync);
            }
        }
        Ok(())
    }
    fn clear_selection_arrows(&mut self, key: u8) {
        self.windows.remove(&ResultsPanel::Up(key + 1));
        self.windows.remove(&ResultsPanel::Down(key + 1));
    }
    pub fn frames(&self) -> Vec<ResultsMenuFrame> {
        if !self.shown {
            return Vec::new();
        }
        let mut frames = self
            .windows
            .iter()
            .filter(|(panel, _)| !matches!(panel, ResultsPanel::LearnMarkers))
            .map(|(panel, window)| {
                let draws = self.draws(*panel);
                ResultsMenuFrame {
                    panel: *panel,
                    pose: Arc::new(glyph_pose(window.pose(), &draws)),
                    draws,
                    native: self.native.clone(),
                    text: self.text.clone(),
                    cursor_position: if *panel == ResultsPanel::Cursor {
                        self.cursor.draw_position()
                    } else {
                        None
                    },
                }
            })
            .collect::<Vec<_>>();
        frames.extend(self.closing.iter().map(|closing| ResultsMenuFrame {
            panel: closing.panel,
            pose: Arc::new(glyph_pose(closing.window.pose(), &closing.draws)),
            draws: closing.draws.clone(),
            native: self.native.clone(),
            text: self.text.clone(),
            cursor_position: None,
        }));
        frames
    }

    fn draws(&self, panel: ResultsPanel) -> Vec<ResultDraw> {
        let mut result = Vec::new();
        let packet = |result: &mut Vec<ResultDraw>, object, source, packet| {
            result.push(ResultDraw {
                object,
                value: ResultDrawValue::Packet {
                    source,
                    packet,
                    centre: false,
                },
                colour: None,
            })
        };
        let number = |result: &mut Vec<ResultDraw>, object, value, digits| {
            result.push(ResultDraw {
                object,
                value: ResultDrawValue::Number { value, digits },
                colour: None,
            })
        };
        match panel {
            ResultsPanel::Experience => {
                packet(&mut result, 3, 5, 0x13);
                number(
                    &mut result,
                    4,
                    self.total_exp.wrapping_sub(self.elapsed_exp),
                    7,
                );
                packet(&mut result, 6, 5, 0x14);
                number(&mut result, 7, self.facts.money as i32, 8)
            }
            ResultsPanel::Items => {
                packet(&mut result, 26, 5, 6);
                for (i, row) in self
                    .display_items
                    .iter()
                    .skip(self.item_display_first)
                    .take(5)
                    .enumerate()
                {
                    result.push(ResultDraw {
                        object: 2 + i as u16,
                        value: ResultDrawValue::ItemIcon { number: row.number },
                        colour: None,
                    });
                    result.push(ResultDraw {
                        object: 8 + i as u16,
                        value: ResultDrawValue::Item { number: row.number },
                        colour: None,
                    });
                    number(&mut result, 14 + i as u16, i32::from(row.quantity), 2)
                }
                if let Some(row) = self
                    .item_incoming
                    .and_then(|index| self.display_items.get(index))
                {
                    result.push(ResultDraw {
                        object: 7,
                        value: ResultDrawValue::ItemIcon { number: row.number },
                        colour: None,
                    });
                    result.push(ResultDraw {
                        object: 13,
                        value: ResultDrawValue::Item { number: row.number },
                        colour: None,
                    });
                    number(&mut result, 19, i32::from(row.quantity), 2)
                }
            }
            ResultsPanel::Party(slot) => {
                let card = &self.cards[usize::from(slot)];
                result.push(ResultDraw {
                    object: 2,
                    value: ResultDrawValue::Face {
                        character: card.source.character as u16,
                        variant: card.source.variant,
                    },
                    colour: None,
                });
                result.push(ResultDraw {
                    object: 3,
                    value: ResultDrawValue::Words(card.source.name.clone()),
                    colour: None,
                });
                number(&mut result, 5, card.level, 2);
                number(&mut result, 7, card.remaining, 7);
                result.push(ResultDraw {
                    object: 9,
                    value: ResultDrawValue::Health {
                        value: card.source.hp,
                        maximum: card.stats[0],
                    },
                    colour: None,
                });
            }
            ResultsPanel::Level(slot) => {
                let level = &self.levels[&slot];
                for (i, id) in [0xe, 0xf, 0x10, 0x11, 0x12].into_iter().enumerate() {
                    packet(&mut result, 3 + i as u16, 5, id)
                }
                result.push(ResultDraw {
                    object: 8,
                    value: ResultDrawValue::Number {
                        value: level.displayed_level,
                        digits: 2,
                    },
                    colour: level.colours[0],
                });
                for lane in 0..5 {
                    result.push(ResultDraw {
                        object: 9 + lane as u16,
                        value: ResultDrawValue::Number {
                            value: level.displayed[lane],
                            digits: if lane == 0 { 4 } else { 3 },
                        },
                        colour: level.colours[lane + 1],
                    })
                }
            }
            ResultsPanel::SkillLevel(slot) => {
                if let Some(row) = self
                    .facts
                    .skill_levels
                    .iter()
                    .rev()
                    .find(|row| row.character == self.cards[usize::from(slot)].source.character)
                    && (1..40).contains(&row.row)
                {
                    packet(&mut result, 2, SKILL_TEXT, u16::from(row.row - 1));
                }
            }
            ResultsPanel::Link => {
                if (1..11).contains(&self.learn_id) {
                    packet(&mut result, 2, 6, u16::from(self.learn_id - 1));
                }
                packet(&mut result, 3, 5, 5)
            }
            ResultsPanel::Skill => {
                if (1..40).contains(&self.learn_id) {
                    packet(&mut result, 2, SKILL_TEXT, u16::from(self.learn_id - 1));
                }
                packet(&mut result, 3, 5, 5)
            }
            ResultsPanel::Technique
                if self.state == ResultsState::Kh2Ability && self.learn_id == KH2_MAX_AP =>
            {
                // Max AP: one line alone, worded as the max MP card is.
                result.push(ResultDraw {
                    object: 2,
                    value: ResultDrawValue::Kh2Text("card_max_ap".to_owned()),
                    colour: None,
                })
            }
            ResultsPanel::Technique if self.state == ResultsState::Kh2Ability => {
                // A KH2 ability: its name, Radiata's own learned caption, and
                // the card's ability icon in the weapon icon's place.
                if let Some(ability) = usize::from(self.learn_id)
                    .checked_sub(1)
                    .and_then(|at| super::kh2_abilities::Ability::ALL.get(at))
                {
                    result.push(ResultDraw {
                        object: 2,
                        value: ResultDrawValue::Kh2Text(format!("{}_name", ability.key())),
                        colour: None,
                    });
                }
                packet(&mut result, 3, 5, 5);
                result.push(ResultDraw {
                    object: 4,
                    value: ResultDrawValue::Kh2Icon("ability".to_owned()),
                    colour: None,
                })
            }
            ResultsPanel::Technique => {
                let weapon = self.learn_id & 15;
                let level = self.learn_id >> 4;
                packet(
                    &mut result,
                    2,
                    TECHNIQUE_TEXT_BASE + u32::from(weapon),
                    u16::from(level) * 2,
                );
                packet(&mut result, 3, 5, 5);
                result.push(ResultDraw {
                    object: 4,
                    value: ResultDrawValue::Weapon(weapon.wrapping_sub(1)),
                    colour: None,
                })
            }
            ResultsPanel::Volty => {
                let weapon = self.learn_id;
                // The volty-get state passes (weapon << 4) | 10 to the child;
                // the technique message selects packet 2 * 10, independently
                // of the weapon type.
                packet(&mut result, 3, TECHNIQUE_TEXT_BASE + u32::from(weapon), 20);
                packet(&mut result, 4, 5, 5);
                result.push(ResultDraw {
                    object: 5,
                    value: ResultDrawValue::Weapon(weapon.wrapping_sub(1)),
                    colour: None,
                })
            }
            ResultsPanel::Caution => packet(&mut result, 3, 5, 10),
            ResultsPanel::Comment => packet(&mut result, 2, 5, 9),
            ResultsPanel::Discard | ResultsPanel::Inventory => {
                let inventory = panel == ResultsPanel::Inventory;
                if inventory {
                    packet(&mut result, 38, 5, 7);
                } else {
                    packet(&mut result, 26, 5, 8);
                    packet(&mut result, 30, 5, 11);
                }
                let selection = if inventory {
                    self.inventory
                } else {
                    self.discard
                };
                let first = selection.display_first;
                let rows: Vec<_> = if inventory {
                    self.facts
                        .inventory
                        .iter()
                        .map(|row| (row.item, row.unavailable))
                        .collect()
                } else {
                    self.facts
                        .leftovers
                        .iter()
                        .map(|row| (row.item, row.unavailable))
                        .collect()
                };
                let count = if inventory { 8 } else { 5 };
                let names = if inventory { 11 } else { 8 };
                let quantities = if inventory { 20 } else { 14 };
                let displayed = rows
                    .iter()
                    .copied()
                    .skip(first)
                    .take(count)
                    .enumerate()
                    .map(|(index, row)| {
                        (
                            2 + index as u16,
                            names + index as u16,
                            quantities + index as u16,
                            row,
                        )
                    })
                    .chain(
                        selection
                            .incoming
                            .and_then(|index| rows.get(index).copied())
                            .map(|row| {
                                (
                                    2 + count as u16,
                                    names + count as u16,
                                    quantities + count as u16,
                                    row,
                                )
                            }),
                    );
                for (icon, name, quantity, (item, unavailable)) in displayed {
                    let colour = unavailable.then_some(0x8028_2828);
                    result.push(ResultDraw {
                        object: icon,
                        value: ResultDrawValue::ItemIcon {
                            number: item.item(),
                        },
                        colour,
                    });
                    result.push(ResultDraw {
                        object: name,
                        value: ResultDrawValue::Item {
                            number: item.item(),
                        },
                        colour,
                    });
                    result.push(ResultDraw {
                        object: quantity,
                        value: ResultDrawValue::Number {
                            value: i32::from(item.quantity()),
                            digits: 2,
                        },
                        colour,
                    })
                }
            }
            ResultsPanel::Ask => {
                packet(&mut result, 8, 5, 24);
                packet(&mut result, 4, 5, 25);
                packet(&mut result, 6, 5, 26)
            }
            ResultsPanel::ItemInfo => {
                let item = if self.inventory_active {
                    self.facts
                        .inventory
                        .get(self.inventory.selected)
                        .map(|row| row.item)
                } else if self.discard.cancel {
                    None
                } else {
                    self.facts
                        .leftovers
                        .get(self.discard.selected)
                        .map(|row| row.item)
                };
                if let Some(item) = item.filter(|item| item.item() != 0) {
                    result.push(ResultDraw {
                        object: 2,
                        value: ResultDrawValue::Description {
                            number: item.item(),
                        },
                        colour: None,
                    });
                }
            }
            _ => {}
        }
        result
    }
    pub fn retained_bytes(&self) -> usize {
        self.native.len()
            + self.ailment_native.len()
            + self.text.values().map(|text| text.len()).sum::<usize>()
            + texture_bytes(&self.closing_textures)
            + self
                .windows
                .values()
                .map(BattlePafWindow::retained_bytes)
                .sum::<usize>()
            + self.cards.capacity() * size_of::<Card>()
            + self
                .cards
                .iter()
                .map(|card| {
                    card.source.name.capacity() * 2
                        + card
                            .source
                            .reflection
                            .as_ref()
                            .map_or(0, ReflectionRecord::retained_bytes)
                })
                .sum::<usize>()
            + self.facts.drops.capacity() * size_of::<DroppedItem>()
            + self.display_items.capacity() * size_of::<DisplayItem>()
            + self.facts.characters.capacity() * size_of::<ResultCharacter>()
            + self
                .facts
                .characters
                .iter()
                .map(character_bytes)
                .sum::<usize>()
            + self.facts.leftovers.capacity() * size_of::<ResultDrop>()
            + self.facts.inventory.capacity() * size_of::<ResultInventoryRow>()
            + self.facts.skill_levels.capacity() * size_of::<SkillLevelUp>()
            + self.facts.learned_skills.capacity()
            + self.facts.learned_attacks.capacity()
            + self.facts.learned_volty.capacity()
            + self.scroll_bars.len() * size_of::<ScrollBar>()
            + self.closing.capacity() * size_of::<ClosingPanel>()
            + self
                .closing
                .iter()
                .map(|closing| {
                    closing.window.retained_bytes()
                        + closing.draws.capacity() * size_of::<ResultDraw>()
                        + closing
                            .draws
                            .iter()
                            .map(|draw| match &draw.value {
                                ResultDrawValue::Words(words) => words.capacity() * 2,
                                _ => 0,
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            u32::from(self.shown),
            u32::from(self.stopped),
            u32::from(self.pending_frame),
            u32::from(self.framing),
            u32::from(self.resume_time),
            self.result as u32,
            self.state as u32,
            self.elapsed_exp as u32,
            self.total_exp as u32,
            self.timer.to_bits(),
            self.increment as u32,
            self.index as u32,
            u32::from(self.saved_pause_byte),
            u32::from(self.frame_active),
            u32::from(self.face_icons_attached),
            self.last_sync.to_bits(),
            self.learn_timer.to_bits(),
            u32::from(self.learn_id),
            self.item_first as u32,
            self.item_display_first as u32,
            self.item_incoming.map_or(u32::MAX, |index| index as u32),
            u32::from(self.item_scrolling),
            u32::from(self.inventory_active),
            self.ask_selection.map_or(u32::MAX, u32::from),
            self.selection_decision
                .map_or(u32::MAX, |decision| decision as u32),
        ] {
            fold(value)
        }
        fold_textures(&self.closing_textures, fold);
        for selection in [self.discard, self.inventory] {
            fold(selection.selected as u32);
            fold(selection.first as u32);
            fold(selection.display_first as u32);
            fold(selection.incoming.map_or(u32::MAX, |index| index as u32));
            fold(u32::from(selection.cancel));
            fold(u32::from(selection.scrolling))
        }
        self.cursor.fold_digest(fold);
        fold(u32::from(self.cursor_target.is_some()));
        if let Some((key, object)) = self.cursor_target {
            fold(u32::from(key));
            fold(object as u32);
        }
        for line in &self.cursor_lines {
            fold(line.target.map_or(u32::MAX, |object| object as u32));
            fold(u32::from(line.held));
        }
        fold(self.scroll_bars.len() as u32);
        for (key, bar) in &self.scroll_bars {
            fold(u32::from(*key));
            for value in [
                bar.current_x,
                bar.current_y,
                bar.target_y,
                bar.speed,
                bar.hidden_x,
            ] {
                fold(value.to_bits());
            }
            fold(bar.base_y as u32);
            fold(bar.range_y);
            fold(bar.count as u32);
            fold(bar.index.map_or(u32::MAX, |index| index as u32));
            fold(u32::from(bar.member));
            fold(u32::from(bar.once));
            fold(u32::from(bar.paused));
            let null_pose = lycoris_formats::paf::Sequence {
                clock: 0.0,
                offset: [0; 2],
                primitives: vec![bar.null_slider],
                scratch_records: 0,
            }
            .snapshot();
            super::window_frame::fold_pose(&null_pose, fold);
        }
        fold(self.display_items.len() as u32);
        for item in &self.display_items {
            fold(u32::from(item.number));
            fold(u32::from(item.quantity));
        }
        fold_bytes(&self.native, fold);
        fold_bytes(&self.ailment_native, fold);
        for (key, text) in &self.text {
            fold(*key);
            fold_bytes(text, fold)
        }
        for (panel, window) in &self.windows {
            fold(panel.key());
            window.fold_digest(fold)
        }
        fold(self.closing.len() as u32);
        for closing in &self.closing {
            closing.window.fold_digest(fold);
            ResultsMenuFrame {
                panel: closing.panel,
                pose: Arc::new(closing.window.pose()),
                draws: closing.draws.clone(),
                native: Arc::from([]),
                text: BTreeMap::new(),
                cursor_position: None,
            }
            .fold_digest(fold);
        }
        for card in &self.cards {
            fold_character(&card.source, fold);
            fold(card.source.character);
            fold(
                card.source
                    .actor
                    .map_or(u32::MAX, |actor| actor.index as u32),
            );
            fold(card.source.actor.map_or(0, |actor| actor.generation));
            fold(card.level as u32);
            for value in card.stats {
                fold(value as u32)
            }
            fold(card.remaining as u32);
            fold(card.experience as u32);
            fold(card.growth as u32);
            for threshold in card.source.next_experience {
                fold(threshold as u32)
            }
            if let Some(reflection) = &card.source.reflection {
                reflection.fold_digest(fold)
            }
        }
        for (slot, level) in &self.levels {
            fold(u32::from(*slot));
            fold(level.before_level as u32);
            for value in level.before {
                fold(value as u32)
            }
            fold(level.displayed_level as u32);
            for value in level.displayed {
                fold(value as u32);
            }
            for colour in level.colours {
                fold(u32::from(colour.is_some()));
                if let Some(colour) = colour {
                    fold(colour);
                }
            }
            fold(level.timer.to_bits());
            fold(u32::from(level.revealed))
        }
        for (slot, timer) in &self.skill_timers {
            fold(u32::from(*slot));
            fold(timer.to_bits())
        }
        for (slot, colour) in &self.skill_colours {
            fold(u32::from(*slot));
            fold(*colour)
        }
        for row in &self.facts.inventory {
            fold(u32::from_le_bytes(row.item.0));
            fold(row.inventory_index);
            fold(u32::from(row.unavailable))
        }
        for row in &self.facts.leftovers {
            fold(u32::from_le_bytes(row.item.0));
            fold(u32::from(row.unavailable));
            fold(u32::from(row.caution_eligible))
        }
        fold(self.facts.money);
        fold(self.facts.experience);
        fold(self.facts.obtained_drop_count as u32);
        fold(self.facts.characters.len() as u32);
        for character in &self.facts.characters {
            fold_character(character, fold);
        }
        fold(u32::from(self.facts.learned_link));
        for row in &self.facts.drops {
            fold(u32::from(row.item));
            fold(u32::from(row.count));
            fold(u32::from(row.flags));
            fold(u32::from(row.source))
        }
        for row in &self.facts.skill_levels {
            fold(row.character);
            fold(u32::from(row.row));
            fold(u32::from(row.level))
        }
        for rows in [
            &self.facts.learned_skills,
            &self.facts.learned_attacks,
            &self.facts.learned_volty,
        ] {
            fold_bytes(rows, fold)
        }
    }
}
fn selector_key(panel: ResultsPanel) -> Option<u8> {
    match panel {
        ResultsPanel::Discard => Some(0),
        ResultsPanel::Inventory => Some(1),
        ResultsPanel::Ask => Some(2),
        _ => None,
    }
}
fn native_i32(value: f32) -> Option<i32> {
    value.is_finite().then_some(value as i32)
}
/// The discard and generic item-list pagers, reached only through a bound
/// list's scroll on the repeat word. Each wrap (into or out of the discard
/// End point, or around the inventory) needs a fresh press; a page and the
/// end-row-first step do not. These callbacks update all rows immediately
/// and move the cursor without playing a one-row scroll.
fn page_selection(
    selection: &mut Selection,
    count: usize,
    visible: usize,
    next: bool,
    discard: bool,
    fresh: bool,
) {
    if count == 0 {
        return;
    }
    let final_first = count.saturating_sub(visible);
    let row = selection
        .selected
        .saturating_sub(selection.first)
        .min(visible - 1);
    if selection.cancel {
        if !fresh {
            return;
        }
        selection.cancel = false;
        selection.first = if next { 0 } else { final_first };
        selection.selected = if next { 0 } else { count - 1 };
    } else if next && selection.first + visible >= count {
        if selection.selected == count - 1 {
            if !fresh {
                return;
            }
            if discard {
                selection.cancel = true;
            } else {
                selection.first = 0;
                selection.selected = 0;
            }
        } else {
            selection.selected = count - 1;
        }
    } else if !next && selection.first == 0 {
        if selection.selected == 0 {
            if !fresh {
                return;
            }
            if discard {
                selection.cancel = true;
            } else {
                selection.first = final_first;
                selection.selected = count - 1;
            }
        } else {
            selection.selected = 0;
        }
    } else {
        selection.first = if next {
            (selection.first + visible).min(final_first)
        } else {
            selection.first.saturating_sub(visible)
        };
        selection.selected = (selection.first + row).min(count - 1);
    }
    selection.display_first = selection.first;
    selection.incoming = None;
    selection.scrolling = false;
}
fn character_bytes(character: &ResultCharacter) -> usize {
    character.name.capacity() * 2
        + character
            .reflection
            .as_ref()
            .map_or(0, ReflectionRecord::retained_bytes)
}
fn fold_character(character: &ResultCharacter, fold: &mut impl FnMut(u32)) {
    fold(character.character);
    fold(u32::from(character.actor.is_some()));
    if let Some(actor) = character.actor {
        fold(u32::from(actor.index));
        fold(actor.generation);
    }
    for value in [
        u32::from(character.variant),
        u32::from(character.level),
        character.hp_cap as u32,
        character.experience,
        character.hp as u32,
        u32::from(character.ailment),
        u32::from(character.controlled_hero),
        u32::from(character.party_leader),
    ] {
        fold(value);
    }
    fold(character.name.len() as u32);
    for word in &character.name {
        fold(u32::from(*word));
    }
    for value in character.stats {
        fold(value as u32);
    }
    for value in character.next_experience {
        fold(value as u32);
    }
    fold(u32::from(character.reflection.is_some()));
    if let Some(record) = &character.reflection {
        record.fold_digest(fold);
    }
}
fn hide(primitive: &mut Primitive, hidden: bool) {
    primitive.masked_word = (primitive.masked_word & !0x8000_0000) | (u32::from(hidden) << 31);
    primitive.attribute_mask |= 0x8000_0000;
    primitive.masked_word_written = true;
}
fn glyph_pose(pose: Paf, draws: &[ResultDraw]) -> Paf {
    let mut pool = pose.evaluate(0.0, [0; 2]);
    // Messages and numbers keep hidden template sprites but separately show
    // the rendered glyph helper. Preserve the template's seed for static art;
    // publish the effective glyph visibility for active rows.
    for draw in draws {
        if let ResultDrawValue::Health { value, .. } = draw.value {
            if let Some(primitive) = draw
                .object
                .checked_sub(1)
                .and_then(|index| pool.primitives.get_mut(usize::from(index)))
                && primitive.size.is_some_and(|size| size[0] != 0)
            {
                // A gauge caches its width before the value test, then shows
                // a nonzero value or hides zero. Party PAF 72 writes its gauge
                // width once; entry 74 and exit 76 only move it.
                hide(primitive, value == 0);
            }
            continue;
        }
        if matches!(
            draw.value,
            ResultDrawValue::Packet { .. }
                | ResultDrawValue::Words(_)
                | ResultDrawValue::Number { .. }
                | ResultDrawValue::Item { .. }
                | ResultDrawValue::Description { .. }
                // Weapon and item icons clear bit 31 for the populated
                // authored icon object.
                | ResultDrawValue::Weapon(_)
                | ResultDrawValue::ItemIcon { .. }
                | ResultDrawValue::Kh2Text(_)
                | ResultDrawValue::Kh2Icon(_)
        ) && let Some(primitive) = draw
            .object
            .checked_sub(1)
            .and_then(|index| pool.primitives.get_mut(usize::from(index)))
        {
            hide(primitive, false);
        }
    }
    pool.snapshot()
}
fn position(primitives: &[Primitive], object: usize) -> io::Result<[i16; 2]> {
    primitives
        .get(
            object
                .checked_sub(1)
                .ok_or_else(|| invalid("results object zero"))?,
        )
        .and_then(|primitive| primitive.position)
        .ok_or_else(|| invalid(format!("results layout marker {object} absent")))
}

#[cfg(test)]
#[path = "../../tests/unit/combat/results_presentation.rs"]
mod tests;
