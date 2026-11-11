//! Native step2_99/yoko debug editors. Addresses and field ownership are
//! recorded in inventory/pause-debug-2026-10-01/debug-editors-evidence.md.
//! Kame event editors: inventory/free-camera-followup-2026-10-01/event-editors-evidence.md.

use crate::flags::EventFlags;

pub const ENEMY_PARAMETER_BYTES: usize = 0x6c;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DebugEditorKind {
    BattleParameters,
    CharacterParameters,
    FriendList,
    EventFlags,
    EventValues,
    /// CBattleResultSelect (debug step2_99 464060), opened by
    /// FuncNishiBtlQuickExit (46B4B0).
    BattleResult,
}

/// CBattleResultSelect's two columns (s_pszName 472C00, s_pszName2 472C20).
/// Row 0 is the empty string; the cursor never reaches it.
pub(crate) const BATTLE_RESULT_NAMES: [&str; 5] = ["", "win", "lose", "draw", "game over"];
pub(crate) const BATTLE_REASON_NAMES: [&str; 5] = [
    "",
    "chara status",
    "time passing",
    "hero action",
    "chara HP check",
];

/// DataCenter kind1 records in the common sixteen-word-name layout, and
/// immutable kind0 source names indexed by personal ID. The editor changes
/// its owned enemy table, never the source files.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DebugEditorSource {
    pub enemy_parameters: Vec<u8>,
    pub personal_names: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugEditorText {
    pub x: u16,
    pub y: u16,
    pub color: u32,
    pub text: String,
    pub name_words: Vec<u16>,
    /// TextMessage positions are centered signed coordinates, independent of
    /// CText::Locate. Friend names have the native 0.7 scale and 22-unit pitch.
    pub native_name_position: Option<[i16; 2]>,
    pub name_scale: f32,
    /// Raw little-endian SJIS pairs for TextOutforSJIS, converted by the font
    /// renderer rather than interpreted as the personal-name glyph encoding.
    pub native_sjis_words: Vec<u16>,
    pub native_dimensions: Option<[u16; 2]>,
    pub shadow_color: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugEditorRect {
    pub x: i16,
    pub y: i16,
    /// CreateBoxlF4 accepts a negative width in the event-value selector.
    pub width: i16,
    pub height: i16,
    pub color: u32,
    pub outline: bool,
    pub priority: u16,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugEditorFrame {
    pub kind: DebugEditorKind,
    pub texts: Vec<DebugEditorText>,
    pub rects: Vec<DebugEditorRect>,
}

impl DebugEditorFrame {
    pub(crate) fn new(kind: DebugEditorKind) -> Self {
        Self {
            kind,
            texts: Vec::new(),
            rects: Vec::new(),
        }
    }
    pub(crate) fn text(&mut self, x: u16, y: u16, color: u32, text: impl Into<String>) {
        self.texts.push(DebugEditorText {
            x,
            y,
            color,
            text: text.into(),
            name_words: Vec::new(),
            native_name_position: None,
            name_scale: 1.0,
            native_sjis_words: Vec::new(),
            native_dimensions: None,
            shadow_color: None,
        });
    }
    pub(crate) fn name(&mut self, row: usize, words: Vec<u16>) {
        self.texts.push(DebugEditorText {
            x: 0,
            y: 0,
            color: 0x80a0a0a0,
            text: String::new(),
            name_words: words,
            native_name_position: Some([-155, -155 + 22 * row as i16]),
            name_scale: f32::from_bits(0x3f333333),
            native_sjis_words: Vec::new(),
            native_dimensions: None,
            shadow_color: None,
        });
    }
    pub(crate) fn sjis(
        &mut self,
        position: [i16; 2],
        dimensions: [u16; 2],
        color: u32,
        words: Vec<u16>,
    ) {
        self.texts.push(DebugEditorText {
            x: 0,
            y: 0,
            color,
            text: String::new(),
            name_words: Vec::new(),
            native_name_position: Some(position),
            name_scale: 1.0,
            native_sjis_words: words,
            native_dimensions: Some(dimensions),
            shadow_color: None,
        });
    }
    pub(crate) fn rect(
        &mut self,
        position: [i16; 2],
        dimensions: [i16; 2],
        color: u32,
        outline: bool,
        priority: u16,
    ) {
        self.rects.push(DebugEditorRect {
            x: position[0],
            y: position[1],
            width: dimensions[0],
            height: dimensions[1],
            color,
            outline,
            priority,
        });
    }
    pub(crate) fn event_help(&mut self, rows: [&str; 3]) {
        for (row, text) in rows.into_iter().enumerate() {
            self.text(80, 364 + row as u16 * 16, 0x80ff_ffff, text);
            self.texts.last_mut().unwrap().shadow_color = Some(0x8010_1010);
        }
    }
}

/// CRadiPad::ReadPad repeats the whole held word. A changed combination resets
/// the initial clock; after twenty stable Run intervals it repeats every Run.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct EditorRepeat {
    previous: u16,
    initial_clock: u32,
}
impl EditorRepeat {
    pub(crate) fn run(&mut self, held: u16, edge: u16) -> u16 {
        if held == 0 || held != self.previous {
            self.initial_clock = 0;
            self.previous = held;
            return edge;
        }
        if self.initial_clock < 20 {
            self.initial_clock += 1;
            edge
        } else {
            held
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Editor {
    pub kind: DebugEditorKind,
    pub character: u32,
    pub variant: u32,
    pub selected: usize,
    pub top: usize,
    pub column: u8,
    pub page: u8,
    pub roster: Vec<u32>,
    pub repeat: EditorRepeat,
    pub event_horizontal_offset: i32,
    pub event_value_editing: bool,
    /// FuncKameEventFlag draws before toggling/clearing, so this Run's visible
    /// values are the pre-edit domain even though the live mutation is instant.
    pub event_flags_display: Option<EventFlags>,
}
impl Editor {
    pub(crate) fn new(kind: DebugEditorKind, character: u32, roster: Vec<u32>) -> Self {
        Self {
            kind,
            character,
            variant: 0,
            selected: 0,
            top: 0,
            column: 0,
            page: 0,
            roster,
            repeat: Default::default(),
            event_horizontal_offset: 0,
            event_value_editing: false,
            event_flags_display: None,
        }
    }
    pub(crate) fn move_row(&mut self, up: bool, count: usize, visible: usize) {
        if count == 0 {
            self.selected = 0;
            self.top = 0;
            return;
        }
        self.selected = if up {
            (self.selected + count - 1) % count
        } else {
            (self.selected + 1) % count
        };
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + visible {
            self.top = self.selected + 1 - visible;
        }
    }
    pub(crate) fn move_event_row(&mut self, delta: i32, visible: usize, max_top: usize) {
        let row = self.selected as i32 + delta;
        if row < 0 {
            self.top = (self.top as i32 + row).max(0) as usize;
            self.selected = 0;
        } else if row >= visible as i32 {
            self.top = (self.top + row as usize + 1 - visible).min(max_top);
            self.selected = visible - 1;
        } else {
            self.selected = row as usize;
        }
    }
    pub(crate) fn event_flag_index(&self) -> u32 {
        (self.event_horizontal_offset
            + (self.top + self.selected) as i32 * 10
            + i32::from(self.column)) as u32
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DebugEditorState {
    pub(crate) source: Option<DebugEditorSource>,
    pub(crate) active: Option<Editor>,
    /// CYoko saves only gDebugFlag bits8/16; retained through the closing Run.
    pub(crate) yoko_saved_flags: Option<u32>,
}
impl DebugEditorState {
    pub fn is_pristine(&self) -> bool {
        self.source.is_none() && self.active.is_none() && self.yoko_saved_flags.is_none()
    }
    pub fn source_ready(&self) -> bool {
        self.source.is_some()
    }
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }
    pub fn retained_bytes(&self) -> usize {
        self.active.as_ref().map_or(0, |e| {
            e.roster.len() * 4
                + e.event_flags_display
                    .as_ref()
                    .map_or(0, |flags| flags.words().len() * 4)
        }) + self.source.as_ref().map_or(0, |s| {
            s.enemy_parameters.len() + s.personal_names.iter().map(|n| n.len() * 2).sum::<usize>()
        })
    }
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(self.yoko_saved_flags.unwrap_or(u32::MAX));
        word(u32::from(self.active.is_some()));
        if let Some(e) = &self.active {
            for value in [
                e.kind as u32,
                e.character,
                e.variant,
                e.selected as u32,
                e.top as u32,
                u32::from(e.column),
                u32::from(e.page),
                u32::from(e.repeat.previous),
                e.repeat.initial_clock,
                e.roster.len() as u32,
                e.event_horizontal_offset as u32,
                u32::from(e.event_value_editing),
            ] {
                word(value);
            }
            for &id in &e.roster {
                word(id);
            }
            word(u32::from(e.event_flags_display.is_some()));
            if let Some(flags) = &e.event_flags_display {
                for &value in flags.words() {
                    word(value);
                }
            }
        }
        word(u32::from(self.source.is_some()));
        if let Some(source) = &self.source {
            word(source.enemy_parameters.len() as u32);
            for chunk in source.enemy_parameters.chunks(4) {
                let mut b = [0; 4];
                b[..chunk.len()].copy_from_slice(chunk);
                word(u32::from_le_bytes(b));
            }
            word(source.personal_names.len() as u32);
            for name in &source.personal_names {
                word(name.len() as u32);
                for &character in name {
                    word(u32::from(character));
                }
            }
        }
    }
    /// Mirrors MakeTarget's initial index followed by the native sentinel walk.
    pub(crate) fn enemy_offset(&self, character: u32, variant: u32) -> Option<usize> {
        if !(1001..1177).contains(&character) {
            return None;
        }
        let bytes = &self.source.as_ref()?.enemy_parameters;
        let mut offset = (character - 1000) as usize * ENEMY_PARAMETER_BYTES;
        while let Some(record) = bytes.get(offset..offset + ENEMY_PARAMETER_BYTES) {
            let id = u32::from(u16_at(record, 0x26));
            if id == 0 {
                return None;
            }
            if id == character && (u32::from(u16_at(record, 0x10)) >> 4) & 31 == variant {
                return Some(offset);
            }
            offset += ENEMY_PARAMETER_BYTES;
        }
        None
    }
    pub fn enemy_parameter(&self, character: u32, variant: u32) -> Option<&[u8]> {
        let offset = self.enemy_offset(character, variant)?;
        self.source
            .as_ref()?
            .enemy_parameters
            .get(offset..offset + ENEMY_PARAMETER_BYTES)
    }
}

pub(crate) const WHITE: u32 = 0x80808080;
pub(crate) const SELECTED: u32 = 0x80404080;

pub(crate) const EVENT_FLAG_PREFIX_SJIS: [u16; 10] = [
    0x6482, 0x9682, 0x8582, 0x8e82, 0x9482, 0x6582, 0x8c82, 0x8182, 0x8782, 0x4081,
];
pub(crate) const EVENT_VALUE_TITLE_SJIS: [u16; 10] = [
    0x6482, 0x9682, 0x8582, 0x8e82, 0x9482, 0x7582, 0x8182, 0x8c82, 0x9582, 0x8582,
];

pub(crate) fn event_sjis_digits(value: u32, minimum_width: usize) -> Vec<u16> {
    format!("{value:0minimum_width$}")
        .bytes()
        .map(|digit| u16::from_le_bytes([0x82, 0x4f + digit - b'0']))
        .collect()
}

/// FuncNum2Sjis0x46F410 uses signed word division and a wrapping word power of
/// ten. Besides INT_MIN producing minus zero, large magnitudes acquire two
/// extra leading digits when that power of ten first wraps back to positive.
pub(crate) fn event_value_sjis(value: u32) -> Vec<u16> {
    let signed = value as i32;
    let magnitude = if signed < 0 {
        signed.wrapping_neg()
    } else {
        signed
    };
    let mut digits = Vec::new();
    if magnitude <= 0 {
        digits.push(0x4f82);
    } else {
        let mut place = 1i32;
        loop {
            let digit = (magnitude / place) % 10;
            digits.push(u16::from_le_bytes([0x82, 0x4f + digit as u8]));
            place = place.wrapping_mul(10);
            if magnitude / place <= 0 {
                break;
            }
        }
        digits.reverse();
    }
    if signed < 0 {
        digits.insert(0, 0x7c81);
    }
    digits
}
pub(crate) const SKILL_NAMES: [&str; 39] = [
    "attack plus",
    "defence plus",
    "avoid plus",
    "luck plus",
    "max hp plus",
    "guard poison",
    "guard paralysis",
    "guard myopia",
    "guard freeze",
    "guard fire",
    "guard stone",
    "guard curse",
    "guard confuision",
    "guard bind",
    "guard steal",
    "guard all",
    "protect fire",
    "protect water",
    "protect wind",
    "protect earth",
    "healthy body",
    "time heal",
    "combative spirit",
    "nine lives",
    "100t body",
    "perfect guard",
    "frantic guard",
    "giant power",
    "steel link",
    "absorb hp",
    "perfect combustion",
    "---",
    "berserker",
    "bad carrer",
    "shapness",
    "king of day",
    "king of night",
    "save volty",
    "tri emblem",
];
pub(crate) const TACTICS_NAMES: [&str; 30] = [
    "attack to my target",
    "help cure",
    "help support",
    "decoy",
    "go to far",
    "fake death",
    "trust",
    "execute volty",
    "all trust",
    "---",
    "---",
    "---",
    "attack up",
    "---",
    "speed up",
    "defence up",
    "---",
    "last chance",
    "---",
    "heavens gate",
    "song of circle",
    "song of life",
    "song of black magic",
    "song of mushroom",
    "song of forget",
    "song of karate",
    "song of goblin",
    "---",
    "earth unrest",
    "time stop",
];
pub(crate) const FORMATION_NAMES: [&str; 10] = [
    "wave", "surround", "line", "guard", "circle", "wide", "arrow", "kamikaze", "square", "attack",
];
pub(crate) const PAGE_NAMES: [&str; 5] = [
    "Skill Level",
    "Skill Experience",
    "Tactics Learning",
    "Formation Learning",
    "Other Parameter",
];
pub(crate) const PAGE_ROWS: [usize; 5] = [39, 39, 31, 12, 8];
pub(crate) const WEAPON_NAMES: [&str; 4] = ["sword", "blade", "ax", "spear"];
pub(crate) const COMMON_LABELS: [&str; 15] = [
    "HP",
    "HP Max",
    "Volty",
    "Attack",
    "Defence",
    "Avoid",
    "Luck",
    "Level",
    "Defence Element",
    "Drop Experience",
    "Drop Money",
    "Can Join",
    "Friend List",
    "Growth Type",
    "Sex",
];
pub(crate) const PERSONAL_LABELS: [&str; 11] = [
    "Experience",
    "Money",
    "Debt",
    "Skill ID",
    "Skill Level",
    "Skill Exp",
    "Link Count",
    "Guild Type",
    "Guild Unit",
    "Guild Rank",
    "Emotion",
];
pub(crate) const ENEMY_LABELS: [&str; 11] = [
    "Anti Queer Paralysis",
    "Anti Queer Confusion",
    "Anti Queer Freeze",
    "Anti Queer Fire",
    "Anti Queer Stone",
    "Anti Queer Poison",
    "Anti Queer Bind",
    "Anti Queer Myopia",
    "Anti Queer Curse",
    "Anti Queer Death",
    "Item Drop Rate",
];

pub(crate) fn bits(flags: &EventFlags, first: u32, count: u32) -> u32 {
    (0..count).fold(0, |value, bit| {
        value | (u32::from(flags.get(first + bit)) << bit)
    })
}
pub(crate) fn set_bits(flags: &mut EventFlags, first: u32, count: u32, value: u32) {
    for bit in 0..count {
        flags.set(first + bit, value & (1 << bit) != 0);
    }
}
pub(crate) fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
pub(crate) fn i16_at(bytes: &[u8], at: usize) -> i32 {
    i32::from(u16_at(bytes, at) as i16)
}
pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
pub(crate) fn i32_at(bytes: &[u8], at: usize) -> i32 {
    u32_at(bytes, at) as i32
}
pub(crate) fn put_i32(bytes: &mut [u8], at: usize, value: i32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn effective_hp(bytes: &[u8]) -> i32 {
    let sum = i32_at(bytes, 4).wrapping_add(i32_at(bytes, 8));
    if sum < 0 {
        0
    } else {
        sum.min(i32_at(bytes, 0xc))
    }
}
fn clamp_hp(bytes: &mut [u8]) {
    let maximum = effective_hp(bytes);
    let hp = i32_at(bytes, 0);
    put_i32(bytes, 0, if hp > maximum { maximum } else { hp.max(0) });
}

/// CCharaParamEditorTarget::ChangeValue, including the two toggle arms and
/// Level's intentionally empty store arm. Callers own the personal/enemy tail.
pub(crate) fn change_common(bytes: &mut [u8], row: usize, delta: i32) {
    match row {
        0 => {
            put_i32(bytes, 0, i32_at(bytes, 0).wrapping_add(delta));
            clamp_hp(bytes);
            if i32_at(bytes, 0) == 0 {
                put_i32(bytes, 0, effective_hp(bytes).min(1));
            }
        }
        1 => {
            let new = i32_at(bytes, 4).wrapping_add(delta);
            let limit = i32_at(bytes, 0xc);
            put_i32(bytes, 4, if new > limit { limit } else { new.max(0) });
            clamp_hp(bytes);
            if effective_hp(bytes) == 0 {
                put_i32(bytes, 4, limit.min(1));
                clamp_hp(bytes);
                // The native zero-maximum correction assigns current HP even
                // when it was nonzero before this branch.
                put_i32(bytes, 0, effective_hp(bytes).min(1));
            }
        }
        2 => bytes[0x24] = (i32::from(bytes[0x24]) + delta).clamp(0, 100) as u8,
        3..=6 => {
            let at = 0x14 + 4 * (row - 3);
            let value = (i16_at(bytes, at) + delta).clamp(0, 999) as i16;
            bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        8 => {
            let value = (i32::from((bytes[0x10] >> 1) & 7) + delta).clamp(0, 4) as u8;
            bytes[0x10] = (bytes[0x10] & !0x0e) | (value << 1);
        }
        9 | 10 => {
            let at = if row == 9 { 0x2a } else { 0x28 };
            let value = (i32::from(u16_at(bytes, at)) + delta).clamp(0, 65535) as u16;
            bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        11 => bytes[0x10] ^= 0x10,
        12 | 13 => {
            let shift = if row == 12 { 3 } else { 1 };
            let value = (i32::from((bytes[0x11] >> shift) & 3) + delta).clamp(0, 2) as u8;
            bytes[0x11] = (bytes[0x11] & !(3 << shift)) | (value << shift);
        }
        14 => bytes[0x10] ^= 1,
        _ => {}
    }
}

pub(crate) fn common_value(bytes: &[u8], row: usize) -> String {
    match row {
        0 => i32_at(bytes, 0).to_string(),
        1 => effective_hp(bytes).to_string(),
        2 => bytes[0x24].to_string(),
        3..=6 => {
            let at = 0x14 + 4 * (row - 3);
            (i16_at(bytes, at) + i16_at(bytes, at + 2))
                .clamp(0, 999)
                .to_string()
        }
        7 => bytes[0x25].to_string(),
        8 => ["Nothing", "Earth", "Water", "Fire", "Wind"]
            .get(usize::from((bytes[0x10] >> 1) & 7))
            .unwrap_or(&"")
            .to_string(),
        9 => u16_at(bytes, 0x2a).to_string(),
        10 => u16_at(bytes, 0x28).to_string(),
        11 => ((bytes[0x10] >> 4) & 1).to_string(),
        12 => ((bytes[0x11] >> 3) & 3).to_string(),
        13 => ((bytes[0x11] >> 1) & 3).to_string(),
        14 => if bytes[0x10] & 1 == 0 {
            "Male"
        } else {
            "Female"
        }
        .to_string(),
        _ => String::new(),
    }
}

pub(crate) fn change_personal(bytes: &mut [u8], row: usize, delta: i32) {
    match row {
        16 | 17 => {
            let at = if row == 16 { 0x5c } else { 0x60 };
            // The native lwu/daddu path then sign-extends the low32 word
            // before its signed money limit comparison.
            let value = (u32_at(bytes, at).wrapping_add(delta as u32) as i32).clamp(0, 99_999_999);
            put_i32(bytes, at, value);
        }
        18..=24 => {
            let (at, limit) = [
                (0x58, 39),
                (0x59, 5),
                (0x5a, 160),
                (0x5b, 100),
                (0x55, 16),
                (0x56, 255),
                (0x57, 100),
            ][row - 18];
            bytes[at] = (i32::from(bytes[at]) + delta).clamp(0, limit) as u8;
        }
        25 => {
            let value = (i16_at(bytes, 0x7a) + delta).clamp(-1000, 1000) as i16;
            bytes[0x7a..0x7c].copy_from_slice(&value.to_le_bytes());
        }
        _ => change_common(bytes, row, delta),
    }
}
pub(crate) fn personal_value(bytes: &[u8], row: usize) -> String {
    match row {
        15 => u32_at(bytes, 0x50).to_string(),
        16 => u32_at(bytes, 0x5c).to_string(),
        17 => u32_at(bytes, 0x60).to_string(),
        18..=24 => bytes[[0x58, 0x59, 0x5a, 0x5b, 0x55, 0x56, 0x57][row - 18]].to_string(),
        25 => i16_at(bytes, 0x7a).to_string(),
        _ => common_value(bytes, row),
    }
}
pub(crate) fn change_enemy(bytes: &mut [u8], row: usize, delta: i32) {
    match row {
        15..=24 => {
            let shift = 2 * (row - 15);
            let packed = u32_at(bytes, 0x50);
            let value = (((packed >> shift) & 3) as i32 + delta).clamp(0, 2) as u32;
            let packed = (packed & !(3 << shift)) | (value << shift);
            bytes[0x50..0x54].copy_from_slice(&packed.to_le_bytes());
        }
        25 => bytes[0x68] = (i32::from(bytes[0x68]) + delta).clamp(0, 100) as u8,
        _ => change_common(bytes, row, delta),
    }
}
pub(crate) fn enemy_value(bytes: &[u8], row: usize) -> String {
    match row {
        15..=24 => ((u32_at(bytes, 0x50) >> (2 * (row - 15))) & 3).to_string(),
        25 => bytes[0x68].to_string(),
        _ => common_value(bytes, row),
    }
}

#[cfg(test)]
#[path = "../tests/unit/debug_editors/tests.rs"]
mod tests;
