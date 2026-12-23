use crate::{
    flags::EventFlags,
    inventory::ItemInfo,
    personal::{PERSONAL_BYTES, PERSONAL_COUNT, PersonalStore},
    world::clock::WorldClock,
};
use lycoris_core::{GameBuild, digest::Digest};
use lycoris_formats::save::SaveLayout;
use std::{io, sync::Arc};

pub const CONFIG_BYTES: usize = 0x870;
pub const EVENT_FLAG_WORDS: usize = 256;
pub const GLOBAL_EVENT_VALUES: usize = 256;
pub const ITEM_PARAMETER_BYTES: usize = 1024 * 28;

/// The warp location code is script global 35: config word 0x49C.
pub const WARP_LOCATION_GLOBAL: usize = 35;

const FLAGS_OFFSET: usize = 0x10;
const VALUES_OFFSET: usize = 0x410;
const WARP_LOCATION_OFFSET: usize = VALUES_OFFSET + WARP_LOCATION_GLOBAL * 4;
const CURRENT_CHARACTER_OFFSET: usize = 0x830;
const PARTY_OFFSET: usize = 0x834;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SeedSource {
    Blank,
    FreshR1,
    DebugR2,
    Imported,
    /// Ordinary title selection, before any debug FF map shortcut.
    NewGame,
    /// Ordinary host Continue; reconstruct transient equipment ownership.
    NormalSave,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeedProvenance {
    pub source: SeedSource,
    pub build: GameBuild,
    pub source_revision: String,
    pub character_parameters_sha256: Option<String>,
    pub item_parameters_sha256: String,
    pub imported_save_sha256: Option<String>,
}

impl SeedProvenance {
    /// Stable content identity for the immutable source description carried
    /// by a seeded Play. Folder sources can make `source_revision` hundreds of
    /// kilobytes long, so the live world caches this digest behind an equality
    /// guard rather than re-running safe-Rust SHA compression every Run.
    pub(crate) fn content_digest(&self) -> [u8; 32] {
        fn string(hasher: &mut Digest, value: &str) {
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
        fn optional_string(hasher: &mut Digest, value: Option<&str>) {
            match value {
                Some(value) => {
                    hasher.update(&[1]);
                    string(hasher, value);
                }
                None => hasher.update(&[0]),
            }
        }

        let mut hasher = Digest::new();
        hasher.update(b"lycoris-seed-provenance-v1\0");
        hasher.update(&[self.source as u8]);
        hasher.update(&[match self.build {
            GameBuild::Usa => 1,
            GameBuild::Japan => 2,
            GameBuild::Debug => 3,
            GameBuild::Unknown => 0,
        }]);
        string(&mut hasher, &self.source_revision);
        optional_string(&mut hasher, self.character_parameters_sha256.as_deref());
        string(&mut hasher, &self.item_parameters_sha256);
        optional_string(&mut hasher, self.imported_save_sha256.as_deref());
        hasher.finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReturnLocation {
    pub map: u32,
    pub position: [i32; 3],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SeedEntry {
    pub active_map: Option<u32>,
    pub return_location: Option<ReturnLocation>,

    pub global_status: u64,
    /// Exact IEEE-754 words for the title field-entry position.
    pub hero_position: [u32; 4],
    /// Exact IEEE-754 words for the title field-entry Euler/posture vector.
    pub hero_posture: [u32; 4],
}

/// The Voices setting in config byte 0 bits 4..5.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DialogueMode {
    #[default]
    VoiceAndText,
    TextOnly,
    VoiceOnly,
}

impl DialogueMode {
    pub const ALL: [Self; 3] = [Self::VoiceOnly, Self::VoiceAndText, Self::TextOnly];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::VoiceAndText => "Voice + Text",
            Self::TextOnly => "Text Only",
            Self::VoiceOnly => "Voice Only",
        }
    }

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::VoiceAndText => "voice_text",
            Self::TextOnly => "text_only",
            Self::VoiceOnly => "voice_only",
        }
    }

    #[must_use]
    pub fn from_key(value: &str) -> Option<Self> {
        match value {
            "voice_text" => Some(Self::VoiceAndText),
            "text_only" => Some(Self::TextOnly),
            "voice_only" => Some(Self::VoiceOnly),
            _ => None,
        }
    }

    /// The menu tables' order: Voice+Text=0, TextOnly=1, VoiceOnly=2.
    #[must_use]
    pub const fn native_bits(self) -> u8 {
        match self {
            Self::VoiceAndText => 0,
            Self::TextOnly => 1,
            Self::VoiceOnly => 2,
        }
    }

    #[must_use]
    pub const fn from_native_bits(value: u8) -> Self {
        match value & 3 {
            1 => Self::TextOnly,
            2 => Self::VoiceOnly,
            _ => Self::VoiceAndText,
        }
    }
}

const SAVED_BGM_BANK_AT: usize = 0x850;
const SAVED_BANK2_MUSIC_AT: usize = 0x852;
const SPEAKER_ANGLES_AT: usize = 0x854;
/// The default speaker angles: 45, 135, 220 and 320 degrees.
pub const DEFAULT_SPEAKER_ANGLES: [f32; 4] = [
    f32::from_bits(0x3f49_0fdb),
    f32::from_bits(0x4016_cbe4),
    f32::from_bits(0x4075_be0b),
    f32::from_bits(0x40b2_b8c2),
];

/// The complete config allocation, kept byte-for-byte. Typed accessors
/// name only fields whose debug writers/readers have been recovered.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConfigState {
    bytes: Box<[u8]>,
}

impl ConfigState {
    pub fn cleared() -> io::Result<Self> {
        Self::from_bytes(&vec![0; CONFIG_BYTES])
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != CONFIG_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "config state is {} bytes; expected {CONFIG_BYTES}",
                    bytes.len()
                ),
            ));
        }
        Ok(Self {
            bytes: bytes.to_vec().into_boxed_slice(),
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Application flag bytes at the start of the party configuration.
    pub(crate) fn update_application_flag_byte(
        &mut self,
        offset: u16,
        clear: u8,
        set: u8,
    ) -> io::Result<()> {
        if offset > 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "party application flag byte is outside 0..4",
            ));
        }
        let byte = &mut self.bytes[usize::from(offset)];
        *byte = (*byte & !clear) | set;
        Ok(())
    }

    /// Config byte 0 bit 0; every other configuration bit is kept.
    pub fn vibration_enabled(&self) -> bool {
        self.bytes[0] & 1 != 0
    }
    pub fn set_vibration_enabled(&mut self, enabled: bool) {
        self.bytes[0] = (self.bytes[0] & !1) | u8::from(enabled);
    }

    /// Config byte 0 bit 1 retains 16:9; the other option bits are independent.
    pub fn wide_display(&self) -> bool {
        self.bytes[0] & 2 != 0
    }
    pub fn set_wide_display(&mut self, on: bool) {
        self.bytes[0] = (self.bytes[0] & !2) | (u8::from(on) << 1);
    }

    /// Config byte 0 bits 2..3 retain the selected sound output. The
    /// surrounding option bits are independent.
    pub fn sound_output(&self) -> u8 {
        (self.bytes[0] >> 2) & 3
    }
    pub fn set_sound_output(&mut self, mode: u8) {
        self.bytes[0] = (self.bytes[0] & !0x0c) | ((mode & 3) << 2);
    }

    /// The four speaker angles 3D volume pans between, at config bytes
    /// 0x854..0x863 (front right, front left, rear left, rear right, as
    /// atan2(z, x)). All zero means the config was reset before the default
    /// angles were written.
    pub fn speaker_angles(&self) -> Option<[f32; 4]> {
        let angles: [f32; 4] = std::array::from_fn(|index| {
            let at = SPEAKER_ANGLES_AT + 4 * index;
            f32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap())
        });
        (angles.iter().any(|angle| angle.to_bits() != 0)).then_some(angles)
    }
    pub fn set_speaker_angles(&mut self, angles: [f32; 4]) {
        for (index, angle) in angles.into_iter().enumerate() {
            let at = SPEAKER_ANGLES_AT + 4 * index;
            self.bytes[at..at + 4].copy_from_slice(&angle.to_le_bytes());
        }
    }

    /// The music bank that was playing when the save was made (0xFFFF: none).
    pub fn saved_bgm_bank(&self) -> u16 {
        self.u16(SAVED_BGM_BANK_AT)
    }
    /// Bank 2's track when the save was made, whether or not it was playing.
    pub fn saved_bank2_music(&self) -> u16 {
        self.u16(SAVED_BANK2_MUSIC_AT)
    }
    pub fn set_saved_bgm(&mut self, bank: u16, bank2_music: u16) {
        self.put_u16(SAVED_BGM_BANK_AT, bank);
        self.put_u16(SAVED_BANK2_MUSIC_AT, bank2_music);
    }

    /// Config byte 0 bits 6..7 hold the battle camera mode.
    pub fn battle_camera_mode(&self) -> u8 {
        self.bytes[0] >> 6
    }
    /// The game's UI offers Manual (0) and Homing (2); existing 1/3 read as Homing.
    pub fn set_battle_camera_homing(&mut self, homing: bool) {
        self.bytes[0] = (self.bytes[0] & 0x3f) | (u8::from(homing) << 7);
    }

    #[must_use]
    pub fn dialogue_mode(&self) -> DialogueMode {
        DialogueMode::from_native_bits(self.bytes[0] >> 4)
    }

    pub fn set_dialogue_mode(&mut self, mode: DialogueMode) {
        self.bytes[0] = (self.bytes[0] & !0x30) | (mode.native_bits() << 4);
    }

    pub fn hero_speed_setting(&self) -> i32 {
        self.u32(0x4e0) as i32
    }

    pub fn set_hero_speed_setting(&mut self, value: i32) {
        self.put_u32(0x4e0, value as u32);
    }

    fn u16(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.bytes[offset], self.bytes[offset + 1]])
    }

    fn u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes([
            self.bytes[offset],
            self.bytes[offset + 1],
            self.bytes[offset + 2],
            self.bytes[offset + 3],
        ])
    }

    fn put_u16(&mut self, offset: usize, value: u16) {
        self.bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn current_character(&self) -> u16 {
        self.u16(CURRENT_CHARACTER_OFFSET)
    }

    pub fn set_current_character(&mut self, value: u16) {
        self.put_u16(CURRENT_CHARACTER_OFFSET, value);
    }

    pub fn party_words(&self) -> [u32; 5] {
        std::array::from_fn(|index| self.u32(PARTY_OFFSET + index * 4))
    }

    pub fn party(&self) -> [u16; 5] {
        self.party_words().map(|word| word as u16)
    }

    pub fn set_party(&mut self, party: [u16; 5]) {
        for (index, character) in party.into_iter().enumerate() {
            self.put_u32(PARTY_OFFSET + index * 4, u32::from(character));
        }
    }

    pub fn add_party(&mut self, character: u32, protected: bool) -> i32 {
        if character >= 305 {
            return -1;
        }
        let words = self.party_words();
        let mut first = None;
        for (index, word) in words.into_iter().enumerate() {
            if word as u16 == 0 {
                if first.is_none() {
                    first = Some(index);
                }
            } else if u32::from(word as u16) == character {
                return -2;
            }
        }
        let Some(index) = first else {
            return -3;
        };
        let flags = (words[index] & 0xffff_0000 & !(2 << 16)) | (u32::from(protected) << 17);
        self.put_u32(PARTY_OFFSET + index * 4, flags | character);

        index as i32
    }

    pub fn release_party(&mut self, character: u32, compact: bool, force: bool) -> i32 {
        if character >= 305 {
            return -1;
        }
        let words = self.party_words();
        let Some(index) = words
            .iter()
            .position(|word| u32::from(*word as u16) == character)
        else {
            return -2;
        };
        if !force && words[index] & (2 << 16) != 0 {
            return -3;
        }
        let clear = if compact {
            for slot in index..4 {
                self.put_u32(PARTY_OFFSET + slot * 4, words[slot + 1]);
            }
            4
        } else {
            index
        };
        self.put_u32(PARTY_OFFSET + clear * 4, 0);
        0
    }

    pub fn release_all_party(&mut self, keep_current: bool) {
        for (index, word) in self.party_words().into_iter().enumerate() {
            if word as u16 != 0 && !(keep_current && word as u16 == self.current_character()) {
                self.put_u32(PARTY_OFFSET + index * 4, 0);
            }
        }
    }

    /// Script command 0x18 mode 3 changes bit 0 in exactly four flag bytes, not
    /// record 5.
    pub fn set_active_party_member(&mut self, character: u32) {
        for (index, word) in self.party_words()[..4].iter().copied().enumerate() {
            let active = u32::from(u32::from(word as u16) == character) << 16;
            self.put_u32(PARTY_OFFSET + index * 4, (word & !(1 << 16)) | active);
        }
    }

    pub fn reflect_party_selection(&mut self, selected: [u16; 5]) {
        let before = self.party_words();
        let active = before[..4]
            .iter()
            .find(|word| (**word >> 16) & 1 != 0)
            .map(|word| *word as u16)
            .unwrap_or(0);
        for (index, character) in selected[..4].iter().copied().enumerate() {
            let mut flags = if character == 0 {
                0
            } else {
                before
                    .iter()
                    .find(|word| **word as u16 == character)
                    .map(|word| (*word >> 16) as u16)
                    .unwrap_or(0)
            };
            flags &= !1;
            if character == active {
                flags |= 1;
            }
            self.put_u32(
                PARTY_OFFSET + index * 4,
                u32::from(character) | (u32::from(flags) << 16),
            );
        }
        // The selector never owns cfg party word five.
        self.put_u32(PARTY_OFFSET + 4 * 4, before[4]);
    }

    pub fn world_clock(&self) -> WorldClock {
        let status = self.u32(0);
        WorldClock {
            counters: [self.u32(8) as i32, self.u32(12) as i32],
            selected: ((status >> 29) & 1) as u8,
            running: [status & (1 << 30) != 0, status & (1 << 31) != 0],
            enabled: status & (1 << 28) != 0,
            saved: None,
        }
    }

    pub fn set_world_clock(&mut self, clock: WorldClock) {
        let mut status = self.u32(0) & 0x0fff_ffff;
        status |= u32::from(clock.enabled) << 28;
        status |= u32::from(clock.selected & 1) << 29;
        status |= u32::from(clock.running[0]) << 30;
        status |= u32::from(clock.running[1]) << 31;
        self.put_u32(0, status);
        self.put_u32(8, clock.counters[0] as u32);
        self.put_u32(12, clock.counters[1] as u32);
    }

    pub fn return_location(&self) -> ReturnLocation {
        ReturnLocation {
            map: self.u32(0x7f8),
            position: [
                self.u32(0x7ec) as i32,
                self.u32(0x7f0) as i32,
                self.u32(0x7f4) as i32,
            ],
        }
    }

    pub fn set_return_location(&mut self, value: ReturnLocation) {
        for (index, component) in value.position.into_iter().enumerate() {
            self.put_u32(0x7ec + index * 4, component as u32);
        }
        self.put_u32(0x7f8, value.map);
    }

    pub fn hero_position(&self) -> [u32; 4] {
        std::array::from_fn(|index| self.u32(0x810 + index * 4))
    }

    pub fn set_hero_position(&mut self, value: [f32; 4]) {
        for (index, component) in value.into_iter().enumerate() {
            self.put_u32(0x810 + index * 4, component.to_bits());
        }
    }

    pub fn hero_posture(&self) -> [u32; 4] {
        std::array::from_fn(|index| self.u32(0x820 + index * 4))
    }

    pub fn set_hero_posture(&mut self, value: [f32; 4]) {
        for (index, component) in value.into_iter().enumerate() {
            self.put_u32(0x820 + index * 4, component.to_bits());
        }
    }

    pub fn set_target_time(&mut self, hour: u8, minute: u8, transition: u8) {
        self.set_clock_target(hour, minute);
        self.bytes[0x84a] = transition;
    }

    pub(crate) fn set_clock_target(&mut self, hour: u8, minute: u8) {
        self.bytes[0x848] = hour;
        self.bytes[0x849] = minute;
    }

    pub fn target_time(&self) -> [u8; 3] {
        [self.bytes[0x848], self.bytes[0x849], self.bytes[0x84a]]
    }

    #[must_use]
    pub fn weapon_skill_level(&self, class: u8) -> u16 {
        if (1..=4).contains(&class) {
            self.u16(0x464 + 4 * usize::from(class))
        } else {
            0
        }
    }

    pub fn weapon_skill_points(&self, class: u8) -> u32 {
        if (1..=4).contains(&class) {
            self.u32(0x464 + 4 * usize::from(class))
        } else {
            0
        }
    }

    pub fn set_weapon_skill_points(&mut self, class: u8, value: u32) {
        if (1..=4).contains(&class) {
            self.put_u32(0x464 + 4 * usize::from(class), value.min(0x7fff_ffff));
        }
    }

    pub fn map_icon_targets(&self) -> [u32; 4] {
        [
            self.u32(0x534),
            self.u32(0x588),
            self.u32(0x574),
            self.u32(0x578),
        ]
    }

    /// Config word 0x49C selects one of the three warp map routes.
    pub fn warp_location_code(&self) -> u32 {
        self.u32(WARP_LOCATION_OFFSET)
    }

    pub fn set_warp_location_code(&mut self, value: u32) {
        self.put_u32(WARP_LOCATION_OFFSET, value);
    }

    /// Config halfword 0x84A packs the current map in the low ten bits and the
    /// stand in the upper six. Field routes 2/4 use it for the scene load.
    pub fn field_map_and_stand(&self) -> (u16, u8) {
        let packed = self.u16(0x84a);
        (packed & 0x03ff, (packed >> 10) as u8)
    }

    pub fn set_field_map_and_stand(&mut self, map: u16, stand: u8) {
        self.put_u16(0x84a, (map & 0x03ff) | (u16::from(stand & 0x3f) << 10));
    }

    pub fn startup_script(&self) -> Option<(u16, u16)> {
        let file = self.u16(0x84c);
        (file != 0).then(|| (file, self.u16(0x84e)))
    }

    pub fn set_startup_script(&mut self, file: u16, script: u16) {
        self.put_u16(0x84c, file);
        self.put_u16(0x84e, script);
    }

    pub fn take_startup_script(&mut self) -> Option<(u16, u16)> {
        let pending = self.startup_script()?;
        self.set_startup_script(0, 0);
        Some(pending)
    }

    pub(crate) fn flags(&self) -> EventFlags {
        EventFlags::from_words(std::array::from_fn(|index| {
            self.u32(FLAGS_OFFSET + index * 4)
        }))
    }

    pub(crate) fn global_values(&self) -> [u32; GLOBAL_EVENT_VALUES] {
        std::array::from_fn(|index| self.u32(VALUES_OFFSET + index * 4))
    }

    pub(crate) fn set_event_flag(&mut self, id: u32, value: bool) {
        if id >= (EVENT_FLAG_WORDS * 32) as u32 {
            return;
        }
        let offset = FLAGS_OFFSET + (id as usize / 32) * 4;
        let mask = 1u32 << (id % 32);
        let word = self.u32(offset);
        self.put_u32(offset, if value { word | mask } else { word & !mask });
    }

    fn write_script_domains(&mut self, flags: &EventFlags, values: &[u32; 256]) {
        for (index, value) in flags.words().iter().copied().enumerate() {
            self.put_u32(FLAGS_OFFSET + index * 4, value);
        }
        for (index, value) in values.iter().copied().enumerate() {
            self.put_u32(VALUES_OFFSET + index * 4, value);
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersistentGameState {
    pub flags: EventFlags,
    #[serde_as(as = "[_; GLOBAL_EVENT_VALUES]")]
    pub global_values: [u32; GLOBAL_EVENT_VALUES],
    pub config: ConfigState,
    pub people: PersonalStore,
    /// Mod feature `kh2-combo`: Jack's abilities, kept beside the save slot.
    #[serde(default)]
    pub kh2_abilities: crate::combat::kh2_abilities::Abilities,
    /// Mod feature `kh2-combo`: Jack's MP and MP Charge, kept between
    /// battles; `None` until magic first touches it (full MP).
    #[serde(default)]
    pub kh2_mp: Option<crate::combat::kh2_magic::Mp>,
    /// Mod feature `kh2-combo`: the L1 shortcut panel's spells, kept beside
    /// the save slot.
    #[serde(default)]
    pub kh2_shortcuts: crate::combat::kh2_shortcuts::Shortcuts,
}

impl PersistentGameState {
    pub fn blank() -> io::Result<Self> {
        let config = ConfigState::cleared()?;
        Ok(Self {
            flags: EventFlags::from_words([0; EVENT_FLAG_WORDS]),
            global_values: [0; GLOBAL_EVENT_VALUES],
            config,
            people: PersonalStore::cleared()?,
            kh2_abilities: Default::default(),
            kh2_mp: None,
            kh2_shortcuts: Default::default(),
        })
    }

    pub fn from_decoded_title_save(bytes: &[u8]) -> io::Result<Self> {
        let layout = SaveLayout::for_size(bytes.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid save data"))?;
        Self::from_decoded_title_save_for_build(bytes, layout.build)
    }

    pub fn from_decoded_title_save_for_build(bytes: &[u8], build: GameBuild) -> io::Result<Self> {
        let layout = SaveLayout::for_build(build)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid game source"))?;
        if bytes.len() != layout.total_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid save data",
            ));
        }
        let config_bytes = bytes.get(0x80..0x80 + CONFIG_BYTES).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "title save config is truncated",
            )
        })?;
        let config = ConfigState::from_bytes(config_bytes)?;
        let mut people = PersonalStore::cleared()?;
        people.restore_title_personal_copy_for_build(bytes, build)?;
        Ok(Self {
            flags: config.flags(),
            global_values: config.global_values(),
            config,
            people,
            kh2_abilities: Default::default(),
            kh2_mp: None,
            kh2_shortcuts: Default::default(),
        })
    }

    /// Window counters alias the script words, including writes earlier in this update.
    pub(crate) fn increment_lottery_counters(
        &mut self,
        mut live: Option<&mut [u32; 256]>,
        played: bool,
        won: bool,
    ) {
        for (index, increment) in [(91, played), (92, won)] {
            if !increment {
                continue;
            }
            let old = live
                .as_ref()
                .map_or(self.global_values[index], |values| values[index]);
            let next = (old as i32).saturating_add(1) as u32;
            if let Some(values) = live.as_deref_mut() {
                values[index] = next;
            }
            self.global_values[index] = next;
            self.config.put_u32(VALUES_OFFSET + index * 4, next);
        }
    }

    pub fn update_script_domains(&mut self, flags: &EventFlags, values: [u32; 256]) {
        self.flags = flags.clone();
        self.global_values = values;
        self.config.write_script_domains(flags, &values);
    }

    pub fn update_world_clock(&mut self, clock: WorldClock) {
        self.config.set_world_clock(clock);
    }

    /// Config word 0x4E0 is also script global 52 (the global array starts at
    /// 0x410). Keep both persistent views coherent; the live interpreter is
    /// updated by the calling equipment/party boundary before its next
    /// instruction.
    pub fn set_hero_speed_setting(&mut self, value: i32) {
        self.config.set_hero_speed_setting(value);
        self.global_values[52] = value as u32;
    }

    /// The warp location code is also script global 35. Keep both persistent
    /// views coherent; the caller publishes the same value to the live
    /// interpreter, whose next synchronization would otherwise restore the old
    /// one.
    pub fn set_warp_location_code(&mut self, value: u32) {
        self.config.set_warp_location_code(value);
        self.global_values[WARP_LOCATION_GLOBAL] = value;
    }

    /// Settlement writes global 21+class at config 0x468..0x474.
    /// Keep both persistent views coherent; settlement publishes the same
    /// value to the live interpreter before the next session synchronization.
    pub fn set_weapon_skill_points(&mut self, class: u8, value: u32) {
        if (1..=4).contains(&class) {
            self.config.set_weapon_skill_points(class, value);
            self.global_values[21 + usize::from(class)] = self.config.weapon_skill_points(class);
        }
    }

    /// Keep the persistent config bytes and flag view coherent at
    /// effect boundaries; the caller publishes to the live interpreter.
    pub fn set_config_event_flag(&mut self, id: u32, value: bool) {
        self.flags.set(id, value);
        self.config.set_event_flag(id, value);
    }

    pub(crate) fn enter_normal_field_step0(&mut self) {
        let event_mode = self.config.bytes[2] & 1 != 0;
        self.config.bytes[2] &= !1;
        self.set_config_event_flag(0, event_mode);
    }

    /// Saving clears transient additions in the saved copy. The final HP store
    /// restores original HP after an intermediate clamp. Idempotent
    /// normalization also handles older host-save payloads.
    pub fn normalize_normal_save(&mut self) {
        self.set_hero_speed_setting(0);
        for character in 1..PERSONAL_COUNT as u32 {
            let person = self
                .people
                .get_mut(character)
                .expect("personal store extent");
            person.prefix_mut()[8..12].fill(0);
            for offset in [0x16, 0x1a, 0x1e, 0x22] {
                person.prefix_mut()[offset..offset + 2].fill(0);
            }
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.config.bytes.len() + self.people.retained_bytes()
    }

    pub fn fold_digest(&self, hasher: &mut Digest) {
        hasher.update(self.config.bytes());
        // Personal data is 305 * 0x23c = 174,460 bytes and usually does not
        // change during a cutscene. Fold its cached content digest rather than
        // re-encoding and re-hashing the complete table on every Run. The
        // marker makes this intentional seeded-digest version change explicit;
        // the digest remains sensitive to every byte in every personal record.
        hasher.update(b"lycoris-personal-store-digest-v1\0");
        hasher.update(self.people.digest());
        if self.kh2_abilities != Default::default() {
            let mut words = Vec::new();
            self.kh2_abilities
                .fold_digest(&mut |word| words.extend_from_slice(&word.to_le_bytes()));
            hasher.update(&words);
        }
        if let Some(mp) = &self.kh2_mp {
            let mut words = Vec::new();
            mp.fold_digest(&mut |word| words.extend_from_slice(&word.to_le_bytes()));
            hasher.update(&words);
        }
        if self.kh2_shortcuts != Default::default() {
            let mut words = Vec::new();
            self.kh2_shortcuts
                .fold_digest(&mut |word| words.extend_from_slice(&word.to_le_bytes()));
            hasher.update(&words);
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeedResources {
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub item_parameters: Arc<[u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InitializerReport {
    pub fixed_flag_writes: usize,
    pub jack_inventory_rows: usize,
    pub unresolved_other_character_branches: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadySessionSeed {
    pub provenance: SeedProvenance,
    pub state: PersistentGameState,
    pub resources: SeedResources,
    pub entry: SeedEntry,
    pub initializer: InitializerReport,
}

impl ReadySessionSeed {
    pub fn retained_bytes(&self) -> usize {
        self.state.retained_bytes()
            + self.resources.item_parameters.len()
            + self.provenance.source_revision.capacity()
            + self
                .provenance
                .character_parameters_sha256
                .as_ref()
                .map_or(0, String::capacity)
            + self.provenance.item_parameters_sha256.capacity()
            + self
                .provenance
                .imported_save_sha256
                .as_ref()
                .map_or(0, String::capacity)
            + self.initializer.note.capacity()
    }

    pub fn fold_digest(&self, hasher: &mut Digest) {
        let provenance_digest = self.provenance.content_digest();
        self.fold_digest_with_provenance_digest(hasher, &provenance_digest);
    }

    /// Fold a caller-validated seed source content digest. The marker word
    /// names the seeded-digest version; all mutable entry and
    /// persistent state stays live below this cached immutable prefix.
    pub(crate) fn fold_digest_with_provenance_digest(
        &self,
        hasher: &mut Digest,
        provenance_digest: &[u8; 32],
    ) {
        hasher.update(b"lycoris-session-seed-v2\0");
        hasher.update(provenance_digest);
        hasher.update(&self.entry.active_map.unwrap_or(u32::MAX).to_le_bytes());
        hasher.update(&self.entry.global_status.to_le_bytes());
        match self.entry.return_location {
            Some(location) => {
                hasher.update(&[1]);
                hasher.update(&location.map.to_le_bytes());
                for component in location.position {
                    hasher.update(&component.to_le_bytes());
                }
            }
            None => hasher.update(&[0]),
        }
        self.state.fold_digest(hasher);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionSeed {
    #[default]
    Uninitialized,
    Ready(Box<ReadySessionSeed>),
}

impl SessionSeed {
    pub fn ready(&self) -> Option<&ReadySessionSeed> {
        match self {
            Self::Uninitialized => None,
            Self::Ready(seed) => Some(seed),
        }
    }

    pub fn ready_mut(&mut self) -> Option<&mut ReadySessionSeed> {
        match self {
            Self::Uninitialized => None,
            Self::Ready(seed) => Some(seed),
        }
    }

    pub fn blank(
        build: GameBuild,
        source_revision: String,
        item_parameters: Arc<[u8]>,
    ) -> io::Result<Self> {
        validate_item_parameters(&item_parameters)?;
        let item_parameters_sha256 = Digest::digest_hex(&item_parameters);
        Ok(Self::Ready(Box::new(ReadySessionSeed {
            provenance: SeedProvenance {
                source: SeedSource::Blank,
                build,
                source_revision,
                character_parameters_sha256: None,
                item_parameters_sha256,
                imported_save_sha256: None,
            },
            state: PersistentGameState::blank()?,
            resources: SeedResources { item_parameters },
            entry: SeedEntry::default(),
            initializer: InitializerReport {
                fixed_flag_writes: 0,
                jack_inventory_rows: 0,
                unresolved_other_character_branches: false,
                note: "explicit all-zero research state; no title initializer executed".to_owned(),
            },
        })))
    }

    pub fn fresh_r1(
        build: GameBuild,
        source_revision: String,
        character_parameters: &[u8],
        item_parameters: Arc<[u8]>,
    ) -> io::Result<Self> {
        title_seed(
            SeedSource::FreshR1,
            build,
            source_revision,
            character_parameters,
            item_parameters,
        )
    }

    pub fn debug_r2(
        build: GameBuild,
        source_revision: String,
        character_parameters: &[u8],
        item_parameters: Arc<[u8]>,
    ) -> io::Result<Self> {
        title_seed(
            SeedSource::DebugR2,
            build,
            source_revision,
            character_parameters,
            item_parameters,
        )
    }

    /// Build a live Continue seed from a validated ordinary host save. The
    /// current scene comes from config 0x84A; config 0x7F8 is a separate return
    /// point.
    pub fn from_normal_save(
        build: GameBuild,
        source_revision: String,
        mut state: PersistentGameState,
        item_parameters: Arc<[u8]>,
    ) -> io::Result<Self> {
        validate_item_parameters(&item_parameters)?;
        state.normalize_normal_save();
        let (map, _) = state.config.field_map_and_stand();
        let location = state.config.return_location();
        Ok(Self::Ready(Box::new(ReadySessionSeed {
            provenance: SeedProvenance {
                source: SeedSource::NormalSave,
                build,
                source_revision,
                character_parameters_sha256: None,
                item_parameters_sha256: Digest::digest_hex(&item_parameters),
                imported_save_sha256: None,
            },
            entry: SeedEntry {
                active_map: (map != 0).then_some(u32::from(map)),
                return_location: (location.map != 0).then_some(location),
                global_status: 0,
                hero_position: state.config.hero_position(),
                hero_posture: state.config.hero_posture(),
            },
            resources: SeedResources { item_parameters },
            state,
            initializer: InitializerReport {
                fixed_flag_writes: 0,
                jack_inventory_rows: 0,
                unresolved_other_character_branches: false,
                note: "normalized ordinary host save; field effects reconstructed at session admission".to_owned(),
            },
        })))
    }
    pub fn imported(
        build: GameBuild,
        source_revision: String,
        decoded_save: &[u8],
        item_parameters: Arc<[u8]>,
    ) -> io::Result<Self> {
        validate_item_parameters(&item_parameters)?;
        let item_parameters_sha256 = Digest::digest_hex(&item_parameters);
        let state = PersistentGameState::from_decoded_title_save_for_build(decoded_save, build)?;
        let location = state.config.return_location();
        let (current_map, _) = state.config.field_map_and_stand();
        Ok(Self::Ready(Box::new(ReadySessionSeed {
            provenance: SeedProvenance {
                source: SeedSource::Imported,
                build,
                source_revision,
                character_parameters_sha256: None,
                item_parameters_sha256,
                imported_save_sha256: Some(Digest::digest_hex(decoded_save)),
            },
            resources: SeedResources { item_parameters },
            entry: SeedEntry {
                active_map: (current_map != 0).then_some(u32::from(current_map)),
                return_location: (location.map != 0).then_some(location),
                global_status: 0,
                hero_position: state.config.hero_position(),
                hero_posture: state.config.hero_posture(),
            },
            state,
            initializer: InitializerReport {
                fixed_flag_writes: 0,
                jack_inventory_rows: 0,
                unresolved_other_character_branches: false,
                note: "validated current-format title save; no title initializer executed"
                    .to_owned(),
            },
        })))
    }
}

fn validate_item_parameters(bytes: &[u8]) -> io::Result<()> {
    let records = bytes.len() / 28;
    if records == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "item parameter table is {} bytes; less than one 28-byte record",
                bytes.len()
            ),
        ));
    }
    let _ = lycoris_formats::item_parameters::ItemParameters::parse(bytes, records)?;
    Ok(())
}

fn title_seed(
    source: SeedSource,
    build: GameBuild,
    source_revision: String,
    character_parameters: &[u8],
    item_parameters: Arc<[u8]>,
) -> io::Result<SessionSeed> {
    if !matches!(build, GameBuild::Usa | GameBuild::Japan | GameBuild::Debug) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Invalid game source",
        ));
    }
    validate_item_parameters(&item_parameters)?;
    let people = PersonalStore::from_parameter_bytes(character_parameters, false)?;
    let mut state = PersistentGameState {
        flags: EventFlags::from_words([0; EVENT_FLAG_WORDS]),
        global_values: [0; GLOBAL_EVENT_VALUES],
        config: ConfigState::cleared()?,
        people,
        kh2_abilities: Default::default(),
        kh2_mp: None,
        kh2_shortcuts: Default::default(),
    };

    for flag in [928, 929, 930] {
        state.flags.set(flag, true);
    }
    state.flags.set(931, false);
    let fixed_flag_writes = apply_event_800_2_fixed_flags(&mut state.flags);
    apply_event_800_2_jack(&mut state)?;
    apply_event_800_2_junzaburo(&mut state)?;

    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    let clock = WorldClock {
        counters: [8_424_000, 0],
        selected: 0,
        running: [true, false],
        enabled: true,
        saved: None,
    };

    state.config.set_world_clock(clock);
    state.config.set_target_time(0, 1, 0);
    state.config.set_hero_position([-173.0, -3.0, 247.0, 1.0]);
    state.config.set_hero_posture([0.0, 3.036_873, 0.0, 1.0]);
    state.update_script_domains(&state.flags.clone(), state.global_values);

    let return_location = ReturnLocation {
        map: 754,
        position: [-173, 0, 247],
    };
    let (active_map, returned) = match source {
        SeedSource::FreshR1 => (754, None),
        SeedSource::DebugR2 => {
            state.config.set_return_location(return_location);
            (994, Some(return_location))
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "title_seed requires an R1 or R2 source",
            ));
        }
    };
    let entry = SeedEntry {
        active_map: Some(active_map),
        return_location: returned,
        global_status: if source == SeedSource::DebugR2 {
            0x40
        } else {
            0
        },
        hero_position: state.config.hero_position(),
        hero_posture: state.config.hero_posture(),
    };
    Ok(SessionSeed::Ready(Box::new(ReadySessionSeed {
        provenance: SeedProvenance {
            source,
            build,
            source_revision,
            character_parameters_sha256: Some(Digest::digest_hex(character_parameters)),
            item_parameters_sha256: Digest::digest_hex(&item_parameters),
            imported_save_sha256: None,
        },
        state,
        resources: SeedResources { item_parameters },
        entry,
        initializer: InitializerReport {
            fixed_flag_writes,
            jack_inventory_rows: 10,
            unresolved_other_character_branches: true,
            note: "event 800/2 character-dependent branches remain under transcription; the fixed flags, Jack opening block, Junzaburo item/equipment block and final proved value 17 are applied"
                .to_owned(),
        },
    })))
}

fn apply_event_800_2_jack(state: &mut PersistentGameState) -> io::Result<()> {
    {
        let jack = state
            .people
            .get_mut(1)
            .ok_or_else(|| io::Error::other("fresh title seed has no Jack record"))?;

        jack.inventory.clear();
        jack.inventory.first[0] = ItemInfo([2, 0, 1, 0]);
        jack.inventory.first[1] = ItemInfo([7, 0, 1, 0]);
        for (slot, row) in [
            [0x37, 0x03, 2, 0],
            [0x40, 0x03, 1, 0],
            [0x62, 0x03, 1, 0],
            [0x63, 0x03, 1, 0],
            [0x51, 0x00, 1, 1],
            [0x52, 0x01, 1, 1],
            [0x48, 0x02, 1, 1],
            [0x4a, 0x02, 1, 1],
        ]
        .into_iter()
        .enumerate()
        {
            jack.inventory.second[slot] = ItemInfo(row);
        }

        jack.set_money(100);
        jack.set_armor_model(1);
    }

    let final_person = state
        .people
        .get_mut(304)
        .ok_or_else(|| io::Error::other("fresh title seed has no character 304 record"))?;
    final_person.inventory.second[0] = ItemInfo([0x63, 0x03, 1, 0]);
    state.global_values[17] = 1;
    Ok(())
}

fn apply_event_800_2_junzaburo(state: &mut PersistentGameState) -> io::Result<()> {
    let junzaburo = state
        .people
        .get_mut(92)
        .ok_or_else(|| io::Error::other("fresh title seed has no Junzaburo record"))?;

    junzaburo.inventory.second[0] = ItemInfo([0x1a, 0x01, 1, 1]);
    Ok(())
}

fn apply_event_800_2_fixed_flags(flags: &mut EventFlags) -> usize {
    const WRITES: &[(u32, u32, u32)] = &[
        (146, 4, 0),
        (150, 4, 1),
        (154, 4, 0xf),
        (158, 4, 0xf),
        (162, 4, 0xf),
        (166, 4, 0),
        (170, 4, 1),
        (174, 4, 0xf),
        (178, 4, 0xf),
        (182, 4, 0xf),
        (186, 4, 0),
        (190, 4, 1),
        (194, 4, 0xf),
        (198, 4, 0xf),
        (202, 4, 0xf),
        (206, 4, 0),
        (222, 4, 1),
        (226, 4, 0xf),
        (230, 4, 0xf),
        (234, 4, 0xf),
        (1100, 2, 1),
        (1200, 2, 1),
        (1300, 2, 1),
        (1400, 2, 1),
        (517, 3, 0),
        (849, 3, 1),
        (852, 3, 2),
        (861, 3, 3),
        (864, 3, 0),
        (867, 3, 1),
        (870, 3, 2),
        (873, 3, 3),
        (876, 3, 0),
        (879, 3, 1),
        (882, 3, 2),
        (885, 3, 3),
        (893, 3, 0),
        (896, 3, 1),
        (899, 3, 2),
        (902, 3, 3),
        (905, 3, 0),
        (908, 3, 1),
        (911, 3, 2),
        (932, 3, 3),
        (935, 3, 0),
        (938, 3, 1),
        (941, 3, 2),
        (944, 3, 3),
        (947, 3, 0),
        (1537, 3, 1),
        (1540, 3, 2),
        (1543, 3, 3),
        (1546, 3, 0),
        (1549, 3, 1),
        (1552, 3, 2),
        (1555, 3, 3),
        (1558, 3, 0),
        (1561, 3, 1),
        (1564, 3, 2),
        (1567, 3, 3),
        (1570, 3, 0),
        (1573, 3, 1),
        (1576, 3, 2),
        (1579, 3, 3),
        (1809, 3, 1),
        (1750, 4, 2),
        (1754, 4, 1),
        (1758, 4, 3),
        (1762, 4, 4),
        (1766, 4, 5),
        (1770, 4, 6),
        (1774, 4, 7),
        (1778, 4, 8),
        (1782, 4, 9),
        (1786, 4, 0xa),
        (443, 2, 3),
    ];
    for &(first, count, packed) in WRITES {
        for bit in 0..count {
            flags.set(first + bit, packed & (1 << bit) != 0);
        }
    }
    WRITES.len()
}

const _: () = assert!(PERSONAL_COUNT * PERSONAL_BYTES == 174_460);

#[cfg(test)]
#[path = "../tests/unit/game_state/party_selection_tests.rs"]
mod party_selection_tests;

#[cfg(test)]
#[path = "../tests/unit/game_state/wide_display_config_tests.rs"]
mod wide_display_config_tests;
