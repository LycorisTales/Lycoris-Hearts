//! One settings authority for native and host presentations.
//!
//! Disk preferences, session overrides and current effects are separate. A
//! menu draft begins with the effective values, but only edited fields are
//! projected back onto disk preferences. Both existing preference files are
//! staged together; a small journal and backups survive interrupted writes.
use crate::{
    config::{self, AppSettings, DepthOfFieldSetting},
    game_settings::{AspectRatio, ControllerDeviceView, GameSettings},
    live_message::MessageFontRequest,
    materials::{TextureFilter, TextureFiltering},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const GAME_FILE: &str = "game-settings.json";
const APP_FILE: &str = "settings.txt";
const TRANSACTION_DIR: &str = ".settings-transaction";
const LOCK_FILE: &str = ".settings-write.lock";
const MAX_GAME_BYTES: u64 = 256 * 1024;
const MAX_APP_BYTES: u64 = 64 * 1024;
const COMMIT_MARKER: &[u8] = b"complete\n";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SettingsBundle {
    pub game: GameSettings,
    pub app: AppSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingsTab {
    Screen,
    Sound,
    Controls,
    Game,
    Application,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::Screen,
        Self::Sound,
        Self::Controls,
        Self::Game,
        Self::Application,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::Sound => "Sound",
            Self::Controls => "Controls",
            Self::Game => "Game",
            Self::Application => "Application",
        }
    }
}

/// Stable IDs describe preferences, never rendering row indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingId {
    AspectRatio,
    Fullscreen,
    TextureFilter,
    TextureSampling,
    DepthOfField,
    BlackBars,
    AntiAliasing,
    Resolution,
    AudioEnabled,
    AudioMute,
    AudioVolume,
    AudioOutput,
    AudioOutputMode,
    SpeakerAngles,
    AudioLanguage,
    AlternateAudioSource,
    ControllerDevice,
    ControlBindings,
    Vibration,
    DualSenseFeedback,
    HapticStrength,
    TouchControls,
    DialogueMode,
    MessageFont,
    MessageFontCut,
    MessageFontScale,
    MessageFontPath,
    BattleCamera,
    RememberGameSource,
    BootSource,
    SecondVoiceSource,
    SecondAudioOutput,
    DualVoiceWait,
    PreloadTriggerMap,
}

impl SettingId {
    pub const ALL: [Self; 34] = [
        Self::AspectRatio,
        Self::Fullscreen,
        Self::TextureFilter,
        Self::TextureSampling,
        Self::DepthOfField,
        Self::BlackBars,
        Self::AntiAliasing,
        Self::Resolution,
        Self::AudioEnabled,
        Self::AudioMute,
        Self::AudioVolume,
        Self::AudioOutput,
        Self::AudioOutputMode,
        Self::SpeakerAngles,
        Self::AudioLanguage,
        Self::AlternateAudioSource,
        Self::ControllerDevice,
        Self::ControlBindings,
        Self::Vibration,
        Self::DualSenseFeedback,
        Self::HapticStrength,
        Self::TouchControls,
        Self::DialogueMode,
        Self::MessageFont,
        Self::MessageFontCut,
        Self::MessageFontScale,
        Self::MessageFontPath,
        Self::BattleCamera,
        Self::RememberGameSource,
        Self::BootSource,
        Self::SecondVoiceSource,
        Self::SecondAudioOutput,
        Self::DualVoiceWait,
        Self::PreloadTriggerMap,
    ];

    pub const fn stable_id(self) -> &'static str {
        match self {
            Self::AspectRatio => "screen.aspect_ratio",
            Self::Fullscreen => "screen.fullscreen",
            Self::TextureFilter => "screen.texture_filter",
            Self::TextureSampling => "screen.texture_sampling",
            Self::DepthOfField => "screen.depth_of_field",
            Self::BlackBars => "screen.black_bars",
            Self::AntiAliasing => "screen.anti_aliasing",
            Self::Resolution => "screen.resolution",
            Self::AudioEnabled => "sound.enabled",
            Self::AudioMute => "sound.mute",
            Self::AudioVolume => "sound.volume",
            Self::AudioOutput => "sound.output",
            Self::AudioOutputMode => "sound.output_mode",
            Self::SpeakerAngles => "sound.speaker_angles",
            Self::AudioLanguage => "sound.language",
            Self::AlternateAudioSource => "sound.alternate_source",
            Self::ControllerDevice => "controls.device",
            Self::ControlBindings => "controls.bindings",
            Self::Vibration => "controls.vibration",
            Self::DualSenseFeedback => "controls.dualsense_feedback",
            Self::HapticStrength => "controls.haptic_strength",
            Self::TouchControls => "controls.touch",
            Self::DialogueMode => "game.dialogue",
            Self::MessageFont => "game.message_font",
            Self::MessageFontCut => "game.message_font_cut",
            Self::MessageFontScale => "game.message_font_scale",
            Self::MessageFontPath => "game.message_font_path",
            Self::BattleCamera => "game.battle_camera",
            Self::RememberGameSource => "application.remember_source",
            Self::BootSource => "application.boot_source",
            Self::SecondVoiceSource => "application.second_voice_source",
            Self::SecondAudioOutput => "application.second_audio_output",
            Self::DualVoiceWait => "application.dual_voice_wait",
            Self::PreloadTriggerMap => "application.preload_trigger_map",
        }
    }

    pub const fn tab(self) -> SettingsTab {
        match self {
            Self::AspectRatio
            | Self::Fullscreen
            | Self::TextureFilter
            | Self::TextureSampling
            | Self::DepthOfField
            | Self::BlackBars
            | Self::AntiAliasing
            | Self::Resolution => SettingsTab::Screen,
            Self::AudioEnabled
            | Self::AudioMute
            | Self::AudioVolume
            | Self::AudioOutput
            | Self::AudioOutputMode
            | Self::SpeakerAngles
            | Self::AudioLanguage
            | Self::AlternateAudioSource => SettingsTab::Sound,
            Self::ControllerDevice
            | Self::ControlBindings
            | Self::Vibration
            | Self::DualSenseFeedback
            | Self::HapticStrength
            | Self::TouchControls => SettingsTab::Controls,
            Self::DialogueMode
            | Self::MessageFont
            | Self::MessageFontCut
            | Self::MessageFontScale
            | Self::MessageFontPath
            | Self::BattleCamera => SettingsTab::Game,
            _ => SettingsTab::Application,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingSupport {
    Live,
    NextBoot,
    ViewerOnly,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SettingCapability {
    pub support: SettingSupport,
    pub reason: String,
    pub preview: bool,
}

impl SettingCapability {
    pub fn live() -> Self {
        Self {
            support: SettingSupport::Live,
            reason: String::new(),
            preview: true,
        }
    }
    pub fn deferred(reason: impl Into<String>) -> Self {
        Self {
            support: SettingSupport::NextBoot,
            reason: reason.into(),
            preview: false,
        }
    }
    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            support: SettingSupport::Unsupported,
            reason: reason.into(),
            preview: false,
        }
    }
}

/// The inventory keeps host preferences out of PS2 configuration/save bits.
#[derive(Clone, Debug)]
pub(crate) struct SettingInventoryEntry {
    pub id: SettingId,
    pub owning_preference: &'static str,
    pub allowed_values: &'static str,
    pub default: &'static str,
    pub supported_contexts: &'static str,
    pub preview_operation: &'static str,
    pub apply_operation: &'static str,
    pub rollback_operation: &'static str,
    pub persistence_mapping: &'static str,
    pub apply_boundary: &'static str,
    /// A new prepared game/playback session, rather than a process restart.
    pub restart_required: bool,
    pub capability: SettingCapability,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SettingsOverrides {
    pub aspect_ratio: Option<AspectRatio>,
    pub fullscreen: Option<bool>,
    pub texture_filter: Option<TextureFilter>,
    pub texture_filtering: Option<TextureFiltering>,
    pub depth_of_field: Option<DepthOfFieldSetting>,
    pub audio_enabled: Option<bool>,
    pub audio_mute: Option<bool>,
    pub audio_volume: Option<f32>,
    /// Outer None means no override; Some(None) explicitly selects default.
    pub audio_device: Option<Option<String>>,
    pub message_font: Option<MessageFontRequest>,
    pub preload_trigger_map: Option<bool>,
    pub excluded_font_fields: BTreeSet<SettingId>,
}

impl SettingsOverrides {
    fn apply(&self, bundle: &mut SettingsBundle) {
        if let Some(value) = self.aspect_ratio {
            bundle.game.aspect_ratio = value;
        }
        if let Some(value) = self.fullscreen {
            bundle.game.fullscreen = value;
        }
        if let Some(value) = self.texture_filter {
            bundle.app.texture_filter = value;
        }
        if let Some(value) = self.texture_filtering {
            bundle.app.texture_filtering = value;
        }
        if let Some(value) = self.depth_of_field {
            bundle.app.depth_of_field = value;
        }
        if let Some(value) = self.audio_enabled {
            bundle.app.audio.enabled = value;
        }
        if let Some(value) = self.audio_mute {
            bundle.app.audio.mute = value;
        }
        if let Some(value) = self.audio_volume {
            bundle.app.audio.volume = value;
        }
        if let Some(value) = &self.audio_device {
            bundle.game.audio_device = value.clone();
            bundle.app.audio.device = value.clone();
        }
        if let Some(value) = &self.message_font {
            if !self.excluded_font_fields.contains(&SettingId::MessageFont) {
                bundle.app.message_font.mode = value.mode;
            }
            if !self
                .excluded_font_fields
                .contains(&SettingId::MessageFontCut)
            {
                bundle.app.message_font.cut = value.cut;
            }
            if !self
                .excluded_font_fields
                .contains(&SettingId::MessageFontScale)
            {
                bundle.app.message_font.cell_scale = value.cell_scale;
            }
            if !self
                .excluded_font_fields
                .contains(&SettingId::MessageFontPath)
            {
                bundle.app.message_font.path = value.path.clone();
            }
        }
        if let Some(value) = self.preload_trigger_map {
            bundle.app.preload_trigger_map = value;
        }
    }

    fn clear(&mut self, id: SettingId) {
        match id {
            SettingId::AspectRatio => self.aspect_ratio = None,
            SettingId::Fullscreen => self.fullscreen = None,
            SettingId::TextureFilter => self.texture_filter = None,
            SettingId::TextureSampling => self.texture_filtering = None,
            SettingId::DepthOfField => self.depth_of_field = None,
            SettingId::AudioEnabled => self.audio_enabled = None,
            SettingId::AudioMute => self.audio_mute = None,
            SettingId::AudioVolume => self.audio_volume = None,
            SettingId::AudioOutput => self.audio_device = None,
            SettingId::MessageFont
            | SettingId::MessageFontCut
            | SettingId::MessageFontScale
            | SettingId::MessageFontPath => {
                self.excluded_font_fields.insert(id);
            }
            SettingId::PreloadTriggerMap => self.preload_trigger_map = None,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsCaller {
    NewGame,
    Camp,
    Application,
    Startup,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseIntent {
    End,
    Back,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseChoice {
    Save,
    Discard,
    KeepEditing,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsOutcome {
    StartNewGame,
    ReturnToTitle,
    ReturnToCaller,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CloseRequest {
    Stay,
    ConfirmBack,
    Save(SettingsOutcome),
    Discard(SettingsOutcome),
    Finish(SettingsOutcome),
    Blocked(String),
}

#[derive(Clone, Debug)]
pub(crate) struct DisplayConfirmation {
    deadline: Instant,
    previous_effective: (AspectRatio, bool),
    previous_draft: (AspectRatio, bool),
    previous_touched: BTreeSet<SettingId>,
}

impl DisplayConfirmation {
    pub fn remaining(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SettingsSession {
    pub draft: SettingsBundle,
    baseline: SettingsBundle,
    configured_baseline: SettingsBundle,
    opened_effective: SettingsBundle,
    native_battle_camera_opened: Option<bool>,
    native_battle_camera_epoch: Option<u64>,
    /// The native option when Settings opened. Save refreshes `baseline`,
    /// so the Camp completion compares with this instead (as Battle Camera).
    native_vibration_opened: Option<bool>,
    touched: BTreeSet<SettingId>,
    caller: SettingsCaller,
    pending_outcome: Option<SettingsOutcome>,
    close_confirmation: bool,
    blocking_operation: Option<String>,
    display_confirmation: Option<DisplayConfirmation>,
    display_edit_checkpoint: Option<BTreeSet<SettingId>>,
    pub error: String,
}

impl SettingsSession {
    pub fn bind_native_vibration(&mut self, enabled: bool) {
        self.native_vibration_opened = Some(enabled);
        self.draft.game.vibration = enabled;
        self.baseline.game.vibration = enabled;
        self.configured_baseline.game.vibration = enabled;
        self.opened_effective.game.vibration = enabled;
        self.touched.remove(&SettingId::Vibration);
    }
    pub fn bind_native_battle_camera(&mut self, mode: u8) {
        let homing = mode != 0;
        self.native_battle_camera_opened = Some(homing);
        self.draft.game.battle_camera_homing = homing;
        self.baseline.game.battle_camera_homing = homing;
        self.configured_baseline.game.battle_camera_homing = homing;
        self.opened_effective.game.battle_camera_homing = homing;
        self.touched.remove(&SettingId::BattleCamera);
    }
    pub fn bind_native_battle_camera_epoch(&mut self, epoch: u64) {
        self.native_battle_camera_epoch = Some(epoch);
    }
    pub fn native_battle_camera_epoch(&self) -> Option<u64> {
        self.native_battle_camera_epoch
    }
    pub fn acknowledge_native_battle_camera(&mut self) {
        if self.native_battle_camera_opened.is_some() {
            self.native_battle_camera_opened = Some(self.draft.game.battle_camera_homing);
        }
    }
    pub fn native_battle_camera_changed(&self) -> bool {
        self.native_battle_camera_opened
            .is_some_and(|opened| self.draft.game.battle_camera_homing != opened)
    }
    pub fn native_vibration_changed(&self) -> bool {
        self.native_vibration_opened
            .is_some_and(|opened| self.draft.game.vibration != opened)
    }
    pub fn dirty(&self) -> bool {
        self.draft != self.baseline
            || self
                .touched
                .iter()
                .any(|id| !setting_equal(*id, &self.draft, &self.configured_baseline))
    }
    pub fn mark_edited(&mut self, id: SettingId) {
        if id == SettingId::Fullscreen
            && self.display_confirmation.is_none()
            && self.display_edit_checkpoint.is_none()
        {
            self.display_edit_checkpoint = Some(self.touched.clone());
        }
        self.touched.insert(id);
        if id == SettingId::AudioOutput {
            synchronize_audio_output(&mut self.draft, &self.baseline);
        }
        self.error.clear();
    }
    pub fn edited_ids(&self) -> Vec<SettingId> {
        SettingId::ALL
            .into_iter()
            .filter(|id| {
                self.touched.contains(id) || !setting_equal(*id, &self.draft, &self.baseline)
            })
            .collect()
    }
    pub fn validate(&self) -> io::Result<()> {
        validate_bundle(&self.draft)
    }
    pub fn caller(&self) -> SettingsCaller {
        self.caller
    }
    pub fn set_blocking_operation(&mut self, reason: Option<String>) {
        self.blocking_operation = reason;
    }
    pub fn needs_close_confirmation(&self) -> bool {
        self.close_confirmation
    }
    pub fn requested_outcome(&self) -> Option<SettingsOutcome> {
        self.pending_outcome
    }
    pub fn display_confirmation(&self) -> Option<&DisplayConfirmation> {
        self.display_confirmation.as_ref()
    }

    pub fn request_close(&mut self, intent: CloseIntent) -> CloseRequest {
        if self.close_confirmation {
            return CloseRequest::Blocked(
                "Choose Save Changes, Discard Changes, or Keep Editing before ending settings."
                    .into(),
            );
        }
        if let Some(reason) = &self.blocking_operation {
            return CloseRequest::Blocked(reason.clone());
        }
        if self.display_confirmation.is_some() {
            return CloseRequest::Blocked(
                "Keep or revert the display change before closing settings.".into(),
            );
        }
        let outcome = match (self.caller, intent) {
            (SettingsCaller::NewGame, CloseIntent::End) => SettingsOutcome::StartNewGame,
            (SettingsCaller::NewGame, CloseIntent::Back) => SettingsOutcome::ReturnToTitle,
            _ => SettingsOutcome::ReturnToCaller,
        };
        self.pending_outcome = Some(outcome);
        if !self.dirty() {
            return CloseRequest::Finish(outcome);
        }
        // r_InitialSetting applies each choice on Confirm and reverts nothing
        // on Cancel, so Back keeps the edits like End.
        CloseRequest::Save(outcome)
    }

    pub fn choose_close(&mut self, choice: CloseChoice) -> CloseRequest {
        let Some(outcome) = self.pending_outcome else {
            return CloseRequest::Stay;
        };
        match choice {
            CloseChoice::Save => {
                self.close_confirmation = false;
                CloseRequest::Save(outcome)
            }
            CloseChoice::Discard => {
                self.close_confirmation = false;
                CloseRequest::Discard(outcome)
            }
            CloseChoice::KeepEditing => {
                self.close_confirmation = false;
                self.pending_outcome = None;
                CloseRequest::Stay
            }
        }
    }

    pub fn confirm_display(&mut self) {
        self.display_confirmation = None;
        self.display_edit_checkpoint = None;
    }

    /// The presentation asks for confirmation before invoking a reset.
    pub fn reset_tab(&mut self, tab: SettingsTab) {
        let defaults = SettingsBundle::default();
        for id in SettingId::ALL.into_iter().filter(|id| id.tab() == tab) {
            if matches!(id, SettingId::ControlBindings | SettingId::ControllerDevice) {
                continue;
            }
            copy_setting(id, &defaults, &mut self.draft);
            self.mark_edited(id);
        }
        if tab == SettingsTab::Controls {
            self.draft.game.restore_controls_defaults(&[]);
            self.touched.insert(SettingId::ControlBindings);
        }
        self.error.clear();
    }

    pub fn reset_all(&mut self) {
        if self.display_edit_checkpoint.is_none() {
            self.display_edit_checkpoint = Some(self.touched.clone());
        }
        let revision = self.draft.game.binding_revision.wrapping_add(1);
        self.draft = SettingsBundle::default();
        self.draft.game.binding_revision = revision;
        self.touched.extend(SettingId::ALL);
        self.error.clear();
    }
}

/// Hosts preflight before storage changes and can restore the prior effective
/// state after a partly applied effect. Drawing never invokes these effects.
pub(crate) trait SettingsEffects {
    fn preflight(
        &mut self,
        _previous: &SettingsBundle,
        _target: &SettingsBundle,
    ) -> io::Result<()> {
        Ok(())
    }
    fn apply(&mut self, target: &SettingsBundle) -> io::Result<()>;
    fn rollback(&mut self, previous: &SettingsBundle) -> io::Result<()> {
        self.apply(previous)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SettingsError {
    pub operation: &'static str,
    pub reason: String,
    pub recovery_error: Option<String>,
    pub configured_is_known: bool,
    pub effective_is_known: bool,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {}", self.operation, self.reason)?;
        if let Some(recovery) = &self.recovery_error {
            write!(
                f,
                "; recovery also failed: {recovery}. Configured state: {}. Effective state: {}.",
                if self.configured_is_known {
                    "previous preferences retained or restored"
                } else {
                    "unknown; the recovery journal is retained"
                },
                if self.effective_is_known {
                    "previous effective snapshot restored"
                } else {
                    "unknown; host rollback failed"
                }
            )?;
        }
        Ok(())
    }
}
impl std::error::Error for SettingsError {}

#[derive(Clone, Debug)]
struct SourceSettingsContext {
    path: PathBuf,
    build: lycoris_core::GameBuild,
    attached: bool,
}

pub(crate) struct SettingsService {
    dir: Option<PathBuf>,
    persisted: SettingsBundle,
    effective: SettingsBundle,
    overrides: SettingsOverrides,
    source_context: Option<SourceSettingsContext>,
    capabilities: BTreeMap<SettingId, SettingCapability>,
    pending_restart: BTreeSet<SettingId>,
    pub status: String,
    pub effective_is_known: bool,
    pub persisted_is_known: bool,
}

impl SettingsService {
    pub fn load(overrides: SettingsOverrides) -> Self {
        Self::load_from_dir(config::config_dir(), overrides)
    }

    pub fn load_from_dir(dir: Option<PathBuf>, overrides: SettingsOverrides) -> Self {
        let (mut persisted, status, recovered) = match &dir {
            Some(dir) => match read_preferences_recovered(dir) {
                Ok((bundle, notes)) => (bundle, notes.join("; "), true),
                Err(error) => (
                    SettingsBundle::default(),
                    format!("settings could not be recovered: {error}"),
                    false,
                ),
            },
            None => (
                SettingsBundle::default(),
                "No configuration directory is available; settings are session-only.".into(),
                true,
            ),
        };
        persisted.app.attach_storage(dir.as_deref());
        let mut service = Self::from_settings(persisted.game, persisted.app, overrides);
        service.dir = dir;
        service.status = status;
        service.persisted_is_known = recovered;
        service
    }

    pub fn from_settings(
        mut game: GameSettings,
        mut app: AppSettings,
        overrides: SettingsOverrides,
    ) -> Self {
        // This factory receives an already migrated logical output choice.
        app.audio.device = game.audio_device.clone();
        game.audio_device = app.audio.device.clone();
        let persisted = SettingsBundle { game, app };
        let mut effective = persisted.clone();
        overrides.apply(&mut effective);
        let capabilities = SettingId::ALL
            .into_iter()
            .map(|id| (id, default_capability(id)))
            .collect();
        Self {
            dir: None,
            persisted,
            effective,
            overrides,
            source_context: None,
            capabilities,
            pending_restart: BTreeSet::new(),
            status: String::new(),
            effective_is_known: true,
            persisted_is_known: true,
        }
    }
    pub fn persisted(&self) -> &SettingsBundle {
        &self.persisted
    }
    pub fn effective(&self) -> &SettingsBundle {
        &self.effective
    }
    pub fn configured(&self) -> SettingsBundle {
        let mut requested = self.persisted.clone();
        self.overrides.apply(&mut requested);
        self.constrain_source(&mut requested);
        requested
    }

    pub fn source_matches(&self, path: &Path, build: lycoris_core::GameBuild) -> bool {
        self.source_context.as_ref().is_some_and(|source| {
            source.attached && source.build == build && same_source_path(&source.path, path)
        })
    }

    pub fn detach_source(&mut self) {
        if let Some(source) = &mut self.source_context {
            source.attached = false;
        }
        self.effective.app.message_font.mode = self.configured().app.message_font.mode;
        self.refresh_pending_restart();
    }

    fn constrain_source(&self, requested: &mut SettingsBundle) {
        if self
            .source_context
            .as_ref()
            .is_some_and(|source| source.attached && source.build == lycoris_core::GameBuild::Japan)
        {
            requested.app.message_font.mode = lycoris_render::font_glyphs::MessageFont::GameGlyphs;
        }
    }

    /// Called only after an accepted source was identified, before its first
    /// session is prepared. Ordinary same-source fallback retains preferences.
    pub fn normalize_for_source(
        &mut self,
        active: &Path,
        build: lycoris_core::GameBuild,
        alternate: Option<&crate::audio_language::ValidatedAudioSource>,
    ) -> Result<Vec<SettingId>, SettingsError> {
        use crate::audio_language::AudioLanguage;
        let active_path = fs::canonicalize(active).unwrap_or_else(|_| active.to_owned());
        let language = AudioLanguage::from_build(build);
        let region_changed = self
            .source_context
            .as_ref()
            .is_some_and(|previous| AudioLanguage::from_build(previous.build) != language);
        let mut requested = self.configured();
        let self_alternate = requested
            .app
            .audio
            .alternate_voice_source
            .as_deref()
            .is_some_and(|path| same_source_path(path, &active_path));
        let valid_opposite = alternate.is_some_and(|source| {
            source.coverage.complete()
                && Some(source.language) != language
                && requested
                    .app
                    .audio
                    .alternate_voice_source
                    .as_deref()
                    .is_some_and(|path| same_source_path(path, &source.path))
                && !same_source_path(&source.path, &active_path)
        });
        let mut changed = Vec::new();
        if self_alternate {
            requested.app.audio.alternate_voice_source = None;
            changed.push(SettingId::AlternateAudioSource);
        }
        if (self_alternate || (region_changed && !valid_opposite))
            && requested.app.audio.primary_language.is_some()
        {
            requested.app.audio.primary_language = None;
            changed.push(SettingId::AudioLanguage);
        }
        if !changed.is_empty() {
            self.persist_owned(&requested, &changed, "source settings")?;
        }
        self.source_context = Some(SourceSettingsContext {
            path: active_path,
            build,
            attached: true,
        });
        let configured = self.configured();
        self.effective.app.message_font.mode = configured.app.message_font.mode;
        self.effective.app.audio.alternate_voice_source =
            configured.app.audio.alternate_voice_source;
        // Before a new output is prepared, the new active game is the known
        // route. Preparation then reports any validated opposite route.
        self.effective.app.audio.primary_language = language;
        self.refresh_pending_restart();
        Ok(changed)
    }

    pub fn initialize_connected_controller(
        &mut self,
        devices: &[ControllerDeviceView],
    ) -> Result<bool, SettingsError> {
        if devices.is_empty() {
            return Ok(false);
        }
        let mut storage_is_known = self.persisted_is_known;
        let result = if let Some(dir) = self.dir.as_deref() {
            with_preferences_lock(dir, true, || {
                recover_locked(dir)?;
                let (mut latest, _) = read_preferences(dir)?;
                storage_is_known = true;
                if latest.game.initialize_connected_controller(devices) {
                    validate_bundle(&latest)?;
                    persist_bundle_locked(dir, &latest)?;
                }
                Ok(latest)
            })
        } else {
            let mut latest = self.persisted.clone();
            latest.game.initialize_connected_controller(devices);
            validate_bundle(&latest).map(|()| latest)
        };
        let mut latest = result.map_err(|error| {
            self.owned_error("controller initialization", error, storage_is_known)
        })?;
        let owned = [SettingId::ControllerDevice, SettingId::ControlBindings];
        let changed = owned
            .iter()
            .any(|id| !setting_equal(*id, &latest, &self.effective));
        for id in owned {
            copy_setting(id, &latest, &mut self.effective);
        }
        latest.app.attach_storage(self.dir.as_deref());
        self.persisted = latest;
        self.persisted_is_known = true;
        self.refresh_pending_restart();
        Ok(changed)
    }

    /// Persist a hot-plug switch outside Settings (see
    /// `GameSettings::follow_connected_controller`).
    pub fn follow_connected_controller(
        &mut self,
        device: &ControllerDeviceView,
    ) -> Result<bool, SettingsError> {
        let mut storage_is_known = self.persisted_is_known;
        let result = if let Some(dir) = self.dir.as_deref() {
            with_preferences_lock(dir, true, || {
                recover_locked(dir)?;
                let (mut latest, _) = read_preferences(dir)?;
                storage_is_known = true;
                if latest.game.follow_connected_controller(device) {
                    validate_bundle(&latest)?;
                    persist_bundle_locked(dir, &latest)?;
                }
                Ok(latest)
            })
        } else {
            let mut latest = self.persisted.clone();
            latest.game.follow_connected_controller(device);
            validate_bundle(&latest).map(|()| latest)
        };
        let mut latest = result
            .map_err(|error| self.owned_error("controller hot-plug", error, storage_is_known))?;
        let owned = [SettingId::ControllerDevice, SettingId::ControlBindings];
        let changed = owned
            .iter()
            .any(|id| !setting_equal(*id, &latest, &self.effective));
        for id in owned {
            copy_setting(id, &latest, &mut self.effective);
        }
        latest.app.attach_storage(self.dir.as_deref());
        self.persisted = latest;
        self.persisted_is_known = true;
        self.refresh_pending_restart();
        Ok(changed)
    }

    pub fn initialize_connected_controller_in_session(
        &mut self,
        session: &mut SettingsSession,
        devices: &[ControllerDeviceView],
    ) -> Result<bool, SettingsError> {
        let owned = [SettingId::ControllerDevice, SettingId::ControlBindings];
        let defaults = SettingsBundle::default();
        if owned.iter().any(|id| session.touched.contains(id))
            || [
                &session.baseline,
                &session.draft,
                &session.configured_baseline,
                &session.opened_effective,
            ]
            .into_iter()
            .any(|bundle| {
                owned
                    .iter()
                    .any(|id| !setting_equal(*id, bundle, &defaults))
            })
        {
            return Ok(false);
        }
        if !self.initialize_connected_controller(devices)? {
            return Ok(false);
        }
        for id in owned {
            copy_setting(id, &self.effective, &mut session.draft);
            copy_setting(id, &self.effective, &mut session.baseline);
            copy_setting(id, &self.effective, &mut session.opened_effective);
            copy_setting(id, &self.persisted, &mut session.configured_baseline);
        }
        Ok(true)
    }

    fn persist_owned(
        &mut self,
        requested: &SettingsBundle,
        owned: &[SettingId],
        operation: &'static str,
    ) -> Result<(), SettingsError> {
        let mut storage_is_known = self.persisted_is_known;
        let result = if let Some(dir) = self.dir.as_deref() {
            with_preferences_lock(dir, true, || {
                recover_locked(dir)?;
                let (mut latest, _) = read_preferences(dir)?;
                storage_is_known = true;
                for id in owned {
                    copy_setting(*id, requested, &mut latest);
                }
                validate_bundle(&latest)?;
                persist_bundle_locked(dir, &latest)?;
                Ok(latest)
            })
        } else {
            let mut latest = self.persisted.clone();
            for id in owned {
                copy_setting(*id, requested, &mut latest);
            }
            validate_bundle(&latest).map(|()| latest)
        };
        match result {
            Ok(mut persisted) => {
                persisted.app.attach_storage(self.dir.as_deref());
                self.persisted = persisted;
                self.persisted_is_known = true;
                Ok(())
            }
            Err(error) => Err(self.owned_error(operation, error, storage_is_known)),
        }
    }

    fn owned_error(
        &mut self,
        operation: &'static str,
        error: io::Error,
        storage_is_known: bool,
    ) -> SettingsError {
        self.persisted_is_known = storage_is_known && !storage_recovery_failed(&error);
        let recovery_error = error
            .get_ref()
            .and_then(|error| error.downcast_ref::<RecoveryFailure>())
            .map(|_| error.to_string());
        SettingsError {
            operation,
            reason: error.to_string(),
            recovery_error,
            configured_is_known: self.persisted_is_known,
            effective_is_known: self.effective_is_known,
        }
    }
    pub fn pending_restart(&self) -> Vec<SettingId> {
        self.pending_restart.iter().copied().collect()
    }
    pub fn capability(&self, id: SettingId) -> SettingCapability {
        self.capabilities
            .get(&id)
            .cloned()
            .unwrap_or_else(|| default_capability(id))
    }
    pub fn set_capability(&mut self, id: SettingId, capability: SettingCapability) {
        self.capabilities.insert(id, capability);
    }
    pub fn inventory(&self) -> Vec<SettingInventoryEntry> {
        SettingId::ALL
            .into_iter()
            .map(|id| inventory_entry(id, self.capability(id)))
            .collect()
    }

    pub fn begin_session(&self, caller: SettingsCaller) -> SettingsSession {
        // Pending restart preferences stay visible even though the active
        // output/language still uses the previous effective choice.
        let mut draft = self.effective.clone();
        let configured = self.configured();
        for id in SettingId::ALL {
            // Audio Language applies live, but effective holds the resolved
            // language; the draft keeps the stored preference so "game
            // language" (None) is not saved back as a fixed language.
            if self.capability(id).support != SettingSupport::Live || id == SettingId::AudioLanguage
            {
                copy_setting(id, &configured, &mut draft);
            }
        }
        SettingsSession {
            baseline: draft.clone(),
            draft,
            configured_baseline: self.persisted.clone(),
            opened_effective: self.effective.clone(),
            native_battle_camera_opened: None,
            native_battle_camera_epoch: None,
            native_vibration_opened: None,
            touched: BTreeSet::new(),
            caller,
            pending_outcome: None,
            close_confirmation: false,
            blocking_operation: None,
            display_confirmation: None,
            display_edit_checkpoint: None,
            error: String::new(),
        }
    }

    pub fn preview(
        &mut self,
        session: &mut SettingsSession,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        session
            .validate()
            .map_err(|error| record_error(self, session, "validation", error, None))?;
        let target = self.live_target(&session.draft, &self.effective);
        let previous = self.effective.clone();
        effects
            .preflight(&previous, &target)
            .map_err(|error| record_error(self, session, "preview preflight", error, None))?;
        if let Err(error) = effects.apply(&target) {
            let recovery = effects
                .rollback(&previous)
                .err()
                .map(|error| error.to_string());
            self.effective_is_known = recovery.is_none();
            return Err(record_error(self, session, "preview", error, recovery));
        }
        self.effective = target;
        self.effective_is_known = true;
        if session.display_confirmation.is_none() {
            // An ordinary accepted preview has no countdown to roll back.
            // preview_display already captured its checkpoint before calling
            // this method, so a later fullscreen edit can start a new one.
            session.display_edit_checkpoint = None;
        }
        Ok(())
    }

    pub fn preview_display(
        &mut self,
        session: &mut SettingsSession,
        duration: Duration,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        let confirmation = DisplayConfirmation {
            deadline: Instant::now() + duration,
            previous_effective: (
                self.effective.game.aspect_ratio,
                self.effective.game.fullscreen,
            ),
            previous_draft: (
                self.effective.game.aspect_ratio,
                self.effective.game.fullscreen,
            ),
            previous_touched: session
                .display_edit_checkpoint
                .clone()
                .unwrap_or_else(|| session.touched.clone()),
        };
        // A second adjustment in the countdown keeps the first working state.
        let previous = session.display_confirmation.clone().unwrap_or(confirmation);
        self.preview(session, effects)?;
        session.display_confirmation = Some(previous);
        Ok(())
    }

    pub fn revert_display(
        &mut self,
        session: &mut SettingsSession,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        let Some(confirmation) = session.display_confirmation.clone() else {
            return Ok(());
        };
        let mut target = self.effective.clone();
        (target.game.aspect_ratio, target.game.fullscreen) = confirmation.previous_effective;
        if let Err(error) = effects.rollback(&target) {
            self.effective_is_known = false;
            let recovery = Some(error.to_string());
            return Err(record_error(
                self,
                session,
                "display recovery",
                error,
                recovery,
            ));
        }
        self.effective = target;
        self.effective_is_known = true;
        (
            session.draft.game.aspect_ratio,
            session.draft.game.fullscreen,
        ) = confirmation.previous_draft;
        for id in [SettingId::AspectRatio, SettingId::Fullscreen] {
            if confirmation.previous_touched.contains(&id) {
                session.touched.insert(id);
            } else {
                session.touched.remove(&id);
            }
        }
        session.display_confirmation = None;
        session.display_edit_checkpoint = None;
        Ok(())
    }

    pub fn expire_display(
        &mut self,
        session: &mut SettingsSession,
        now: Instant,
        effects: &mut impl SettingsEffects,
    ) -> Result<bool, SettingsError> {
        if session
            .display_confirmation
            .as_ref()
            .is_some_and(|confirmation| confirmation.remaining(now).is_zero())
        {
            self.revert_display(session, effects)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn discard(
        &mut self,
        session: &mut SettingsSession,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        let target = session.opened_effective.clone();
        let effect_recovery = effects.rollback(&target).err();
        self.effective_is_known = effect_recovery.is_none();
        if self.effective_is_known {
            self.effective = target;
        }
        let storage_recovery = self
            .dir
            .as_deref()
            .and_then(|dir| recover_preferences(dir).err());
        if storage_recovery.is_some() {
            self.persisted_is_known = false;
        }
        if let Some(error) = effect_recovery.or(storage_recovery) {
            let mut result = record_error(
                self,
                session,
                "discard recovery",
                error,
                Some("The menu remains open until recovery succeeds.".into()),
            );
            result.configured_is_known = self.persisted_is_known;
            result.effective_is_known = self.effective_is_known;
            session.error = result.to_string();
            return Err(result);
        }
        if !self.persisted_is_known {
            self.refresh_persisted().map_err(|error| {
                record_error(self, session, "discard storage recovery", error, None)
            })?;
        }
        session.draft = session.baseline.clone();
        session.touched.clear();
        session.display_confirmation = None;
        session.display_edit_checkpoint = None;
        session.error.clear();
        Ok(())
    }

    pub fn save(
        &mut self,
        session: &mut SettingsSession,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        if let Some(reason) = &session.blocking_operation {
            return Err(record_error(
                self,
                session,
                "save",
                io::Error::other(reason.clone()),
                None,
            ));
        }
        if session.display_confirmation.is_some() {
            return Err(record_error(
                self,
                session,
                "save",
                io::Error::other("Keep or revert the display change first."),
                None,
            ));
        }
        synchronize_audio_output(&mut session.draft, &session.baseline);
        if let Err(error) = session.validate() {
            let recovery = effects
                .rollback(&session.opened_effective)
                .err()
                .map(|error| error.to_string());
            self.effective_is_known = recovery.is_none();
            if self.effective_is_known {
                self.effective = session.opened_effective.clone();
            }
            return Err(record_error(self, session, "validation", error, recovery));
        }
        let edited = session.edited_ids();
        let previous_effective = session.opened_effective.clone();
        let dir = self.dir.clone();
        let mut storage_is_known = self.persisted_is_known;
        let result = if let Some(dir) = dir {
            with_preferences_lock(&dir, true, || {
                recover_locked(&dir)?;
                let (mut configured, _) = read_preferences(&dir)?;
                storage_is_known = true;
                for id in &edited {
                    copy_setting(*id, &session.draft, &mut configured);
                }
                let mut overrides = self.overrides.clone();
                for id in &edited {
                    overrides.clear(*id);
                }
                let mut requested = configured.clone();
                overrides.apply(&mut requested);
                self.constrain_source(&mut requested);
                let target = self.live_target(&requested, &self.effective);
                effects.preflight(&self.effective, &requested)?;
                validate_bundle(&configured)?;
                let transaction = Transaction::stage(&dir, &configured)?;
                if let Err(error) = transaction.install() {
                    let storage_recovery = transaction.rollback().err();
                    return Err(io_error_with_recovery(error, storage_recovery, None));
                }
                if let Err(error) = effects.apply(&target) {
                    let storage_recovery = transaction.rollback().err();
                    return Err(io_error_with_recovery(error, storage_recovery, None));
                }
                if let Err(error) = transaction.commit() {
                    let storage_recovery = transaction.rollback().err();
                    return Err(io_error_with_recovery(error, storage_recovery, None));
                }
                Ok((configured, target, overrides))
            })
        } else {
            let mut configured = self.persisted.clone();
            for id in &edited {
                copy_setting(*id, &session.draft, &mut configured);
            }
            let mut overrides = self.overrides.clone();
            for id in &edited {
                overrides.clear(*id);
            }
            let mut requested = configured.clone();
            overrides.apply(&mut requested);
            self.constrain_source(&mut requested);
            let target = self.live_target(&requested, &self.effective);
            effects
                .preflight(&self.effective, &requested)
                .and_then(|()| effects.apply(&target))
                .map(|()| (configured, target, overrides))
        };
        let (mut configured, target, overrides) = match result {
            Ok(result) => result,
            Err(error) => {
                let effect_recovery = effects.rollback(&previous_effective).err();
                self.effective_is_known = effect_recovery.is_none();
                self.persisted_is_known = storage_is_known && !storage_recovery_failed(&error);
                let error = io_error_with_recovery(error, None, effect_recovery);
                let text = error.to_string();
                let recovery_error = error
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<RecoveryFailure>())
                    .map(|_| text.clone());
                if self.effective_is_known {
                    self.effective = previous_effective;
                }
                let mut result = record_error(self, session, "save", error, recovery_error);
                result.configured_is_known = self.persisted_is_known;
                result.effective_is_known = self.effective_is_known;
                session.error = result.to_string();
                return Err(result);
            }
        };
        configured.app.attach_storage(self.dir.as_deref());
        self.persisted = configured;
        self.effective = target;
        self.overrides = overrides;
        self.refresh_pending_restart();
        self.effective_is_known = true;
        self.persisted_is_known = true;
        self.status = if self.dir.is_some() {
            "Settings saved.".into()
        } else {
            "Settings applied for this session; no configuration directory is available.".into()
        };
        session.baseline = session.draft.clone();
        session.configured_baseline = self.persisted.clone();
        session.opened_effective = self.effective.clone();
        session.touched.clear();
        session.display_edit_checkpoint = None;
        session.error.clear();
        Ok(())
    }

    fn live_target(&self, requested: &SettingsBundle, previous: &SettingsBundle) -> SettingsBundle {
        let mut target = previous.clone();
        for id in SettingId::ALL {
            if self.capability(id).support == SettingSupport::Live {
                copy_setting(id, requested, &mut target);
            }
        }
        self.constrain_source(&mut target);
        target
    }

    /// Retain a missing configured endpoint while the host uses its default.
    pub fn set_effective_audio_device(&mut self, device: Option<String>) {
        self.effective.game.audio_device = device.clone();
        self.effective.app.audio.device = device;
        self.refresh_pending_restart();
    }

    /// The application fullscreen shortcut is an explicit session override.
    /// The host changes the window first; a menu edit can later save it.
    pub fn set_session_fullscreen(&mut self, fullscreen: bool) {
        self.overrides.fullscreen = Some(fullscreen);
        self.effective.game.fullscreen = fullscreen;
    }

    pub fn set_effective_primary_language(
        &mut self,
        language: Option<crate::audio_language::AudioLanguage>,
    ) {
        self.effective.app.audio.primary_language = language;
        self.refresh_pending_restart();
    }

    fn refresh_pending_restart(&mut self) {
        let desired = self.configured();
        self.pending_restart = SettingId::ALL
            .into_iter()
            .filter(|id| {
                self.capability(*id).support == SettingSupport::NextBoot
                    && !(*id == SettingId::AudioLanguage
                        && desired.app.audio.primary_language.is_none())
                    && !setting_equal(*id, &desired, &self.effective)
            })
            .collect();
    }

    /// Refresh after a source-only host adapter wrote the legacy store. Live
    /// state and explicit CLI choices remain owned by the active session.
    pub fn refresh_persisted(&mut self) -> io::Result<()> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let (mut persisted, notes) = read_preferences_recovered(dir)?;
        persisted.app.attach_storage(Some(dir));
        self.persisted = persisted;
        self.refresh_pending_restart();
        self.status = notes.join("; ");
        self.persisted_is_known = true;
        Ok(())
    }

    /// Called at a new playback/session boundary, before its resources are
    /// prepared. The host applies this snapshot and reports any fallback.
    pub fn promote_pending(&mut self) -> &SettingsBundle {
        self.effective = self.session_target();
        self.refresh_pending_restart();
        self.effective_is_known = true;
        &self.effective
    }

    /// What a new session boundary can apply. Anti-aliasing is the window
    /// surface's sample count, fixed until the next launch, so it stays
    /// pending rather than being reported as applied.
    fn session_target(&self) -> SettingsBundle {
        let mut requested = self.configured();
        requested.app.anti_aliasing = self.effective.app.anti_aliasing;
        requested.app.resolution = self.effective.app.resolution;
        requested
    }

    pub fn promote_pending_with_effects(
        &mut self,
        effects: &mut impl SettingsEffects,
    ) -> Result<(), SettingsError> {
        let requested = self.session_target();
        let previous = self.effective.clone();
        if let Err(error) = effects
            .preflight(&previous, &requested)
            .and_then(|()| effects.apply(&requested))
        {
            let recovery = effects
                .rollback(&previous)
                .err()
                .map(|error| error.to_string());
            self.effective_is_known = recovery.is_none();
            return Err(SettingsError {
                operation: "session settings",
                reason: error.to_string(),
                recovery_error: recovery,
                configured_is_known: self.persisted_is_known,
                effective_is_known: self.effective_is_known,
            });
        }
        self.effective = requested;
        self.refresh_pending_restart();
        self.effective_is_known = true;
        Ok(())
    }
}

fn record_error(
    service: &SettingsService,
    session: &mut SettingsSession,
    operation: &'static str,
    error: io::Error,
    recovery_error: Option<String>,
) -> SettingsError {
    let result = SettingsError {
        operation,
        reason: error.to_string(),
        configured_is_known: service.persisted_is_known,
        effective_is_known: service.effective_is_known,
        recovery_error,
    };
    session.error = result.to_string();
    result
}

fn io_error_with_recovery(
    error: io::Error,
    storage: Option<io::Error>,
    effects: Option<io::Error>,
) -> io::Error {
    if storage.is_none() && effects.is_none() {
        error
    } else {
        io::Error::other(RecoveryFailure {
            source: error,
            storage,
            effects,
        })
    }
}

#[derive(Debug)]
struct RecoveryFailure {
    source: io::Error,
    storage: Option<io::Error>,
    effects: Option<io::Error>,
}

impl fmt::Display for RecoveryFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}; recovery failed (", self.source)?;
        if let Some(error) = &self.storage {
            write!(formatter, "storage: {error}")?;
        }
        if let Some(error) = &self.effects {
            if self.storage.is_some() {
                write!(formatter, "; ")?;
            }
            write!(formatter, "effects: {error}")?;
        }
        write!(formatter, ")")
    }
}
impl std::error::Error for RecoveryFailure {}

fn storage_recovery_failed(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|error| error.downcast_ref::<RecoveryFailure>())
        .is_some_and(|failure| {
            failure.storage.is_some() || storage_recovery_failed(&failure.source)
        })
}

fn synchronize_audio_output(bundle: &mut SettingsBundle, baseline: &SettingsBundle) {
    if bundle.game.audio_device != baseline.game.audio_device {
        bundle.app.audio.device = bundle.game.audio_device.clone();
    } else {
        bundle.game.audio_device = bundle.app.audio.device.clone();
    }
}

fn setting_equal(id: SettingId, first: &SettingsBundle, second: &SettingsBundle) -> bool {
    let mut projected = first.clone();
    copy_setting(id, second, &mut projected);
    projected == *first
}

fn same_source_path(first: &Path, second: &Path) -> bool {
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    canonical(first) == canonical(second)
}

fn copy_setting(id: SettingId, source: &SettingsBundle, target: &mut SettingsBundle) {
    match id {
        SettingId::AspectRatio => target.game.aspect_ratio = source.game.aspect_ratio,
        SettingId::Fullscreen => {
            target.game.fullscreen = source.game.fullscreen;
            target.game.exclusive_fullscreen = source.game.exclusive_fullscreen;
        }
        SettingId::TextureFilter => target.app.texture_filter = source.app.texture_filter,
        SettingId::TextureSampling => target.app.texture_filtering = source.app.texture_filtering,
        SettingId::DepthOfField => target.app.depth_of_field = source.app.depth_of_field,
        SettingId::BlackBars => target.app.black_bars = source.app.black_bars,
        SettingId::AntiAliasing => target.app.anti_aliasing = source.app.anti_aliasing,
        SettingId::Resolution => target.app.resolution = source.app.resolution,
        SettingId::AudioEnabled => target.app.audio.enabled = source.app.audio.enabled,
        SettingId::AudioMute => target.app.audio.mute = source.app.audio.mute,
        SettingId::AudioVolume => {
            // Master and the three bus volumes are one Volume window.
            target.app.audio.volume = source.app.audio.volume;
            target.app.audio.music_volume = source.app.audio.music_volume;
            target.app.audio.effects_volume = source.app.audio.effects_volume;
            target.app.audio.voice_volume = source.app.audio.voice_volume;
        }
        SettingId::AudioOutput => {
            target.game.audio_device = source.game.audio_device.clone();
            target.app.audio.device = source.app.audio.device.clone();
        }
        SettingId::AudioOutputMode => target.app.audio.output_mode = source.app.audio.output_mode,
        SettingId::SpeakerAngles => {
            target.app.audio.speaker_angles = source.app.audio.speaker_angles
        }
        SettingId::AudioLanguage => {
            target.app.audio.primary_language = source.app.audio.primary_language
        }
        SettingId::AlternateAudioSource => {
            target.app.audio.alternate_voice_source =
                source.app.audio.alternate_voice_source.clone()
        }
        SettingId::ControllerDevice => {
            target.game.selected_device = source.game.selected_device.clone();
            target.game.controls_initialized = source.game.controls_initialized;
        }
        SettingId::ControlBindings => {
            target.game.controls_initialized = source.game.controls_initialized;
            target.game.binding_version = source.game.binding_version;
            target.game.binding_revision = source.game.binding_revision;
            target.game.keyboard_actions = source.game.keyboard_actions.clone();
            target.game.keyboard_mode = source.game.keyboard_mode;
            target.game.keyboard_base = source.game.keyboard_base.clone();
            target.game.profiles = source.game.profiles.clone();
        }
        SettingId::DialogueMode => target.app.dialogue_mode = source.app.dialogue_mode,
        SettingId::MessageFont => target.app.message_font.mode = source.app.message_font.mode,
        SettingId::MessageFontCut => target.app.message_font.cut = source.app.message_font.cut,
        SettingId::MessageFontScale => {
            target.app.message_font.cell_scale = source.app.message_font.cell_scale
        }
        SettingId::MessageFontPath => {
            target.app.message_font.path = source.app.message_font.path.clone()
        }
        SettingId::RememberGameSource => {
            target.game.remember_boot_source = source.game.remember_boot_source
        }
        SettingId::BootSource => target.game.boot_source = source.game.boot_source.clone(),
        SettingId::SecondVoiceSource => {
            target.app.audio.voice_source_2 = source.app.audio.voice_source_2.clone()
        }
        SettingId::SecondAudioOutput => {
            target.app.audio.device_2 = source.app.audio.device_2.clone()
        }
        SettingId::DualVoiceWait => {
            target.app.audio.dual_voice_wait = source.app.audio.dual_voice_wait
        }
        SettingId::PreloadTriggerMap => {
            target.app.preload_trigger_map = source.app.preload_trigger_map
        }
        SettingId::Vibration => target.game.vibration = source.game.vibration,
        SettingId::DualSenseFeedback => {
            target.game.dualsense_feedback = source.game.dualsense_feedback;
        }
        SettingId::HapticStrength => target.game.haptic_strength = source.game.haptic_strength,
        SettingId::TouchControls => target.game.touch = source.game.touch,
        SettingId::BattleCamera => {
            target.game.battle_camera_homing = source.game.battle_camera_homing
        }
    }
}

fn default_capability(id: SettingId) -> SettingCapability {
    match id {
        SettingId::AudioOutput => {
            SettingCapability::deferred("The output device changes on the next game boot.")
        }
        SettingId::BootSource | SettingId::RememberGameSource => {
            SettingCapability::deferred("This preference affects future game boots.")
        }
        SettingId::AntiAliasing => SettingCapability::deferred(
            "The picture's sample count is fixed when the renderer starts; this applies the next time the game starts.",
        ),
        SettingId::SecondVoiceSource | SettingId::SecondAudioOutput | SettingId::DualVoiceWait => {
            SettingCapability::deferred(
                "This preference applies when the next game or playback session is prepared.",
            )
        }
        SettingId::PreloadTriggerMap => SettingCapability {
            support: SettingSupport::ViewerOnly,
            reason: "This preference currently affects the cutscene viewer.".into(),
            preview: false,
        },
        SettingId::MessageFont
        | SettingId::MessageFontCut
        | SettingId::MessageFontScale
        | SettingId::MessageFontPath => SettingCapability::deferred(
            "This preference applies when the next playback session is prepared.",
        ),
        SettingId::Vibration => SettingCapability::unsupported(
            "Vibration is set from Camp → Config or New Game setup, as in the original.",
        ),
        SettingId::BattleCamera => SettingCapability::unsupported(
            "Battle Camera is available while a game with native configuration is active.",
        ),
        _ => SettingCapability::live(),
    }
}

fn inventory_entry(id: SettingId, capability: SettingCapability) -> SettingInventoryEntry {
    let (owner, values, default) = match id {
        SettingId::AspectRatio => ("GameSettings.aspect_ratio", "4:3 / 16:9", "16:9"),
        SettingId::Fullscreen => (
            "GameSettings.fullscreen, exclusive_fullscreen",
            "Windowed / Borderless Fullscreen / Fullscreen",
            "Windowed",
        ),
        SettingId::TextureFilter => (
            "AppSettings.texture_filter",
            "Nearest / Bilinear",
            "Bilinear",
        ),
        SettingId::TextureSampling => (
            "AppSettings.texture_filtering",
            "Console / Mipmapped / Anisotropic 2x, 4x, 8x, 16x (Bilinear only)",
            "Console",
        ),
        SettingId::DepthOfField => ("AppSettings.depth_of_field", "On / Off", "On"),
        SettingId::BlackBars => ("AppSettings.black_bars", "Show / Hide", "Show"),
        SettingId::AntiAliasing => (
            "AppSettings.anti_aliasing",
            "Off / FXAA / MSAA 2x, 4x, 8x",
            "MSAA 4x",
        ),
        SettingId::Resolution => (
            "AppSettings.resolution",
            "720p / 1080p / 1440p / 4K",
            "720p",
        ),
        SettingId::AudioEnabled => ("AppSettings.audio.enabled", "On / Off", "On"),
        SettingId::AudioMute => ("AppSettings.audio.mute", "On / Off", "Off"),
        SettingId::AudioVolume => ("AppSettings.audio.volume", "0%..100%", "100%"),
        SettingId::AudioOutput => (
            "GameSettings.audio_device + AppSettings.audio.device (one logical choice)",
            "System default / explicit endpoint",
            "System default",
        ),
        SettingId::AudioOutputMode => (
            "AppSettings.audio.output_mode",
            "Mono / Stereo / Headphones / Dolby Surround",
            "Stereo",
        ),
        SettingId::SpeakerAngles => (
            "AppSettings.audio.speaker_angles",
            "Front 15..75 degrees, rear 95..165 degrees from straight ahead, 5 degree steps",
            "Front 45, rear 130 (SetDefaultSpeakerAngle)",
        ),
        SettingId::AudioLanguage => (
            "AppSettings.audio.primary_language",
            "Active game / English / Japanese",
            "Active game",
        ),
        SettingId::AlternateAudioSource => (
            "AppSettings.audio.alternate_voice_source",
            "Validated user-supplied ISO / extracted folder",
            "None",
        ),
        SettingId::ControllerDevice => (
            "GameSettings.selected_device",
            "Stable controller identity / none",
            "None",
        ),
        SettingId::ControlBindings => (
            "GameSettings.keyboard_mode/base/actions + profiles mode/base/actions/keyboard_overrides/calibration",
            "Simple / Advanced; reported buttons/axes/hats/keys; deadzones 0..95%; direction threshold 5..95%",
            "Simple; keyboard PS2 defaults; recognized controller preset or unmapped; stick 15%, trigger 10%, direction 50%",
        ),
        SettingId::DialogueMode => (
            "AppSettings.dialogue_mode",
            "Voice Only / Voice + Text / Text Only",
            "Voice + Text",
        ),
        SettingId::MessageFont => (
            "AppSettings.message_font.mode",
            "Game glyphs / Tekton Pro (supported English releases)",
            "Original game glyphs",
        ),
        SettingId::MessageFontCut => (
            "AppSettings.message_font.cut",
            "Automatic / one of 17 TektonCut variants; menu exposes installed cuts",
            "Automatic (Bold when installed)",
        ),
        SettingId::MessageFontScale => (
            "AppSettings.message_font.cell_scale",
            "Automatic (0) / 1x / 2x / 4x / 8x",
            "Automatic (2x)",
        ),
        SettingId::MessageFontPath => (
            "AppSettings.message_font.path",
            "Custom font path / automatic",
            "Automatic",
        ),
        SettingId::RememberGameSource => ("GameSettings.remember_boot_source", "On / Off", "On"),
        SettingId::BootSource => (
            "GameSettings.boot_source",
            "User-supplied ISO / extracted folder / none",
            "None",
        ),
        SettingId::SecondVoiceSource => (
            "AppSettings.audio.voice_source_2",
            "ISO / folder / none",
            "None",
        ),
        SettingId::SecondAudioOutput => (
            "AppSettings.audio.device_2",
            "Explicit endpoint / none",
            "None",
        ),
        SettingId::DualVoiceWait => ("AppSettings.audio.dual_voice_wait", "On / Off", "Off"),
        SettingId::PreloadTriggerMap => ("AppSettings.preload_trigger_map", "On / Off", "On"),
        SettingId::DualSenseFeedback => (
            "GameSettings.dualsense_feedback",
            "HD Haptics / Classic Rumble",
            "HD Haptics",
        ),
        SettingId::HapticStrength => (
            "GameSettings.haptic_strength",
            "50% / 75% / 100% / 125% / 150%",
            "100%",
        ),
        SettingId::TouchControls => (
            "GameSettings.touch",
            "Opacity 20-100% / Size 70-140% / Haptics, Left-handed, Button names On or Off",
            "100% / 100% / On / Off / Off",
        ),
        SettingId::Vibration => (
            "No host preference or verified native motor adapter",
            "Unavailable (intended On / Off)",
            "Unavailable; native setting left unchanged",
        ),
        SettingId::BattleCamera => (
            "Native ConfigState byte0 bits6..7",
            "Manual / Homing",
            "Current saved game option",
        ),
    };
    let persistence_mapping = match id {
        SettingId::AspectRatio => "game-settings.json: aspect_ratio",
        SettingId::Fullscreen => "game-settings.json: fullscreen",
        SettingId::ControllerDevice => "game-settings.json: selected_device",
        SettingId::ControlBindings => {
            "game-settings.json: keyboard_mode, keyboard_base, keyboard_actions, profiles; binding_version/revision are metadata"
        }
        SettingId::RememberGameSource => "game-settings.json: remember_boot_source",
        SettingId::BootSource => "game-settings.json: boot_source",
        SettingId::AudioOutput => {
            "game-settings.json: audio_device + settings.txt: audio_device (one transaction)"
        }
        SettingId::TextureFilter => "settings.txt: texture_filter",
        SettingId::TextureSampling => "settings.txt: texture_filtering",
        SettingId::DepthOfField => "settings.txt: depth_of_field",
        SettingId::BlackBars => "settings.txt: black_bars",
        SettingId::AntiAliasing => "settings.txt: anti_aliasing",
        SettingId::Resolution => "settings.txt: resolution",
        SettingId::AudioEnabled => "settings.txt: audio_enabled",
        SettingId::AudioMute => "settings.txt: audio_mute",
        SettingId::AudioVolume => {
            "settings.txt: audio_volume, audio_music_volume, audio_effects_volume, audio_voice_volume"
        }
        SettingId::AudioOutputMode => "settings.txt: audio_output_mode",
        SettingId::SpeakerAngles => "settings.txt: audio_speaker_angles",
        SettingId::AudioLanguage => "settings.txt: audio_primary_language",
        SettingId::AlternateAudioSource => "settings.txt: audio_alternate_voice_source",
        SettingId::DialogueMode => "settings.txt: dialogue_mode",
        SettingId::MessageFont => "settings.txt: message_font",
        SettingId::MessageFontCut => "settings.txt: message_font_cut",
        SettingId::MessageFontScale => "settings.txt: message_font_scale",
        SettingId::MessageFontPath => "settings.txt: message_font_file",
        SettingId::SecondVoiceSource => "settings.txt: audio_voice_source_2",
        SettingId::SecondAudioOutput => "settings.txt: audio_device_2",
        SettingId::DualVoiceWait => "settings.txt: audio_dual_voice_wait",
        SettingId::PreloadTriggerMap => "settings.txt: preload_trigger_map",
        SettingId::Vibration => "None; unavailable row cannot edit/save",
        SettingId::DualSenseFeedback => "game-settings.json: dualsense_feedback",
        SettingId::HapticStrength => "game-settings.json: haptic_strength",
        SettingId::TouchControls => "game-settings.json: touch",
        SettingId::BattleCamera => "Native game configuration and normal save",
    };
    let supported_contexts = match id {
        SettingId::AspectRatio | SettingId::Fullscreen => {
            "Game display/window; all native menu callers"
        }
        SettingId::ControllerDevice | SettingId::ControlBindings => {
            "Game keyboard/controller input; all native menu callers"
        }
        SettingId::MessageFont
        | SettingId::MessageFontCut
        | SettingId::MessageFontScale
        | SettingId::MessageFontPath => {
            "Game/viewer messages in supported English releases; Japanese uses native glyphs"
        }
        SettingId::RememberGameSource | SettingId::BootSource => {
            "Startup chooser/future boot; edits allowed from any native menu caller"
        }
        SettingId::PreloadTriggerMap => "Viewer event launch only; no game-map effect",
        SettingId::AntiAliasing => "Game picture and window surface; read once at startup",
        SettingId::Resolution => "Game picture target; the picture view is rebuilt at a new size",
        SettingId::Vibration => "Unavailable in all contexts",
        SettingId::DualSenseFeedback | SettingId::HapticStrength => {
            "Selected DualSense output; all native menu callers"
        }
        SettingId::BattleCamera => {
            "Available from Camp and F1 in an active game, and from New Game for the new configuration"
        }
        _ => "Game and viewer presentation/playback; all native menu callers",
    };
    let apply_operation = match id {
        SettingId::AspectRatio => {
            "Presenter.display + PlaybackRuntime::set_wide_display; refresh paused picture"
        }
        SettingId::Fullscreen => {
            "Window::set_fullscreen (borderless, or exclusive at the monitor's size)"
        }
        SettingId::TextureFilter => "Presenter::set_texture_filter; refresh paused picture",
        SettingId::TextureSampling => {
            "Presenter::set_texture_filtering; rebuild material sampling and refresh paused picture"
        }
        SettingId::DepthOfField => "Presenter.depth_of_field_enabled; refresh paused picture",
        SettingId::BlackBars => "Presenter.black_bars; refresh paused picture",
        SettingId::AntiAliasing => {
            "Picture sample count (capped to the adapter) and window surface at startup; LYCORIS_MSAA overrides"
        }
        SettingId::Resolution => "Picture target size, live",
        SettingId::AudioEnabled | SettingId::AudioMute | SettingId::AudioVolume => {
            "MediaOutputClient::set_live_settings; output gate/gain preserves playback timeline"
        }
        SettingId::AudioOutput => {
            "Prepare MediaOutputConfig.device at next session; report actual endpoint and retain missing configured choice"
        }
        SettingId::AudioOutputMode => {
            "MediaOutputClient::set_live_settings -> native speaker mode/pan law; authored music/movie stereo retained"
        }
        SettingId::SpeakerAngles => {
            "PlaybackRuntime::set_speaker_angles -> recorded Run boundary -> config+854 angles Calc3DVolume pans between"
        }
        SettingId::AudioLanguage | SettingId::AlternateAudioSource => {
            "Validate source/build/audio assets; resolve_primary_source -> PlaybackRuntime::set_primary_voice_source (recorded Run boundary + audio lane) in a running game, else PlayRequest.primary_voice_source at the next session"
        }
        SettingId::ControllerDevice => {
            "ControllerManager::select_device; clear old-device deliveries and require neutral release"
        }
        SettingId::ControlBindings => {
            "Install GameSettings mapping layers/revision; resolve active contexts, calibration and neutral release before input delivery"
        }
        SettingId::DialogueMode => {
            "PlaybackRuntime::set_dialogue_mode -> native message mode at next Run"
        }
        SettingId::MessageFont
        | SettingId::MessageFontCut
        | SettingId::MessageFontScale
        | SettingId::MessageFontPath => {
            "Preflight GlyphFont and OverlayAssets; Presenter::set_overlay and refresh paused picture"
        }
        SettingId::RememberGameSource | SettingId::BootSource => {
            "Update startup preference metadata; current SourceHandle stays attached"
        }
        SettingId::SecondVoiceSource => {
            "Prepare PlayRequest.voice_source_2 + AudioOptions second voice lane at next session"
        }
        SettingId::SecondAudioOutput => {
            "Prepare MediaOutputConfig.device_2 at next session; absent endpoint renders lane without playback"
        }
        SettingId::DualVoiceWait => {
            "Prepare PlayRequest.dual_voice_wait -> PlaybackPolicy at next session"
        }
        SettingId::PreloadTriggerMap => {
            "Viewer prepares trigger-entry starting map before Play; game always uses native map lifecycle"
        }
        SettingId::Vibration => "None; unsupported operation is disabled",
        SettingId::DualSenseFeedback | SettingId::HapticStrength => {
            "Game::sync_motor_output reselects haptic or rumble output on the next frame"
        }
        SettingId::TouchControls => "The touch overlay draws with the new rows on the next frame",
        SettingId::BattleCamera => {
            "Camp completion or F1 input -> recorded Sync -> ConfigState -> BattleCameraControl"
        }
    };
    let rollback_operation = match id {
        SettingId::AspectRatio | SettingId::Fullscreen => {
            "Reapply prior display on Revert/timeout/Discard/failure; restore last accepted draft checkpoint"
        }
        SettingId::TextureFilter
        | SettingId::TextureSampling
        | SettingId::DepthOfField
        | SettingId::BlackBars => {
            "Reapply opening presenter preferences and refresh paused picture"
        }
        SettingId::AudioEnabled
        | SettingId::AudioMute
        | SettingId::AudioVolume
        | SettingId::AudioOutputMode => {
            "Reapply opening output gates/gain/native speaker mode without advancing playback"
        }
        SettingId::ControllerDevice | SettingId::ControlBindings => {
            "Restore opening device/mapping layers; neutralize delivered input and require release"
        }
        SettingId::DialogueMode => "Queue opening native dialogue mode for next Run",
        SettingId::SpeakerAngles => "Queue opening speaker angles for next Run",
        SettingId::MessageFont
        | SettingId::MessageFontCut
        | SettingId::MessageFontScale
        | SettingId::MessageFontPath => {
            "Reload opening font/overlay snapshot and refresh paused picture"
        }
        SettingId::RememberGameSource | SettingId::BootSource => {
            "Restore opening startup metadata; never detach active source"
        }
        SettingId::Vibration => "None; native state was never changed",
        SettingId::DualSenseFeedback | SettingId::HapticStrength => {
            "Reapply the opening feedback mode and strength on the next frame"
        }
        SettingId::BattleCamera => "Draft discard leaves native configuration unchanged",
        _ => {
            "Discard configured draft; active session stays attached; failed save restores both files and opening effective snapshot"
        }
    };
    let apply_boundary = match capability.support {
        SettingSupport::Unsupported => "Unavailable",
        SettingSupport::ViewerOnly => "Next viewer Play; no game-runtime effect",
        SettingSupport::NextBoot => match id {
            SettingId::RememberGameSource | SettingId::BootSource => {
                "Future startup source selection"
            }
            SettingId::AudioLanguage | SettingId::AlternateAudioSource => {
                "Next fresh game/playback session; development restore retains recorded spoken sources"
            }
            SettingId::AntiAliasing => "Next application launch",
            _ => "Next prepared game/playback session",
        },
        SettingSupport::Live => match id {
            SettingId::RememberGameSource | SettingId::BootSource => {
                "Metadata now; source selection at a future boot"
            }
            SettingId::DialogueMode => {
                "Next native Run while paused; presentation resumes with selected mode"
            }
            _ => "Current menu preview/commit; no game-session restart",
        },
    };
    SettingInventoryEntry {
        id,
        owning_preference: owner,
        allowed_values: values,
        default,
        supported_contexts,
        preview_operation: if capability.support == SettingSupport::Unsupported {
            "None; unavailable row has no editable value"
        } else if capability.preview {
            apply_operation
        } else {
            "No live preview; configured choice remains separate from active effect"
        },
        apply_operation,
        rollback_operation,
        persistence_mapping,
        apply_boundary,
        restart_required: capability.support == SettingSupport::NextBoot,
        capability,
    }
}

fn validate_bundle(bundle: &SettingsBundle) -> io::Result<()> {
    bundle.game.validate()?;
    if !bundle.app.audio.volume.is_finite() || !(0.0..=1.0).contains(&bundle.app.audio.volume) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Master volume must be finite and between 0% and 100%.",
        ));
    }
    let validate_text = |value: &str| -> io::Result<()> {
        if value.len() > 4096 || value.contains(['\n', '\r', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A preference path or device name is too long or contains a line break.",
            ));
        }
        Ok(())
    };
    for value in [
        bundle.app.audio.device.as_deref(),
        bundle.app.audio.device_2.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        validate_text(value)?;
    }
    for path in [
        bundle.game.boot_source.as_deref(),
        bundle.app.audio.voice_source_2.as_deref(),
        bundle.app.audio.alternate_voice_source.as_deref(),
        bundle.app.message_font.path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        validate_text(&path.to_string_lossy())?;
    }
    let game = serde_json::to_vec_pretty(&bundle.game).map_err(io::Error::other)?;
    let app = bundle.app.serialized()?;
    if game.len() as u64 > MAX_GAME_BYTES || app.len() as u64 > MAX_APP_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The settings bundle exceeds its storage budget.",
        ));
    }
    Ok(())
}

/// The legacy viewer writes only fields changed since it loaded. Output is
/// mirrored into the game store in the same recoverable transaction.
pub(crate) fn save_app_changes(settings: &AppSettings, dir: &Path) -> io::Result<AppSettings> {
    with_preferences_lock(dir, true, || {
        recover_locked(dir)?;
        let (mut latest, _) = read_preferences(dir)?;
        let baseline = SettingsBundle {
            game: latest.game.clone(),
            app: settings.storage_baseline(),
        };
        let requested = SettingsBundle {
            game: latest.game.clone(),
            app: settings.clone(),
        };
        let changed = changed_app_ids(&baseline.app, settings);
        for id in SettingId::ALL {
            if id == SettingId::AudioOutput {
                if baseline.app.audio.device != requested.app.audio.device {
                    latest.game.audio_device = requested.app.audio.device.clone();
                    latest.app.audio.device = requested.app.audio.device.clone();
                }
            } else if !setting_equal(id, &baseline, &requested) {
                copy_setting(id, &requested, &mut latest);
            }
        }
        validate_bundle(&latest)?;
        let transaction = Transaction::stage(dir, &latest)?;
        if let Err(error) = transaction.install().and_then(|()| transaction.commit()) {
            return Err(io_error_with_recovery(
                error,
                transaction.rollback().err(),
                None,
            ));
        }
        let remaining: BTreeSet<_> = settings
            .session_override_ids()
            .difference(&changed)
            .copied()
            .collect();
        for id in &remaining {
            copy_setting(*id, &requested, &mut latest);
        }
        latest.app.set_session_override_ids(remaining);
        Ok(latest.app)
    })
}

pub(crate) fn changed_app_ids(
    baseline: &AppSettings,
    requested: &AppSettings,
) -> BTreeSet<SettingId> {
    let baseline = SettingsBundle {
        game: GameSettings::default(),
        app: baseline.clone(),
    };
    let requested = SettingsBundle {
        game: GameSettings::default(),
        app: requested.clone(),
    };
    SettingId::ALL
        .into_iter()
        .filter(|id| !setting_equal(*id, &baseline, &requested))
        .collect()
}

pub(crate) fn load_game_snapshot() -> GameSettings {
    SettingsService::load(SettingsOverrides::default())
        .persisted
        .game
}

/// Compatibility adapter for callers deliberately saving a complete game
/// preference set. Menu editors use the baseline-aware adapter below.
pub(crate) fn save_game_preferences(settings: &GameSettings) -> io::Result<()> {
    let dir = config::config_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "No configuration directory is available",
        )
    })?;
    save_game_changes_in(None, settings, &dir)
}

pub(crate) fn save_game_changes(
    baseline: &GameSettings,
    settings: &GameSettings,
) -> io::Result<()> {
    let dir = config::config_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "No configuration directory is available",
        )
    })?;
    save_game_changes_in(Some(baseline), settings, &dir)
}

fn save_game_changes_in(
    baseline: Option<&GameSettings>,
    settings: &GameSettings,
    dir: &Path,
) -> io::Result<()> {
    with_preferences_lock(dir, true, || {
        recover_locked(dir)?;
        let (mut latest, _) = read_preferences(dir)?;
        let baseline = SettingsBundle {
            game: baseline.cloned().unwrap_or_else(|| latest.game.clone()),
            app: latest.app.clone(),
        };
        let requested = SettingsBundle {
            game: settings.clone(),
            app: latest.app.clone(),
        };
        for id in SettingId::ALL {
            if !setting_equal(id, &baseline, &requested) {
                copy_setting(id, &requested, &mut latest);
            }
        }
        latest.app.audio.device = latest.game.audio_device.clone();
        if !latest.game.remember_boot_source {
            latest.game.boot_source = None;
        }
        persist_bundle_locked(dir, &latest)
    })
}

/// Automatic source remembering owns only startup metadata. In particular it
/// must never serialize session CLI aspect/audio choices into preferences.
pub(crate) fn save_game_boot_source(remember: bool, path: Option<&Path>) -> io::Result<()> {
    let dir = config::config_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "No configuration directory is available",
        )
    })?;
    save_game_boot_source_in(remember, path, &dir)
}

fn save_game_boot_source_in(remember: bool, path: Option<&Path>, dir: &Path) -> io::Result<()> {
    with_preferences_lock(dir, true, || {
        recover_locked(dir)?;
        let (mut latest, _) = read_preferences(dir)?;
        latest.game.remember_boot_source = remember;
        latest.game.boot_source = if remember {
            path.map(Path::to_owned)
        } else {
            None
        };
        persist_bundle_locked(dir, &latest)
    })
}

fn persist_bundle_locked(dir: &Path, bundle: &SettingsBundle) -> io::Result<()> {
    let transaction = Transaction::stage(dir, bundle)?;
    if let Err(error) = transaction.install().and_then(|()| transaction.commit()) {
        return Err(io_error_with_recovery(
            error,
            transaction.rollback().err(),
            None,
        ));
    }
    Ok(())
}

fn read_preferences_recovered(dir: &Path) -> io::Result<(SettingsBundle, Vec<String>)> {
    if !dir.exists() {
        return read_preferences(dir);
    }
    with_preferences_lock(dir, false, || {
        recover_locked(dir)?;
        read_preferences(dir)
    })
}

pub(crate) fn load_app_snapshot(dir: &Path) -> io::Result<AppSettings> {
    let (bundle, notes) = read_preferences_recovered(dir)?;
    if notes
        .iter()
        .any(|note| note.starts_with("Application settings unreadable"))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, notes.join("; ")));
    }
    Ok(bundle.app)
}

fn read_preferences(dir: &Path) -> io::Result<(SettingsBundle, Vec<String>)> {
    read_preferences_paths(&dir.join(GAME_FILE), &dir.join(APP_FILE))
}

fn read_preferences_paths(
    game_path: &Path,
    app_path: &Path,
) -> io::Result<(SettingsBundle, Vec<String>)> {
    let mut notes = Vec::new();
    let game = match GameSettings::read(game_path) {
        Ok(game) => game,
        Err(error) if error.kind() == io::ErrorKind::NotFound => GameSettings::default(),
        Err(error) => {
            notes.push(format!(
                "Game settings unreadable; defaults are active: {error}"
            ));
            GameSettings::default()
        }
    };
    let mut app = match AppSettings::read(app_path) {
        Ok(app) => app,
        Err(error) if error.kind() == io::ErrorKind::NotFound => AppSettings::default(),
        Err(error) => {
            notes.push(format!(
                "Application settings unreadable; defaults are active: {error}"
            ));
            AppSettings::default()
        }
    };
    let mut game = game;
    // Presence, including JSON null, has precedence over the legacy viewer
    // field. Default deserialization alone loses this distinction.
    let game_has_output = fs::metadata(game_path)
        .ok()
        .filter(|metadata| metadata.len() <= MAX_GAME_BYTES)
        .and_then(|_| fs::read(game_path).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|value| {
            value
                .as_object()
                .is_some_and(|object| object.contains_key("audio_device"))
        });
    if game_has_output {
        app.audio.device = game.audio_device.clone();
    } else {
        game.audio_device = app.audio.device.clone();
    }
    Ok((SettingsBundle { game, app }, notes))
}

fn with_preferences_lock<T>(
    dir: &Path,
    create: bool,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    if !dir.exists() && !create {
        return operation();
    }
    if create {
        fs::create_dir_all(dir)?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_FILE))?;
    lock.lock()?;
    let result = operation();
    // Dropping the handle always releases its OS lock. A cleanup-only unlock
    // error cannot turn an already durable commit into an apparent failure.
    let _ = lock.unlock();
    result
}

/// Called before legacy presentations load, as well as by the combined service.
pub(crate) fn recover_preferences(dir: &Path) -> io::Result<()> {
    if !dir.join(TRANSACTION_DIR).exists() {
        return Ok(());
    }
    with_preferences_lock(dir, false, || recover_locked(dir))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TransactionManifest {
    version: u32,
    existed: [bool; 2],
    old_sha256: [Option<String>; 2],
    new_sha256: [String; 2],
}

struct Transaction {
    dir: PathBuf,
    manifest: TransactionManifest,
}

impl Transaction {
    fn stage(dir: &Path, bundle: &SettingsBundle) -> io::Result<Self> {
        validate_bundle(bundle)?;
        let bytes = [
            serde_json::to_vec_pretty(&bundle.game).map_err(io::Error::other)?,
            bundle.app.serialized()?,
        ];
        let root = dir.join(TRANSACTION_DIR);
        fs::create_dir(&root)?;
        let mut manifest = TransactionManifest {
            version: 1,
            existed: [false; 2],
            old_sha256: [None, None],
            new_sha256: [String::new(), String::new()],
        };
        let stage = (|| {
            for (index, name) in [GAME_FILE, APP_FILE].into_iter().enumerate() {
                let target = dir.join(name);
                match fs::symlink_metadata(&target) {
                    Ok(metadata) => {
                        if !metadata.file_type().is_file() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                format!("{} is not an ordinary settings file", target.display()),
                            ));
                        }
                        let original = read_bounded(
                            &target,
                            if index == 0 {
                                MAX_GAME_BYTES
                            } else {
                                MAX_APP_BYTES
                            },
                        )?;
                        write_synced(&root.join(format!("old-{index}")), &original)?;
                        manifest.existed[index] = true;
                        manifest.old_sha256[index] = Some(digest(&original));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                write_synced(&root.join(format!("new-{index}")), &bytes[index])?;
                manifest.new_sha256[index] = digest(&bytes[index]);
            }
            write_synced(
                &root.join("manifest.preparing"),
                &serde_json::to_vec(&manifest).map_err(io::Error::other)?,
            )?;
            fs::rename(root.join("manifest.preparing"), root.join("manifest.json"))?;
            sync_directory(&root)?;
            sync_directory(dir)
        })();
        if let Err(error) = stage {
            // No target has been replaced before the complete manifest.
            let _ = fs::remove_dir_all(&root);
            return Err(error);
        }
        Ok(Self {
            dir: dir.to_owned(),
            manifest,
        })
    }

    fn root(&self) -> PathBuf {
        self.dir.join(TRANSACTION_DIR)
    }
    fn install(&self) -> io::Result<()> {
        for (index, name) in [GAME_FILE, APP_FILE].into_iter().enumerate() {
            checked_install(
                &self.root().join(format!("new-{index}")),
                &self.dir.join(name),
                &self.manifest.new_sha256[index],
                &self.root().join(format!("install-{index}")),
            )?;
        }
        sync_directory(&self.dir)
    }
    fn commit(&self) -> io::Result<()> {
        write_synced(&self.root().join("committed"), COMMIT_MARKER)?;
        sync_directory(&self.root())?;
        sync_directory(&self.dir)?;
        // A durable commit is success even if cleanup is interrupted. The
        // next reader verifies both installed digests and removes the journal.
        let _ = self.cleanup();
        Ok(())
    }
    fn rollback(&self) -> io::Result<()> {
        for (index, name) in [GAME_FILE, APP_FILE].into_iter().enumerate() {
            if self.manifest.existed[index] {
                let checksum = self.manifest.old_sha256[index].as_deref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "A settings backup checksum is missing.",
                    )
                })?;
                checked_install(
                    &self.root().join(format!("old-{index}")),
                    &self.dir.join(name),
                    checksum,
                    &self.root().join(format!("rollback-{index}")),
                )?;
            } else {
                remove_file_if_present(&self.dir.join(name))?;
            }
        }
        sync_directory(&self.dir)?;
        self.cleanup()
    }

    fn cleanup(&self) -> io::Result<()> {
        // Removing the journal first makes an interrupted cleanup inert.
        // It can never be mistaken for a still-uncommitted transaction.
        remove_file_if_present(&self.root().join("manifest.json"))?;
        fs::remove_dir_all(self.root())
    }
}

fn recover_locked(dir: &Path) -> io::Result<()> {
    recover_locked_inner(dir).map_err(|error| {
        io_error_with_recovery(
            io::Error::other("The existing settings transaction could not be recovered."),
            Some(error),
            None,
        )
    })
}

fn recover_locked_inner(dir: &Path) -> io::Result<()> {
    let root = dir.join(TRANSACTION_DIR);
    if !root.exists() {
        return Ok(());
    }
    let manifest_path = root.join("manifest.json");
    if !manifest_path.exists() {
        // Replacements only start after a complete manifest is synced.
        fs::remove_dir_all(root)?;
        return Ok(());
    }
    let bytes = read_bounded(&manifest_path, 8192)?;
    let manifest: TransactionManifest = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if manifest.version != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unknown settings recovery journal version.",
        ));
    }
    let committed = read_bounded(&root.join("committed"), 32)
        .ok()
        .is_some_and(|bytes| bytes == COMMIT_MARKER);
    if committed
        && [GAME_FILE, APP_FILE]
            .into_iter()
            .enumerate()
            .all(|(index, name)| {
                read_bounded(
                    &dir.join(name),
                    if index == 0 {
                        MAX_GAME_BYTES
                    } else {
                        MAX_APP_BYTES
                    },
                )
                .ok()
                .is_some_and(|bytes| digest(&bytes) == manifest.new_sha256[index])
            })
    {
        let _ = Transaction {
            dir: dir.to_owned(),
            manifest,
        }
        .cleanup();
        return Ok(());
    }
    Transaction {
        dir: dir.to_owned(),
        manifest,
    }
    .rollback()
}

fn read_bounded(path: &Path, maximum: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if file.metadata()?.len() > maximum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The settings recovery file exceeds its byte budget.",
        ));
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The settings recovery file changed beyond its byte budget.",
        ));
    }
    Ok(bytes)
}
fn digest(bytes: &[u8]) -> String {
    lycoris_core::digest::Digest::digest_hex(bytes)
}
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    lycoris_core::file::sync_all(&file)
}
fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
fn checked_install(source: &Path, target: &Path, checksum: &str, staging: &Path) -> io::Result<()> {
    let bytes = read_bounded(source, MAX_GAME_BYTES.max(MAX_APP_BYTES))?;
    if digest(&bytes) != checksum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "A settings recovery file failed its checksum; the journal has been retained.",
        ));
    }
    write_synced(staging, &bytes)?;
    // Windows rename does not replace an existing file. The synced journal
    // keeps this remove/rename interval recoverable on every supported host.
    remove_file_if_present(target)?;
    fs::rename(staging, target)
}
#[cfg(not(windows))]
fn sync_directory(path: &Path) -> io::Result<()> {
    lycoris_core::file::sync_all(&File::open(path)?)
}
#[cfg(windows)]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/settings_service/tests.rs"]
mod tests;
