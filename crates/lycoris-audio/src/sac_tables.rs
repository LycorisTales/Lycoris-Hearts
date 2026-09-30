//! Validated SAC tables loaded from the user's source, never bundled payloads.
//! Source access happens during preparation; decoders share the resulting tables.
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_formats::{
    build,
    iso::IsoSource,
    revision::FileRevision,
    sac::{decoder, idct, pass1, pass3},
};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

pub const PASS1_SHA256: &str = "921984646e3696dff1266295d486f66f374b1169cdc2bb9b4999d5c99355d01d";
pub const IDCT_SHA256: &str = "8fef4fc68763381e638183d7dfa815669f91816c166ae76569561b4f486d2f4a";
pub const PASS3_SHA256: &str = "3d48c858430d3a98da799f66c136cd3f83140229d82f5ae11d4e9aeb75e350f9";
pub const PAYLOAD_BYTES: [usize; 3] = [4400, 4144, 2208];
pub const PAYLOAD_NAMES: [&str; 3] = ["pass1.bin", "idct.bin", "pass3.bin"];
const DIGESTS: [&str; 3] = [PASS1_SHA256, IDCT_SHA256, PASS3_SHA256];
const BOOT_LIMIT: u64 = 16 * 1024 * 1024;
const CACHE_ENTRIES: usize = 8;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Validate both identity and command structure before a decoder can use data.
pub fn from_payloads(pass1: &[u8], idct: &[u8], pass3: &[u8]) -> io::Result<decoder::Tables> {
    for (index, payload) in [pass1, idct, pass3].into_iter().enumerate() {
        if payload.len() != PAYLOAD_BYTES[index] || Sha256::digest_hex(payload) != DIGESTS[index] {
            return Err(invalid(format!(
                "SAC {} is not a supported reference table (expected {} bytes, SHA-256 {})",
                PAYLOAD_NAMES[index], PAYLOAD_BYTES[index], DIGESTS[index]
            )));
        }
    }
    Ok(decoder::Tables {
        pass1: pass1::Tables::from_static_reference(pass1)?,
        idct: idct::Tables::from_static_reference(idct)?,
        pass3: pass3::Tables::from_static_reference(pass3)?,
    })
}

/// Read only the expected payload length plus one byte, including for oversized files.
pub fn read_files(paths: &[PathBuf; 3]) -> io::Result<decoder::Tables> {
    let mut payloads: [Vec<u8>; 3] = std::array::from_fn(|_| Vec::new());
    for ((path, limit), payload) in paths.iter().zip(PAYLOAD_BYTES).zip(&mut payloads) {
        File::open(path)?
            .take(limit as u64 + 1)
            .read_to_end(payload)?;
    }
    let [pass1, idct, pass3] = &payloads;
    from_payloads(pass1, idct, pass3)
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum InputRevision {
    Game(FileRevision),
    Files([FileRevision; 3]),
}

impl InputRevision {
    fn validate(&self) -> io::Result<()> {
        match self {
            Self::Game(revision) => revision.validate(),
            Self::Files(revisions) => revisions.iter().try_for_each(FileRevision::validate),
        }
    }
}

#[derive(Default)]
struct TableCache {
    entries: HashMap<InputRevision, Arc<decoder::Tables>>,
}

impl TableCache {
    fn get_or_load(
        &mut self,
        revision: InputRevision,
        load: impl FnOnce() -> io::Result<decoder::Tables>,
    ) -> io::Result<Arc<decoder::Tables>> {
        if let Some(tables) = self.entries.get(&revision) {
            return Ok(Arc::clone(tables));
        }
        let tables = Arc::new(load()?);
        revision.validate()?;
        if self.entries.len() >= CACHE_ENTRIES {
            // Existing playback keeps its Arc; eviction never interrupts a decoder.
            self.entries.clear();
        }
        self.entries.insert(revision, Arc::clone(&tables));
        Ok(tables)
    }
}

fn cached(
    revision: InputRevision,
    load: impl FnOnce() -> io::Result<decoder::Tables>,
) -> io::Result<Arc<decoder::Tables>> {
    static CACHE: OnceLock<Mutex<TableCache>> = OnceLock::new();
    // Serialize the first load so simultaneous movie/BGM preparation shares one read.
    // This lock is never acquired from a playback callback or per-frame decoder.
    CACHE
        .get_or_init(|| Mutex::new(TableCache::default()))
        .lock()
        .map_err(|_| io::Error::other("SAC table preparation cache is poisoned"))?
        .get_or_load(revision, load)
}

pub fn from_files(paths: &[PathBuf; 3]) -> io::Result<Arc<decoder::Tables>> {
    let revisions = [
        FileRevision::capture(&paths[0])?,
        FileRevision::capture(&paths[1])?,
        FileRevision::capture(&paths[2])?,
    ];
    cached(InputRevision::Files(revisions), || read_files(paths))
}

fn game_file(path: &Path) -> io::Result<PathBuf> {
    if !path.is_dir() {
        return Ok(path.to_owned());
    }
    let mut candidates = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry
                .file_name()
                .to_str()
                .and_then(build::boot_product)
                .is_some()
        {
            candidates.push(entry.path());
        }
    }
    match candidates.as_slice() {
        [boot] => Ok(boot.clone()),
        [] => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the extracted source has no boot executable; include it, choose the game ISO, or configure the three locally extracted SAC table files",
        )),
        _ => Err(invalid(
            "the extracted source contains more than one boot executable",
        )),
    }
}

fn read_boot(revision: &FileRevision) -> io::Result<Vec<u8>> {
    let mut file = File::open(&revision.path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let (offset, length) = if &magic == b"\x7fELF" {
        (0, revision.bytes)
    } else {
        // The ISO reader validates filesystem extents and the game TOC first.
        let source = IsoSource::open(&revision.path, BOOT_LIMIT)?;
        let identity = build::identify(&source)?;
        if !matches!(identity.build, GameBuild::Usa | GameBuild::Japan) {
            return Err(invalid("SAC extraction does not recognize this game build"));
        }
        let mut boots = source.root_files.iter().filter(|(name, _)| {
            build::boot_product(name).as_deref() == Some(identity.product_code.as_str())
        });
        let (_, extent) = boots
            .next()
            .ok_or_else(|| invalid("game boot executable is absent"))?;
        if boots.next().is_some() {
            return Err(invalid("game boot executable is ambiguous"));
        }
        (extent.offset, extent.length)
    };
    if length > BOOT_LIMIT {
        return Err(invalid("boot executable exceeds the SAC extraction budget"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut boot = vec![0; length as usize];
    file.read_exact(&mut boot)?;
    revision.validate()?;
    if !boot.starts_with(b"\x7fELF") {
        return Err(invalid("game boot executable is not ELF"));
    }
    Ok(boot)
}

fn find_verified_payload<'a>(
    boot: &'a [u8],
    first_command: u32,
    length: usize,
    digest: &str,
) -> io::Result<&'a [u8]> {
    let mut header = [0; 8];
    header[..4].copy_from_slice(&0x0100_0404u32.to_le_bytes());
    header[4..].copy_from_slice(&first_command.to_le_bytes());
    let mut candidate_count = 0;
    for (offset, bytes) in boot.windows(header.len()).enumerate().step_by(4) {
        if bytes != header {
            continue;
        }
        candidate_count += 1;
        if candidate_count > 128 {
            return Err(invalid(
                "too many SAC table candidates in the boot executable",
            ));
        }
        if let Some(payload) = boot.get(offset..offset.saturating_add(length))
            && Sha256::digest_hex(payload) == digest
        {
            return Ok(payload);
        }
    }
    Err(invalid(
        "the boot executable has no matching verified SAC reference table",
    ))
}

fn payloads_from_boot(boot: &[u8]) -> io::Result<[Vec<u8>; 3]> {
    let commands = [0x6c10_01f0, 0x6c40_0300, 0x6c40_0100];
    let mut result: [Vec<u8>; 3] = std::array::from_fn(|_| Vec::new());
    for index in 0..3 {
        result[index] =
            find_verified_payload(boot, commands[index], PAYLOAD_BYTES[index], DIGESTS[index])
                .map_err(|error| invalid(format!("{}: {error}", PAYLOAD_NAMES[index])))?
                .to_vec();
    }
    Ok(result)
}

/// Read verified payloads from a game ISO, an extracted source containing its
/// boot executable, or an explicit ELF boot image. No fixed disc/ELF offsets
/// are assumed. Modified releases work only if the table identities still match.
/// Callers may save these files to a local cache; they must not bundle them.
pub fn extract_payloads(path: &Path) -> io::Result<[Vec<u8>; 3]> {
    let revision = FileRevision::capture(&game_file(path)?)?;
    payloads_from_boot(&read_boot(&revision)?)
}

/// Resolve once per source revision and share immutable tables across decoders.
pub fn from_game(path: &Path) -> io::Result<Arc<decoder::Tables>> {
    let revision = FileRevision::capture(&game_file(path)?)?;
    cached(InputRevision::Game(revision.clone()), || {
        let [pass1, idct, pass3] = payloads_from_boot(&read_boot(&revision)?)?;
        from_payloads(&pass1, &idct, &pass3)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableSource {
    Setting,
    DiscImage,
}

impl TableSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Setting => "the configured local SAC table files",
            Self::DiscImage => "the verified SAC tables from the game source",
        }
    }
}

pub struct Resolved {
    pub tables: Arc<decoder::Tables>,
    pub source: TableSource,
    pub notes: Vec<String>,
}

/// Prefer verified explicit files, otherwise use the selected game source.
/// Missing/unsupported tables are a preparation error, never an invented fallback.
pub fn resolve(setting: Option<&[PathBuf; 3]>, game: Option<&Path>) -> io::Result<Resolved> {
    let mut notes = Vec::new();
    if let Some(paths) = setting {
        match from_files(paths) {
            Ok(tables) => {
                return Ok(Resolved {
                    tables,
                    source: TableSource::Setting,
                    notes,
                });
            }
            Err(error) => notes.push(format!(
                "the configured SAC table files were not used: {error}"
            )),
        }
    }
    if let Some(path) = game {
        match from_game(path) {
            Ok(tables) => {
                return Ok(Resolved {
                    tables,
                    source: TableSource::DiscImage,
                    notes,
                });
            }
            Err(error) => notes.push(format!(
                "SAC tables could not be loaded from the game source: {error}"
            )),
        }
    }
    if notes.is_empty() {
        notes.push(
            "SAC decoding requires a game source or three locally extracted table files".to_owned(),
        );
    }
    Err(io::Error::new(io::ErrorKind::NotFound, notes.join("; ")))
}

#[cfg(test)]
#[path = "../tests/unit/sac_tables/tests.rs"]
mod tests;
