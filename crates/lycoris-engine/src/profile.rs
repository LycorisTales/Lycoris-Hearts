use crate::{
    game_state::{GLOBAL_EVENT_VALUES, PersistentGameState},
    inventory::ItemInfo,
    personal::{PERSONAL_COUNT, PersonalData},
    world::clock::WorldClock,
};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{self, Write as _},
};

/// `sltiu at, a1, 0x2000` in both config-flag accessors.
pub const EVENT_FLAG_COUNT: u32 = 8192;
/// The profile text format this build writes and is willing to read.
pub const PROFILE_FORMAT: &str = "lycoris-profile";
pub const PROFILE_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Named personal-record fields
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FieldWidth {
    /// One byte.
    U8,
    /// A masked bit run inside one byte: `(shift, bits)`.
    Bits(u8, u8),
    I16,
    I32,
    U32,
}

/// Where a field belongs on a page written for a player rather than for an
/// engine reader.
///
/// This is presentation metadata only: it changes no bound, no accessor and no
/// stored byte. It exists so a UI can group the record into things a player
/// recognises without inventing a name for a field this port cannot cite.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum FieldGroup {
    /// HP, its cap and the level.
    Vitals,
    /// The four battle numbers and their bonuses.
    Battle,
    /// Money.
    Wealth,
    /// What the character looks like and how it feels.
    Appearance,
    /// Save state whose accessor is proved but whose meaning is not. A page
    /// meant for a player hides these behind a switch and numbers them; it
    /// never shows their address.
    Unnamed,
}

impl FieldGroup {
    /// Every group, in the order a page shows them.
    pub const ALL: [Self; 5] = [
        Self::Vitals,
        Self::Battle,
        Self::Wealth,
        Self::Appearance,
        Self::Unnamed,
    ];

    /// The heading a page prints for this group, in game words.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::Vitals => "Health, level and party order",
            Self::Battle => "Battle stats",
            Self::Wealth => "Money",
            Self::Appearance => "Look and mood",
            Self::Unnamed => "Values the game has not named",
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalField {
    /// Stable key in the profile file. Never renamed once written.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub key: crate::snapshot::StaticName,
    /// The debug Character Parameter Editor's own label where one is proved,
    /// otherwise the field's address.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub label: crate::snapshot::StaticName,
    /// The game-facing name. Free of addresses and accessor names, so a release
    /// UI can print it directly. A field whose meaning is not recovered is
    /// numbered ("Unnamed value 3") rather than named after its offset.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub display: crate::snapshot::StaticName,
    /// Which section of a player-facing page this field belongs to.
    pub group: FieldGroup,
    pub offset: usize,
    pub width: FieldWidth,
    pub min: i64,
    pub max: i64,
    /// A field whose accessor has no store arm. The editor may show it; a
    /// profile may not set it.
    pub read_only: bool,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub evidence: crate::snapshot::StaticName,
}

impl PersonalField {
    /// True when this port knows what the field *is*, not merely where it is.
    /// A player-facing page shows the rest only on request.
    #[must_use]
    pub fn is_named(&self) -> bool {
        self.group != FieldGroup::Unnamed
    }
}

pub const PERSONAL_FIELDS: &[PersonalField] = &[
    PersonalField {
        key: "hp",
        label: "HP",
        display: "HP",
        group: FieldGroup::Vitals,
        offset: 0x00,
        width: FieldWidth::I32,
        min: 0,
        max: i32::MAX as i64,
        read_only: false,
        evidence: "character parameter 000; store clamped to min(+0x04 + +0x08, +0x0C)",
    },
    PersonalField {
        key: "hp_max",
        label: "HP Max",
        display: "Max HP",
        group: FieldGroup::Vitals,
        offset: 0x04,
        width: FieldWidth::I32,
        min: 0,
        max: i32::MAX as i64,
        read_only: false,
        evidence: "character parameter 001; clamped by +0x0C and re-clamps +0x00",
    },
    PersonalField {
        key: "hp_max_bonus",
        label: "+0x08 HP Max bonus",
        display: "Max HP bonus",
        group: FieldGroup::Vitals,
        offset: 0x08,
        width: FieldWidth::I32,
        min: 0,
        max: i32::MAX as i64,
        read_only: false,
        evidence: "read by character parameter 000/001/002 as the equipment half of the HP cap",
    },
    PersonalField {
        key: "hp_max_limit",
        label: "+0x0C HP Max limit",
        display: "Max HP limit",
        group: FieldGroup::Vitals,
        offset: 0x0c,
        width: FieldWidth::I32,
        min: 0,
        max: i32::MAX as i64,
        read_only: false,
        evidence: "character parameter 002",
    },
    PersonalField {
        key: "flag_10_bit4",
        label: "+0x10 bit 4",
        display: "Unnamed switch 1",
        group: FieldGroup::Unnamed,
        offset: 0x10,
        width: FieldWidth::Bits(4, 1),
        min: 0,
        max: 1,
        read_only: false,
        evidence: "character parameter 013; mask ~0x10",
    },
    PersonalField {
        key: "field_11_bits34",
        label: "+0x11 bits 3-4",
        display: "Unnamed setting 1",
        group: FieldGroup::Unnamed,
        offset: 0x11,
        width: FieldWidth::Bits(3, 2),
        min: 0,
        max: 3,
        read_only: false,
        evidence: "character parameter 072; mask ~0x18, read. Restored from a title save by PersonalStore::restore_title_personal_mode_bits",
    },
    PersonalField {
        key: "attack",
        label: "Attack",
        display: "Attack",
        group: FieldGroup::Battle,
        offset: 0x14,
        width: FieldWidth::I16,
        min: 0,
        max: 999,
        read_only: false,
        evidence: "no character parameter store arm found; offset/width from the Avoid/Luck base+bonus pair shape and the console record (Jack 25)",
    },
    PersonalField {
        key: "attack_bonus",
        label: "+0x16 Attack bonus",
        display: "Attack bonus",
        group: FieldGroup::Battle,
        offset: 0x16,
        width: FieldWidth::I16,
        min: -999,
        max: 999,
        read_only: false,
        evidence: "pair partner of +0x14, as +0x1E is of +0x1C (0x002A07B8-0x002A07C0)",
    },
    PersonalField {
        key: "defence",
        label: "Defence",
        display: "Defence",
        group: FieldGroup::Battle,
        offset: 0x18,
        width: FieldWidth::I16,
        min: 0,
        max: 999,
        read_only: false,
        evidence: "no character parameter store arm found; offset/width as for Attack (Jack 30)",
    },
    PersonalField {
        key: "defence_bonus",
        label: "+0x1A Defence bonus",
        display: "Defence bonus",
        group: FieldGroup::Battle,
        offset: 0x1a,
        width: FieldWidth::I16,
        min: -999,
        max: 999,
        read_only: false,
        evidence: "pair partner of +0x18",
    },
    PersonalField {
        key: "avoid",
        label: "Avoid",
        display: "Avoid",
        group: FieldGroup::Battle,
        offset: 0x1c,
        width: FieldWidth::I16,
        min: 0,
        max: 999,
        read_only: false,
        evidence: "character parameter 003; store clamp 0..999, get is +0x1C + +0x1E clamped",
    },
    PersonalField {
        key: "avoid_bonus",
        label: "+0x1E Avoid bonus",
        display: "Avoid bonus",
        group: FieldGroup::Battle,
        offset: 0x1e,
        width: FieldWidth::I16,
        min: -999,
        max: 999,
        read_only: false,
        evidence: "read by character parameter 003",
    },
    PersonalField {
        key: "luck",
        label: "Luck",
        display: "Luck",
        group: FieldGroup::Battle,
        offset: 0x20,
        width: FieldWidth::I16,
        min: 0,
        max: 999,
        read_only: false,
        evidence: "character parameter 007; store clamp 0..999",
    },
    PersonalField {
        key: "luck_bonus",
        label: "+0x22 Luck bonus",
        display: "Luck bonus",
        group: FieldGroup::Battle,
        offset: 0x22,
        width: FieldWidth::I16,
        min: -999,
        max: 999,
        read_only: false,
        evidence: "read by character parameter 007",
    },
    PersonalField {
        key: "field_24",
        label: "+0x24",
        display: "Unnamed value 1",
        group: FieldGroup::Unnamed,
        offset: 0x24,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 063",
    },
    PersonalField {
        key: "field_25",
        label: "+0x25",
        display: "Unnamed value 2",
        group: FieldGroup::Unnamed,
        offset: 0x25,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: true,
        evidence: "character parameter 067; read arm only",
    },
    PersonalField {
        key: "level",
        label: "Level",
        display: "Level",
        group: FieldGroup::Vitals,
        offset: 0x25,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: true,
        evidence: "character parameter 067 USA286930 reads CLifeData+0x25 and has no store arm; parameter 012 reads ailment instead",
    },
    PersonalField {
        key: "ailment",
        label: "Ailment",
        display: "Ailment",
        group: FieldGroup::Vitals,
        offset: 0x54,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: true,
        evidence: "character parameter 012 USA289280 reads raw ailment at CLifeData+0x54; its store is inert",
    },
    PersonalField {
        key: "field_55",
        label: "+0x55",
        display: "Unnamed value 3",
        group: FieldGroup::Unnamed,
        offset: 0x55,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 020; the store truncates with no clamp",
    },
    PersonalField {
        key: "ranking_key",
        label: "+0x57 ranking key",
        display: "Party order key",
        group: FieldGroup::Vitals,
        offset: 0x57,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "PersonalData::ranking_key",
    },
    PersonalField {
        key: "money",
        label: "Money",
        display: "Money",
        group: FieldGroup::Wealth,
        offset: 0x5c,
        width: FieldWidth::U32,
        min: 0,
        max: 99_999_999,
        read_only: false,
        evidence: "character parameter 006; clamp 0..99,999,999",
    },
    PersonalField {
        key: "field_60",
        label: "+0x60",
        display: "Unnamed value 4",
        group: FieldGroup::Unnamed,
        offset: 0x60,
        width: FieldWidth::I32,
        min: 0,
        max: i32::MAX as i64,
        read_only: false,
        evidence: "character parameter 019; a negative request stores zero",
    },
    PersonalField {
        key: "armour_modeling_type",
        label: "+0x77 armour modeling type",
        display: "Armour style",
        group: FieldGroup::Appearance,
        offset: 0x77,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "reflect armor modeling type; opcode 0x20 selector 0xFF substitutes it",
    },
    PersonalField {
        key: "emotion",
        label: "Emotion",
        display: "Mood",
        group: FieldGroup::Appearance,
        offset: 0x7a,
        width: FieldWidth::I16,
        min: -1000,
        max: 1000,
        read_only: false,
        evidence: "character parameter 009; clamp -1000..1000",
    },
    PersonalField {
        key: "field_7c",
        label: "+0x7C",
        display: "Unnamed value 5",
        group: FieldGroup::Unnamed,
        offset: 0x7c,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 015; clamp 0..255",
    },
    PersonalField {
        key: "field_7d",
        label: "+0x7D",
        display: "Unnamed value 6",
        group: FieldGroup::Unnamed,
        offset: 0x7d,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 016",
    },
    PersonalField {
        key: "field_7e",
        label: "+0x7E",
        display: "Unnamed value 7",
        group: FieldGroup::Unnamed,
        offset: 0x7e,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 017 USA reads and writes character data+0x7E; native changed writes normalize nonzero +0x7C/+0x7D under character person+0x332 bit6 with +0x08 bit6 clear, then clear +0x08 bit6; the script owner handles raw signed requests before byte storage; Blackjack action 1470#7.1/2/1 writes 1 with person264 +0x332 clear",
    },
    PersonalField {
        key: "field_7f",
        label: "+0x7F",
        display: "Unnamed value 7",
        group: FieldGroup::Unnamed,
        offset: 0x7f,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 027",
    },
    PersonalField {
        key: "field_80",
        label: "+0x80",
        display: "Unnamed value 8",
        group: FieldGroup::Unnamed,
        offset: 0x80,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 028",
    },
    PersonalField {
        key: "field_81",
        label: "+0x81",
        display: "Unnamed value 9",
        group: FieldGroup::Unnamed,
        offset: 0x81,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 018",
    },
    PersonalField {
        key: "field_82",
        label: "+0x82",
        display: "Unnamed value 10",
        group: FieldGroup::Unnamed,
        offset: 0x82,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 029",
    },
    PersonalField {
        key: "field_83",
        label: "+0x83",
        display: "Unnamed value 11",
        group: FieldGroup::Unnamed,
        offset: 0x83,
        width: FieldWidth::U8,
        min: 0,
        max: 255,
        read_only: false,
        evidence: "character parameter 030",
    },
];

pub fn field(key: &str) -> Option<&'static PersonalField> {
    PERSONAL_FIELDS.iter().find(|field| field.key == key)
}

pub const CHARA_PARA_CODE_FIELDS: &[(u8, &str)] = &[
    (0, "hp"),
    (1, "hp_max"),
    (2, "hp_max_limit"),
    (3, "avoid"),
    (6, "money"),
    (7, "luck"),
    (9, "emotion"),
    (12, "ailment"),
    (13, "flag_10_bit4"),
    (15, "field_7c"),
    (16, "field_7d"),
    (17, "field_7e"),
    (18, "field_81"),
    (19, "field_60"),
    (20, "field_55"),
    (27, "field_7f"),
    (28, "field_80"),
    (29, "field_82"),
    (30, "field_83"),
    (63, "field_24"),
    (67, "field_25"),
    (72, "field_11_bits34"),
];

pub fn chara_para_code_field(code: u8) -> Option<&'static PersonalField> {
    CHARA_PARA_CODE_FIELDS
        .iter()
        .find(|(index, _)| *index == code)
        .and_then(|(_, key)| field(key))
}

fn read_field(record: &PersonalData, spec: &PersonalField) -> i64 {
    let bytes = record.prefix();
    let at = spec.offset;
    match spec.width {
        FieldWidth::U8 => i64::from(bytes[at]),
        FieldWidth::Bits(shift, bits) => i64::from((bytes[at] >> shift) & ((1u8 << bits) - 1)),
        FieldWidth::I16 => i64::from(i16::from_le_bytes([bytes[at], bytes[at + 1]])),
        FieldWidth::I32 => i64::from(i32::from_le_bytes([
            bytes[at],
            bytes[at + 1],
            bytes[at + 2],
            bytes[at + 3],
        ])),
        FieldWidth::U32 => i64::from(u32::from_le_bytes([
            bytes[at],
            bytes[at + 1],
            bytes[at + 2],
            bytes[at + 3],
        ])),
    }
}

/// Store `value` through the engine's own clamp for this field. Returns the
/// value actually stored, which a caller compares with its request to report a
/// correction.
fn write_field(record: &mut PersonalData, spec: &PersonalField, value: i64) -> i64 {
    let clamped = value.clamp(spec.min, spec.max);
    let bytes = record.prefix_mut();
    let at = spec.offset;
    match spec.width {
        FieldWidth::U8 => bytes[at] = clamped as u8,
        FieldWidth::Bits(shift, bits) => {
            let mask = ((1u8 << bits) - 1) << shift;
            bytes[at] = (bytes[at] & !mask) | (((clamped as u8) << shift) & mask);
        }
        FieldWidth::I16 => {
            bytes[at..at + 2].copy_from_slice(&(clamped as i16).to_le_bytes());
        }
        FieldWidth::I32 => {
            bytes[at..at + 4].copy_from_slice(&(clamped as i32).to_le_bytes());
        }
        FieldWidth::U32 => {
            bytes[at..at + 4].copy_from_slice(&(clamped as u32).to_le_bytes());
        }
    }
    clamped
}

/// A read-only view of one character's named parameters.
pub fn read_personal_field(record: &PersonalData, spec: &PersonalField) -> i64 {
    read_field(record, spec)
}

pub fn write_personal_field(record: &mut PersonalData, spec: &PersonalField, value: i64) -> i64 {
    write_field(record, spec, value)
}

// ---------------------------------------------------------------------------
// The profile
// ---------------------------------------------------------------------------

/// One inventory row a profile states, in the engine's own `ITEM_POSSESSION`
/// shape: item, stack count, flag byte (bit 0 equipped).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InventoryRow {
    pub item: u16,
    pub quantity: u8,
    pub flags: u8,
}

/// Everything a profile states about one character. Absent entries leave the
/// base state (the source parameter table, or an imported save) untouched, so
/// a profile that changes one stat stays one line long.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterProfile {
    /// Named fields by [`PersonalField::key`].
    #[serde_as(as = "BTreeMap<crate::snapshot::StaticStr, _>")]
    pub fields: BTreeMap<crate::snapshot::StaticName, i64>,
    /// When present, the character's two item banks are replaced wholesale
    /// (special bank first, then normal bank, each dense and zero-terminated).
    pub special_bank: Option<Vec<InventoryRow>>,
    pub normal_bank: Option<Vec<InventoryRow>>,
}

impl CharacterProfile {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.special_bank.is_none() && self.normal_bank.is_none()
    }
}

/// The world clock a profile states, in the config's own encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClockProfile {
    pub counters: [i32; 2],
    pub selected: u8,
    pub running: [bool; 2],
    pub enabled: bool,
}

impl From<WorldClock> for ClockProfile {
    fn from(clock: WorldClock) -> Self {
        Self {
            counters: clock.counters,
            selected: clock.selected,
            running: clock.running,
            enabled: clock.enabled,
        }
    }
}

impl From<ClockProfile> for WorldClock {
    fn from(profile: ClockProfile) -> Self {
        Self {
            counters: profile.counters,
            selected: profile.selected,
            running: profile.running,
            enabled: profile.enabled,
            saved: None,
        }
    }
}

/// An editable save profile.
///
/// Every member is optional: a profile states only what it changes, so the
/// default profile is empty and applying it is a no-op. That is what keeps a
/// headless run's digest identical with and without `--profile` when the file
/// states nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameProfile {
    /// Free-text note carried through the report.
    pub note: String,
    /// `cfg+0x830`.
    pub current_character: Option<u16>,
    /// `cfg+0x834 + 4*i`. A stated party replaces all five words.
    pub party: Option<[u16; 5]>,
    pub clock: Option<ClockProfile>,
    /// Flags this profile sets or clears, by index `0..8191`. Absent indices
    /// are left alone.
    pub flags: BTreeMap<u32, bool>,
    /// Global event values `0..255` this profile states.
    pub global_values: BTreeMap<u32, u32>,
    /// Per-character overrides by personal id `0..304`.
    pub characters: BTreeMap<u32, CharacterProfile>,
}

/// What applying a profile changed, and everything it asked for that the engine
/// corrected or refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProfileApplyReport {
    pub flags_set: usize,
    pub flags_cleared: usize,
    pub global_values_written: usize,
    pub characters_touched: usize,
    pub fields_written: usize,
    pub inventory_rows_written: usize,
    pub current_character: Option<u16>,
    pub party: Option<[u16; 5]>,
    pub clock: Option<ClockProfile>,
    /// One line per corrected or refused request, each naming the engine rule.
    pub corrections: Vec<String>,
}

impl GameProfile {
    pub fn is_empty(&self) -> bool {
        self.current_character.is_none()
            && self.party.is_none()
            && self.clock.is_none()
            && self.flags.is_empty()
            && self.global_values.is_empty()
            && self.characters.values().all(CharacterProfile::is_empty)
    }

    /// Reject everything the engine's own bounds reject, before any state is
    /// touched. `apply` calls this first, so a refused profile never leaves a
    /// half-applied seed behind.
    pub fn validate(&self) -> io::Result<()> {
        if let Some(character) = self.current_character
            && usize::from(character) >= PERSONAL_COUNT
        {
            return Err(invalid(format!(
                "current character {character} is outside the 305 personal records (sltiu at, v0, 0x131)"
            )));
        }
        if let Some(party) = self.party {
            for member in party {
                if usize::from(member) >= PERSONAL_COUNT {
                    return Err(invalid(format!(
                        "party member {member} is outside the 305 personal records"
                    )));
                }
            }
        }
        for index in self.flags.keys() {
            if *index >= EVENT_FLAG_COUNT {
                return Err(invalid(format!(
                    "event flag {index} is outside 0..{} (sltiu at, a1, 0x2000)",
                    EVENT_FLAG_COUNT - 1
                )));
            }
        }
        for id in self.global_values.keys() {
            if *id >= GLOBAL_EVENT_VALUES as u32 {
                return Err(invalid(format!(
                    "global event value {id} is outside 0..255 (sltiu at, a1, 0x100)"
                )));
            }
        }
        for (character, profile) in &self.characters {
            if *character as usize >= PERSONAL_COUNT {
                return Err(invalid(format!(
                    "character {character} is outside the 305 personal records"
                )));
            }
            for key in profile.fields.keys() {
                let Some(spec) = field(key) else {
                    return Err(invalid(format!(
                        "character {character}: unknown field {key}"
                    )));
                };
                if spec.read_only {
                    return Err(invalid(format!(
                        "character {character}: {key} is read-only ({})",
                        spec.evidence
                    )));
                }
            }
            if let Some(bank) = &profile.special_bank
                && bank.len() > crate::inventory::SPECIAL_BANK_CAPACITY
            {
                return Err(invalid(format!(
                    "character {character}: {} special items exceed the ten-entry bank at character data+0x84",
                    bank.len()
                )));
            }
            if let Some(bank) = &profile.normal_bank
                && bank.len() > crate::inventory::NORMAL_BANK_CAPACITY
            {
                return Err(invalid(format!(
                    "character {character}: {} normal items exceed the hundred-entry bank at character data+0xAC",
                    bank.len()
                )));
            }
        }
        Ok(())
    }

    /// Apply onto persistent state, in the engine's own order: config first,
    /// then the flag/value domains the config also carries, then the personal
    /// records. Every clamp is the accessor's own.
    pub fn apply(&self, state: &mut PersistentGameState) -> io::Result<ProfileApplyReport> {
        self.validate()?;
        let mut report = ProfileApplyReport::default();

        if let Some(character) = self.current_character {
            state.config.set_current_character(character);
            report.current_character = Some(character);
        }
        if let Some(party) = self.party {
            state.config.set_party(party);
            report.party = Some(party);
        }
        if let Some(clock) = self.clock {
            state.update_world_clock(clock.into());
            report.clock = Some(clock);
        }

        for (index, value) in &self.flags {
            state.flags.set(*index, *value);
            if *value {
                report.flags_set += 1;
            } else {
                report.flags_cleared += 1;
            }
        }
        for (id, value) in &self.global_values {
            if let Some(slot) = state.global_values.get_mut(*id as usize) {
                *slot = *value;
                report.global_values_written += 1;
            }
        }

        for (character, profile) in &self.characters {
            if profile.is_empty() {
                continue;
            }
            let Some(record) = state.people.get_mut(*character) else {
                report
                    .corrections
                    .push(format!("character {character} has no personal record"));
                continue;
            };
            report.characters_touched += 1;
            for (key, value) in &profile.fields {
                let Some(spec) = field(key) else { continue };
                let stored = write_field(record, spec, *value);
                report.fields_written += 1;
                if stored != *value {
                    report.corrections.push(format!(
                        "character {character} {key}: {value} clamped to {stored} ({})",
                        spec.evidence
                    ));
                }
            }
            if let Some(rows) = &profile.special_bank {
                record.inventory.first.fill(ItemInfo([0; 4]));
                for (slot, row) in rows.iter().enumerate() {
                    record.inventory.first[slot] = ItemInfo([
                        row.item as u8,
                        (row.item >> 8) as u8,
                        row.quantity,
                        row.flags,
                    ]);
                    report.inventory_rows_written += 1;
                }
            }
            if let Some(rows) = &profile.normal_bank {
                record.inventory.second.fill(ItemInfo([0; 4]));
                for (slot, row) in rows.iter().enumerate() {
                    record.inventory.second[slot] = ItemInfo([
                        row.item as u8,
                        (row.item >> 8) as u8,
                        row.quantity,
                        row.flags,
                    ]);
                    report.inventory_rows_written += 1;
                }
            }
        }

        // The config allocation carries the flag and value arrays, so the two
        // typed copies and the bytes must agree before anything digests them.
        let flags = state.flags.clone();
        let values = state.global_values;
        state.update_script_domains(&flags, values);
        Ok(report)
    }

    /// The complete profile of a persistent state: every field, every set flag,
    /// every nonzero global value and every nonempty inventory bank. This is
    /// what a UI edits and what `save` writes.
    pub fn capture(state: &PersistentGameState) -> Self {
        let mut profile = Self {
            note: String::new(),
            current_character: Some(state.config.current_character()),
            party: Some(state.config.party()),
            clock: Some(state.config.world_clock().into()),
            flags: BTreeMap::new(),
            global_values: BTreeMap::new(),
            characters: BTreeMap::new(),
        };
        for index in 0..EVENT_FLAG_COUNT {
            if state.flags.get(index) {
                profile.flags.insert(index, true);
            }
        }
        for (id, value) in state.global_values.iter().enumerate() {
            if *value != 0 {
                profile.global_values.insert(id as u32, *value);
            }
        }
        for id in 0..PERSONAL_COUNT as u32 {
            let Some(record) = state.people.get(id) else {
                continue;
            };
            let mut character = CharacterProfile::default();
            for spec in PERSONAL_FIELDS {
                if spec.read_only {
                    continue;
                }
                let value = read_field(record, spec);
                if value != 0 {
                    character.fields.insert(spec.key, value);
                }
            }
            let special = bank_rows(&record.inventory.first);
            let normal = bank_rows(&record.inventory.second);
            if !special.is_empty() {
                character.special_bank = Some(special);
            }
            if !normal.is_empty() {
                character.normal_bank = Some(normal);
            }
            if !character.is_empty() {
                profile.characters.insert(id, character);
            }
        }
        profile
    }

    // -----------------------------------------------------------------------
    // Persistence
    // -----------------------------------------------------------------------

    /// The profile text format, version [`PROFILE_VERSION`].
    ///
    /// Line oriented, UTF-8, `#` comments, `key = value`. No serialization
    /// crate is involved, so the format is exactly what this function writes
    /// and [`GameProfile::parse`] reads, and a person can edit it by hand:
    ///
    /// ```text
    /// lycoris-profile 1
    /// note = two flags flipped
    /// current_character = 1
    /// party = 1, 2, 0, 0, 0
    /// clock = 8424000, 0, selected 0, running 1 0, enabled 1
    /// flag 1750 = 1
    /// flag 1751 = 0
    /// flag 2000..2007 = 1
    /// value 17 = 1
    /// character 1 money = 100
    /// character 1 special = 2:1:0, 7:1:0
    /// character 1 normal = 823:2:0, 81:1:1
    /// ```
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{PROFILE_FORMAT} {PROFILE_VERSION}");
        if !self.note.is_empty() {
            let _ = writeln!(out, "note = {}", self.note.replace(['\r', '\n'], " "));
        }
        if let Some(character) = self.current_character {
            let _ = writeln!(out, "current_character = {character}");
        }
        if let Some(party) = self.party {
            let members: Vec<String> = party.iter().map(u16::to_string).collect();
            let _ = writeln!(out, "party = {}", members.join(", "));
        }
        if let Some(clock) = self.clock {
            let _ = writeln!(
                out,
                "clock = {}, {}, selected {}, running {} {}, enabled {}",
                clock.counters[0],
                clock.counters[1],
                clock.selected,
                u8::from(clock.running[0]),
                u8::from(clock.running[1]),
                u8::from(clock.enabled),
            );
        }
        for (index, value) in &self.flags {
            let _ = writeln!(out, "flag {index} = {}", u8::from(*value));
        }
        for (id, value) in &self.global_values {
            let _ = writeln!(out, "value {id} = {value}");
        }
        for (character, profile) in &self.characters {
            for (key, value) in &profile.fields {
                let _ = writeln!(out, "character {character} {key} = {value}");
            }
            if let Some(rows) = &profile.special_bank {
                let _ = writeln!(out, "character {character} special = {}", rows_text(rows));
            }
            if let Some(rows) = &profile.normal_bank {
                let _ = writeln!(out, "character {character} normal = {}", rows_text(rows));
            }
        }
        out
    }

    pub fn parse(text: &str) -> io::Result<Self> {
        let mut lines = text.lines().enumerate();
        let header = loop {
            let Some((number, line)) = lines.next() else {
                return Err(invalid("profile file is empty".to_owned()));
            };
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            break (number, trimmed.to_owned());
        };
        let mut header_parts = header.1.split_whitespace();
        if header_parts.next() != Some(PROFILE_FORMAT) {
            return Err(invalid(format!(
                "line {}: expected a `{PROFILE_FORMAT} <version>` header",
                header.0 + 1
            )));
        }
        let version: u32 = header_parts
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| invalid("profile header has no version".to_owned()))?;
        if version != PROFILE_VERSION {
            return Err(invalid(format!(
                "profile version {version} is not {PROFILE_VERSION}"
            )));
        }

        let mut profile = Self::default();
        for (number, line) in lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, value)) = trimmed.split_once('=') else {
                return Err(invalid(format!(
                    "line {}: expected `key = value`",
                    number + 1
                )));
            };
            let value = value.trim();
            let key: Vec<&str> = key.split_whitespace().collect();
            let at = |message: String| invalid(format!("line {}: {message}", number + 1));
            match key.as_slice() {
                ["note"] => profile.note = value.to_owned(),
                ["current_character"] => {
                    profile.current_character =
                        Some(value.parse().map_err(|_| at("bad character".to_owned()))?);
                }
                ["party"] => {
                    let members: Result<Vec<u16>, _> =
                        value.split(',').map(|part| part.trim().parse()).collect();
                    let members = members.map_err(|_| at("bad party member".to_owned()))?;
                    let members: [u16; 5] = members
                        .try_into()
                        .map_err(|_| at("party needs five members".to_owned()))?;
                    profile.party = Some(members);
                }
                ["clock"] => profile.clock = Some(parse_clock(value).map_err(at)?),
                ["flag", index] => {
                    let on = parse_bool(value).map_err(at)?;
                    for index in parse_range(index).map_err(at)? {
                        profile.flags.insert(index, on);
                    }
                }
                ["value", id] => {
                    let parsed = parse_u32(value).map_err(at)?;
                    for id in parse_range(id).map_err(at)? {
                        profile.global_values.insert(id, parsed);
                    }
                }
                ["character", character, what] => {
                    let character: u32 = character
                        .parse()
                        .map_err(|_| at("bad character id".to_owned()))?;
                    let entry = profile.characters.entry(character).or_default();
                    match *what {
                        "special" => entry.special_bank = Some(parse_rows(value).map_err(at)?),
                        "normal" => entry.normal_bank = Some(parse_rows(value).map_err(at)?),
                        name => {
                            let spec =
                                field(name).ok_or_else(|| at(format!("unknown field {name}")))?;
                            let parsed: i64 = value
                                .parse()
                                .map_err(|_| at(format!("{name} needs an integer")))?;
                            entry.fields.insert(spec.key, parsed);
                        }
                    }
                }
                _ => return Err(at(format!("unknown key {:?}", key.join(" ")))),
            }
        }
        profile.validate()?;
        Ok(profile)
    }

    pub fn load(path: &std::path::Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| invalid(format!("{} is not UTF-8", path.display())))?;
        Self::parse(&text)
    }

    /// Write atomically enough for a configuration directory: a temporary file
    /// beside the target, flushed, then renamed.
    pub fn save(&self, path: &std::path::Path) -> io::Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        {
            let mut file = std::fs::File::create(&temporary)?;
            file.write_all(self.to_text().as_bytes())?;
            lycoris_core::file::sync_all(&file)?;
        }
        std::fs::rename(&temporary, path)
    }
}

fn bank_rows(bank: &[ItemInfo]) -> Vec<InventoryRow> {
    bank.iter()
        .take_while(|entry| entry.item() != 0)
        .map(|entry| InventoryRow {
            item: entry.item(),
            quantity: entry.quantity(),
            flags: entry.flags(),
        })
        .collect()
}

fn rows_text(rows: &[InventoryRow]) -> String {
    rows.iter()
        .map(|row| format!("{}:{}:{}", row.item, row.quantity, row.flags))
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_rows(value: &str) -> Result<Vec<InventoryRow>, String> {
    if value.is_empty() || value == "-" {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|part| {
            let mut fields = part.trim().split(':');
            let item = fields
                .next()
                .and_then(|value| value.trim().parse().ok())
                .ok_or_else(|| format!("bad inventory row {part:?}"))?;
            let quantity = fields
                .next()
                .map_or(Ok(1), |value| value.trim().parse())
                .map_err(|_| format!("bad quantity in {part:?}"))?;
            let flags = fields
                .next()
                .map_or(Ok(0), |value| value.trim().parse())
                .map_err(|_| format!("bad flags in {part:?}"))?;
            if fields.next().is_some() {
                return Err(format!(
                    "inventory row {part:?} has more than item:count:flags"
                ));
            }
            Ok(InventoryRow {
                item,
                quantity,
                flags,
            })
        })
        .collect()
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "0" | "off" | "false" | "clear" => Ok(false),
        "1" | "on" | "true" | "set" => Ok(true),
        other => Err(format!("expected 0/1, got {other:?}")),
    }
}

fn parse_u32(value: &str) -> Result<u32, String> {
    let value = value.trim();
    let parsed = match value.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => value.parse(),
    };
    parsed.map_err(|_| format!("expected an integer, got {value:?}"))
}

/// `1750` or `1750..1799`, inclusive at both ends because a flag block in the
/// decoded EVD is written as a first index and a count.
fn parse_range(spec: &str) -> Result<std::ops::RangeInclusive<u32>, String> {
    match spec.split_once("..") {
        Some((first, last)) => {
            let first = parse_u32(first)?;
            let last = parse_u32(last)?;
            if last < first {
                return Err(format!("range {spec:?} ends before it starts"));
            }
            Ok(first..=last)
        }
        None => {
            let only = parse_u32(spec)?;
            Ok(only..=only)
        }
    }
}

fn parse_clock(value: &str) -> Result<ClockProfile, String> {
    let mut clock = ClockProfile {
        counters: [0, 0],
        selected: 0,
        running: [false, false],
        enabled: false,
    };
    let mut counters = 0;
    for part in value.split(',') {
        let words: Vec<&str> = part.split_whitespace().collect();
        match words.as_slice() {
            [number] => {
                let parsed: i32 = number
                    .parse()
                    .map_err(|_| format!("bad clock counter {number:?}"))?;
                *clock
                    .counters
                    .get_mut(counters)
                    .ok_or_else(|| "clock has only two counters".to_owned())? = parsed;
                counters += 1;
            }
            ["selected", value] => {
                clock.selected = value
                    .parse::<u8>()
                    .map_err(|_| format!("bad clock selector {value:?}"))?
                    & 1;
            }
            ["running", first, second] => {
                clock.running = [parse_bool(first)?, parse_bool(second)?];
            }
            ["enabled", value] => clock.enabled = parse_bool(value)?,
            _ => return Err(format!("unknown clock field {part:?}")),
        }
    }
    Ok(clock)
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A compact summary of one profile, for a report that has to show what a run
/// actually applied.
pub fn describe(profile: &GameProfile) -> String {
    let set = profile.flags.values().filter(|value| **value).count();
    format!(
        "{} flag writes ({set} set, {} cleared), {} global values, {} characters, \
         current character {}, party {}, clock {}",
        profile.flags.len(),
        profile.flags.len() - set,
        profile.global_values.len(),
        profile.characters.len(),
        profile
            .current_character
            .map_or_else(|| "unstated".to_owned(), |value| value.to_string()),
        profile.party.map_or_else(
            || "unstated".to_owned(),
            |party| party
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join("/")
        ),
        profile.clock.map_or_else(
            || "unstated".to_owned(),
            |clock| format!("{} ticks", clock.counters[0])
        ),
    )
}
