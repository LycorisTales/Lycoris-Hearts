//! Ordinary file-backed game saves: native persistent domains, not replay snapshots.
use crate::{
    game_state::{CONFIG_BYTES, ConfigState, PersistentGameState},
    personal::{PERSONAL_BYTES, PERSONAL_COUNT, PersonalStore},
};
use lycoris_core::{GameBuild, digest::Digest};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAGIC: &[u8; 12] = b"LYCORISSAVE\0";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 64;
const PAYLOAD_BYTES: usize = CONFIG_BYTES + PERSONAL_COUNT * PERSONAL_BYTES;
const FILE_BYTES: usize = HEADER_BYTES + PAYLOAD_BYTES;
const SLOT_LIMIT: u8 = 99;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveDecision {
    Cancel,
    SaveIfEmpty,
    ConfirmOverwrite,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveOutcome {
    Cancelled,
    NeedsOverwrite,
    Saved,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveSummary {
    pub slot: u8,
    pub build: GameBuild,
    pub playtime: u32,
    pub map: u32,
    pub current_character: u16,
    /// Native header+58 save-place/progress selector (not the field map).
    pub progress: u16,
    pub level: u8,
    /// Native header+5A: progression bits 0..3 and clear-game bit7.
    pub flags: u8,
    /// Native header+5C: character id with armor-model variant in the top byte.
    pub party: [u32; 5],
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotStatus {
    Ready(SaveSummary),
    Damaged { slot: u8, reason: String },
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveGame {
    pub build: GameBuild,

    pub playtime: u32,
    /// Decoded header checksum, copied into persistent state during native loading.
    /// Legacy host saves do not retain this native identity.
    pub native_header_crc: Option<u32>,
    pub state: PersistentGameState,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SaveStore {
    directory: PathBuf,
}

impl SaveStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn slot_path(&self, slot: u8) -> io::Result<PathBuf> {
        check_slot(slot)?;
        Ok(self.directory.join(format!("slot-{slot:02}.lycorissave")))
    }
    /// Damaged slots remain visible so a caller can distinguish corruption from emptiness.
    pub fn list_slots(&self) -> io::Result<Vec<SlotStatus>> {
        let mut slots = Vec::new();
        for slot in 0..=SLOT_LIMIT {
            let path = self.slot_path(slot)?;
            match fs::metadata(&path) {
                Ok(_) => match self.read_slot(slot).and_then(|bytes| summary(slot, &bytes)) {
                    Ok(summary) => slots.push(SlotStatus::Ready(summary)),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
                        ) =>
                    {
                        slots.push(SlotStatus::Damaged {
                            slot,
                            reason: error.to_string(),
                        });
                    }
                    Err(error) => return Err(error),
                },
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(slots)
    }
    pub fn load(&self, slot: u8) -> io::Result<SaveGame> {
        decode(&self.read_slot(slot)?)
    }
    fn read_slot(&self, slot: u8) -> io::Result<Vec<u8>> {
        let path = self.slot_path(slot)?;
        let metadata = fs::metadata(&path)?;
        if metadata.len() != FILE_BYTES as u64
            && !usize::try_from(metadata.len())
                .ok()
                .is_some_and(|size| lycoris_formats::save::SaveLayout::for_size(size).is_some())
        {
            return Err(invalid(format!(
                "save file has an unsupported extent: {} bytes",
                metadata.len(),
            )));
        }
        fs::read(path)
    }
    /// Cancel and overwrite refusal leave the existing file untouched.
    /// A completed write flushes a same-directory temporary file and commits it atomically.
    pub fn save(
        &self,
        slot: u8,
        build: GameBuild,
        state: &PersistentGameState,
        playtime: u32,
        decision: SaveDecision,
    ) -> io::Result<SaveOutcome> {
        self.save_with(slot, decision, || encode(build, state, playtime))
    }

    /// Publish a completed native payload prepared by the simulation owner.
    /// The caller owns native RNG consumption; this layer validates the image
    /// and provides the same overwrite/race/atomicity guarantees as host saves.
    pub fn save_native(
        &self,
        slot: u8,
        payload: &[u8],
        decision: SaveDecision,
    ) -> io::Result<SaveOutcome> {
        if !(1..=99).contains(&slot) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native save slot must be 1..=99",
            ));
        }
        self.save_with(slot, decision, || {
            if lycoris_formats::save::SaveLayout::for_size(payload.len()).is_none() {
                return Err(invalid("native save payload extent mismatch"));
            }
            decode(payload)?;
            Ok(payload.to_vec())
        })
    }

    fn save_with(
        &self,
        slot: u8,
        decision: SaveDecision,
        encode: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<SaveOutcome> {
        let path = self.slot_path(slot)?;
        if decision == SaveDecision::Cancel {
            return Ok(SaveOutcome::Cancelled);
        }
        let occupied = match fs::metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if occupied && decision == SaveDecision::SaveIfEmpty {
            return Ok(SaveOutcome::NeedsOverwrite);
        }
        let bytes = encode()?;
        fs::create_dir_all(&self.directory)?;
        let (temporary_path, mut temporary) = temporary_file(&self.directory, slot)?;
        let mut cleanup = TempCleanup(temporary_path.clone());
        temporary.write_all(&bytes)?;
        lycoris_core::file::sync_all(&temporary)?;
        drop(temporary);
        if occupied {
            replace_existing(&temporary_path, &path)?;
        } else {
            // Atomic no-replace creation even if another process creates this slot
            // after the occupancy check. A newly occupied slot needs a new decision.
            match fs::hard_link(&temporary_path, &path) {
                Ok(()) => {
                    let _ = fs::remove_file(&temporary_path);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Ok(SaveOutcome::NeedsOverwrite);
                }
                Err(error) => return Err(error),
            }
        }
        cleanup.0 = PathBuf::new();
        Ok(SaveOutcome::Saved)
    }
}

struct TempCleanup(PathBuf);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn temporary_file(directory: &Path, slot: u8) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".slot-{slot:02}-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "save temporary names exhausted",
    ))
}
fn replace_existing(source: &Path, destination: &Path) -> io::Result<()> {
    // std::fs::rename replaces an existing destination on supported hosts.
    // The temporary is in the same directory, so this is one filesystem rename.
    fs::rename(source, destination)
}
fn check_slot(slot: u8) -> io::Result<()> {
    if slot > SLOT_LIMIT {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "save slot must be 0..=99",
        ))
    } else {
        Ok(())
    }
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn build_code(build: GameBuild) -> u32 {
    match build {
        GameBuild::Usa => 1,
        GameBuild::Japan => 2,
        GameBuild::Debug => 3,
        GameBuild::Unknown => 0,
    }
}
fn parse_build(code: u32) -> io::Result<GameBuild> {
    match code {
        1 => Ok(GameBuild::Usa),
        2 => Ok(GameBuild::Japan),
        3 => Ok(GameBuild::Debug),
        0 => Ok(GameBuild::Unknown),
        _ => Err(invalid("save build identifier is invalid")),
    }
}
fn file_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Digest::new();
    hasher.update(&bytes[..32]);
    hasher.update(&bytes[HEADER_BYTES..]);
    hasher.finish()
}
fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn encode(build: GameBuild, state: &PersistentGameState, playtime: u32) -> io::Result<Vec<u8>> {
    if state.people.len() != PERSONAL_COUNT {
        return Err(invalid(
            "personal record count differs from native save domain",
        ));
    }
    if state.config.flags() != state.flags || state.config.global_values() != state.global_values {
        return Err(invalid("save config and live script domains disagree"));
    }
    let mut bytes = Vec::with_capacity(FILE_BYTES);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&build_code(build).to_le_bytes());
    bytes.extend_from_slice(&playtime.to_le_bytes());
    bytes.extend_from_slice(&(PAYLOAD_BYTES as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 32]);
    bytes.extend_from_slice(state.config.bytes());
    for person in state.people.iter() {
        bytes.extend_from_slice(&person.to_bytes());
    }
    let digest = file_digest(&bytes);
    bytes[32..64].copy_from_slice(&digest);
    Ok(bytes)
}

fn decode_native_image(bytes: &[u8]) -> io::Result<lycoris_formats::save::TitleSave> {
    use lycoris_formats::save::{SaveEncoding, TitleSave};
    // Scrambling can leave the signature word unchanged. Validate the whole
    // payload instead of choosing its encoding from that word alone.
    TitleSave::decode(bytes)
        .or_else(|_| TitleSave::decode_with_encoding(bytes, SaveEncoding::Plaintext))
}

pub fn decode(bytes: &[u8]) -> io::Result<SaveGame> {
    use lycoris_formats::save::{PLAYTIME_OFFSET, SaveLayout};
    if SaveLayout::for_size(bytes.len()).is_some() {
        let decoded = decode_native_image(bytes)?;
        return Ok(SaveGame {
            build: decoded.build(),
            playtime: word(decoded.bytes(), PLAYTIME_OFFSET),
            native_header_crc: Some(word(decoded.bytes(), 0x74)),
            state: PersistentGameState::from_decoded_title_save(decoded.bytes())?,
        });
    }
    if bytes.len() != FILE_BYTES {
        return Err(invalid(format!(
            "save file has {} bytes; expected {FILE_BYTES}",
            bytes.len()
        )));
    }
    if &bytes[..12] != MAGIC {
        return Err(invalid("save file signature is invalid"));
    }
    if word(bytes, 12) != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("save file version {} is unsupported", word(bytes, 12)),
        ));
    }
    if word(bytes, 24) != PAYLOAD_BYTES as u32 || word(bytes, 28) != 0 {
        return Err(invalid("save file length or reserved header is invalid"));
    }
    let build = parse_build(word(bytes, 16))?;
    let playtime = word(bytes, 20);
    if file_digest(&bytes) != bytes[32..64] {
        return Err(invalid("save file checksum mismatch"));
    }
    let config = ConfigState::from_bytes(&bytes[HEADER_BYTES..HEADER_BYTES + CONFIG_BYTES])?;
    let people = PersonalStore::from_parameter_bytes(&bytes[HEADER_BYTES + CONFIG_BYTES..], true)?;
    Ok(SaveGame {
        build,
        playtime,
        native_header_crc: None,
        state: PersistentGameState {
            flags: config.flags(),
            global_values: config.global_values(),
            config,
            people,
        },
    })
}

/// Catalog details come from the validated native menu header. Legacy host
/// files predate that header; reconstruct their fields from persistent state.
fn summary(slot: u8, bytes: &[u8]) -> io::Result<SaveSummary> {
    use lycoris_formats::save::SaveLayout;
    let save = decode(bytes)?;
    let current_character = save.state.config.current_character();
    let mut result = SaveSummary {
        slot,
        build: save.build,
        playtime: save.playtime,
        map: u32::from(save.state.config.field_map_and_stand().0),
        current_character,
        progress: u16::from_le_bytes(save.state.config.bytes()[0x500..0x502].try_into().unwrap()),
        level: save
            .state
            .people
            .get(u32::from(current_character))
            .map_or(1, |p| p.prefix()[0x25]),
        flags: 0,
        party: save.state.config.party().map(|id| {
            u32::from(id)
                | (u32::from(
                    save.state
                        .people
                        .get(u32::from(id))
                        .filter(|_| id != 0)
                        .map_or(0, |p| p.armor_model()),
                ) << 24)
        }),
    };
    for index in 0..5 {
        if save.state.flags.get(454 + index) {
            result.flags |= 1 << if index == 4 { 7 } else { index };
        }
    }
    if SaveLayout::for_size(bytes.len()).is_some() {
        let image = decode_native_image(bytes)?;
        let header = image.bytes();
        result.progress = u16::from_le_bytes(header[0x58..0x5a].try_into().unwrap());
        result.flags = header[0x5a];
        result.level = header[0x5b];
        result.party = std::array::from_fn(|index| word(header, 0x5c + index * 4));
    }
    Ok(result)
}
