//! The application-side view of [`lycoris_engine::profile`].
//!
//! This module holds **no UI**. It is the data a Profile tab binds to: where
//! profile files live, how they are listed, loaded and saved, and the field
//! rows a stat editor and a flag editor need. Keeping it separate from
//! `session_profile` is deliberate: that module is the inspector's view of a
//! *running* session's seed and stays debug-facing, while a [`GameProfile`] is
//! an ordinary saved document a user edits and re-uses.
//!
//! Profiles live in `<config dir>/game-profiles/<name>.profile`, beside the
//! recent-source list, in the `lycoris-profile 1` text format
//! ([`lycoris_engine::profile::GameProfile::to_text`]). They are not memory
//! card saves and are never presented as such.

use lycoris_engine::{
    game_state::PersistentGameState,
    personal::PersonalData,
    profile::{
        EVENT_FLAG_COUNT, FieldGroup, GameProfile, PERSONAL_FIELDS, PersonalField,
        ProfileApplyReport,
    },
};
use lycoris_formats::{item_parameters::ItemParameters, rmf::GlyphTable};
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub const PROFILE_EXTENSION: &str = "profile";
const DIRECTORY: &str = "game-profiles";
/// Where the generated **Game start (fresh)** document is kept between runs, so
/// the page can show the state a cutscene begins from before anything is
/// played. One file per source identity; see [`cached_game_start_path`].
const CACHE_DIRECTORY: &str = "cache";
/// A profile that states every flag and every character is still small; this
/// bound refuses a file that is not one.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// `<config dir>/game-profiles`, or `None` when the environment names no
/// config location. The caller then keeps profiles in memory and says so.
pub fn profile_dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|directory| directory.join(DIRECTORY))
}

/// One profile file on disk, for a list the user picks from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileEntry {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// Every `*.profile` in the profile directory, sorted by name. An unreadable
/// directory is an empty list, never an error the shell has to render.
pub fn list() -> Vec<ProfileEntry> {
    let Some(directory) = profile_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut found: Vec<ProfileEntry> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != PROFILE_EXTENSION {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
                return None;
            }
            Some(ProfileEntry {
                name: path.file_stem()?.to_str()?.to_owned(),
                path,
                bytes: metadata.len(),
            })
        })
        .collect();
    found.sort_by(|left, right| left.name.cmp(&right.name));
    found
}

/// Reject a name that would escape the profile directory or collide with a
/// platform reserved name. The UI shows the reason rather than silently
/// rewriting what the user typed.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err("a profile name is 1 to 64 characters".to_owned());
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ' '))
    {
        return Err("a profile name uses letters, digits, spaces, - and _ only".to_owned());
    }
    if name.starts_with(' ') || name.ends_with(' ') || name.ends_with('.') {
        return Err("a profile name does not start or end with a space or a dot".to_owned());
    }
    Ok(())
}

pub fn path_for(name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let directory = profile_dir().ok_or_else(|| {
        "no config directory in the environment; profiles are session-only".to_owned()
    })?;
    Ok(directory.join(format!("{name}.{PROFILE_EXTENSION}")))
}

pub fn load_named(name: &str) -> Result<GameProfile, String> {
    let path = path_for(name)?;
    load_path(&path).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn save_named(name: &str, profile: &GameProfile) -> Result<PathBuf, String> {
    let path = path_for(name)?;
    profile
        .save(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

pub fn load_path(path: &Path) -> io::Result<GameProfile> {
    GameProfile::load(path)
}

// ---------------------------------------------------------------------------
// The generated "Game start (fresh)" document, cached by source identity
// ---------------------------------------------------------------------------

/// `<config dir>/game-profiles/cache`. Generated documents only; nothing the
/// user typed is ever written here, and the directory can be deleted at any
/// time without losing a saved profile.
pub fn cache_dir() -> Option<PathBuf> {
    profile_dir().map(|directory| directory.join(CACHE_DIRECTORY))
}

/// A short, file-name-safe identity for one attached source.
///
/// The source revision is a whole-file census string, so it is hashed rather
/// than pasted into a path. Two different discs never share an identity, and
/// the same disc always reproduces one, which is what makes the cache safe to
/// reuse across runs.
#[must_use]
pub fn source_identity(build: &str, source_revision: &str) -> String {
    let mut hasher = lycoris_core::sha256::Sha256::new();
    hasher.update(build.as_bytes());
    hasher.update(b"\0");
    hasher.update(source_revision.as_bytes());
    let digest = hasher.finish_hex();
    digest.chars().take(16).collect()
}

/// Where the generated Game start document for one source identity is kept.
pub fn cached_game_start_path(identity: &str) -> Option<PathBuf> {
    if identity.is_empty()
        || !identity
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return None;
    }
    cache_dir()
        .map(|directory| directory.join(format!("game-start-{identity}.{PROFILE_EXTENSION}")))
}

/// Read the cached Game start document for this source, when one was written by
/// an earlier run. A missing or unreadable cache is simply `None`: the caller
/// regenerates it, which is always possible from the source itself.
pub fn load_cached_game_start(identity: &str) -> Option<GameProfile> {
    let path = cached_game_start_path(identity)?;
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    GameProfile::load(&path).ok()
}

/// Write the generated Game start document so the next run does not have to
/// execute the title script again.
pub fn store_cached_game_start(identity: &str, profile: &GameProfile) -> Result<PathBuf, String> {
    let path = cached_game_start_path(identity)
        .ok_or_else(|| "no config directory in this environment".to_owned())?;
    profile
        .save(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Plain-language names
// ---------------------------------------------------------------------------

const ROSTER_NAME_OFFSET: usize = 0x2c;

const ROSTER_NAME_MAX: usize = 16;

/// The reviewed English glyph table, parsed once. `None` when the embedded
/// document does not parse, in which case every name falls back to its number
/// rather than to nonsense.
fn glyph_table() -> Option<&'static GlyphTable> {
    static TABLE: OnceLock<Option<GlyphTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| lycoris_formats::rmf::english_glyph_table().ok())
        .as_ref()
}

#[must_use]
pub fn character_name_from_record(record: &PersonalData) -> Option<String> {
    let table = glyph_table()?;
    let prefix = record.prefix();
    let mut name = String::new();
    for index in 0..ROSTER_NAME_MAX {
        let at = ROSTER_NAME_OFFSET + index * 2;
        let (Some(low), Some(high)) = (prefix.get(at), prefix.get(at + 1)) else {
            break;
        };
        let word = u16::from_le_bytes([*low, *high]);
        if word == 0 {
            break;
        }
        // An unmapped glyph makes the whole name untrustworthy; a partly
        // decoded name would be worse than the number.
        name.push_str(table.get(word)?);
    }
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// The character's name in the base state, when there is one.
#[must_use]
pub fn character_name(base: Option<&PersistentGameState>, character: u32) -> Option<String> {
    base.and_then(|state| state.people.get(character))
        .and_then(character_name_from_record)
}

/// Every roster name, read straight out of the shipped character table (disc
/// file 18) rather than out of a session, so the page can name characters
/// before anything has been played. One entry per record; an empty string is a
/// record the roster does not name.
#[must_use]
pub fn roster_names(character_parameters: &[u8]) -> Vec<String> {
    let stride = lycoris_engine::personal::PERSONAL_BYTES;
    character_parameters
        .chunks_exact(stride)
        .map(|record| {
            PersonalData::from_bytes(record)
                .ok()
                .as_ref()
                .and_then(character_name_from_record)
                .unwrap_or_default()
        })
        .collect()
}

/// How a character is written on the page: the name the game gives it, with the
/// roster number in brackets so two characters sharing a name stay distinct.
/// A character the roster does not name is "Character N" — never a bare id.
#[must_use]
pub fn character_label(base: Option<&PersistentGameState>, character: u32) -> String {
    match character_name(base, character) {
        Some(name) => format!("{name} ({character})"),
        None => format!("Character {character}"),
    }
}

/// "Nobody" for the empty party slot, otherwise the character.
#[must_use]
pub fn party_slot_label(base: Option<&PersistentGameState>, character: u16) -> String {
    if character == 0 {
        return "Nobody".to_owned();
    }
    character_label(base, u32::from(character))
}

#[must_use]
pub fn item_kind_word(kind: u8) -> &'static str {
    match kind {
        1 => "Weapon",
        2 => "Armour",
        3 => "Accessory",
        _ => "Item",
    }
}

#[must_use]
pub fn item_label(table: Option<&ItemParameters<'_>>, item: u16) -> String {
    if item == 0 {
        return "Empty".to_owned();
    }
    match table.and_then(|table| table.record(u32::from(item)).ok()) {
        Some(record) => format!("{} {item}", item_kind_word(record.kind())),
        None => format!("Item {item}"),
    }
}

#[must_use]
pub fn flag_description(index: u32) -> Option<&'static str> {
    match index {
        0 => Some("A scene or game-mode change is running"),
        99 => Some("Leaving this scene — a map change, or a transition to battle, camp or title"),
        220 => Some("In battle"),
        8000 => Some("This event was started from the developer menu — it runs its debug block"),
        _ => None,
    }
}

/// How one event flag is written on the page.
#[must_use]
pub fn flag_label(index: u32) -> String {
    match flag_description(index) {
        Some(description) => format!("Flag {index} — {description}"),
        None => format!("Flag {index}"),
    }
}

#[must_use]
pub fn global_value_name(id: u32) -> Option<&'static str> {
    match id {
        0 => Some("Random number"),
        17 => Some("Last item result"),
        18 => Some("Last choice result"),
        _ => None,
    }
}

/// How one global value is written on the page: its plain name where one is
/// known, otherwise "Value N".
#[must_use]
pub fn global_value_label(id: u32) -> String {
    match global_value_name(id) {
        Some(name) => format!("{name} ({id})"),
        None => format!("Value {id}"),
    }
}

#[must_use]
pub fn world_clock_label(ticks: i32) -> String {
    let parts = lycoris_engine::world::clock::TimeParts::split(ticks);
    format!("Day {}, {:02}:{:02}", parts.day, parts.hour, parts.minute)
}

// ---------------------------------------------------------------------------
// Rows a Profile tab binds to
// ---------------------------------------------------------------------------

/// One editable stat row: the engine field, the value currently in the
/// profile, and the bounds the engine's own accessor enforces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatRow {
    pub field: &'static PersonalField,
    /// `None` when the profile states nothing for this field and the base
    /// state's value applies.
    pub value: Option<i64>,
}

/// A profile the user does not own and cannot overwrite: the state the game
/// itself starts from, and the two research states beside it.
///
/// These are listed before the saved files because the first question the page
/// has to answer is "what does a cutscene begin with?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    GameStart,
    /// Nothing set at all: no records, no flags, an empty party.
    Blank,
    /// The debug title's second start (R2). Only offered in a debug-ui build.
    Debug,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::GameStart, Self::Blank, Self::Debug];

    /// The name the page prints. No build, no seed identifier, no address.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::GameStart => "Game start (fresh)",
            Self::Blank => "Blank",
            Self::Debug => "Debug",
        }
    }

    /// One plain sentence saying what the profile is for.
    #[must_use]
    pub fn explanation(self) -> &'static str {
        match self {
            Self::GameStart => {
                "The state a new game begins with — the party, everyone's stats and everything \
                 they carry, exactly as the game sets it up. Cutscenes start from this."
            }
            Self::Blank => {
                "Nothing at all: no party, no characters, no money, every event flag clear."
            }
            Self::Debug => {
                "The developer build's second start. Only shown in a debug build of this viewer."
            }
        }
    }

    /// Whether this build offers the profile at all.
    #[must_use]
    pub fn shown(self) -> bool {
        !matches!(self, Self::Debug) || crate::shell::DEBUG_UI
    }
}

/// The read-only profiles the page lists before the user's own files, produced
/// once when a source is attached.
#[derive(Debug, Default, Clone)]
pub struct PresetProfiles {
    /// The attached source's identity, as [`source_identity`] computes it.
    pub identity: String,
    pub game_start: Option<GameProfile>,
    pub blank: Option<GameProfile>,
    pub debug: Option<GameProfile>,
    /// One plain line saying where Game start came from this run.
    pub status: String,
    /// Every character's own name, from the shipped roster. Indexed by
    /// character number; an empty entry is a record the roster does not name.
    pub roster: Vec<String>,
    /// The shipped item table, so a carried row can say what it is without a
    /// session being open.
    pub item_parameters: Option<std::sync::Arc<[u8]>>,
    /// The game's own written names — items, characters and enemies — read
    /// from parameter kinds 6, 0 and 1 (disc files 24, 18 and 19). `None` when
    /// the source did not carry them, in which case a row falls back to its
    /// kind and number.
    pub names: Option<std::sync::Arc<lycoris_session_assets::item_names::GameNames>>,
}

impl PresetProfiles {
    #[must_use]
    pub fn get(&self, preset: Preset) -> Option<&GameProfile> {
        match preset {
            Preset::GameStart => self.game_start.as_ref(),
            Preset::Blank => self.blank.as_ref(),
            Preset::Debug => self.debug.as_ref(),
        }
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.game_start.is_some()
    }

    /// The character's own name, when the roster gives one.
    #[must_use]
    pub fn character_name(&self, character: u32) -> Option<&str> {
        usize::try_from(character)
            .ok()
            .and_then(|index| self.roster.get(index))
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    }

    /// How this character is written on the page.
    #[must_use]
    pub fn character_label(&self, character: u32) -> String {
        match self.character_name(character) {
            Some(name) => format!("{name} ({character})"),
            None => format!("Character {character}"),
        }
    }

    /// How one party slot is written on the page.
    #[must_use]
    pub fn party_slot_label(&self, character: u16) -> String {
        if character == 0 {
            return "Nobody".to_owned();
        }
        self.character_label(u32::from(character))
    }

    /// How one carried item is written on the page: the game's own written
    /// name when the item name table gives one, and the kind and number when
    /// it does not.
    #[must_use]
    pub fn item_label(&self, item: u16) -> String {
        if let Some(name) = self.item_name(item) {
            return name.to_owned();
        }
        let table = self
            .item_parameters
            .as_ref()
            .and_then(|bytes| ItemParameters::parse(bytes, ITEM_RECORD_LIMIT).ok());
        item_label(table.as_ref(), item)
    }

    /// The item's written name, straight from disc file 24.
    #[must_use]
    pub fn item_name(&self, item: u16) -> Option<&str> {
        (item != 0)
            .then_some(self.names.as_ref())
            .flatten()
            .and_then(|names| names.item_name(u32::from(item)))
    }

    /// The kind and number a row falls back to, and what the debug-ui tooltip
    /// always shows beside the name.
    #[must_use]
    pub fn item_kind_and_number(&self, item: u16) -> String {
        let table = self
            .item_parameters
            .as_ref()
            .and_then(|bytes| ItemParameters::parse(bytes, ITEM_RECORD_LIMIT).ok());
        item_label(table.as_ref(), item)
    }

    /// Characters the roster names, matched against a search box. An empty
    /// search matches everything; digits match the number as well as the name.
    #[must_use]
    pub fn search(&self, needle: &str, limit: usize) -> Vec<u32> {
        let needle = needle.trim().to_ascii_lowercase();
        (0..u32::try_from(self.roster.len()).unwrap_or(0))
            .filter(|character| {
                if needle.is_empty() {
                    return true;
                }
                if character.to_string().contains(&needle) {
                    return true;
                }
                self.character_name(*character)
                    .is_some_and(|name| name.to_ascii_lowercase().contains(&needle))
            })
            .take(limit)
            .collect()
    }
}

/// Records the item table is read for. The shipped table is far smaller; this
/// only bounds a damaged one.
const ITEM_RECORD_LIMIT: usize = 65536;

/// [`stat_rows`], split into the sections a player-facing page shows and in the
/// order [`FieldGroup::ALL`] gives. An empty group is dropped.
pub fn stat_rows_grouped(profile: &GameProfile, character: u32) -> Vec<(FieldGroup, Vec<StatRow>)> {
    let rows = stat_rows(profile, character);
    FieldGroup::ALL
        .into_iter()
        .filter_map(|group| {
            let members: Vec<StatRow> = rows
                .iter()
                .filter(|row| row.field.group == group)
                .cloned()
                .collect();
            (!members.is_empty()).then_some((group, members))
        })
        .collect()
}

/// Put one character back to the state the game starts it in.
///
/// With the Game start document available the character's own statements are
/// replaced by its; without it they are simply removed, and the base state — the
/// same game start — applies instead. Both end at the same effective character,
/// which is why the second form is a fallback and not a different action.
pub fn reset_character_to_game_start(
    profile: &mut GameProfile,
    character: u32,
    game_start: Option<&GameProfile>,
) -> bool {
    let replacement = game_start.and_then(|start| start.characters.get(&character).cloned());
    let had = profile.characters.contains_key(&character);
    match replacement {
        Some(entry) => {
            profile.characters.insert(character, entry);
            true
        }
        None => {
            profile.characters.remove(&character);
            had
        }
    }
}

pub fn stat_rows(profile: &GameProfile, character: u32) -> Vec<StatRow> {
    let stated = profile.characters.get(&character);
    PERSONAL_FIELDS
        .iter()
        .map(|field| StatRow {
            field,
            value: stated.and_then(|entry| entry.fields.get(field.key).copied()),
        })
        .collect()
}

#[must_use]
pub fn provenance(field: &PersonalField) -> String {
    if crate::shell::DEBUG_UI {
        format!(
            " [{} · CPersonalData+{:#04x} · {}]",
            field.key, field.offset, field.evidence
        )
    } else {
        String::new()
    }
}

/// Set or clear one stat in a profile. A field the game alone writes is refused
/// in the player's own words, with the accessor added only in a debug-ui build.
pub fn set_stat(
    profile: &mut GameProfile,
    character: u32,
    key: &str,
    value: Option<i64>,
) -> Result<(), String> {
    let field =
        lycoris_engine::profile::field(key).ok_or_else(|| format!("unknown field {key}"))?;
    if field.read_only {
        return Err(format!(
            "{} is set by the game and cannot be changed here.{}",
            field.display,
            provenance(field)
        ));
    }
    let entry = profile.characters.entry(character).or_default();
    match value {
        Some(value) => {
            if !(field.min..=field.max).contains(&value) {
                return Err(format!(
                    "{} must be between {} and {}.{}",
                    field.display,
                    field.min,
                    field.max,
                    provenance(field)
                ));
            }
            entry.fields.insert(field.key, value);
        }
        None => {
            entry.fields.remove(field.key);
        }
    }
    if entry.is_empty() {
        profile.characters.remove(&character);
    }
    Ok(())
}

/// One page of the flag editor. The whole array is 8,192 bits, so a UI pages
/// it rather than building eight thousand widgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagRow {
    pub index: u32,
    /// What the base state holds.
    pub base: bool,
    /// What the profile states, when it states anything.
    pub stated: Option<bool>,
}

impl FlagRow {
    pub fn effective(&self) -> bool {
        self.stated.unwrap_or(self.base)
    }
}

pub fn flag_page(
    profile: &GameProfile,
    base: &lycoris_engine::flags::EventFlags,
    first: u32,
    count: u32,
) -> Vec<FlagRow> {
    let last = first.saturating_add(count).min(EVENT_FLAG_COUNT);
    (first.min(EVENT_FLAG_COUNT)..last)
        .map(|index| FlagRow {
            index,
            base: base.get(index),
            stated: profile.flags.get(&index).copied(),
        })
        .collect()
}

/// Set, clear or stop stating one flag.
pub fn set_flag(profile: &mut GameProfile, index: u32, value: Option<bool>) -> Result<(), String> {
    if index >= EVENT_FLAG_COUNT {
        return Err(format!(
            "there is no event flag {index}; the game has flags 0 to {}",
            EVENT_FLAG_COUNT - 1
        ));
    }
    match value {
        Some(value) => profile.flags.insert(index, value),
        None => profile.flags.remove(&index),
    };
    Ok(())
}

pub fn set_flag_range(
    profile: &mut GameProfile,
    first: u32,
    last: u32,
    value: Option<bool>,
) -> Result<usize, String> {
    if last < first {
        return Err("the range ends before it starts".to_owned());
    }
    if last >= EVENT_FLAG_COUNT {
        return Err(format!(
            "there is no event flag {last}; the game has flags 0 to {}",
            EVENT_FLAG_COUNT - 1
        ));
    }
    for index in first..=last {
        set_flag(profile, index, value)?;
    }
    Ok((last - first + 1) as usize)
}

/// A one-line summary a status bar shows after an apply, in game words.
pub fn summarize(applied: &ProfileApplyReport) -> String {
    format!(
        "{} event flags set, {} cleared, {} global values, {} characters, {} stats, {} carried \
         items{}",
        applied.flags_set,
        applied.flags_cleared,
        applied.global_values_written,
        applied.characters_touched,
        applied.fields_written,
        applied.inventory_rows_written,
        if applied.corrections.is_empty() {
            String::new()
        } else {
            format!(
                "; {} put back inside the game's limits",
                applied.corrections.len()
            )
        },
    )
}

#[cfg(test)]
#[path = "../tests/unit/profile_model/tests.rs"]
pub(crate) mod tests;
