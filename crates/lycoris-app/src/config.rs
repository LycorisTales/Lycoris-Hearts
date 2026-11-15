//! Recent-source and application-setting persistence in the config directory.
//!
//! Source selection uses native pickers, --game-path, or this recent list.
//! Nothing here reads game data; it only remembers the paths the
//! user already chose, and a path is never used to infer a build.
//!
//! [`AppSettings`] holds ordinary GUI playback settings. The SAC decoder's
//! reference tables are built in (`lycoris_audio::sac_tables::tables`), so no
//! setting names them.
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

/// `%APPDATA%\Lycoris Tales` on Windows, `~/Library/Application Support/
/// Lycoris Tales` on macOS and iOS (where `HOME` is the app's container), or
/// the XDG/HOME equivalent elsewhere.
///
/// Returns `None` when no environment variable names a config location; the
/// caller then keeps an in-memory list and says so.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(target_vendor = "apple")]
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Lycoris Tales"),
        );
    }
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

/// Where files the player handles themselves go (playtests, states): on iOS
/// the app's `Documents`, which the Files app and Finder show; elsewhere
/// [`config_dir`].
pub fn documents_dir() -> Option<PathBuf> {
    if cfg!(target_os = "ios") {
        let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
        return Some(PathBuf::from(home).join("Documents"));
    }
    config_dir()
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
        match Self::read(&file) {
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

/// What the audio lane of an ordinary GUI Play is asked to do.
///
/// `enabled` defaults to **true**: the game plays sound, so an ordinary Play
/// does too. The `--play-audio` flag still overrides it for a measured run.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSettings {
    pub enabled: bool,
    pub mute: bool,
    /// Listener volume applied after conversion, `0.0..=1.0`. Exactly 1.0 is
    /// the unscaled path and is bit-identical to no volume control at all.
    pub volume: f32,
    /// Bus volumes the timeline applies while it sums the event mix,
    /// `0.0..=1.0` each: BGM, sound effects and speech. All at 1.0 is the
    /// unscaled sum. Movies take the master volume only.
    pub music_volume: f32,
    pub effects_volume: f32,
    pub voice_volume: f32,
    pub device: Option<String>,
    /// The Second Audio Track switch. Off — the default — leaves the second
    /// source, device and wait stored but unused, so a session loads, opens
    /// and waits on nothing for lane 2. Sessions read them through
    /// [`Self::active_voice_source_2`], [`Self::active_device_2`] and
    /// [`Self::active_dual_voice_wait`].
    pub second_track: bool,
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
    /// (`PlaybackPolicy::dual_voice_wait`). Off by default: it departs from
    /// the game's page timing, so with it off every digest is unchanged.
    pub dual_voice_wait: bool,
    /// Primary listening language. `None` follows the active game's language.
    /// This never enables the simultaneous recording lane.
    pub primary_language: Option<crate::audio_language::AudioLanguage>,
    /// Voice Language's mixes: who speaks which language when both sources
    /// are there. `Whole` is `primary_language` for everyone.
    pub voice_mix: crate::audio_language::VoiceMix,
    /// Custom's choices: the voice cast rows (by name) set to Japanese; every
    /// other row is English.
    pub voice_custom_japanese: std::collections::BTreeSet<String>,
    /// User-supplied other-language source, revalidated when it is opened.
    pub alternate_voice_source: Option<PathBuf>,
    pub output_mode: crate::audio_lane::AudioOutputMode,
    /// Speaker Settings, the game's cut Dolby setup: degrees as the 3-D
    /// volume measures them (atan2(z, x)) for front right, front left, rear
    /// left and rear right. The defaults are [`DEFAULT_SPEAKER_DEGREES`].
    pub speaker_angles: [u16; 4],
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            mute: false,
            volume: 1.0,
            music_volume: 1.0,
            effects_volume: 1.0,
            voice_volume: 1.0,
            device: None,
            second_track: false,
            voice_source_2: None,
            device_2: None,
            dual_voice_wait: false,
            primary_language: None,
            voice_mix: crate::audio_language::VoiceMix::Whole,
            voice_custom_japanese: std::collections::BTreeSet::new(),
            alternate_voice_source: None,
            output_mode: crate::audio_lane::AudioOutputMode::Stereo,
            speaker_angles: DEFAULT_SPEAKER_DEGREES,
        }
    }
}

/// The game's default speaker angles in degrees: 45, 135, 220, 320.
pub const DEFAULT_SPEAKER_DEGREES: [u16; 4] = [45, 135, 220, 320];

impl AudioSettings {
    /// The speaker angles in radians. Whole degrees convert to the defaults'
    /// exact bits (0x3F490FDB, ...).
    pub fn speaker_radians(&self) -> [f32; 4] {
        self.speaker_angles
            .map(|degrees| f64::from(degrees).to_radians() as f32)
    }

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

    /// The second voice source a session loads: none while the second track
    /// is off.
    #[must_use]
    pub fn active_voice_source_2(&self) -> Option<&Path> {
        self.voice_source_2.as_deref().filter(|_| self.second_track)
    }

    /// The second output device a session opens: none while the second track
    /// is off.
    #[must_use]
    pub fn active_device_2(&self) -> Option<&str> {
        self.device_2.as_deref().filter(|_| self.second_track)
    }

    /// Whether a session holds voiced pages for both lanes: never while the
    /// second track is off.
    #[must_use]
    pub fn active_dual_voice_wait(&self) -> bool {
        self.second_track && self.dual_voice_wait
    }

    /// The status sentence the dual-language row shows.
    #[must_use]
    pub fn dual_voice_line(&self) -> String {
        if !self.second_track {
            return "Second audio track: off. Dual-language recording is off.".to_owned();
        }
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

/// Edge smoothing for the live 3-D picture. The MSAA modes set the offscreen
/// picture's sample count, capped to what the GPU supports; FXAA filters the
/// finished picture on the host, never the game's own frame-blend history.
/// Read once at startup, so a change applies at the next launch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AntiAliasing {
    Off,
    /// The default: one post-process pass, so the exact GS alpha shades once
    /// per pixel.
    #[default]
    Fxaa,
    Msaa2,
    Msaa4,
    Msaa8,
}

impl AntiAliasing {
    /// Every choice the settings UI offers, in menu order.
    pub const ALL: [Self; 5] = [Self::Off, Self::Fxaa, Self::Msaa2, Self::Msaa4, Self::Msaa8];

    #[must_use]
    pub const fn samples(self) -> u32 {
        match self {
            Self::Off | Self::Fxaa => 1,
            Self::Msaa2 => 2,
            Self::Msaa4 => 4,
            Self::Msaa8 => 8,
        }
    }

    #[must_use]
    pub const fn fxaa(self) -> bool {
        matches!(self, Self::Fxaa)
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fxaa => "FXAA",
            Self::Msaa2 => "MSAA 2x",
            Self::Msaa4 => "MSAA 4x",
            Self::Msaa8 => "MSAA 8x",
        }
    }

    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Fxaa => "fxaa",
            Self::Msaa2 => "2x",
            Self::Msaa4 => "4x",
            Self::Msaa8 => "8x",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "1" | "none" => Some(Self::Off),
            "fxaa" => Some(Self::Fxaa),
            "2x" | "2" => Some(Self::Msaa2),
            "4x" | "4" => Some(Self::Msaa4),
            "8x" | "8" => Some(Self::Msaa8),
            _ => None,
        }
    }
}

/// Resolution Scale: the live 3-D picture's height in steps of 720 lines.
/// Outside Fit to window it renders at the 16:9 size here, and the window
/// scales it; Fit to window keeps the height and follows the window's shape.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Resolution {
    #[default]
    Hd720,
    Hd1080,
    Qhd1440,
    Uhd2160,
}

impl Resolution {
    /// Every choice the settings UI offers, in menu order.
    pub const ALL: [Self; 4] = [Self::Hd720, Self::Hd1080, Self::Qhd1440, Self::Uhd2160];

    /// The PC picture's size.
    #[must_use]
    pub const fn size(self) -> [u32; 2] {
        match self {
            Self::Hd720 => [1280, 720],
            Self::Hd1080 => [1920, 1080],
            Self::Qhd1440 => [2560, 1440],
            Self::Uhd2160 => [3840, 2160],
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hd720 => "1x",
            Self::Hd1080 => "1.5x",
            Self::Qhd1440 => "2x",
            Self::Uhd2160 => "3x",
        }
    }

    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::Hd720 => "720p",
            Self::Hd1080 => "1080p",
            Self::Qhd1440 => "1440p",
            Self::Uhd2160 => "4k",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "720p" | "720" | "1x" => Some(Self::Hd720),
            "1080p" | "1080" | "1.5x" => Some(Self::Hd1080),
            "1440p" | "1440" | "2x" => Some(Self::Qhd1440),
            "4k" | "2160p" | "2160" | "3x" => Some(Self::Uhd2160),
            _ => None,
        }
    }
}

/// Settings persisted beside the recent-source list.
///
/// [`Default`] is written out rather than derived because two rows default to
/// the game's own behaviour rather than to `false`.
#[derive(Debug, Clone)]
pub struct AppSettings {
    pub audio: AudioSettings,
    pub dialogue_mode: lycoris_engine::game_state::DialogueMode,
    /// Filtering for ordinary 3-D map, actor and particle materials.
    pub texture_filter: crate::materials::TextureFilter,
    /// Minification anti-aliasing for ordinary 3-D map and actor materials.
    /// `Console` is the GS's own `TEX1 MXL = 0` sampling and the default.
    pub texture_filtering: crate::materials::TextureFiltering,

    pub depth_of_field: DepthOfFieldSetting,
    /// Draw the event letterbox (obi) bands over the picture.
    pub black_bars: bool,
    /// MSAA samples for the game window; lower is lighter on older GPUs.
    /// Applies at the next launch.
    pub anti_aliasing: AntiAliasing,
    /// The live picture's size, 720p up to 4K.
    pub resolution: Resolution,
    /// Start an event that a map's own trigger launches **on that map**.
    ///
    /// 124 shipped events load no map: a map script launches them, so the map
    /// is attached, settled and standing under the player before the event's
    /// first command (`lycoris_engine::trigger_entry`). On by default; off
    /// starts the event cold with no map.
    pub preload_trigger_map: bool,
    /// Which raster the RMF message text is drawn from, which cut of the
    /// family, and optionally the file to read it from. `GameGlyphs` — disc
    /// file 26's own tiles — is the default.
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
            && self.texture_filter == other.texture_filter
            && self.texture_filtering == other.texture_filtering
            && self.depth_of_field == other.depth_of_field
            && self.black_bars == other.black_bars
            && self.anti_aliasing == other.anti_aliasing
            && self.resolution == other.resolution
            && self.preload_trigger_map == other.preload_trigger_map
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
            texture_filter: crate::materials::TextureFilter::default(),
            texture_filtering: crate::materials::TextureFiltering::default(),
            depth_of_field: DepthOfFieldSetting::default(),
            black_bars: true,
            anti_aliasing: AntiAliasing::default(),
            resolution: Resolution::default(),
            preload_trigger_map: true,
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
                texture_filter: crate::materials::TextureFilter::default(),
                texture_filtering: crate::materials::TextureFiltering::default(),
                depth_of_field: DepthOfFieldSetting::default(),
                black_bars: true,
                anti_aliasing: AntiAliasing::default(),
                resolution: Resolution::default(),
                preload_trigger_map: true,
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
            texture_filter: crate::materials::TextureFilter::default(),
            texture_filtering: crate::materials::TextureFiltering::default(),
            depth_of_field: DepthOfFieldSetting::default(),
            black_bars: true,
            anti_aliasing: AntiAliasing::default(),
            resolution: Resolution::default(),
            preload_trigger_map: true,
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
                result.texture_filter = settings.texture_filter;
                result.texture_filtering = settings.texture_filtering;
                result.depth_of_field = settings.depth_of_field;
                result.black_bars = settings.black_bars;
                result.anti_aliasing = settings.anti_aliasing;
                result.resolution = settings.resolution;
                result.preload_trigger_map = settings.preload_trigger_map;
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

    /// Explicit CLI ownership also matters when its value equals the stored
    /// value: another editor may change that preference before this one saves.
    pub fn mark_session_overrides_for(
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
        writeln!(handle, "audio_music_volume = {}", self.audio.music_volume)?;
        writeln!(
            handle,
            "audio_effects_volume = {}",
            self.audio.effects_volume
        )?;
        writeln!(handle, "audio_voice_volume = {}", self.audio.voice_volume)?;
        writeln!(handle, "dialogue_mode = {}", self.dialogue_mode.key())?;
        writeln!(
            handle,
            "audio_device = {}",
            self.audio.device.as_deref().unwrap_or("")
        )?;
        writeln!(
            handle,
            "audio_second_track = {}",
            if self.audio.second_track { "on" } else { "off" }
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
            "audio_speaker_angles = {}",
            self.audio
                .speaker_angles
                .map(|degrees| degrees.to_string())
                .join(",")
        )?;
        writeln!(
            handle,
            "audio_primary_language = {}",
            self.audio
                .primary_language
                .map_or("auto", |language| language.setting())
        )?;
        writeln!(
            handle,
            "audio_voice_mix = {}",
            self.audio.voice_mix.setting()
        )?;
        writeln!(
            handle,
            "audio_voice_custom_japanese = {}",
            self.audio
                .voice_custom_japanese
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("|")
        )?;
        if let Some(path) = &self.audio.alternate_voice_source {
            writeln!(handle, "audio_alternate_voice_source = {}", path.display())?;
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
            "black_bars = {}",
            if self.black_bars { "show" } else { "hide" }
        )?;
        writeln!(handle, "anti_aliasing = {}", self.anti_aliasing.setting())?;
        writeln!(handle, "resolution = {}", self.resolution.setting())?;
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
        handle.flush()
    }
}

/// Parse every persisted application setting without touching the filesystem.
#[must_use]
pub fn parse_app_settings(text: &str) -> AppSettings {
    let mut audio = AudioSettings::default();
    let mut dialogue_mode = lycoris_engine::game_state::DialogueMode::VoiceAndText;
    let mut texture_filter = crate::materials::TextureFilter::default();
    let mut texture_filtering = crate::materials::TextureFiltering::default();
    let mut depth_of_field = DepthOfFieldSetting::default();
    let mut black_bars = true;
    let mut anti_aliasing = AntiAliasing::default();
    let mut resolution = Resolution::default();
    let mut preload_trigger_map = true;
    let mut message_font = crate::live_message::MessageFontRequest::default();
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
            "audio_second_track" => match value {
                "on" | "true" | "1" => audio.second_track = true,
                "off" | "false" | "0" => audio.second_track = false,
                _ => {}
            },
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
            "audio_speaker_angles" => {
                let parsed: Vec<u16> = value
                    .split(',')
                    .filter_map(|part| part.trim().parse().ok())
                    .filter(|degrees| *degrees < 360)
                    .collect();
                if let Ok(angles) = <[u16; 4]>::try_from(parsed) {
                    audio.speaker_angles = angles;
                }
            }
            "audio_primary_language" => {
                audio.primary_language = crate::audio_language::AudioLanguage::parse(value);
            }
            "audio_voice_mix" => {
                audio.voice_mix = crate::audio_language::VoiceMix::parse(value).unwrap_or_default();
            }
            "audio_voice_custom_japanese" => {
                audio.voice_custom_japanese = value
                    .split('|')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "audio_alternate_voice_source" => {
                audio.alternate_voice_source = (!value.is_empty()).then(|| PathBuf::from(value));
            }
            "audio_volume"
            | "audio_music_volume"
            | "audio_effects_volume"
            | "audio_voice_volume" => {
                if let Ok(parsed) = value.parse::<f32>()
                    && parsed.is_finite()
                {
                    *match key {
                        "audio_music_volume" => &mut audio.music_volume,
                        "audio_effects_volume" => &mut audio.effects_volume,
                        "audio_voice_volume" => &mut audio.voice_volume,
                        _ => &mut audio.volume,
                    } = parsed.clamp(0.0, 1.0);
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
            "black_bars" => match value.trim().to_ascii_lowercase().as_str() {
                "show" | "on" => black_bars = true,
                "hide" | "off" => black_bars = false,
                _ => {}
            },
            "resolution" => {
                if let Some(parsed) = Resolution::parse(value) {
                    resolution = parsed;
                }
            }
            "anti_aliasing" => {
                if let Some(parsed) = AntiAliasing::parse(value) {
                    anti_aliasing = parsed;
                }
            }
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
            // Retired keys, among them the old movie-decoder rows
            // (`movie_decoder`, `movie_decoder_path_name`,
            // `movie_decoder_executable`) and the old SAC table overrides
            // (`audio_table_0`, `audio_table_1`, `audio_table_2`; the tables
            // are now built in), the old `accuracy_preview` switch (the game
            // now always keeps playing past unimplemented behavior) and the
            // old `cutout_edges` choice (cut-out edges are always smooth), are
            // ignored and not written back.
            _ => {}
        }
    }
    AppSettings {
        audio,
        dialogue_mode,
        texture_filter,
        texture_filtering,
        depth_of_field,
        black_bars,
        anti_aliasing,
        resolution,
        preload_trigger_map,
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
