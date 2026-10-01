//! Recent-source and application-setting persistence in the config directory.
//!
//! Source selection uses native pickers, --game-path, or this recent list.
//! Nothing here reads game data; it only remembers the paths the
//! user already chose, and a path is never used to infer a build.
//!
//! [`AppSettings`] holds ordinary GUI playback settings. Optional
//! [`AudioSettings::tables`] paths select three locally extracted SAC tables;
//! [`verify_tables`] validates their payload identities. Without an override,
//! audio preparation reads the tables from the selected game source.
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Entries retained. The list is a convenience, not a session record.
pub const MAX_ENTRIES: usize = 8;
/// Refuse an oversized or absurd config file rather than allocating for it.
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_PATH_CHARS: usize = 4096;
const FILE_NAME: &str = "recent-sources.txt";
const SETTINGS_FILE_NAME: &str = "settings.txt";

/// `%APPDATA%\Lycoris Tales`, or the XDG/HOME equivalent elsewhere.
///
/// Returns `None` when no environment variable names a config location; the
/// caller then keeps an in-memory list and says so.
pub fn config_dir() -> Option<PathBuf> {
    for key in ["APPDATA", "XDG_CONFIG_HOME"] {
        if let Some(value) = std::env::var_os(key)
            && !value.is_empty()
        {
            return Some(PathBuf::from(value).join("Lycoris Tales"));
        }
    }
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(".config").join("Lycoris Tales"))
}

/// Read a legacy preference only when the current file is absent. Saving
/// always uses [`config_dir`]; this lookup never creates or moves files.
pub(crate) fn read_config_path(name: &str) -> Option<PathBuf> {
    config_dir().map(|dir| {
        let _ = crate::settings_service::recover_preferences(&dir);
        read_config_path_in(&dir, name)
    })
}

pub(crate) fn read_config_path_in(dir: &Path, name: &str) -> PathBuf {
    let file = dir.join(name);
    if matches!(fs::symlink_metadata(&file), Err(error) if error.kind() == io::ErrorKind::NotFound)
        && let Some(parent) = dir.parent()
    {
        let legacy = parent.join("lycoris-tales").join(name);
        if fs::symlink_metadata(&legacy).is_ok() {
            return legacy;
        }
    }
    file
}

/// The most recently opened sources, newest first.
#[derive(Debug, Default)]
pub struct RecentSources {
    entries: Vec<String>,
    file: Option<PathBuf>,
    /// What happened on the last load or save, shown in the diagnostics drawer.
    pub status: String,
}

impl RecentSources {
    pub fn load() -> Self {
        Self::load_from_dir(config_dir())
    }

    fn load_from_dir(dir: Option<PathBuf>) -> Self {
        let Some(dir) = dir else {
            return Self {
                entries: Vec::new(),
                file: None,
                status: "no config directory in the environment; recent list is session-only"
                    .into(),
            };
        };
        let file = dir.join(FILE_NAME);
        let mut result = Self {
            entries: Vec::new(),
            status: format!("recent sources: {}", file.display()),
            file: Some(file.clone()),
        };
        match Self::read(&read_config_path_in(&dir, FILE_NAME)) {
            Ok(entries) => result.entries = entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => result.status = format!("recent sources unreadable: {error}"),
        }
        result
    }

    fn read(file: &std::path::Path) -> io::Result<Vec<String>> {
        let size = fs::metadata(file)?.len();
        if size > MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "recent-source list exceeds its byte budget",
            ));
        }
        let text = fs::read_to_string(file)?;
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && line.chars().count() <= MAX_PATH_CHARS)
            .map(str::to_owned)
            .take(MAX_ENTRIES)
            .collect())
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Promote `path` to the front, then persist. A write failure is reported
    /// in `status` and never blocks opening the source.
    pub fn remember(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() || path.chars().count() > MAX_PATH_CHARS {
            return;
        }
        self.entries.retain(|entry| entry != path);
        self.entries.insert(0, path.to_owned());
        self.entries.truncate(MAX_ENTRIES);
        if let Err(error) = self.save() {
            self.status = format!("recent sources not saved: {error}");
        }
    }

    fn save(&self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut handle = fs::File::create(file)?;
        for entry in &self.entries {
            writeln!(handle, "{entry}")?;
        }
        handle.flush()
    }
}

// ---------------------------------------------------------------------------
// Application settings
// ---------------------------------------------------------------------------

/// Expected length and digest for a SAC coefficient payload supplied by the
/// user. Payloads are checked in decoder order: pass1, idct, then pass3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableIdentity {
    /// Decoder table label.
    pub label: &'static str,
    /// Required payload length.
    pub bytes: u64,
    pub sha256: &'static str,
}

/// Supported SAC coefficient payload identities, in decoder order.
pub const SAC_TABLES: [TableIdentity; 3] = [
    TableIdentity {
        label: "table_reference_0 (pass1)",
        bytes: 4400,
        sha256: "921984646e3696dff1266295d486f66f374b1169cdc2bb9b4999d5c99355d01d",
    },
    TableIdentity {
        label: "table_reference_1 (idct)",
        bytes: 4144,
        sha256: "8fef4fc68763381e638183d7dfa815669f91816c166ae76569561b4f486d2f4a",
    },
    TableIdentity {
        label: "table_reference_2 (pass3)",
        bytes: 2208,
        sha256: "3d48c858430d3a98da799f66c136cd3f83140229d82f5ae11d4e9aeb75e350f9",
    },
];

/// What one configured table file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableCheck {
    /// The file matches the supported payload's length and digest.
    Verified,
    /// The file was read and is not that payload. The digest is kept so the
    /// report can say what was found rather than only that it was wrong.
    Mismatch { bytes: u64, sha256: String },
    /// The file could not be read at all.
    Unreadable { reason: String },
}

impl TableCheck {
    #[must_use]
    pub fn verified(&self) -> bool {
        matches!(self, Self::Verified)
    }
}

/// The three checks, and the one sentence the workspace shows for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablesStatus {
    pub checks: [TableCheck; 3],
    pub line: String,
}

impl TablesStatus {
    #[must_use]
    pub fn verified(&self) -> bool {
        self.checks.iter().all(TableCheck::verified)
    }
}

/// The sentence shown when no table path is configured at all.
///
/// Without an override the decoder reads verified tables from the selected
/// game ISO or extracted boot executable during audio preparation.
pub const TABLES_UNSET_LINE: &str =
    "automatic: SAC tables are loaded from the selected game source";

/// Check three configured files against [`SAC_TABLES`].
///
/// Reading is bounded by the expected length plus one byte: a file that is
/// longer is a mismatch and is never fully read into memory.
#[must_use]
pub fn verify_tables(paths: &[PathBuf; 3]) -> TablesStatus {
    let checks = [
        check_table(&paths[0], &SAC_TABLES[0]),
        check_table(&paths[1], &SAC_TABLES[1]),
        check_table(&paths[2], &SAC_TABLES[2]),
    ];
    let verified = checks.iter().all(TableCheck::verified);
    let line = if verified {
        format!(
            "BGM tables: {} verified against the supported payload identities",
            paths[0].parent().map_or_else(
                || paths[0].display().to_string(),
                |dir| dir.display().to_string()
            ),
        )
    } else {
        let mut parts = Vec::new();
        for (index, check) in checks.iter().enumerate() {
            let identity = &SAC_TABLES[index];
            match check {
                TableCheck::Verified => {}
                TableCheck::Mismatch { bytes, sha256 } => parts.push(format!(
                    "{} at {} is {bytes} byte(s) with SHA-256 {sha256}, expected {} byte(s) \
                     / {}",
                    identity.label,
                    paths[index].display(),
                    identity.bytes,
                    identity.sha256,
                )),
                TableCheck::Unreadable { reason } => parts.push(format!(
                    "{} at {} could not be read: {reason}",
                    identity.label,
                    paths[index].display()
                )),
            }
        }
        format!(
            "BGM tables: payload verification failed — {}. The \
             override is ignored; tables will be requested from the selected game source.",
            parts.join("; ")
        )
    };
    TablesStatus { checks, line }
}

fn check_table(path: &Path, identity: &TableIdentity) -> TableCheck {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            return TableCheck::Unreadable {
                reason: error.to_string(),
            };
        }
    };
    if metadata.len() != identity.bytes {
        return TableCheck::Mismatch {
            bytes: metadata.len(),
            sha256: "not computed: the length already differs".to_owned(),
        };
    }
    match fs::read(path) {
        Ok(bytes) => {
            let digest = lycoris_core::sha256::Sha256::digest_hex(&bytes);
            if digest == identity.sha256 {
                TableCheck::Verified
            } else {
                TableCheck::Mismatch {
                    bytes: bytes.len() as u64,
                    sha256: digest,
                }
            }
        }
        Err(error) => TableCheck::Unreadable {
            reason: error.to_string(),
        },
    }
}

/// What the audio lane of an ordinary GUI Play is asked to do.
///
/// `enabled` defaults to **true**: the console plays sound, so an ordinary Play
/// that starts silent is a viewer difference and not an engine one. The
/// `--play-audio` flag still overrides it for a measured run.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSettings {
    pub enabled: bool,
    pub mute: bool,
    /// Listener volume applied after conversion, `0.0..=1.0`. Exactly 1.0 is
    /// the unscaled path and is bit-identical to no volume control at all.
    pub volume: f32,
    /// The three SAC reference tables, in `sac-decode` order. They stay outside
    /// the repository; this only remembers where the user put them.
    pub tables: Option<[PathBuf; 3]>,

    pub device: Option<String>,
    /// The dual-language recording mode's **second** voice asset source: the
    /// other release, as an extracted folder or an ISO. Only kind-3 dialogue
    /// voices are read from it; BGM and SE stay with the game path, which is
    /// what makes the two lanes' music and effects sample-identical.
    ///
    /// `None` — the default — is the mode off, and then nothing about audio or
    /// message timing changes at all.
    pub voice_source_2: Option<PathBuf>,
    /// The endpoint the second lane opens, typically a virtual cable OBS
    /// records as its second track. Matched against
    /// `lycoris_audio::device::output_device_names` exactly like
    /// [`Self::device`]; a refusal is named, and lane 2 is still rendered.
    pub device_2: Option<String>,
    /// Hold every voiced page until **both** lanes' clips have ended
    /// (`PlaybackPolicy::dual_voice_wait`). Off by default: it deliberately
    /// departs from console timing, so with it off every digest is unchanged.
    pub dual_voice_wait: bool,
    /// Primary listening language. `None` follows the active game's language.
    /// This never enables the simultaneous recording lane.
    pub primary_language: Option<crate::audio_language::AudioLanguage>,
    /// User-supplied other-language source, revalidated when it is opened.
    pub alternate_voice_source: Option<PathBuf>,
    pub output_mode: crate::audio_lane::AudioOutputMode,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            mute: false,
            volume: 1.0,
            tables: None,
            device: None,
            voice_source_2: None,
            device_2: None,
            dual_voice_wait: false,
            primary_language: None,
            alternate_voice_source: None,
            output_mode: crate::audio_lane::AudioOutputMode::Stereo,
        }
    }
}

impl AudioSettings {
    /// The label the output-device chooser shows for the current setting.
    ///
    /// The host default's name is resolved once per process: the chooser is
    /// drawn every frame and enumerating endpoints is a host call, not a field
    /// read. A device added or removed while the viewer runs is picked up by
    /// reopening the drop-down, which enumerates afresh.
    #[must_use]
    pub fn device_label(&self) -> String {
        static DEFAULT_NAME: OnceLock<Option<String>> = OnceLock::new();
        match &self.device {
            None => {
                match DEFAULT_NAME.get_or_init(lycoris_audio::device::default_output_device_name) {
                    Some(name) => format!("System default ({name})"),
                    None => "System default".to_owned(),
                }
            }
            Some(name) => name.clone(),
        }
    }

    /// The label the **second** lane's device chooser shows. Unlike
    /// [`Self::device_label`] there is no host default: a second lane with no
    /// endpoint is rendered and exported but never played.
    #[must_use]
    pub fn device_2_label(&self) -> String {
        match &self.device_2 {
            None => "None (lane 2 rendered, not played)".to_owned(),
            Some(name) => name.clone(),
        }
    }

    /// The status sentence the dual-language row shows.
    #[must_use]
    pub fn dual_voice_line(&self) -> String {
        match &self.voice_source_2 {
            None => "Second voice source: none. Dual-language recording is off.".to_owned(),
            Some(path) => {
                let exists = path.is_dir() || path.is_file();
                format!(
                    "Second voice source: {} ({}). Dual wait: {}.",
                    path.display(),
                    if exists { "found" } else { "MISSING" },
                    if self.dual_voice_wait { "on" } else { "off" }
                )
            }
        }
    }

    /// The status sentence the Cutscenes/Audio workspace shows.
    #[must_use]
    pub fn tables_line(&self) -> String {
        match &self.tables {
            None => TABLES_UNSET_LINE.to_owned(),
            Some(paths) => verify_tables(paths).line,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieDecoderSetting {
    SearchPath(String),
    Explicit(PathBuf),
}

impl Default for MovieDecoderSetting {
    fn default() -> Self {
        Self::SearchPath("ffmpeg".to_owned())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DepthOfFieldSetting {
    #[default]
    On,
    Off,
}

impl DepthOfFieldSetting {
    /// The value the settings file carries, and the label the settings line
    /// shows: `On` or `Off`.
    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }

    #[must_use]
    pub const fn enabled(self) -> bool {
        matches!(self, Self::On)
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "1" => Some(Self::On),
            "off" | "false" | "0" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Settings persisted beside the recent-source list.
///
/// [`Default`] is written out rather than derived because two rows default to
/// the console's own behaviour rather than to `false`.
#[derive(Debug, Clone)]
pub struct AppSettings {
    pub audio: AudioSettings,
    pub dialogue_mode: lycoris_engine::game_state::DialogueMode,
    pub movie_decoder: MovieDecoderSetting,
    /// Filtering for ordinary 3-D map, actor and particle materials.
    pub texture_filter: crate::materials::TextureFilter,
    /// Minification anti-aliasing for ordinary 3-D map and actor materials.
    /// `Console` is the GS's own `TEX1 MXL = 0` sampling and the default.
    pub texture_filtering: crate::materials::TextureFiltering,

    pub depth_of_field: DepthOfFieldSetting,
    /// Start an event that a map's own trigger launches **on that map**.
    ///
    /// 124 shipped events load no map: a map script launches them, and on the
    /// console the map was attached, settled and standing under the player
    /// before the event's first command
    /// (`lycoris_engine::trigger_entry`). On by default, because that is what
    /// the console does; off starts the event cold with no map, which is what
    /// the viewer did before.
    pub preload_trigger_map: bool,
    /// Opt in to continued playback through known unsupported behavior.
    pub accuracy_preview: bool,
    /// Which raster the RMF message text is drawn from, which cut of the
    /// family, and optionally the file to read it from. `GameGlyphs` — disc
    /// file 26's own tiles — is the default and the console's picture.
    pub message_font: crate::live_message::MessageFontRequest,
    file: Option<PathBuf>,
    /// Canonical values at load/save time, used to merge only this editor's
    /// changes into a file another settings presentation may have updated.
    baseline: Option<String>,
    session_overrides: BTreeSet<crate::settings_service::SettingId>,
    /// What happened on the last load or save, shown in the settings panel.
    pub status: String,
}

impl PartialEq for AppSettings {
    fn eq(&self, other: &Self) -> bool {
        self.audio == other.audio
            && self.dialogue_mode == other.dialogue_mode
            && self.movie_decoder == other.movie_decoder
            && self.texture_filter == other.texture_filter
            && self.texture_filtering == other.texture_filtering
            && self.depth_of_field == other.depth_of_field
            && self.preload_trigger_map == other.preload_trigger_map
            && self.accuracy_preview == other.accuracy_preview
            && self.message_font.mode == other.message_font.mode
            && self.message_font.cut == other.message_font.cut
            && self.message_font.cell_scale == other.message_font.cell_scale
            && self.message_font.path == other.message_font.path
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            audio: AudioSettings::default(),
            dialogue_mode: lycoris_engine::game_state::DialogueMode::VoiceAndText,
            movie_decoder: MovieDecoderSetting::default(),
            texture_filter: crate::materials::TextureFilter::default(),
            texture_filtering: crate::materials::TextureFiltering::default(),
            depth_of_field: DepthOfFieldSetting::default(),
            preload_trigger_map: true,
            accuracy_preview: false,
            message_font: crate::live_message::MessageFontRequest::default(),
            file: None,
            baseline: None,
            session_overrides: BTreeSet::new(),
            status: String::new(),
        }
    }
}

impl AppSettings {
    #[must_use]
    pub fn load() -> Self {
        Self::load_from_dir(config_dir())
    }

    pub(crate) fn load_from_dir(dir: Option<PathBuf>) -> Self {
        let Some(dir) = dir else {
            return Self {
                audio: AudioSettings::default(),
                dialogue_mode: lycoris_engine::game_state::DialogueMode::VoiceAndText,
                movie_decoder: MovieDecoderSetting::default(),
                texture_filter: crate::materials::TextureFilter::default(),
                texture_filtering: crate::materials::TextureFiltering::default(),
                depth_of_field: DepthOfFieldSetting::default(),
                preload_trigger_map: true,
                accuracy_preview: false,
                message_font: crate::live_message::MessageFontRequest::default(),
                file: None,
                baseline: None,
                session_overrides: BTreeSet::new(),
                status: "no config directory in the environment; settings are session-only".into(),
            };
        };
        let file = dir.join(SETTINGS_FILE_NAME);
        let mut result = Self {
            audio: AudioSettings::default(),
            dialogue_mode: lycoris_engine::game_state::DialogueMode::VoiceAndText,
            movie_decoder: MovieDecoderSetting::default(),
            texture_filter: crate::materials::TextureFilter::default(),
            texture_filtering: crate::materials::TextureFiltering::default(),
            depth_of_field: DepthOfFieldSetting::default(),
            preload_trigger_map: true,
            accuracy_preview: false,
            message_font: crate::live_message::MessageFontRequest::default(),
            status: format!("settings: {}", file.display()),
            file: Some(file.clone()),
            baseline: None,
            session_overrides: BTreeSet::new(),
        };
        if let Err(error) = crate::settings_service::recover_preferences(&dir) {
            result.status = format!("settings recovery failed: {error}");
            return result;
        }
        match crate::settings_service::load_app_snapshot(&dir) {
            Ok(settings) => {
                result.audio = settings.audio;
                result.dialogue_mode = settings.dialogue_mode;
                result.movie_decoder = settings.movie_decoder;
                result.texture_filter = settings.texture_filter;
                result.texture_filtering = settings.texture_filtering;
                result.depth_of_field = settings.depth_of_field;
                result.preload_trigger_map = settings.preload_trigger_map;
                result.accuracy_preview = settings.accuracy_preview;
                result.message_font = settings.message_font;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => result.status = format!("settings unreadable: {error}"),
        }
        result.refresh_baseline();
        result
    }

    /// Parse the `key = value` file. An unknown or malformed line is ignored
    /// rather than failing the load: a settings file is a convenience, and a
    /// viewer that refused to start over one would be worse than one that
    /// starts with its defaults and says so.
    pub(crate) fn read(file: &Path) -> io::Result<AppSettings> {
        let size = fs::metadata(file)?.len();
        if size > MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "settings file exceeds its byte budget",
            ));
        }
        let text = fs::read_to_string(file)?;
        Ok(parse_app_settings(&text))
    }

    /// Persist. A write failure is reported in `status` and never blocks the
    /// setting from taking effect in this session.
    pub fn save(&mut self) {
        if let Err(error) = self.write() {
            self.status = format!("settings not saved: {error}");
        } else if let Some(file) = &self.file {
            self.status = format!("settings: {}", file.display());
        }
    }

    fn write(&mut self) -> io::Result<()> {
        let Some(file) = self.file.clone() else {
            return Ok(());
        };
        let parent = file.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
        })?;
        let mut merged = crate::settings_service::save_app_changes(self, parent)?;
        merged.file = Some(file);
        merged.refresh_baseline();
        *self = merged;
        Ok(())
    }

    pub(crate) fn storage_baseline(&self) -> AppSettings {
        self.baseline
            .as_deref()
            .map(parse_app_settings)
            .unwrap_or_default()
    }

    /// Call after explicit CLI values are installed, before a viewer starts.
    /// Later GUI saves own edits from this effective snapshot and retain the
    /// other overrides only for this process.
    pub(crate) fn mark_session_overrides(&mut self) {
        let baseline = self.storage_baseline();
        let changed = crate::settings_service::changed_app_ids(&baseline, self);
        self.mark_session_overrides_for(changed);
    }

    /// Explicit CLI ownership also matters when its value equals the stored
    /// value: another editor may change that preference before this one saves.
    pub(crate) fn mark_session_overrides_for(
        &mut self,
        ids: impl IntoIterator<Item = crate::settings_service::SettingId>,
    ) {
        self.session_overrides.extend(ids);
        self.refresh_baseline();
    }

    pub(crate) fn session_override_ids(&self) -> &BTreeSet<crate::settings_service::SettingId> {
        &self.session_overrides
    }

    pub(crate) fn set_session_override_ids(
        &mut self,
        ids: BTreeSet<crate::settings_service::SettingId>,
    ) {
        self.session_overrides = ids;
    }

    pub(crate) fn attach_storage(&mut self, dir: Option<&Path>) {
        self.file = dir.map(|dir| dir.join(SETTINGS_FILE_NAME));
        self.refresh_baseline();
    }

    fn refresh_baseline(&mut self) {
        self.baseline = self
            .serialized()
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
    }

    /// Serialize the existing text format without changing the filesystem.
    pub(crate) fn serialized(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.write_to(&mut bytes)?;
        Ok(bytes)
    }

    fn write_to(&self, mut handle: impl Write) -> io::Result<()> {
        writeln!(handle, "audio_enabled = {}", self.audio.enabled)?;
        writeln!(handle, "audio_mute = {}", self.audio.mute)?;
        writeln!(handle, "audio_volume = {}", self.audio.volume)?;
        writeln!(handle, "dialogue_mode = {}", self.dialogue_mode.key())?;
        writeln!(
            handle,
            "audio_device = {}",
            self.audio.device.as_deref().unwrap_or("")
        )?;
        if let Some(device) = &self.audio.device_2 {
            writeln!(handle, "audio_device_2 = {device}")?;
        }
        if let Some(path) = &self.audio.voice_source_2 {
            writeln!(handle, "audio_voice_source_2 = {}", path.display())?;
        }
        writeln!(
            handle,
            "audio_dual_voice_wait = {}",
            if self.audio.dual_voice_wait {
                "on"
            } else {
                "off"
            }
        )?;
        writeln!(
            handle,
            "audio_output_mode = {}",
            self.audio.output_mode.setting()
        )?;
        writeln!(
            handle,
            "audio_primary_language = {}",
            self.audio
                .primary_language
                .map_or("auto", |language| language.setting())
        )?;
        if let Some(path) = &self.audio.alternate_voice_source {
            writeln!(handle, "audio_alternate_voice_source = {}", path.display())?;
        }
        match &self.movie_decoder {
            MovieDecoderSetting::SearchPath(program) => {
                writeln!(handle, "movie_decoder_path_name = {program}")?;
            }
            MovieDecoderSetting::Explicit(path) => {
                writeln!(handle, "movie_decoder_executable = {}", path.display())?;
            }
        }
        writeln!(handle, "texture_filter = {}", self.texture_filter.setting())?;
        writeln!(
            handle,
            "texture_filtering = {}",
            self.texture_filtering.setting()
        )?;
        writeln!(handle, "depth_of_field = {}", self.depth_of_field.setting())?;
        writeln!(
            handle,
            "accuracy_preview = {}",
            if self.accuracy_preview { "on" } else { "off" }
        )?;
        writeln!(
            handle,
            "preload_trigger_map = {}",
            if self.preload_trigger_map {
                "on"
            } else {
                "off"
            }
        )?;
        writeln!(
            handle,
            "message_font = {}",
            self.message_font.mode.setting()
        )?;
        if let Some(cut) = self.message_font.cut {
            writeln!(handle, "message_font_cut = {}", cut.setting())?;
        }
        if self.message_font.cell_scale != 0 {
            writeln!(
                handle,
                "message_font_scale = {}",
                self.message_font.cell_scale
            )?;
        }
        if let Some(path) = &self.message_font.path {
            writeln!(handle, "message_font_file = {}", path.display())?;
        }
        if let Some(paths) = &self.audio.tables {
            for (index, path) in paths.iter().enumerate() {
                writeln!(handle, "audio_table_{index} = {}", path.display())?;
            }
        }
        handle.flush()
    }
}

/// Parse every persisted application setting without touching the filesystem.
#[must_use]
pub fn parse_app_settings(text: &str) -> AppSettings {
    let mut audio = AudioSettings::default();
    let mut dialogue_mode = lycoris_engine::game_state::DialogueMode::VoiceAndText;
    let mut movie_decoder = MovieDecoderSetting::default();
    let mut texture_filter = crate::materials::TextureFilter::default();
    let mut texture_filtering = crate::materials::TextureFiltering::default();
    let mut depth_of_field = DepthOfFieldSetting::default();
    let mut preload_trigger_map = true;
    let mut accuracy_preview = false;
    let mut message_font = crate::live_message::MessageFontRequest::default();
    let mut tables: [Option<PathBuf>; 3] = [None, None, None];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if value.chars().count() > MAX_PATH_CHARS {
            continue;
        }
        match key {
            "dialogue_mode" => {
                if let Some(mode) = lycoris_engine::game_state::DialogueMode::from_key(value) {
                    dialogue_mode = mode;
                }
            }
            "audio_enabled" => {
                if let Ok(parsed) = value.parse::<bool>() {
                    audio.enabled = parsed;
                }
            }
            "audio_mute" => {
                if let Ok(parsed) = value.parse::<bool>() {
                    audio.mute = parsed;
                }
            }
            "audio_device" => {
                // An empty value is the system default, and is how the chooser
                // clears a device that no longer exists.
                audio.device = (!value.is_empty()).then(|| value.to_owned());
            }
            "audio_device_2" => {
                audio.device_2 = (!value.is_empty()).then(|| value.to_owned());
            }
            "audio_voice_source_2" => {
                audio.voice_source_2 = (!value.is_empty()).then(|| PathBuf::from(value));
            }
            "audio_dual_voice_wait" => match value {
                "on" | "true" | "1" => audio.dual_voice_wait = true,
                "off" | "false" | "0" => audio.dual_voice_wait = false,
                _ => {}
            },
            "audio_output_mode" => {
                if let Some(mode) = crate::audio_lane::AudioOutputMode::parse(value) {
                    audio.output_mode = mode;
                }
            }
            "audio_primary_language" => {
                audio.primary_language = crate::audio_language::AudioLanguage::parse(value);
            }
            "audio_alternate_voice_source" => {
                audio.alternate_voice_source = (!value.is_empty()).then(|| PathBuf::from(value));
            }
            "audio_volume" => {
                if let Ok(parsed) = value.parse::<f32>()
                    && parsed.is_finite()
                {
                    audio.volume = parsed.clamp(0.0, 1.0);
                }
            }
            "audio_table_0" | "audio_table_1" | "audio_table_2" => {
                let index = match key.as_bytes().last() {
                    Some(b'0') => 0,
                    Some(b'1') => 1,
                    _ => 2,
                };
                if !value.is_empty() {
                    tables[index] = Some(PathBuf::from(value));
                }
            }
            "texture_filter" => {
                if let Some(parsed) = crate::materials::TextureFilter::parse(value) {
                    texture_filter = parsed;
                }
            }
            "texture_filtering" => {
                if let Some(parsed) = crate::materials::TextureFiltering::parse(value) {
                    texture_filtering = parsed;
                }
            }
            "depth_of_field" => {
                if let Some(parsed) = DepthOfFieldSetting::parse(value) {
                    depth_of_field = parsed;
                }
            }
            "accuracy_preview" => match value {
                "on" | "true" | "1" => accuracy_preview = true,
                "off" | "false" | "0" => accuracy_preview = false,
                _ => {}
            },
            "preload_trigger_map" => match value {
                "on" | "true" | "1" => preload_trigger_map = true,
                "off" | "false" | "0" => preload_trigger_map = false,
                _ => {}
            },
            "message_font" => {
                if let Some(parsed) = lycoris_render::font_glyphs::MessageFont::parse(value) {
                    message_font.mode = parsed;
                }
            }
            "message_font_cut" => {
                if let Some(parsed) = lycoris_render::font_glyphs::TektonCut::parse(value) {
                    message_font.cut = Some(parsed);
                }
            }
            "message_font_scale" => {
                if let Ok(scale) = value.parse::<u32>() {
                    message_font.cell_scale = lycoris_render::font_glyphs::round_cell_scale(scale);
                }
            }
            "message_font_file" if !value.is_empty() => {
                message_font.path = Some(PathBuf::from(value));
            }
            "movie_decoder_path_name" if !value.is_empty() => {
                movie_decoder = MovieDecoderSetting::SearchPath(value.to_owned());
            }
            "movie_decoder_executable" if !value.is_empty() => {
                movie_decoder = MovieDecoderSetting::Explicit(PathBuf::from(value));
            }
            _ => {}
        }
    }
    // Two of three is not a usable set: the decoder needs all three, so a
    // partial file leaves the setting unset rather than half-applied.
    audio.tables = match (tables[0].take(), tables[1].take(), tables[2].take()) {
        (Some(first), Some(second), Some(third)) => Some([first, second, third]),
        _ => None,
    };
    AppSettings {
        audio,
        dialogue_mode,
        movie_decoder,
        texture_filter,
        texture_filtering,
        depth_of_field,
        preload_trigger_map,
        accuracy_preview,
        message_font,
        file: None,
        baseline: None,
        session_overrides: BTreeSet::new(),
        status: String::new(),
    }
}

#[cfg(test)]
#[path = "../tests/unit/config/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/config/helpers.rs");
