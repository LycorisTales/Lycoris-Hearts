//! Portable, source-qualified cold-session saves.
//!
//! A `.lycostate` stores launch inputs, the persistent seed and the engine's
//! replay transcript. Runtime caches, GPU resources and worker ownership stay
//! outside the file; restoring prepares the same source and deterministically
//! replays the transcript to its saved tick.

use crate::{
    playback::PlayRequest,
    session_profile::{LoadedInitializer, decode_profile_for_restore, encode_profile},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    accuracy::UnsupportedBehavior,
    game_state::{SeedSource, SessionSeed},
    message::WindowInput,
    movie::{MovieFeedback, MovieFeedbackKind, MovieInput},
    pad::Ps2PadState,
    session::{REPLAY_TRANSCRIPT_VERSION, ReplayBoundary, ReplayTranscript},
};
use lycoris_session_assets::SourceAssets;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

const MAGIC: &[u8; 12] = b"LYCOSTATE\0\r\n";
const FORMAT_VERSION: u32 = 1;
const HEADER_BYTES: usize = MAGIC.len() + 4 + 8 + 8 + 64;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 256 * 1024 * 1024;
const MAX_BOUNDARIES: usize = 20_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LycoState {
    format_version: u32,
    application_build: String,
    source: SourceIdentity,
    launch: LaunchDto,
    transcript: TranscriptDto,
    media: Value,
    saved_tick: u64,
    saved_digest: String,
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
    // Older states also carry an `accuracy_preview` key; it is ignored.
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
    voice_source_2: Option<PathBuf>,
    dual_voice_wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "bytes", rename_all = "snake_case")]
enum SeedDto {
    None,
    Uninitialized,
    Ready(Vec<u8>),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TranscriptDto {
    #[serde(default)]
    map_readiness: Vec<(u64, u32, u64)>,
    #[serde(default)]
    bgm_credits: Vec<(u64, u64, u64, u8, u32)>,
    version: u32,
    generation: u64,
    target_tick: u64,
    target_digest: String,
    #[serde(default)]
    seed_source_revision: Option<String>,
    initial_config_flags: Vec<(u32, bool)>,
    #[serde(default)]
    initial_playtime: Option<u32>,
    boundaries: Vec<BoundaryDto>,
    #[serde(default)]
    accuracy_stop: Option<AccuracyStopDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccuracyStopDto {
    finding: String,
    form: String,
    tick: u64,
    opcode: Option<u8>,
    offset: Option<usize>,
    slot: Option<usize>,
    script: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BoundaryDto {
    tick: u64,
    movie_buttons: u16,
    movie_feedback: Option<MovieFeedbackDto>,
    pad: Option<PadDto>,
    dissolve_capture: Option<u64>,
    #[serde(default)]
    battle_capture: Option<u64>,
    wide_display: Option<bool>,
    #[serde(default)]
    dialogue_mode: Option<u8>,
    #[serde(default)]
    sound_output: Option<u8>,
    #[serde(default)]
    battle_camera_homing: Option<bool>,
    #[serde(default)]
    settings_completion: Option<SettingsCompletionDto>,
    #[serde(default)]
    prepare_normal_save: bool,
    #[serde(default)]
    native_save: Option<NativeSaveDto>,
    #[serde(default)]
    title_after_reset: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title_sound_observation: Option<[bool; 3]>,
    /// A live Audio Language change; `path: None` is the game's own speech.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    primary_voice_source: Option<VoiceSourceSwitchDto>,
    /// Speaker Settings' angle bits from this Run on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaker_angles: Option<[u32; 4]>,
    window_inputs: Vec<WindowInputDto>,
    #[serde(default)]
    save_load_events: Vec<SaveLoadHostEventDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VoiceSourceSwitchDto {
    path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SettingsCompletionDto {
    sequence: u64,
    opened_tick: u64,
    outcome: SettingsOutcomeDto,
    #[serde(default)]
    vibration: Option<NativeVibrationOptionDto>,
    #[serde(default)]
    battle_camera_homing: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct NativeVibrationOptionDto {
    enabled: bool,
    confirmation: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SettingsOutcomeDto {
    End,
    Back,
}

impl From<lycoris_engine::world::game_mode::CampSettingsCompletion> for SettingsCompletionDto {
    fn from(value: lycoris_engine::world::game_mode::CampSettingsCompletion) -> Self {
        use lycoris_engine::world::game_mode::CampSettingsOutcome;
        Self {
            sequence: value.request.sequence,
            opened_tick: value.request.opened_tick,
            battle_camera_homing: value.battle_camera_homing,
            vibration: value.vibration.map(|option| NativeVibrationOptionDto {
                enabled: option.enabled,
                confirmation: option.confirmation,
            }),
            outcome: match value.outcome {
                CampSettingsOutcome::End => SettingsOutcomeDto::End,
                CampSettingsOutcome::Back => SettingsOutcomeDto::Back,
            },
        }
    }
}

impl From<SettingsCompletionDto> for lycoris_engine::world::game_mode::CampSettingsCompletion {
    fn from(value: SettingsCompletionDto) -> Self {
        use lycoris_engine::world::game_mode::{CampSettingsOutcome, CampSettingsRequest};
        Self {
            battle_camera_homing: value.battle_camera_homing,
            vibration: value.vibration.map(|option| {
                lycoris_engine::world::game_mode::NativeVibrationOption {
                    enabled: option.enabled,
                    confirmation: option.confirmation,
                }
            }),
            request: CampSettingsRequest {
                sequence: value.sequence,
                opened_tick: value.opened_tick,
            },
            outcome: match value.outcome {
                SettingsOutcomeDto::End => CampSettingsOutcome::End,
                SettingsOutcomeDto::Back => CampSettingsOutcome::Back,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SaveLoadHostEventDto {
    Catalog {
        sequence: u64,
        result: Result<Vec<u8>, String>,
        completed: Vec<bool>,
    },
    Io {
        sequence: u64,
        result: Result<(), String>,
    },
    Animation {
        sequence: u64,
        settled: bool,
    },
    Close {
        sequence: u64,
    },
}
impl From<lycoris_engine::session::SaveLoadHostEvent> for SaveLoadHostEventDto {
    fn from(value: lycoris_engine::session::SaveLoadHostEvent) -> Self {
        use lycoris_engine::{
            message::save_load_window::SlotKind, session::SaveLoadHostEvent as E,
        };
        match value {
            E::Catalog {
                sequence,
                result,
                completed,
            } => Self::Catalog {
                sequence,
                completed: completed.to_vec(),
                result: result.map(|slots| {
                    slots
                        .into_iter()
                        .map(|slot| match slot {
                            SlotKind::Empty => 0,
                            SlotKind::Ready => 1,
                            SlotKind::Damaged => 2,
                        })
                        .collect()
                }),
            },
            E::Io { sequence, result } => Self::Io { sequence, result },
            E::Animation { sequence, settled } => Self::Animation { sequence, settled },
            E::Close { sequence } => Self::Close { sequence },
        }
    }
}
impl TryFrom<SaveLoadHostEventDto> for lycoris_engine::session::SaveLoadHostEvent {
    type Error = io::Error;
    fn try_from(value: SaveLoadHostEventDto) -> io::Result<Self> {
        use lycoris_engine::message::save_load_window::SlotKind;
        Ok(match value {
            SaveLoadHostEventDto::Catalog {
                sequence,
                result,
                completed,
            } => {
                let completed: [bool; 99] = completed.try_into().map_err(|_| {
                    invalid("memory-card replay completed facts must contain99slots")
                })?;
                let result = match result {
                    Err(error) => Err(error),
                    Ok(slots) => {
                        if slots.len() != 99 {
                            return Err(invalid("memory-card replay catalog must contain99slots"));
                        }
                        let mut catalog = [SlotKind::Empty; 99];
                        for (target, source) in catalog.iter_mut().zip(slots) {
                            *target = match source {
                                0 => SlotKind::Empty,
                                1 => SlotKind::Ready,
                                2 => SlotKind::Damaged,
                                _ => return Err(invalid("unknown memory-card replay slot kind")),
                            };
                        }
                        Ok(catalog)
                    }
                };
                Self::Catalog {
                    sequence,
                    result,
                    completed,
                }
            }
            SaveLoadHostEventDto::Io { sequence, result } => Self::Io { sequence, result },
            SaveLoadHostEventDto::Animation { sequence, settled } => {
                Self::Animation { sequence, settled }
            }
            SaveLoadHostEventDto::Close { sequence } => Self::Close { sequence },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NativeSaveDto {
    slot: u8,
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    plaintext: bool,
    bgm_state: u16,
}
impl From<lycoris_engine::normal_save_native::NativeSaveRequest> for NativeSaveDto {
    fn from(value: lycoris_engine::normal_save_native::NativeSaveRequest) -> Self {
        let t = value.timestamp;
        Self {
            slot: value.slot,
            year: t.year,
            month: t.month,
            day: t.day,
            hour: t.hour,
            minute: t.minute,
            second: t.second,
            plaintext: value.encoding == lycoris_formats::save::SaveEncoding::Plaintext,
            bgm_state: value.bgm_state,
        }
    }
}
impl From<NativeSaveDto> for lycoris_engine::normal_save_native::NativeSaveRequest {
    fn from(value: NativeSaveDto) -> Self {
        Self {
            slot: value.slot,
            timestamp: lycoris_engine::normal_save_native::NativeSaveTimestamp {
                year: value.year,
                month: value.month,
                day: value.day,
                hour: value.hour,
                minute: value.minute,
                second: value.second,
            },
            encoding: if value.plaintext {
                lycoris_formats::save::SaveEncoding::Plaintext
            } else {
                lycoris_formats::save::SaveEncoding::Native
            },
            bgm_state: value.bgm_state,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WindowInputDto {
    Up,
    Down,
    PreviousTab,
    NextTab,
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MovieFeedbackDto {
    generation: u64,
    serial: u64,
    kind: MovieFeedbackKindDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "frames", rename_all = "snake_case")]
enum MovieFeedbackKindDto {
    Started,
    Presented(u32),
    NaturalEnd,
    Omitted,
    StartFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PadDto {
    connected: bool,
    held: u16,
    pressed: u16,
    released: u16,
    sticks: [u8; 4],
    pressure: [u8; 12],
}

impl LycoState {
    pub fn capture(
        request: &PlayRequest,
        transcript: ReplayTranscript,
        media: Value,
    ) -> io::Result<Self> {
        validate_transcript(&transcript)?;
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
            saved_tick: transcript.target_tick,
            saved_digest: transcript.target_digest.clone(),
            source,
            launch,
            transcript: transcript.into(),
            media,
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

    pub fn transcript(&self) -> io::Result<ReplayTranscript> {
        self.validate_envelope()?;
        let mut transcript = ReplayTranscript::try_from(self.transcript.clone())?;
        if transcript.seed_source_revision.is_none() {
            transcript.seed_source_revision = Some(self.source.revision.clone());
        }
        validate_transcript(&transcript)?;
        if transcript.target_tick != self.saved_tick
            || transcript.target_digest != self.saved_digest
        {
            return Err(invalid(
                "lycostate saved tick/digest disagree with its transcript",
            ));
        }
        Ok(transcript)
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

    pub(crate) fn source_hint(&self) -> &Path {
        &self.source.original_hint
    }

    pub(crate) fn source_fingerprint(&self) -> Option<&str> {
        self.source.fingerprint.as_deref()
    }

    fn validate_envelope(&self) -> io::Result<()> {
        if self.format_version != FORMAT_VERSION {
            return Err(invalid("unsupported lycostate format version"));
        }
        if self.application_build != executable_identity()? {
            // A state still loads in a later build: its replay may reach a
            // different state (the session reports the digest), but it should
            // not be refused outright after every rebuild.
            eprintln!(
                "lycostate: written by application build {}; loading in this build",
                self.application_build
            );
        }
        if self.transcript.boundaries.len() > MAX_BOUNDARIES {
            return Err(invalid(
                "lycostate replay transcript exceeds its boundary budget",
            ));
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
                SeedDto::Ready(encode_profile(seed)?)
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
            voice_source_2: request.voice_source_2.clone(),
            dual_voice_wait: request.dual_voice_wait,
        })
    }

    fn restore(&self, game_path: PathBuf, loaded: &LoadedInitializer) -> io::Result<PlayRequest> {
        let session_seed = match &self.session_seed {
            SeedDto::None => None,
            SeedDto::Uninitialized => Some(SessionSeed::Uninitialized),
            SeedDto::Ready(bytes) => Some(decode_profile_for_restore(bytes, loaded)?),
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
            voice_source_2: self.voice_source_2.clone(),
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

impl From<ReplayTranscript> for TranscriptDto {
    fn from(value: ReplayTranscript) -> Self {
        Self {
            map_readiness: value
                .map_readiness
                .into_iter()
                .map(|r| (r.tick, r.map, r.serial))
                .collect(),
            version: value.version,
            bgm_credits: value
                .bgm_credits
                .into_iter()
                .map(|span| {
                    (
                        span.first_serial,
                        span.first_tick,
                        span.first_iop_frame,
                        match span.kind {
                            lycoris_engine::bgm_service::BgmCreditKind::BeforeRun => 0,
                            lycoris_engine::bgm_service::BgmCreditKind::Held => 1,
                        },
                        span.count,
                    )
                })
                .collect(),
            generation: value.generation,
            target_tick: value.target_tick,
            target_digest: value.target_digest,
            seed_source_revision: value.seed_source_revision,
            initial_config_flags: value.initial_config_flags,
            initial_playtime: value.initial_playtime,
            boundaries: value.boundaries.into_iter().map(Into::into).collect(),
            accuracy_stop: value.accuracy_stop.map(Into::into),
        }
    }
}
impl TryFrom<TranscriptDto> for ReplayTranscript {
    type Error = io::Error;
    fn try_from(value: TranscriptDto) -> io::Result<Self> {
        if value.boundaries.len() > MAX_BOUNDARIES {
            return Err(invalid(
                "lycostate replay transcript exceeds its boundary budget",
            ));
        }
        if value.bgm_credits.len() > lycoris_engine::bgm_service::MAX_BGM_CREDIT_SPANS {
            return Err(invalid(
                "lycostate BGM clock journal exceeds its span budget",
            ));
        }
        Ok(Self {
            map_readiness: value
                .map_readiness
                .into_iter()
                .map(
                    |(tick, map, serial)| lycoris_engine::session::MapReadiness {
                        tick,
                        map,
                        serial,
                    },
                )
                .collect(),
            version: value.version,
            bgm_credits: value
                .bgm_credits
                .into_iter()
                .map(|(first_serial, first_tick, first_iop_frame, kind, count)| {
                    Ok(lycoris_engine::bgm_service::BgmCreditSpan {
                        first_serial,
                        first_tick,
                        first_iop_frame,
                        count,
                        kind: match kind {
                            0 => lycoris_engine::bgm_service::BgmCreditKind::BeforeRun,
                            1 => lycoris_engine::bgm_service::BgmCreditKind::Held,
                            _ => return Err(invalid("lycostate BGM clock origin is unknown")),
                        },
                    })
                })
                .collect::<io::Result<_>>()?,
            generation: value.generation,
            target_tick: value.target_tick,
            target_digest: value.target_digest,
            seed_source_revision: value.seed_source_revision,
            initial_config_flags: value.initial_config_flags,
            initial_playtime: value.initial_playtime,
            boundaries: value
                .boundaries
                .into_iter()
                .map(TryInto::try_into)
                .collect::<io::Result<_>>()?,
            accuracy_stop: value.accuracy_stop.map(Into::into),
        })
    }
}
impl From<UnsupportedBehavior> for AccuracyStopDto {
    fn from(value: UnsupportedBehavior) -> Self {
        Self {
            finding: value.finding,
            form: value.form,
            tick: value.tick,
            opcode: value.opcode,
            offset: value.offset,
            slot: value.slot,
            script: value.script,
        }
    }
}
impl From<AccuracyStopDto> for UnsupportedBehavior {
    fn from(value: AccuracyStopDto) -> Self {
        Self {
            finding: value.finding,
            form: value.form,
            tick: value.tick,
            opcode: value.opcode,
            offset: value.offset,
            slot: value.slot,
            script: value.script,
        }
    }
}
impl From<ReplayBoundary> for BoundaryDto {
    fn from(value: ReplayBoundary) -> Self {
        Self {
            tick: value.tick,
            movie_buttons: value.movie_input.buttons,
            movie_feedback: value.movie_feedback.map(Into::into),
            pad: value.pad.map(Into::into),
            dissolve_capture: value.dissolve_capture,
            battle_capture: value.battle_capture,
            wide_display: value.wide_display,
            dialogue_mode: value.dialogue_mode.map(|mode| mode.native_bits()),
            sound_output: value.sound_output,
            battle_camera_homing: value.battle_camera_homing,
            settings_completion: value.settings_completion.map(Into::into),
            prepare_normal_save: value.prepare_normal_save,
            native_save: value.native_save.map(Into::into),
            title_after_reset: value.title_after_reset,
            title_sound_observation: value.title_sound_observation.map(Into::into),
            primary_voice_source: value
                .primary_voice_source
                .map(|switch| VoiceSourceSwitchDto { path: switch.path }),
            speaker_angles: value.speaker_angles,
            window_inputs: value.window_inputs.into_iter().map(Into::into).collect(),
            save_load_events: value.save_load_events.into_iter().map(Into::into).collect(),
        }
    }
}
impl TryFrom<BoundaryDto> for ReplayBoundary {
    type Error = io::Error;
    fn try_from(value: BoundaryDto) -> io::Result<Self> {
        Ok(Self {
            tick: value.tick,
            movie_input: MovieInput::new(value.movie_buttons),
            movie_feedback: value.movie_feedback.map(Into::into),
            pad: value.pad.map(Into::into),
            dissolve_capture: value.dissolve_capture,
            battle_capture: value.battle_capture,
            wide_display: value.wide_display,
            dialogue_mode: value.dialogue_mode.map(decode_dialogue_mode).transpose()?,
            sound_output: value.sound_output.map(decode_sound_output).transpose()?,
            battle_camera_homing: value.battle_camera_homing,
            settings_completion: value.settings_completion.map(Into::into),
            prepare_normal_save: value.prepare_normal_save,
            native_save: value.native_save.map(Into::into),
            title_after_reset: value.title_after_reset,
            title_sound_observation: value.title_sound_observation.map(Into::into),
            primary_voice_source: value
                .primary_voice_source
                .map(|switch| lycoris_engine::session::VoiceSourceSwitch { path: switch.path }),
            speaker_angles: value.speaker_angles,
            window_inputs: value.window_inputs.into_iter().map(Into::into).collect(),
            save_load_events: value
                .save_load_events
                .into_iter()
                .map(TryInto::try_into)
                .collect::<io::Result<_>>()?,
        })
    }
}
impl From<WindowInput> for WindowInputDto {
    fn from(value: WindowInput) -> Self {
        match value {
            WindowInput::Up => Self::Up,
            WindowInput::Down => Self::Down,
            WindowInput::PreviousTab => Self::PreviousTab,
            WindowInput::NextTab => Self::NextTab,
            WindowInput::Confirm => Self::Confirm,
            WindowInput::Cancel => Self::Cancel,
        }
    }
}
impl From<WindowInputDto> for WindowInput {
    fn from(value: WindowInputDto) -> Self {
        match value {
            WindowInputDto::Up => Self::Up,
            WindowInputDto::Down => Self::Down,
            WindowInputDto::PreviousTab => Self::PreviousTab,
            WindowInputDto::NextTab => Self::NextTab,
            WindowInputDto::Confirm => Self::Confirm,
            WindowInputDto::Cancel => Self::Cancel,
        }
    }
}
impl From<MovieFeedback> for MovieFeedbackDto {
    fn from(value: MovieFeedback) -> Self {
        Self {
            generation: value.generation,
            serial: value.serial,
            kind: match value.kind {
                MovieFeedbackKind::Started => MovieFeedbackKindDto::Started,
                MovieFeedbackKind::Presented { frames } => MovieFeedbackKindDto::Presented(frames),
                MovieFeedbackKind::NaturalEnd => MovieFeedbackKindDto::NaturalEnd,
                MovieFeedbackKind::Omitted => MovieFeedbackKindDto::Omitted,
                MovieFeedbackKind::StartFailed => MovieFeedbackKindDto::StartFailed,
            },
        }
    }
}
impl From<MovieFeedbackDto> for MovieFeedback {
    fn from(value: MovieFeedbackDto) -> Self {
        Self {
            generation: value.generation,
            serial: value.serial,
            kind: match value.kind {
                MovieFeedbackKindDto::Started => MovieFeedbackKind::Started,
                MovieFeedbackKindDto::Presented(frames) => MovieFeedbackKind::Presented { frames },
                MovieFeedbackKindDto::NaturalEnd => MovieFeedbackKind::NaturalEnd,
                MovieFeedbackKindDto::Omitted => MovieFeedbackKind::Omitted,
                MovieFeedbackKindDto::StartFailed => MovieFeedbackKind::StartFailed,
            },
        }
    }
}
impl From<Ps2PadState> for PadDto {
    fn from(value: Ps2PadState) -> Self {
        Self {
            connected: value.connected,
            held: value.held,
            pressed: value.pressed,
            released: value.released,
            sticks: value.sticks,
            pressure: value.pressure,
        }
    }
}
impl From<PadDto> for Ps2PadState {
    fn from(value: PadDto) -> Self {
        Self {
            connected: value.connected,
            held: value.held,
            pressed: value.pressed,
            released: value.released,
            sticks: value.sticks,
            pressure: value.pressure,
        }
    }
}

pub fn read(path: &Path) -> io::Result<LycoState> {
    let metadata = fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(invalid("lycostate exceeds its compressed byte budget"));
    }
    let bytes = fs::read(path)?;
    if bytes.len() < HEADER_BYTES || &bytes[..MAGIC.len()] != MAGIC {
        return Err(invalid("lycostate magic mismatch"));
    }
    let mut cursor = MAGIC.len();
    let version = take_u32(&bytes, &mut cursor)?;
    if version != FORMAT_VERSION {
        return Err(invalid("unsupported lycostate container version"));
    }
    let compressed_len = take_u64(&bytes, &mut cursor)?;
    let json_len = take_u64(&bytes, &mut cursor)?;
    let checksum = std::str::from_utf8(take(&bytes, &mut cursor, 64)?).map_err(io::Error::other)?;
    let compressed = take(
        &bytes,
        &mut cursor,
        usize::try_from(compressed_len).map_err(io::Error::other)?,
    )?;
    if cursor != bytes.len() {
        return Err(invalid("lycostate has trailing container bytes"));
    }
    if Sha256::digest_hex(compressed) != checksum {
        return Err(invalid("lycostate checksum mismatch"));
    }
    if json_len > MAX_JSON_BYTES {
        return Err(invalid("lycostate exceeds its decoded byte budget"));
    }
    let mut json = Vec::with_capacity(usize::try_from(json_len).map_err(io::Error::other)?);
    GzDecoder::new(compressed)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 != json_len {
        return Err(invalid("lycostate decoded length mismatch"));
    }
    let mut state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    if state.transcript.seed_source_revision.is_none() {
        state.transcript.seed_source_revision = Some(state.source.revision.clone());
    }
    state.loaded_from = Some(path.to_path_buf());
    state.validate_envelope()?;
    state.transcript()?;
    Ok(state)
}

pub fn write(path: &Path, state: &LycoState) -> io::Result<()> {
    state.validate_envelope()?;
    state.transcript()?;
    let json = serde_json::to_vec(state).map_err(io::Error::other)?;
    if json.len() as u64 > MAX_JSON_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "lycostate exceeds its decoded byte budget",
        ));
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json)?;
    let compressed = encoder.finish()?;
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
    bytes.extend_from_slice(&(json.len() as u64).to_le_bytes());
    bytes.extend_from_slice(Sha256::digest_hex(&compressed).as_bytes());
    bytes.extend_from_slice(&compressed);
    atomic_write(path, &bytes)
}

pub(crate) fn executable_identity() -> io::Result<String> {
    static IDENTITY: OnceLock<Result<String, String>> = OnceLock::new();
    match IDENTITY.get_or_init(|| {
        let path = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut file = File::open(path).map_err(|error| error.to_string())?;
        let mut hasher = Sha256::new();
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
fn validate_transcript(transcript: &ReplayTranscript) -> io::Result<()> {
    lycoris_engine::bgm_service::BgmCreditJournal::from_spans(
        transcript.bgm_credits.clone(),
        transcript.target_tick,
    )?;
    lycoris_engine::session::validate_map_readiness(
        &transcript.map_readiness,
        transcript.target_tick,
    )?;
    if transcript.version != REPLAY_TRANSCRIPT_VERSION {
        return Err(invalid("unsupported replay transcript version"));
    }
    if transcript.boundaries.len() > MAX_BOUNDARIES {
        return Err(invalid("replay transcript exceeds its boundary budget"));
    }
    if transcript.target_digest.len() != 64
        || !transcript
            .target_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid("replay transcript target digest is not SHA-256"));
    }
    if transcript
        .boundaries
        .iter()
        .any(|boundary| boundary.tick > transcript.target_tick)
    {
        return Err(invalid(
            "replay transcript contains a boundary after its target tick",
        ));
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
        file.sync_all()?;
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
        Err(invalid("native sound output is outside config bits2..3"))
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
