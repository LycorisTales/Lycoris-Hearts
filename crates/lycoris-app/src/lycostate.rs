//! Portable session snapshots, each tied to the game source it was taken from.
//!
//! A `.lycostate` stores the launch inputs, the host's media envelope and the
//! engine's whole session state at the saved tick (an emulator-style
//! snapshot). Runtime caches, GPU resources and worker ownership stay outside
//! the file; restoring prepares the same source, installs the snapshot into
//! the fresh session and publishes its picture. No input is replayed.
//!
//! # File layout
//!
//! ```text
//! magic           12 bytes  "LYCOSTATE\0\r\n"
//! format version   u32 LE   FORMAT_VERSION
//! body length      u64 LE   compressed bytes that follow the header
//! decoded length   u64 LE   MessagePack bytes inside the gzip body
//! reserved        64 bytes  zero
//! body                      gzip (fast level) of MessagePack, named fields
//! ```
//!
//! The MessagePack body is [`LycoState`]: the envelope (application build,
//! source identity, active mod set, launch, saved tick/digest/generation),
//! the host media as
//! JSON values, and two raw binary fields: the engine snapshot and the host AA
//! history's pixels (moved out of the media, where they would otherwise be a
//! long array of numbers). gzip's CRC32 and length trailer cover the body.

use crate::{
    playback::PlayRequest,
    session_profile::{LoadedInitializer, decode_profile_for_restore, encode_profile},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use lycoris_core::{GameBuild, digest::Digest};
use lycoris_engine::game_state::{SeedSource, SessionSeed};
use lycoris_session_assets::SourceAssets;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

const MAGIC: &[u8; 12] = b"LYCOSTATE\0\r\n";
/// Version 2: session snapshot in gzip(MessagePack). Version 1 (replay
/// transcripts in gzip(JSON)) is not read.
pub(crate) const FORMAT_VERSION: u32 = 2;
const HEADER_BYTES: usize = MAGIC.len() + 4 + 8 + 8 + 64;
/// Compressed file bound. A snapshot is tens of MB before compression; the
/// host AA history is at most 64 MiB of RGBA.
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Decoded MessagePack bound, so a damaged or hostile length cannot make a
/// load allocate without limit.
const MAX_DECODED_BYTES: u64 = 1024 * 1024 * 1024;
/// Initial decode buffer; larger bodies grow it as they decompress.
const INITIAL_DECODE_CAPACITY: u64 = 128 * 1024 * 1024;

/// The engine snapshot a worker took at a Run boundary, or the one a load
/// hands back to a fresh worker.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub tick: u64,
    pub digest: String,
    /// The session generation the snapshot was taken under (0 when unknown).
    pub generation: u64,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for SessionSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSnapshot")
            .field("tick", &self.tick)
            .field("digest", &self.digest)
            .field("generation", &self.generation)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// Bytes written as one MessagePack binary value rather than an array of
/// numbers. Loading also accepts an array (a JSON-built value).
#[derive(Clone, Default, PartialEq, Eq)]
struct RawBytes(Vec<u8>);

impl std::fmt::Debug for RawBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RawBytes({} bytes)", self.0.len())
    }
}

impl Serialize for RawBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for RawBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        lycoris_core::snapshot::ByteBuf::deserialize(deserializer).map(|bytes| Self(bytes.0))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LycoState {
    format_version: u32,
    application_build: String,
    source: SourceIdentity,
    /// The mods the session ran with (none when absent). A state loads only
    /// with the same mod set active.
    #[serde(default)]
    mods: crate::mods_load::ModSet,
    launch: LaunchDto,
    saved_tick: u64,
    saved_digest: String,
    #[serde(default)]
    saved_generation: u64,
    /// The host's own state and media as JSON values.
    media: Value,
    /// The engine's session snapshot (`PlaybackSession::export_snapshot`).
    snapshot: RawBytes,
    #[serde(skip)]
    loaded_from: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SourceIdentity {
    build: GameBuild,
    revision: String,
    #[serde(default)]
    fingerprint: Option<String>,
    original_hint: PathBuf,
    leaf_hint: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LaunchDto {
    file: u32,
    script: u32,
    mode: u8,
    seed: u32,
    fast_seed: Option<u32>,
    current_character: u16,
    widescreen: bool,
    #[serde(default)]
    dialogue_mode: u8,
    #[serde(default)]
    sound_output: u8,
    /// Speaker Settings' angle bits at entry; absent keeps the seed's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaker_angles: Option<[u32; 4]>,
    world_clock_start_ticks: i32,
    ticks: Option<u64>,
    witness: Option<u64>,
    fast_forward: Option<u64>,
    capture_hold: Option<u64>,
    window_capture_holds: Vec<u64>,
    window_capture_fast_forward_lead: Option<u64>,
    preload_trigger_map: bool,
    starting_map: Option<u32>,
    session_seed: SeedDto,
    field_entry: Option<SeedSourceDto>,
    #[serde(default)]
    normal_playtime: Option<u32>,
    #[serde(default)]
    title_save_available: Option<bool>,
    #[serde(default)]
    title_resume_flags: Option<[u8; 2]>,
    debug_block: bool,
    player_attached: bool,
    window_auto_confirm: Option<i64>,
    message_auto_advance: bool,
    #[serde(default)]
    primary_voice_source: Option<PathBuf>,
    #[serde(default)]
    primary_voice_plan: lycoris_formats::voice_cast::VoicePlan,
    recording: Option<crate::audio_language::RecordingVoices>,
    dual_voice_wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "bytes", rename_all = "snake_case")]
enum SeedDto {
    None,
    Uninitialized,
    Ready(RawBytes),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SeedSourceDto {
    Blank,
    FreshR1,
    DebugR2,
    Imported,
    NewGame,
    NormalSave,
}

/// The result of installing a state into a fresh headless session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotCheck {
    pub saved_tick: u64,
    pub saved_digest: String,
    pub restored_tick: u64,
    pub restored_digest: String,
}

impl SnapshotCheck {
    #[must_use]
    pub fn matches(&self) -> bool {
        self.saved_tick == self.restored_tick && self.saved_digest == self.restored_digest
    }
}

impl LycoState {
    /// A state from a worker's snapshot and the host media frozen with it.
    pub fn capture(
        request: &PlayRequest,
        session: SessionSnapshot,
        media: Value,
    ) -> io::Result<Self> {
        validate_digest(&session.digest)?;
        if session.bytes.is_empty() {
            return Err(invalid("session snapshot is empty"));
        }
        let (assets, build, revision) = SourceAssets::open(&request.game_path)?;
        let source = SourceIdentity {
            build,
            revision,
            fingerprint: Some(assets.portable_source_fingerprint()?),
            original_hint: request.game_path.clone(),
            leaf_hint: request.game_path.file_name().map(PathBuf::from),
        };
        let launch = LaunchDto::capture(request, &source)?;
        Ok(Self {
            format_version: FORMAT_VERSION,
            application_build: executable_identity()?,
            source,
            mods: crate::mods_load::active_mod_set(),
            launch,
            saved_tick: session.tick,
            saved_digest: session.digest,
            saved_generation: session.generation,
            media,
            snapshot: RawBytes(session.bytes),
            loaded_from: None,
        })
    }

    pub fn read(path: &Path) -> io::Result<Self> {
        read(path)
    }
    pub fn write(path: &Path, state: &Self) -> io::Result<()> {
        write(path, state)
    }

    pub fn restore_request(
        &self,
        source_override: Option<&Path>,
    ) -> io::Result<(PlayRequest, GameBuild)> {
        self.validate_envelope()?;
        // Before the source checks: a modded disc also changes the content
        // fingerprint, and this message names the mods.
        if let Some(difference) =
            crate::mods_load::mod_set_difference(&self.mods, &crate::mods_load::active_mod_set())
        {
            return Err(invalid(difference));
        }
        let source_path = self.resolve_source(source_override)?;
        let (assets, build, revision) = SourceAssets::open(&source_path)?;
        if build != self.source.build {
            return Err(invalid(
                "lycostate game build does not match the selected source",
            ));
        }
        if let Some(expected) = self.source.fingerprint.as_deref()
            && assets.portable_source_fingerprint()? != expected
        {
            return Err(invalid(
                "lycostate source content fingerprint does not match the selected source",
            ));
        }
        let initializer = assets.session_initializer_assets()?;
        let loaded = LoadedInitializer {
            assets: initializer,
            build,
            revision,
        };
        let request = self.launch.restore(source_path, &loaded)?;
        Ok((request, build))
    }

    /// Move the engine snapshot out for a fresh worker. Afterwards this state
    /// holds no snapshot and can no longer be written.
    pub fn take_session_snapshot(&mut self) -> SessionSnapshot {
        SessionSnapshot {
            tick: self.saved_tick,
            digest: self.saved_digest.clone(),
            generation: self.saved_generation,
            bytes: std::mem::take(&mut self.snapshot.0),
        }
    }

    #[must_use]
    pub fn snapshot_bytes(&self) -> &[u8] {
        &self.snapshot.0
    }
    #[must_use]
    pub fn media(&self) -> &Value {
        &self.media
    }
    #[must_use]
    pub fn saved_tick(&self) -> u64 {
        self.saved_tick
    }
    #[must_use]
    pub fn saved_digest(&self) -> &str {
        &self.saved_digest
    }
    #[must_use]
    pub fn saved_generation(&self) -> u64 {
        self.saved_generation
    }

    pub(crate) fn source_hint(&self) -> &Path {
        &self.source.original_hint
    }

    pub(crate) fn source_fingerprint(&self) -> Option<&str> {
        self.source.fingerprint.as_deref()
    }

    /// Check a state the way a load does, without a window or audio: start a
    /// fresh headless session from the saved launch, install the snapshot,
    /// publish its picture and compare the digest with the saved one.
    pub fn verify_in_fresh_session(
        &self,
        source_override: Option<&Path>,
    ) -> io::Result<SnapshotCheck> {
        let (request, _) = self.restore_request(source_override)?;
        let (mut session, _) =
            crate::playback::start_session_with_preparation(&request, || false, None)?;
        let installed = session.install_snapshot(&self.snapshot.0, lycoris_snapshot::CODEC)?;
        let published = session.publish_restored_picture()?;
        if published.target.0 != installed.tick {
            return Err(invalid(format!(
                "installed tick {} published tick {}",
                installed.tick, published.target.0
            )));
        }
        Ok(SnapshotCheck {
            saved_tick: self.saved_tick,
            saved_digest: self.saved_digest.clone(),
            restored_tick: installed.tick,
            restored_digest: published.digest,
        })
    }

    fn validate_envelope(&self) -> io::Result<()> {
        if self.format_version != FORMAT_VERSION {
            return Err(invalid("unsupported lycostate format version"));
        }
        if self.application_build != executable_identity()? {
            // The snapshot loads tolerantly in a later build (fields added
            // since load as their defaults); the load reports the digest.
            eprintln!(
                "lycostate: written by application build {}; loading in this build",
                self.application_build
            );
        }
        validate_digest(&self.saved_digest)?;
        if self.snapshot.0.is_empty() {
            return Err(invalid("lycostate holds no session snapshot"));
        }
        Ok(())
    }

    fn resolve_source(&self, source_override: Option<&Path>) -> io::Result<PathBuf> {
        if let Some(path) = source_override {
            return Ok(path.to_path_buf());
        }
        if self.source.original_hint.exists() {
            return Ok(self.source.original_hint.clone());
        }
        if let (Some(file), Some(leaf)) = (&self.loaded_from, &self.source.leaf_hint) {
            if let Some(parent) = file.parent() {
                let candidate = parent.join(leaf);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "lycostate game source is unavailable; select the matching executable source",
        ))
    }
}

impl LaunchDto {
    fn capture(request: &PlayRequest, source: &SourceIdentity) -> io::Result<Self> {
        let session_seed = match &request.session_seed {
            None => SeedDto::None,
            Some(SessionSeed::Uninitialized) => SeedDto::Uninitialized,
            Some(SessionSeed::Ready(seed)) => {
                if seed.provenance.build != source.build
                    || seed.provenance.source_revision != source.revision
                {
                    return Err(invalid(
                        "PlayRequest seed provenance does not match its executable source",
                    ));
                }
                SeedDto::Ready(RawBytes(encode_profile(seed)?))
            }
        };
        Ok(Self {
            file: request.file,
            script: request.script,
            mode: request.mode,
            seed: request.seed,
            fast_seed: request.fast_seed,
            current_character: request.current_character,
            widescreen: request.widescreen,
            dialogue_mode: request.dialogue_mode.native_bits(),
            sound_output: decode_sound_output(request.sound_output)?,
            speaker_angles: request
                .speaker_angles
                .map(|angles| angles.map(f32::to_bits)),
            world_clock_start_ticks: request.world_clock_start_ticks,
            ticks: request.ticks,
            witness: request.witness,
            fast_forward: request.fast_forward,
            capture_hold: request.capture_hold,
            window_capture_holds: request.window_capture_holds.clone(),
            window_capture_fast_forward_lead: request.window_capture_fast_forward_lead,
            preload_trigger_map: request.preload_trigger_map,
            starting_map: request.starting_map,
            session_seed,
            field_entry: request.field_entry.map(Into::into),
            normal_playtime: request.normal_playtime,
            title_save_available: request.title_save_available,
            title_resume_flags: request
                .title_resume_flags
                .map(|flags| [flags.progress, flags.selection]),
            debug_block: request.debug_block,
            player_attached: request.player_attached,
            window_auto_confirm: request.window_auto_confirm,
            message_auto_advance: request.message_auto_advance,
            primary_voice_source: request.primary_voice_source.clone(),
            primary_voice_plan: request.primary_voice_plan.clone(),
            recording: request.recording.clone(),
            dual_voice_wait: request.dual_voice_wait,
        })
    }

    fn restore(&self, game_path: PathBuf, loaded: &LoadedInitializer) -> io::Result<PlayRequest> {
        let session_seed = match &self.session_seed {
            SeedDto::None => None,
            SeedDto::Uninitialized => Some(SessionSeed::Uninitialized),
            SeedDto::Ready(bytes) => Some(decode_profile_for_restore(&bytes.0, loaded)?),
        };
        Ok(PlayRequest {
            game_path,
            file: self.file,
            script: self.script,
            mode: self.mode,
            seed: self.seed,
            fast_seed: self.fast_seed,
            current_character: self.current_character,
            widescreen: self.widescreen,
            dialogue_mode: decode_dialogue_mode(self.dialogue_mode)?,
            sound_output: decode_sound_output(self.sound_output)?,
            speaker_angles: self.speaker_angles.map(|angles| angles.map(f32::from_bits)),
            world_clock_start_ticks: self.world_clock_start_ticks,
            ticks: self.ticks,
            witness: self.witness,
            fast_forward: self.fast_forward,
            capture_hold: self.capture_hold,
            window_capture_holds: self.window_capture_holds.clone(),
            window_capture_fast_forward_lead: self.window_capture_fast_forward_lead,
            preload_trigger_map: self.preload_trigger_map,
            starting_map: self.starting_map,
            session_seed,
            field_entry: self.field_entry.map(Into::into),
            normal_playtime: self.normal_playtime,
            title_save_available: self.title_save_available,
            title_resume_flags: self.title_resume_flags.map(|[progress, selection]| {
                lycoris_engine::boot::TitleScriptFlags {
                    progress,
                    selection,
                }
            }),
            debug_block: self.debug_block,
            player_attached: self.player_attached,
            window_auto_confirm: self.window_auto_confirm,
            message_auto_advance: self.message_auto_advance,
            primary_voice_source: self.primary_voice_source.clone(),
            primary_voice_plan: self.primary_voice_plan.clone(),
            recording: self.recording.clone(),
            dual_voice_wait: self.dual_voice_wait,
        })
    }
}

impl From<SeedSource> for SeedSourceDto {
    fn from(value: SeedSource) -> Self {
        match value {
            SeedSource::Blank => Self::Blank,
            SeedSource::FreshR1 => Self::FreshR1,
            SeedSource::DebugR2 => Self::DebugR2,
            SeedSource::Imported => Self::Imported,
            SeedSource::NewGame => Self::NewGame,
            SeedSource::NormalSave => Self::NormalSave,
        }
    }
}
impl From<SeedSourceDto> for SeedSource {
    fn from(value: SeedSourceDto) -> Self {
        match value {
            SeedSourceDto::Blank => Self::Blank,
            SeedSourceDto::FreshR1 => Self::FreshR1,
            SeedSourceDto::DebugR2 => Self::DebugR2,
            SeedSourceDto::Imported => Self::Imported,
            SeedSourceDto::NewGame => Self::NewGame,
            SeedSourceDto::NormalSave => Self::NormalSave,
        }
    }
}

pub fn read(path: &Path) -> io::Result<LycoState> {
    let metadata = fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(invalid("lycostate exceeds its compressed byte budget"));
    }
    let decoded = {
        let bytes = fs::read(path)?;
        if bytes.len() < HEADER_BYTES || &bytes[..MAGIC.len()] != MAGIC {
            return Err(invalid("lycostate magic mismatch"));
        }
        let mut cursor = MAGIC.len();
        let version = take_u32(&bytes, &mut cursor)?;
        if version != FORMAT_VERSION {
            return Err(invalid(format!(
                "unsupported lycostate container version {version} (this build reads {FORMAT_VERSION})"
            )));
        }
        let compressed_len = take_u64(&bytes, &mut cursor)?;
        let decoded_len = take_u64(&bytes, &mut cursor)?;
        take(&bytes, &mut cursor, 64)?;
        let compressed = take(
            &bytes,
            &mut cursor,
            usize::try_from(compressed_len).map_err(io::Error::other)?,
        )?;
        if cursor != bytes.len() {
            return Err(invalid("lycostate has trailing container bytes"));
        }
        if decoded_len > MAX_DECODED_BYTES {
            return Err(invalid("lycostate exceeds its decoded byte budget"));
        }
        let mut decoded = Vec::with_capacity(
            usize::try_from(decoded_len.min(INITIAL_DECODE_CAPACITY)).map_err(io::Error::other)?,
        );
        GzDecoder::new(compressed)
            .take(MAX_DECODED_BYTES + 1)
            .read_to_end(&mut decoded)?;
        if decoded.len() as u64 != decoded_len {
            return Err(invalid("lycostate decoded length mismatch"));
        }
        decoded
    };
    let mut state: LycoState = rmp_serde::from_slice(&decoded)
        .map_err(|error| invalid(format!("lycostate body is malformed: {error}")))?;
    drop(decoded);
    state.loaded_from = Some(path.to_path_buf());
    state.validate_envelope()?;
    Ok(state)
}

pub fn write(path: &Path, state: &LycoState) -> io::Result<()> {
    state.validate_envelope()?;
    let mut body = CountingWriter {
        inner: GzEncoder::new(Vec::new(), Compression::fast()),
        count: 0,
    };
    rmp_serde::encode::write_named(&mut body, state)
        .map_err(|error| invalid(format!("lycostate body could not be encoded: {error}")))?;
    let decoded_len = body.count;
    if decoded_len > MAX_DECODED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "lycostate exceeds its decoded byte budget",
        ));
    }
    let compressed = body.inner.finish()?;
    let total = HEADER_BYTES
        .checked_add(compressed.len())
        .ok_or_else(|| invalid("lycostate size overflow"))?;
    if total as u64 > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "lycostate exceeds its compressed byte budget",
        ));
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    bytes.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&decoded_len.to_le_bytes());
    bytes.extend_from_slice(&[0; 64]);
    bytes.extend_from_slice(&compressed);
    drop(compressed);
    atomic_write(path, &bytes)
}

/// Counts the MessagePack bytes on their way into the gzip encoder, so the
/// header can state the decoded length without a second copy of the body.
struct CountingWriter<W> {
    inner: W,
    count: u64,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.count = self.count.saturating_add(written as u64);
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) fn executable_identity() -> io::Result<String> {
    static IDENTITY: OnceLock<Result<String, String>> = OnceLock::new();
    match IDENTITY.get_or_init(|| {
        let path = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut file = File::open(path).map_err(|error| error.to_string())?;
        let mut hasher = Digest::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        Ok(format!(
            "{}:{}",
            env!("CARGO_PKG_VERSION"),
            hasher.finish_hex()
        ))
    }) {
        Ok(identity) => Ok(identity.clone()),
        Err(error) => Err(io::Error::other(error.clone())),
    }
}

fn validate_digest(digest: &str) -> io::Result<()> {
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid("lycostate saved digest is not SHA-256"));
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "lycostate path has no file name",
            )
        })?
        .to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let backup = parent.join(format!(".{name}.{}.bak", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        lycoris_core::file::sync_all(&file)?;
        drop(file);
        let had_old = path.exists();
        if had_old {
            fs::rename(path, &backup)?;
        }
        if let Err(error) = fs::rename(&temporary, path) {
            if had_old {
                let _ = fs::rename(&backup, path);
            }
            return Err(error);
        }
        if had_old {
            fs::remove_file(&backup)?;
        }
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn take<'a>(bytes: &'a [u8], cursor: &mut usize, count: usize) -> io::Result<&'a [u8]> {
    let end = cursor
        .checked_add(count)
        .ok_or_else(|| invalid("lycostate container offset overflow"))?;
    let value = bytes
        .get(*cursor..end)
        .ok_or_else(|| invalid("lycostate container is truncated"))?;
    *cursor = end;
    Ok(value)
}
fn take_u32(bytes: &[u8], cursor: &mut usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        take(bytes, cursor, 4)?
            .try_into()
            .map_err(io::Error::other)?,
    ))
}
fn take_u64(bytes: &[u8], cursor: &mut usize) -> io::Result<u64> {
    Ok(u64::from_le_bytes(
        take(bytes, cursor, 8)?
            .try_into()
            .map_err(io::Error::other)?,
    ))
}
fn decode_sound_output(value: u8) -> io::Result<u8> {
    if value > 3 {
        Err(invalid("sound output outside config bits2..3"))
    } else {
        Ok(value)
    }
}

fn decode_dialogue_mode(value: u8) -> io::Result<lycoris_engine::game_state::DialogueMode> {
    if value > 2 {
        return Err(invalid(format!("invalid saved dialogue mode {value}")));
    }
    Ok(lycoris_engine::game_state::DialogueMode::from_native_bits(
        value,
    ))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
#[path = "../tests/unit/lycostate/tests.rs"]
mod tests;
