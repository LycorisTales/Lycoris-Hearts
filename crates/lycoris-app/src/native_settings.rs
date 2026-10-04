//! Source-backed settings presentation. Host effects and persistence stay in settings_service.
use crate::{
    game_settings::{ControllerDeviceView, ControlsEditor},
    settings_draw::SettingsArtwork,
    settings_service::{CloseChoice, CloseIntent, SettingId, SettingsSession, SettingsTab},
};
use lycoris_engine::fade::ColorFade;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeSettingsPicker {
    BootIso,
    BootFolder,
    AlternateAudioIso,
    AlternateAudioFolder,
    SecondVoiceIso,
    SecondVoiceFolder,
    MessageFont,
    MovieDecoder,
    SacTables,
}

#[derive(Debug)]
pub(crate) enum NativeSettingsAction {
    Edited(SettingId),
    Sound(crate::settings_audio::MenuSound),
    Close(CloseIntent),
    ChooseClose(CloseChoice),
    KeepDisplay,
    RevertDisplay,
    ResetTab(SettingsTab),
    ResetAll,
    Pick(NativeSettingsPicker),
    RefreshAudioOutputs,
    BlockInputUntilRelease,
}

/// Availability is host evidence. A unavailable choice never claims a working effect.
pub(crate) struct NativeSettingsContext<'a> {
    pub art: Option<egui::TextureId>,
    pub source: Option<&'a Path>,
    pub audio_devices: &'a [String],
    pub audio_output_status: Option<&'a str>,
    pub source_selection_enabled: bool,
    pub pending_restart: &'a [SettingId],
    pub available_font_cuts: &'a [lycoris_render::font_glyphs::TektonCut],
    pub active_audio_language: Option<crate::audio_language::AudioLanguage>,
    pub english_voice_available: bool,
    pub japanese_voice_available: bool,
    pub audio_language_status: Option<&'a str>,
    pub message_font_supported: bool,
    pub vibration_available: bool,
    pub battle_camera_available: bool,
    pub error: Option<&'a str>,
}
impl Default for NativeSettingsContext<'_> {
    fn default() -> Self {
        Self {
            art: None,
            source: None,
            audio_devices: &[],
            audio_output_status: None,
            source_selection_enabled: false,
            pending_restart: &[],
            available_font_cuts: &[],
            active_audio_language: None,
            english_voice_available: false,
            japanese_voice_available: false,
            audio_language_status: None,
            message_font_supported: true,
            vibration_available: false,
            battle_camera_available: false,
            error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Root,
    AudioOutputs {
        second: bool,
    },
    AudioLanguage,
    Controllers,
    SimpleBindings,
    AdvancedGroups,
    AdvancedBindings(crate::game_actions::ActionGroup),
    BindingDetails {
        target: crate::game_settings::BindingEditTarget,
        source: crate::game_settings::BindingSource,
    },
    BindingChoices {
        target: crate::game_settings::BindingEditTarget,
    },
    Calibration,
    ControllerDetails,
    MessageText,
    Startup,
    Recording,
    AdvancedApplication,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Row(usize),
    End,
    Defaults,
}
#[derive(Clone, Debug)]
struct PageFocus {
    page: Page,
    focus: Focus,
    first_row: usize,
}
impl PageFocus {
    fn root() -> Self {
        Self {
            page: Page::Root,
            focus: Focus::Row(0),
            first_row: 0,
        }
    }
}

const TABS: [SettingsTab; 5] = [
    SettingsTab::Screen,
    SettingsTab::Sound,
    SettingsTab::Controls,
    SettingsTab::Game,
    SettingsTab::Application,
];
const PAGE_ROWS: usize = 6;

/// Focus and page navigation are independent from the immutable committed snapshot.
pub(crate) struct NativeSettings {
    artwork: Option<SettingsArtwork>,
    artwork_source: Option<PathBuf>,
    pub(crate) artwork_error: Option<String>,
    tab: usize,
    roots: [PageFocus; 5],
    nested: Vec<PageFocus>,
    input_armed: bool,
    modal_focus: usize,
    modal_kind: Option<u8>,
    reset: Option<ResetTarget>,
    nested_saved: [Vec<PageFocus>; 5],
    retired_artwork: Vec<SettingsArtwork>,
    cursor_current: Option<[f32; 2]>,
    cursor_destination: Option<[f32; 2]>,
    cursor_frames: f32,
    intro_ticks: f32,
    opening_fade: Option<SettingsFade>,
    closing_fade: Option<SettingsFade>,
    binding_column: usize,
}
impl Default for NativeSettings {
    fn default() -> Self {
        Self::new()
    }
}
impl NativeSettings {
    pub(crate) fn new() -> Self {
        Self {
            artwork: None,
            artwork_source: None,
            artwork_error: None,
            tab: 0,
            roots: std::array::from_fn(|_| PageFocus::root()),
            nested: Vec::new(),
            input_armed: false,
            modal_focus: 0,
            modal_kind: None,
            reset: None,
            binding_column: 0,
            nested_saved: std::array::from_fn(|_| Vec::new()),
            retired_artwork: Vec::new(),
            cursor_current: None,
            cursor_destination: None,
            cursor_frames: 0.0,
            intro_ticks: 0.0,
            opening_fade: None,
            closing_fade: None,
        }
    }
    pub(crate) fn open(&mut self) {
        self.nested.clear();
        self.input_armed = false;
        self.reset = None;
        self.modal_kind = None;
        self.intro_ticks = 0.0;
        self.opening_fade = None;
        self.closing_fade = None;
        self.cursor_current = self.cursor_target();
        self.cursor_destination = self.cursor_current;
        self.cursor_frames = 0.0;
    }
    /// Camp admits the child at black after its own outgoing fade is painted.
    pub(crate) fn open_from_camp(&mut self) {
        self.open();
        self.opening_fade = Some(SettingsFade::new(0x80000000, 0, 0x10));
    }
    pub(crate) fn set_source(&mut self, path: Option<&Path>) -> io::Result<()> {
        if self.artwork_source.as_deref() == path {
            return Ok(());
        }
        if let Some(old) = self.artwork.take() {
            self.retired_artwork.push(old);
        }
        self.artwork_source = path.map(Path::to_path_buf);
        self.artwork_error = None;
        if let Some(path) = path {
            match SettingsArtwork::open(path) {
                Ok(artwork) => self.artwork = Some(artwork),
                Err(error) => {
                    self.artwork_source = None;
                    self.artwork_error = Some(error.to_string());
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn render_art(
        &mut self,
        render: &egui_wgpu::RenderState,
        mode: lycoris_render::view::DisplayMode,
        canvas: [u32; 2],
    ) -> io::Result<Option<egui::TextureId>> {
        for mut old in self.retired_artwork.drain(..) {
            old.retire(render);
        }
        let target = self.cursor_current.or_else(|| self.cursor_target());
        self.artwork
            .as_mut()
            .map(|art| art.render(render, mode, canvas, target))
            .transpose()
    }
    pub(crate) fn retire(&mut self, render: &egui_wgpu::RenderState) {
        if let Some(art) = &mut self.artwork {
            art.retire(render);
        }
        for mut old in self.retired_artwork.drain(..) {
            old.retire(render);
        }
    }
    fn current(&self) -> &PageFocus {
        self.nested.last().unwrap_or(&self.roots[self.tab])
    }
    fn current_mut(&mut self) -> &mut PageFocus {
        self.nested.last_mut().unwrap_or(&mut self.roots[self.tab])
    }
    fn push_page(&mut self, page: Page) {
        self.nested.push(PageFocus {
            page,
            focus: Focus::Row(0),
            first_row: 0,
        });
        self.input_armed = false;
    }
    fn switch_tab(&mut self, direction: i32) {
        std::mem::swap(&mut self.nested, &mut self.nested_saved[self.tab]);
        self.tab = (self.tab as i32 + direction).rem_euclid(TABS.len() as i32) as usize;
        std::mem::swap(&mut self.nested, &mut self.nested_saved[self.tab]);
    }
    fn move_focus(&mut self, direction: i32, count: usize) {
        let root = self.nested.is_empty();
        let page = self.current_mut();
        let total = count + if root { 2 } else { 0 };
        if total == 0 {
            return;
        }
        let index = match page.focus {
            Focus::Row(i) => i.min(count.saturating_sub(1)),
            Focus::End => count,
            Focus::Defaults => count + 1,
        };
        let index = (index as i32 + direction).rem_euclid(total as i32) as usize;
        page.focus = if index < count {
            Focus::Row(index)
        } else if index == count {
            Focus::End
        } else {
            Focus::Defaults
        };
        if let Focus::Row(row) = page.focus {
            if row < page.first_row {
                page.first_row = row;
            }
            if row >= page.first_row + PAGE_ROWS {
                page.first_row = row + 1 - PAGE_ROWS;
            }
        }
    }
    fn cursor_target(&self) -> Option<[f32; 2]> {
        if self.modal_kind.is_some() {
            return Some([208.0, 262.0 + self.modal_focus as f32 * 30.0]);
        }
        let page = self.current();
        Some(match page.focus {
            Focus::End => [164.0, 396.0],
            Focus::Defaults => [286.0, 391.0],
            Focus::Row(row) => [
                208.0,
                row_top(
                    &page.page,
                    TABS[self.tab],
                    row.saturating_sub(page.first_row),
                ) + 27.0,
            ],
        })
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: NativeSettingsContext<'_>,
    ) -> Vec<NativeSettingsAction> {
        self.show_inner(ui, session, controls, devices, &context)
    }
}
#[derive(Clone)]
enum RowAction {
    Setting(SettingId),
    Page(Page),
    Picker(NativeSettingsPicker),
    AudioOutput {
        second: bool,
        name: Option<String>,
    },
    Language(crate::audio_language::AudioLanguage),
    Device(Option<String>),
    Binding(crate::game_settings::ControlsBindingRow),
    Calibration(u8),
    BeginCapture {
        target: crate::game_settings::BindingEditTarget,
        source: crate::game_settings::BindingSource,
        append: bool,
        positive: Option<bool>,
    },
    AssignBinding {
        target: crate::game_settings::BindingEditTarget,
        binding: crate::game_actions::PhysicalBinding,
    },
    ClearBinding {
        target: crate::game_settings::BindingEditTarget,
        source: crate::game_settings::BindingSource,
    },
    InheritBinding {
        action: String,
        source: crate::game_settings::BindingSource,
    },
    ResetBindings(Option<crate::game_actions::ActionGroup>),
    ChooseBasePreset,
    ClearRememberedSource,
    ClearAlternateSource,
    ClearSecondVoice,
    ClearFont,
    ClearTables,
    DecoderDefault,
    ResetAll,
    Unsupported,
}
#[derive(Clone)]
struct Row {
    label: String,
    value: String,
    enabled: bool,
    action: RowAction,
}
impl Row {
    fn setting(
        label: &str,
        value: impl Into<String>,
        _help: impl Into<String>,
        _group: &'static str,
        id: SettingId,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            enabled: true,
            action: RowAction::Setting(id),
        }
    }
    fn page(label: &str, value: impl Into<String>, _help: &str, page: Page) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            enabled: true,
            action: RowAction::Page(page),
        }
    }
    fn command(label: &str, value: impl Into<String>, _help: &str, action: RowAction) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            enabled: !matches!(action, RowAction::Unsupported),
            action,
        }
    }
    fn unavailable(label: &str, _help: &str, _group: &'static str) -> Self {
        Self {
            label: label.into(),
            value: "Unavailable".into(),
            enabled: false,
            action: RowAction::Unsupported,
        }
    }
}
fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}
fn path_label(path: Option<&Path>) -> String {
    path.map(|p| {
        p.file_name()
            .unwrap_or(p.as_os_str())
            .to_string_lossy()
            .into_owned()
    })
    .unwrap_or_else(|| "None".into())
}
fn path_help(path: Option<&Path>, empty: &str) -> String {
    path.map(|p| p.display().to_string())
        .unwrap_or_else(|| empty.into())
}

impl NativeSettings {
    fn rows(
        &self,
        session: &SettingsSession,
        controls: &ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
    ) -> Vec<Row> {
        use crate::{audio_language::AudioLanguage, game_settings::ControlsMode};
        let game = &session.draft.game;
        let app = &session.draft.app;
        let selected = game
            .selected_device
            .as_ref()
            .and_then(|id| devices.iter().find(|d| &d.id == id));
        match &self.current().page {
            Page::Root => match TABS[self.tab] {
                SettingsTab::Screen => vec![
                    Row::setting(
                        "Aspect Ratio",
                        if game.aspect_ratio == crate::game_settings::AspectRatio::Wide16x9 {
                            "16:9"
                        } else {
                            "4:3"
                        },
                        "Preview the game's display aspect. Keep the picture or let the countdown restore the previous display.",
                        "Display",
                        SettingId::AspectRatio,
                    ),
                    Row::setting(
                        "Fullscreen",
                        on_off(game.fullscreen),
                        "Preview fullscreen on this monitor. Keep the change or revert it before the countdown ends.",
                        "Display",
                        SettingId::Fullscreen,
                    ),
                    Row::setting(
                        "Texture Filter",
                        app.texture_filter.label(),
                        "Nearest keeps texels crisp; Bilinear blends nearby texels. Anisotropic sampling requires Bilinear.",
                        "Rendering",
                        SettingId::TextureFilter,
                    ),
                    Row::setting(
                        "Texture Sampling",
                        if app.texture_filtering == crate::materials::TextureFiltering::Console {
                            "Console"
                        } else {
                            app.texture_filtering.label()
                        },
                        "Console keeps the PS2's sampling. Mipmaps reduce distant shimmer; anisotropic taps need Bilinear filtering.",
                        "Rendering",
                        SettingId::TextureSampling,
                    ),
                    Row::setting(
                        "Depth of Field",
                        on_off(app.depth_of_field.enabled()),
                        "Use the game's depth-of-field presentation. Turning this off removes only that blur effect.",
                        "Rendering",
                        SettingId::DepthOfField,
                    ),
                ],
                SettingsTab::Sound => {
                    let language = app.audio.primary_language.or(context.active_audio_language);
                    let output_help = context.audio_output_status.map(|status| format!("{status} Device preference changes apply at the next game session."))
                        .unwrap_or_else(|| "Choose the configured output device. Device changes take effect at the next game session; missing devices retain their preference.".into());
                    vec![
                        Row::setting("Audio Enabled", on_off(app.audio.enabled), "Enable audio output. Off and Mute both silence live playback without changing game timing; Mute keeps the enabled preference.", "Playback", SettingId::AudioEnabled),
                        Row::setting("Mute", on_off(app.audio.mute), "Silence playback without stopping its timeline. Discard restores the previous output state.", "Playback", SettingId::AudioMute),
                        Row::setting("Master Volume", format!("{}%", (app.audio.volume * 100.0).round() as u32), "Adjust the master output volume. Music, effects and spoken audio keep their game mix.", "Playback", SettingId::AudioVolume),
                        Row::page("Output Device", app.audio.device.as_deref().unwrap_or("System default"), &output_help, Page::AudioOutputs { second: false }),
                        Row::page("Audio Language", language.map(AudioLanguage::label).unwrap_or("Game language"), context.audio_language_status.unwrap_or("Choose English or Japanese spoken audio using a validated source for that release. Text and gameplay keep the active game source."), Page::AudioLanguage),
                        Row::setting("Output Mode", app.audio.output_mode.label(), "Mono folds music and movie channels and centers native sound effects. Stereo keeps the speaker mix. Headphones uses the native effect-pan curve while music and movies keep stereo.", "Output", SettingId::AudioOutputMode),
                    ]
                }
                SettingsTab::Controls => {
                    let mut rows = vec![
                        Row::page(
                            "Controller",
                            selected
                                .map(|d| d.display_name(devices))
                                .unwrap_or_else(|| {
                                    if game.selected_device.is_some() {
                                        "Disconnected".into()
                                    } else {
                                        "None".into()
                                    }
                                }),
                            "Choose a controller explicitly. A disconnected controller keeps its profile; keyboard and mouse recovery remain available.",
                            Page::Controllers,
                        ),
                        Row::setting(
                            "Mapping Mode",
                            if game.controls_mode() == ControlsMode::Simple {
                                "Simple"
                            } else {
                                "Advanced"
                            },
                            "Simple uses one-to-one PS2 mappings. Advanced adds contextual overrides. Switching modes preserves both mapping layers.",
                            "Mapping",
                            SettingId::ControlBindings,
                        ),
                        Row::page(
                            if game.controls_mode() == ControlsMode::Simple {
                                "PS2 Mapping"
                            } else {
                                "Context Bindings"
                            },
                            "Edit",
                            "Edit the PS2 base mapping or the current contextual overrides. Controller and keyboard assignments are shown separately.",
                            if game.controls_mode() == ControlsMode::Simple {
                                Page::SimpleBindings
                            } else {
                                Page::AdvancedGroups
                            },
                        ),
                        Row::page(
                            "Calibration",
                            "Edit",
                            "Adjust the selected controller's stick and trigger deadzones. Live input feedback appears on the detail page.",
                            Page::Calibration,
                        ),
                        Row::page(
                            "Input Test",
                            "Details",
                            "See the selected controller's connection, reported controls and pressed-input feedback without changing a binding.",
                            Page::ControllerDetails,
                        ),
                        if context.vibration_available {
                            Row::setting(
                                "Vibration",
                                if game.vibration { "On" } else { "Off" },
                                "Apply the native vibration option when returning to Camp.",
                                "Feedback",
                                SettingId::Vibration,
                            )
                        } else {
                            Row::unavailable(
                                "Vibration",
                                "Requires a native Camp caller and a selected controller with two-motor output.",
                                "Feedback",
                            )
                        },
                    ];
                    if game.controls_mode() == ControlsMode::Simple {
                        rows.retain(|row| {
                            !matches!(row.action, RowAction::Page(Page::Calibration))
                        });
                    }
                    rows
                }
                SettingsTab::Game => vec![
                    Row::page(
                        "Message Text",
                        app.message_font.mode.label(),
                        "Choose message glyphs, font cut, raster scale and an optional custom font file. The game's own glyphs remain the default.",
                        Page::MessageText,
                    ),
                    Row::setting(
                        "Dialogue Mode",
                        app.dialogue_mode.label(),
                        "Voice + Text is the original default. Voice Only hides voiced dialogue text; choices and unvoiced text remain. Text Only suppresses new message voices and uses native text waits.",
                        "Dialogue",
                        SettingId::DialogueMode,
                    ),
                    if context.battle_camera_available {
                        Row::setting(
                            "Battle Camera",
                            if game.battle_camera_homing {
                                "Homing"
                            } else {
                                "Manual"
                            },
                            "Homing follows the current target. Manual keeps automatic follow off; camera buttons remain available.",
                            "Camera",
                            SettingId::BattleCamera,
                        )
                    } else {
                        Row::unavailable(
                            "Battle Camera",
                            "Battle Camera is available while a game with native configuration is active.",
                            "Camera",
                        )
                    },
                ],
                SettingsTab::Application => vec![
                    Row::page(
                        "Startup",
                        if game.remember_boot_source {
                            "Remember source"
                        } else {
                            "Choose at boot"
                        },
                        "Configure the remembered game source for a future boot. Selecting a path never replaces the active game session.",
                        Page::Startup,
                    ),
                    Row::page(
                        "Recording",
                        if app.audio.voice_source_2.is_some() {
                            "Second voice source"
                        } else {
                            "Off"
                        },
                        "Configure simultaneous recording separately from the primary Audio Language choice. Second output and dual wait have independent settings.",
                        Page::Recording,
                    ),
                    Row::page(
                        "Advanced",
                        "Options",
                        "Movie decoder, SAC table overrides, viewer trigger-map preload and accuracy-preview preferences.",
                        Page::AdvancedApplication,
                    ),
                    Row::command(
                        "Restore All Settings",
                        "Confirm",
                        "Restore application and game preferences to defaults after confirmation. This never deletes game sources or saves.",
                        RowAction::ResetAll,
                    ),
                ],
            },
            Page::AudioOutputs { second } => {
                let current = if *second {
                    &app.audio.device_2
                } else {
                    &app.audio.device
                };
                let mut result = vec![Row::command(
                    if *second {
                        "No Playback Device"
                    } else {
                        "System Default"
                    },
                    if current.is_none() { "Selected" } else { "" },
                    if *second {
                        "Lane two is rendered for recording and is not played through a device."
                    } else {
                        "Use the system's default output. Changes apply at the next game session."
                    },
                    RowAction::AudioOutput {
                        second: *second,
                        name: None,
                    },
                )];
                for name in context.audio_devices {
                    result.push(Row::command(
                        name,
                        if current.as_ref() == Some(name) {
                            "Selected"
                        } else {
                            ""
                        },
                        "Select this configured endpoint for the next game session.",
                        RowAction::AudioOutput {
                            second: *second,
                            name: Some(name.clone()),
                        },
                    ));
                }
                if let Some(name) = current
                    .as_ref()
                    .filter(|name| !context.audio_devices.contains(name))
                {
                    result.push(Row::unavailable(name, "This configured device is unavailable. Its preference is retained; select another device explicitly to replace it.", "Configured device"));
                }
                result
            }
            Page::AudioLanguage => {
                let language = app.audio.primary_language.or(context.active_audio_language);
                let mut result = [AudioLanguage::English, AudioLanguage::Japanese].into_iter().map(|choice| {
                    let enabled = match choice { AudioLanguage::English => context.english_voice_available, AudioLanguage::Japanese => context.japanese_voice_available };
                    let mut row = Row::command(choice.label(), if language == Some(choice) { "Selected" } else if enabled { "Available" } else { "Source required" }, context.audio_language_status.unwrap_or("Supply and validate a game source of this language. Spoken audio changes at a safe session boundary; text and gameplay remain unchanged."), RowAction::Language(choice));
                    row.enabled = enabled; row
                }).collect::<Vec<_>>();
                result.extend([
                    Row::command("Locate Other ISO", path_label(app.audio.alternate_voice_source.as_deref()), "Choose the other-language game ISO. The source is identified and validated from its metadata and required audio assets.", RowAction::Picker(NativeSettingsPicker::AlternateAudioIso)),
                    Row::command("Locate Other Folder", "Browse", "Choose extracted data for the other-language game. A same-language or unsupported source is rejected.", RowAction::Picker(NativeSettingsPicker::AlternateAudioFolder)),
                    Row::command("Clear Alternate Source", "Clear", "Remove the alternate spoken-audio source reference. No game data is deleted; the active game's language remains available.", RowAction::ClearAlternateSource),
                ]);
                result
            }
            Page::Controllers => {
                let mut result = vec![Row::command(
                    "No Controller",
                    if game.selected_device.is_none() {
                        "Selected"
                    } else {
                        ""
                    },
                    "Use keyboard and mouse. Existing controller profiles stay saved.",
                    RowAction::Device(None),
                )];
                for device in devices {
                    let mut row = Row::command(
                        &device.display_name(devices),
                        if game.selected_device.as_deref() == Some(device.id.as_str()) {
                            "Selected"
                        } else {
                            "Available"
                        },
                        "Choose this stable device identity. Disconnecting does not silently select a different controller.",
                        RowAction::Device(Some(device.id.clone())),
                    );
                    if game.selected_device.as_deref() == Some(device.id.as_str()) {
                        row.value = if device.connected {
                            "Connected"
                        } else {
                            "Disconnected"
                        }
                        .into();
                    }
                    result.push(row);
                }
                if game
                    .selected_device
                    .as_ref()
                    .is_some_and(|id| !devices.iter().any(|device| &device.id == id))
                {
                    result.push(Row::unavailable("Selected Controller Missing", "The saved controller is not attached. Its mapping remains saved; select a listed device explicitly to use another controller.", ""));
                }
                result
            }
            Page::SimpleBindings => controls
                .simple_rows(game, selected)
                .into_iter()
                .map(binding_row)
                .collect(),
            Page::AdvancedGroups => {
                let mut groups = Vec::new();
                if game.controls_base().is_none() {
                    groups.push(Row::command("Choose Base PS2 Preset", "Required for Simple", "This migrated profile has no base mapping. Create one explicitly while retaining all Advanced overrides.", RowAction::ChooseBasePreset));
                }
                if game.controls_base().is_some() {
                    groups.push(Row::page("Base PS2 Mapping", "Edit", "Edit the base PS2 mapping independently while Advanced stays active. Existing contextual overrides remain saved.", Page::SimpleBindings));
                }
                groups.extend(crate::game_actions::ActionGroup::ALL.into_iter().map(|group| Row::page(group.label(), "Edit", "Edit this context's overrides, multiple bindings and conflicts. Inherited mappings follow the PS2 base map.", Page::AdvancedBindings(group))));
                groups
            }
            Page::AdvancedBindings(group) => controls
                .advanced_rows(game, *group, selected)
                .into_iter()
                .map(binding_row)
                .collect(),
            Page::BindingDetails { target, source } => {
                binding_detail_rows(target, *source, self.current_group(), game.controls_mode())
            }
            Page::BindingChoices { target } => {
                let analog = matches!(
                    target,
                    crate::game_settings::BindingEditTarget::Simple(
                        crate::game_settings::Ps2Target::Axis(_)
                    )
                ) || matches!(target, crate::game_settings::BindingEditTarget::Advanced(id) if crate::game_actions::action(id).is_some_and(|a| a.axis.is_some()));
                selected.map(|device| crate::game_settings::physical_choices(device, analog).into_iter().map(|binding| Row::command(&binding.label_for_device(Some(device)), "Assign", "Use this exact reported physical identifier and direction/inversion.", RowAction::AssignBinding { target: target.clone(), binding })).collect()).unwrap_or_else(|| vec![Row::unavailable("Controller disconnected", "Reconnect the controller or choose another device.", "")])
            }
            Page::Calibration => {
                if let Some(profile) = game.selected_profile() {
                    vec![
                        Row::calibration(
                            "Stick Deadzone",
                            format!("{}%", (profile.stick_deadzone * 100.0).round() as u32),
                            "Ignore stick noise inside this radial deadzone. The remaining range is remapped to preserve full stick reach.",
                            0,
                        ),
                        Row::calibration(
                            "Trigger Deadzone",
                            format!("{}%", (profile.trigger_deadzone * 100.0).round() as u32),
                            "Ignore trigger noise below this threshold. Only controls reported by the selected device can be mapped.",
                            1,
                        ),
                        Row::calibration(
                            "Direction Threshold",
                            format!("{}%", (profile.direction_threshold * 100.0).round() as u32),
                            "A stick must pass this threshold before a digital directional binding is pressed.",
                            2,
                        ),
                        Row::page(
                            "Input Test",
                            "Live",
                            "Read live reported inputs for the selected controller. No custom controller symbols are used.",
                            Page::ControllerDetails,
                        ),
                    ]
                } else {
                    vec![Row::unavailable(
                        "Controller Required",
                        "Select a controller before editing its calibration. Keyboard and mouse navigation remain available.",
                        "Calibration",
                    )]
                }
            }
            Page::ControllerDetails => vec![
                Row::command(
                    "Raw OS Name",
                    selected
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| "None".into()),
                    selected
                        .map(|d| d.name.as_str())
                        .unwrap_or("No selected controller"),
                    RowAction::Unsupported,
                ),
                Row::command(
                    "Connection",
                    selected
                        .map(|d| {
                            if d.connected {
                                "Connected"
                            } else {
                                "Disconnected"
                            }
                        })
                        .unwrap_or("No selected device"),
                    "A selected device retains its profile while disconnected. Use the Controller page to choose another device.",
                    RowAction::Unsupported,
                ),
                Row::command(
                    "Reported Buttons",
                    selected
                        .map(|d| d.available_buttons.len().to_string())
                        .unwrap_or_else(|| "0".into()),
                    "Only input controls reported by the backend are exposed for mapping.",
                    RowAction::Unsupported,
                ),
                Row::command(
                    "Reported Axes",
                    selected
                        .map(|d| d.available_axes.len().to_string())
                        .unwrap_or_else(|| "0".into()),
                    "Axis identities are preserved in the profile; recognized layouts provide plain-text physical labels.",
                    RowAction::Unsupported,
                ),
                Row::command(
                    "Reported Hats",
                    selected
                        .map(|d| d.available_hats.len().to_string())
                        .unwrap_or_else(|| "0".into()),
                    "Direction-pad hats keep their raw stable indices and directions.",
                    RowAction::Unsupported,
                ),
                Row::command(
                    "Stable Device ID",
                    selected
                        .map(|d| d.id.clone())
                        .or_else(|| game.selected_device.clone())
                        .unwrap_or_else(|| "None".into()),
                    selected
                        .map(|d| d.id.as_str())
                        .unwrap_or("No selected controller"),
                    RowAction::Unsupported,
                ),
            ],
            Page::MessageText => {
                let custom =
                    app.message_font.mode == lycoris_render::font_glyphs::MessageFont::TektonPro;
                let mut rows = vec![
                    Row::setting(
                        "Message Font",
                        app.message_font.mode.label(),
                        "The game source's own glyph tiles preserve the original text. Tekton Pro is an optional compatible replacement for supported English sources.",
                        "Message Text",
                        SettingId::MessageFont,
                    ),
                    Row::setting(
                        "Font Cut",
                        app.message_font
                            .cut
                            .unwrap_or(lycoris_render::font_glyphs::DEFAULT_CUT)
                            .label(),
                        "Select an installed or supplied Tekton Pro cut. A missing font is reported before saving.",
                        "Message Text",
                        SettingId::MessageFontCut,
                    ),
                    Row::setting(
                        "Raster Scale",
                        if app.message_font.cell_scale == 0 {
                            "Automatic".into()
                        } else {
                            format!("{}x", app.message_font.cell_scale)
                        },
                        "Set the optional font's raster supersampling. The source glyph layout and advances remain unchanged.",
                        "Message Text",
                        SettingId::MessageFontScale,
                    ),
                    Row::command(
                        "Custom Font File",
                        path_label(app.message_font.path.as_deref()),
                        "Locate a local font file. The file is validated before commit; unavailable faces keep the menu open.",
                        RowAction::Picker(NativeSettingsPicker::MessageFont),
                    ),
                    Row::command(
                        "Use Installed Font",
                        "Clear file",
                        "Clear the explicit font path and use the installed font family. No font file is deleted.",
                        RowAction::ClearFont,
                    ),
                ];
                rows[0].enabled = context.message_font_supported;
                rows[1].enabled = context.message_font_supported
                    && custom
                    && !context.available_font_cuts.is_empty();
                rows[2].enabled = context.message_font_supported && custom;
                rows[3].enabled = context.message_font_supported;
                rows[4].enabled = context.message_font_supported && app.message_font.path.is_some();
                rows
            }
            Page::Startup => {
                let mut rows = vec![
                    Row::setting(
                        "Remember Game Source",
                        on_off(game.remember_boot_source),
                        "Remember the configured ISO or extracted folder for the next boot. It does not replace the current game session.",
                        "Startup",
                        SettingId::RememberGameSource,
                    ),
                    Row::command(
                        "Remembered Source",
                        path_label(game.boot_source.as_deref()),
                        &path_help(
                            game.boot_source.as_deref(),
                            "No game source is currently remembered.",
                        ),
                        RowAction::Unsupported,
                    ),
                    Row::command(
                        "Choose Game ISO",
                        "Browse",
                        "Select the game ISO to remember for a future boot. The active session keeps its existing source.",
                        RowAction::Picker(NativeSettingsPicker::BootIso),
                    ),
                    Row::command(
                        "Choose Game Folder",
                        "Browse",
                        "Select extracted game data to remember for a future boot. The active session keeps its existing source.",
                        RowAction::Picker(NativeSettingsPicker::BootFolder),
                    ),
                    Row::command(
                        "Clear Remembered Source",
                        "Clear",
                        "Forget the startup source reference. Game data and saves are not deleted.",
                        RowAction::ClearRememberedSource,
                    ),
                ];
                rows[2].enabled = context.source_selection_enabled;
                rows[3].enabled = context.source_selection_enabled;
                rows
            }
            Page::Recording => vec![
                Row::command(
                    "Second Voice Source ISO",
                    path_label(app.audio.voice_source_2.as_deref()),
                    "Supply a source for simultaneous dual-language recording. This is separate from primary Audio Language and applies at the next session.",
                    RowAction::Picker(NativeSettingsPicker::SecondVoiceIso),
                ),
                Row::command(
                    "Second Voice Folder",
                    "Browse",
                    "Use extracted data for the recording voice lane. Only supported dialogue clips are rendered on that lane.",
                    RowAction::Picker(NativeSettingsPicker::SecondVoiceFolder),
                ),
                Row::page(
                    "Second Output Device",
                    app.audio
                        .device_2
                        .as_deref()
                        .unwrap_or("No playback device"),
                    "Lane two may be rendered for recording without audible playback. An explicit device begins playing it at the next session.",
                    Page::AudioOutputs { second: true },
                ),
                Row::setting(
                    "Dual Voice Wait",
                    on_off(app.audio.dual_voice_wait),
                    "Next session: wait for both recorded voice clips before a voiced page advances. This deliberately changes dialogue timing.",
                    "Recording",
                    SettingId::DualVoiceWait,
                ),
                Row::command(
                    "Clear Second Voice Source",
                    "Off",
                    "Turn simultaneous dual-language recording off without changing the primary Audio Language preference.",
                    RowAction::ClearSecondVoice,
                ),
            ],
            Page::AdvancedApplication => vec![
                Row::command(
                    "Movie Decoder",
                    match &app.movie_decoder {
                        crate::config::MovieDecoderSetting::SearchPath(name) => name.clone(),
                        crate::config::MovieDecoderSetting::Explicit(path) => {
                            path_label(Some(path))
                        }
                    },
                    "Choose a local movie decoder executable. The change applies when the next game session is prepared.",
                    RowAction::Picker(NativeSettingsPicker::MovieDecoder),
                ),
                Row::command(
                    "Use Decoder from PATH",
                    "ffmpeg",
                    "Use the default ffmpeg executable found on PATH for future movie decoding.",
                    RowAction::DecoderDefault,
                ),
                Row::command(
                    "SAC Table Overrides",
                    if app.audio.tables.is_some() {
                        "Custom tables"
                    } else {
                        "From game source"
                    },
                    "Choose the complete verified three-file SAC table set. It overrides automatic source extraction for the next session.",
                    RowAction::Picker(NativeSettingsPicker::SacTables),
                ),
                Row::command(
                    "Use Game SAC Tables",
                    "Clear overrides",
                    "Read verified SAC tables from the game source. No supplied table files are deleted.",
                    RowAction::ClearTables,
                ),
                Row::setting(
                    "Preload Trigger Map",
                    on_off(app.preload_trigger_map),
                    "Viewer preference: attach a triggering map before a viewer event starts. Game mode follows its native field-map lifecycle.",
                    "Viewer",
                    SettingId::PreloadTriggerMap,
                ),
                Row::setting(
                    "Accuracy Preview",
                    on_off(app.accuracy_preview),
                    "Next session: allow preview playback through known unsupported behavior. Native accuracy pauses remain the default.",
                    "Playback",
                    SettingId::AccuracyPreview,
                ),
            ],
        }
    }
}
fn binding_row(binding: crate::game_settings::ControlsBindingRow) -> Row {
    Row {
        label: binding.label.clone(),
        value: String::new(),
        enabled: true,
        action: RowAction::Binding(binding),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResetTarget {
    Tab,
    All,
    Bindings,
    BasePreset,
    Group(crate::game_actions::ActionGroup),
}
#[derive(Clone, Copy, Default)]
struct MenuInput {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    confirm: bool,
    back: bool,
    previous_tab: bool,
    next_tab: bool,
}
impl MenuInput {
    fn read(ui: &egui::Ui, armed: bool) -> Self {
        ui.input(|input| Self {
            up: armed && input.key_pressed(egui::Key::ArrowUp),
            down: armed && input.key_pressed(egui::Key::ArrowDown),
            left: armed && input.key_pressed(egui::Key::ArrowLeft),
            right: armed && input.key_pressed(egui::Key::ArrowRight),
            confirm: armed
                && (input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Space)),
            back: input.key_pressed(egui::Key::Escape)
                || (armed && input.pointer.secondary_clicked()),
            previous_tab: armed
                && (input.key_pressed(egui::Key::PageUp)
                    || (input.modifiers.shift && input.key_pressed(egui::Key::Tab))),
            next_tab: armed
                && (input.key_pressed(egui::Key::PageDown)
                    || (!input.modifiers.shift && input.key_pressed(egui::Key::Tab))),
        })
    }
}
#[derive(Clone, Copy)]
struct MenuMap {
    rect: egui::Rect,
}
impl MenuMap {
    fn point(self, x: f32, y: f32) -> egui::Pos2 {
        egui::pos2(
            self.rect.left() + x * self.rect.width() / 640.0,
            self.rect.top() + y * self.rect.height() / 448.0,
        )
    }
    fn rect(self, x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_max(self.point(x, y), self.point(x + w, y + h))
    }
    fn height(self, value: f32) -> f32 {
        value * self.rect.height() / 448.0
    }
    fn width(self, value: f32) -> f32 {
        value * self.rect.width() / 640.0
    }
}
fn row_top(page: &Page, tab: SettingsTab, index: usize) -> f32 {
    if matches!(page, Page::Root) && tab == SettingsTab::Screen {
        [114.0, 148.0, 182.0, 216.0, 250.0]
            .get(index)
            .copied()
            .unwrap_or(274.0)
    } else if matches!(page, Page::Root) && tab == SettingsTab::Sound {
        [112.0, 146.0, 180.0, 214.0, 248.0, 282.0]
            .get(index)
            .copied()
            .unwrap_or(292.0)
    } else if matches!(
        page,
        Page::SimpleBindings | Page::AdvancedBindings(_) | Page::ControllerDetails
    ) {
        132.0 + index as f32 * 30.0
    } else {
        118.0 + index as f32 * 32.0
    }
}
impl Row {
    fn calibration(label: &str, value: String, _help: &str, which: u8) -> Self {
        Self {
            label: label.into(),
            value,
            enabled: true,
            action: RowAction::Calibration(which),
        }
    }
}
fn adjustment_arrow_origin(
    value: egui::Rect,
    arrow_ink: egui::Rect,
    direction: i32,
    gap: f32,
) -> f32 {
    if direction < 0 {
        value.left() - gap - arrow_ink.right()
    } else {
        value.right() + gap - arrow_ink.left()
    }
}
fn cycle<T: Copy + PartialEq>(value: &mut T, values: &[T], direction: i32) {
    if values.is_empty() {
        return;
    }
    let index = values
        .iter()
        .position(|candidate| candidate == value)
        .unwrap_or(0);
    *value = values[(index as i32 + direction).rem_euclid(values.len() as i32) as usize];
}
fn changed(session: &mut SettingsSession, actions: &mut Vec<NativeSettingsAction>, id: SettingId) {
    session.mark_edited(id);
    actions.push(NativeSettingsAction::Edited(id));
}
fn sound(actions: &mut Vec<NativeSettingsAction>, cue: crate::settings_audio::MenuSound) {
    actions.push(NativeSettingsAction::Sound(cue));
}

impl NativeSettings {
    pub(crate) fn open_control_group(&mut self, group: crate::game_actions::ActionGroup) {
        self.tab = 2;
        self.nested = vec![PageFocus {
            page: Page::AdvancedBindings(group),
            focus: Focus::Row(0),
            first_row: 0,
        }];
        self.input_armed = false;
    }
    fn current_group(&self) -> Option<crate::game_actions::ActionGroup> {
        self.nested.iter().rev().find_map(|page| {
            if let Page::AdvancedBindings(group) = page.page {
                Some(group)
            } else {
                None
            }
        })
    }
    fn paint(
        &mut self,
        ui: &egui::Ui,
        map: MenuMap,
        position: [f32; 2],
        text: &str,
        size: f32,
        width: f32,
        alpha: u8,
    ) -> egui::Rect {
        let alpha = self.text_alpha(alpha);
        let colour = if matches!(text, "Settings" | "End") {
            egui::Color32::from_rgba_unmultiplied(39, 23, 13, alpha)
        } else {
            egui::Color32::from_rgba_unmultiplied(59, 43, 33, alpha)
        };
        if let Some(artwork) = &mut self.artwork {
            artwork.text(ui.ctx()).paint(
                ui.painter(),
                map.point(position[0], position[1]),
                text,
                map.height(size),
                map.width(width),
                colour,
            )
        } else {
            crate::settings_draw::fallback_text(
                ui.painter(),
                map.point(position[0], position[1]),
                text,
                map.height(size),
                map.width(width),
                colour,
            )
        }
    }
    fn measure(
        &mut self,
        ui: &egui::Ui,
        map: MenuMap,
        text: &str,
        size: f32,
        width: f32,
    ) -> egui::Rect {
        if let Some(artwork) = &mut self.artwork {
            artwork
                .text(ui.ctx())
                .measure(ui.painter(), text, map.height(size), map.width(width))
        } else {
            crate::settings_draw::fallback_measure(
                ui.painter(),
                text,
                map.height(size),
                map.width(width),
            )
        }
    }
    fn lines(
        &mut self,
        ui: &egui::Ui,
        map: MenuMap,
        position: [f32; 2],
        text: &str,
        size: f32,
        width: f32,
        count: usize,
        alpha: u8,
    ) {
        let alpha = self.text_alpha(alpha);
        let colour = egui::Color32::from_rgba_unmultiplied(59, 43, 33, alpha);
        if let Some(artwork) = &mut self.artwork {
            artwork.text(ui.ctx()).lines(
                ui.painter(),
                map.point(position[0], position[1]),
                text,
                map.height(size),
                map.width(width),
                count,
                colour,
            );
        } else {
            crate::settings_draw::fallback_lines(
                ui.painter(),
                map.point(position[0], position[1]),
                text,
                map.height(size),
                map.width(width),
                count,
                colour,
            );
        }
    }
    fn arm_input(&mut self, ui: &egui::Ui) -> bool {
        let was_armed = self.input_armed;
        if !self.input_armed
            && ui.input(|input| {
                ![
                    egui::Key::ArrowUp,
                    egui::Key::ArrowDown,
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::Enter,
                    egui::Key::Space,
                    egui::Key::PageUp,
                    egui::Key::PageDown,
                    egui::Key::Tab,
                ]
                .into_iter()
                .any(|key| input.key_down(key))
                    && !input.pointer.any_down()
            })
        {
            self.input_armed = true;
        }
        was_armed
    }
    fn back(&mut self, actions: &mut Vec<NativeSettingsAction>) {
        if self.nested.pop().is_none() {
            actions.push(NativeSettingsAction::Close(CloseIntent::Back));
        }
        self.input_armed = false;
        actions.push(NativeSettingsAction::BlockInputUntilRelease);
        sound(actions, crate::settings_audio::MenuSound::Cancel);
    }
    fn show_inner(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
    ) -> Vec<NativeSettingsAction> {
        use crate::settings_audio::MenuSound;
        let mut actions = Vec::new();
        let available = ui.max_rect();
        let ratio =
            if session.draft.game.aspect_ratio == crate::game_settings::AspectRatio::Wide16x9 {
                16.0 / 9.0
            } else {
                4.0 / 3.0
            };
        let size = egui::vec2(
            (available.height() * ratio).min(available.width()),
            (available.width() / ratio).min(available.height()),
        );
        let map = MenuMap {
            rect: egui::Rect::from_center_size(available.center(), size),
        };
        if let Some(art) = context.art {
            ui.painter().image(
                art,
                map.rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter()
                .rect_filled(map.rect, 0.0, egui::Color32::from_rgb(225, 214, 192));
        }
        self.paint(ui, map, [82.0, 17.0], "Settings", 46.0, 450.0, 255);
        let recovery_armed = self.arm_input(ui);
        let armed = recovery_armed && !self.opening_active() && self.closing_fade.is_none();
        let mut input = if self.closing_fade.is_some() {
            MenuInput::default()
        } else {
            MenuInput::read(ui, armed)
        };
        if self.opening_active() {
            input.back |= recovery_armed && ui.input(|input| input.pointer.secondary_clicked());
        }
        let kind = if controls.pending_conflict().is_some() {
            Some(5)
        } else if controls.capture().is_some() {
            Some(4)
        } else if self.reset.is_some() {
            Some(3)
        } else if session.display_confirmation().is_some() {
            Some(1)
        } else if session.needs_close_confirmation() {
            Some(2)
        } else {
            None
        };
        if kind != self.modal_kind {
            self.modal_kind = kind;
            self.modal_focus = match kind {
                Some(2) => 2,
                Some(1 | 3 | 5) => 1,
                _ => 0,
            };
            if kind.is_some() {
                self.input_armed = false;
            }
        }
        let modal = kind.is_some();
        let tab_positions = [82.0, 180.0, 270.0, 382.0, 467.0];
        for (index, tab) in TABS.into_iter().enumerate() {
            let position = tab_positions[index];
            let width = match index {
                2 => 108.0,
                4 => 144.0,
                _ => 96.0,
            };
            self.paint(
                ui,
                map,
                [position, 63.0],
                tab.label(),
                29.0,
                width,
                if self.tab == index { 255 } else { 200 },
            );
            let response = ui.interact(
                map.rect(position - 5.0, 61.0, width, 29.0),
                ui.id().with(("settings-tab", index)),
                egui::Sense::click(),
            );
            if self.tab == index {
                ui.painter().line_segment(
                    [
                        map.point(position + 3.0, 90.0),
                        map.point(position + 47.0, 90.0),
                    ],
                    egui::Stroke::new(map.height(1.5), egui::Color32::from_rgb(119, 54, 25)),
                );
            }
            if !modal
                && !controls.blocks_close()
                && armed
                && response.clicked()
                && self.tab != index
            {
                self.switch_tab(index as i32 - self.tab as i32);
                sound(&mut actions, MenuSound::WindowMove);
            }
        }
        if modal {
            self.draw_modal(
                ui,
                map,
                session,
                controls,
                devices,
                context,
                input,
                armed && self.input_armed,
                &mut actions,
            );
            self.paint_fade(ui);
            ui.ctx().request_repaint();
            return actions;
        }
        if input.back {
            self.back(&mut actions);
        } else if !controls.blocks_close() && (input.previous_tab || input.next_tab) {
            self.switch_tab(if input.previous_tab { -1 } else { 1 });
            sound(&mut actions, MenuSound::WindowMove);
        }
        let mut rows = self.rows(session, controls, devices, context);
        let count = rows.len();
        if let Focus::Row(index) = self.current().focus {
            if index >= count {
                self.current_mut().focus = Focus::Row(count.saturating_sub(1));
            }
        }
        if !controls.blocks_close() && !input.back {
            if input.up || input.down {
                self.move_focus(if input.up { -1 } else { 1 }, count);
                sound(&mut actions, MenuSound::Cursor);
            }
            if let Focus::Row(index) = self.current().focus {
                if input.left || input.right {
                    if let Some(row) = rows.get(index) {
                        if let RowAction::Binding(binding) = &row.action {
                            let next = if input.left { 0 } else { 1 };
                            if (next == 0 && binding.controller_editable)
                                || (next == 1 && binding.keyboard_editable)
                            {
                                self.binding_column = next;
                                sound(&mut actions, MenuSound::Cursor);
                            }
                        } else {
                            self.activate_row(
                                row,
                                if input.left { -1 } else { 1 },
                                session,
                                controls,
                                devices,
                                context,
                                false,
                                &mut actions,
                            );
                        }
                    }
                    rows = self.rows(session, controls, devices, context);
                }
            } else if self.nested.is_empty() && (input.left || input.right) {
                self.current_mut().focus = match self.current().focus {
                    Focus::End => Focus::Defaults,
                    Focus::Defaults => Focus::End,
                    Focus::Row(_) => unreachable!(),
                };
                sound(&mut actions, MenuSound::Cursor);
            }
        }
        let page = self.current().clone();
        let bindings = matches!(page.page, Page::SimpleBindings | Page::AdvancedBindings(_));
        let selected_device = session
            .draft
            .game
            .selected_device
            .as_ref()
            .and_then(|id| devices.iter().find(|device| &device.id == id));
        if bindings || matches!(page.page, Page::ControllerDetails) {
            let name = selected_device
                .map(|device| device.display_name(devices))
                .unwrap_or_else(|| {
                    if session.draft.game.selected_device.is_some() {
                        "Selected controller disconnected".into()
                    } else {
                        "Keyboard profile - no controller".into()
                    }
                });
            self.paint(ui, map, [78.0, 96.0], &name, 20.0, 525.0, 245);
            if bindings {
                self.paint(
                    ui,
                    map,
                    [208.0, 116.0],
                    if matches!(page.page, Page::SimpleBindings) {
                        "PS2 Control"
                    } else {
                        "Action"
                    },
                    17.0,
                    198.0,
                    220,
                );
                self.paint(
                    ui,
                    map,
                    [406.0, 116.0],
                    "Controller Binding",
                    16.0,
                    107.0,
                    220,
                );
                self.paint(
                    ui,
                    map,
                    [518.0, 116.0],
                    "Keyboard Binding",
                    16.0,
                    104.0,
                    220,
                );
            }
        }
        let mouse_moved = ui.input(|input| input.pointer.delta().length_sq() > 0.0);
        let mut activation: Option<(usize, i32, bool)> = None;
        let visible = page.first_row..rows.len().min(page.first_row + PAGE_ROWS);

        for index in visible {
            let row = &rows[index];
            let local = index - page.first_row;
            let top = row_top(&page.page, TABS[self.tab], local);
            let focused = page.focus == Focus::Row(index);
            let alpha = if !row.enabled {
                105
            } else if focused {
                255
            } else {
                215
            };
            self.paint(
                ui,
                map,
                [208.0, top],
                &row.label,
                if bindings { 26.0 } else { 32.0 },
                if bindings { 195.0 } else { 237.0 },
                alpha,
            );
            let response = ui.interact(
                map.rect(201.0, top + 3.0, 424.0, 29.0),
                ui.id().with(("settings-row", index)),
                egui::Sense::click(),
            );
            if armed && !controls.blocks_close() && mouse_moved && response.hovered() {
                self.current_mut().focus = Focus::Row(index);
            }
            if bindings {
                if let RowAction::Binding(binding) = &row.action {
                    for column in 0..2 {
                        let x = if column == 0 { 406.0 } else { 518.0 };
                        let value = if column == 0 {
                            &binding.controller
                        } else {
                            &binding.keyboard
                        };
                        let editable = if column == 0 {
                            binding.controller_editable
                        } else {
                            binding.keyboard_editable
                        };
                        let active = if column == 0 {
                            binding.controller_active
                        } else {
                            binding.keyboard_active
                        };
                        if active {
                            ui.painter().rect_filled(
                                map.rect(x - 2.0, top + 3.0, 108.0, 25.0),
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(
                                    161,
                                    96,
                                    38,
                                    self.text_alpha(55),
                                ),
                            );
                        }
                        self.paint(
                            ui,
                            map,
                            [x, top + 2.0],
                            value,
                            24.0,
                            if column == 0 { 105.0 } else { 103.0 },
                            if editable {
                                if active || (focused && self.binding_column == column) {
                                    255
                                } else {
                                    215
                                }
                            } else {
                                105
                            },
                        );

                        let cell = ui.interact(
                            map.rect(x - 3.0, top + 2.0, 110.0, 28.0),
                            ui.id().with(("settings-binding-cell", index, column)),
                            egui::Sense::click(),
                        );
                        if armed && !controls.blocks_close() && editable && cell.clicked() {
                            self.current_mut().focus = Focus::Row(index);
                            self.binding_column = column;
                            activation = Some((index, 1, true));
                        }
                    }
                }
            } else {
                let value_bounds =
                    self.paint(ui, map, [461.0, top], &row.value, 30.0, 151.0, alpha);
                if focused
                    && row.enabled
                    && matches!(
                        row.action,
                        RowAction::Setting(_) | RowAction::Calibration(_)
                    )
                {
                    for direction in [-1, 1] {
                        let label = if direction < 0 { "<" } else { ">" };
                        let ink = self.measure(ui, map, label, 26.0, 15.0);
                        let gap = map.height(5.0);
                        let x = adjustment_arrow_origin(value_bounds, ink, direction, gap);
                        let x = (x - map.rect.left()) * 640.0 / map.rect.width();
                        let arrow_bounds =
                            self.paint(ui, map, [x, top + 1.0], label, 26.0, 15.0, 255);
                        if armed
                            && !controls.blocks_close()
                            && ui
                                .interact(
                                    arrow_bounds.expand(map.height(3.0)),
                                    ui.id().with(("settings-adjust", index, direction)),
                                    egui::Sense::click(),
                                )
                                .clicked()
                        {
                            activation = Some((index, direction, false));
                        }
                    }
                }
                if armed && !controls.blocks_close() && response.clicked() && activation.is_none() {
                    self.current_mut().focus = Focus::Row(index);
                    activation = Some((index, 1, true));
                }
            }
        }
        if page.first_row > 0 || rows.len() > PAGE_ROWS {
            let page_number = page.first_row / PAGE_ROWS + 1;
            let pages = rows.len().div_ceil(PAGE_ROWS);
            self.paint(
                ui,
                map,
                [515.0, 379.0],
                &format!("Page {page_number} / {pages}"),
                20.0,
                105.0,
                200,
            );
            if armed
                && !controls.blocks_close()
                && ui
                    .interact(
                        map.rect(512.0, 378.0, 112.0, 29.0),
                        ui.id().with("settings-page-next"),
                        egui::Sense::click(),
                    )
                    .clicked()
            {
                let next = ((page.first_row / PAGE_ROWS + 1) % pages) * PAGE_ROWS;
                self.current_mut().first_row = next;
                self.current_mut().focus = Focus::Row(next);
                sound(&mut actions, MenuSound::Cursor);
            }
            if armed
                && !controls.blocks_close()
                && ui.input(|input| input.smooth_scroll_delta.y != 0.0)
            {
                let direction = ui.input(|input| {
                    if input.smooth_scroll_delta.y > 0.0 {
                        -1
                    } else {
                        1
                    }
                });
                self.move_focus(direction, count);
                sound(&mut actions, MenuSound::Cursor);
            }
        }
        let focus = self.current().focus;
        let mut help = String::new();
        if let Focus::Row(index) = focus {
            if let Some(row) = rows.get(index) {
                match &row.action {
                    RowAction::Setting(id) if context.pending_restart.contains(id) => {
                        help = "Applies next session.".into();
                    }
                    RowAction::Page(Page::AudioOutputs { second: false }) => {
                        help = context.audio_output_status.unwrap_or_default().into();
                    }
                    RowAction::Page(Page::AudioLanguage) | RowAction::Language(_) => {
                        help = context.audio_language_status.unwrap_or_default().into();
                    }
                    RowAction::AudioOutput { second: false, .. } => {
                        help = context.audio_output_status.unwrap_or_default().into();
                    }
                    RowAction::Device(Some(id))
                        if session.draft.game.selected_device.as_deref() == Some(id.as_str()) =>
                    {
                        if selected_device.is_none_or(|device| !device.connected) {
                            help = "Selected controller disconnected.".into();
                        }
                    }
                    _ if !row.enabled && row.value == "Unavailable" => help = "Unavailable.".into(),
                    _ => {}
                }
            }
        }
        if !session.error.is_empty() {
            help = session.error.clone();
        } else if !controls.error.is_empty() {
            help = controls.error.clone();
        } else if let Some(error) = context.error {
            help = error.into();
        }
        self.lines(ui, map, [83.0, 328.0], &help, 19.0, 535.0, 2, 245);
        if self.nested.is_empty() {
            self.paint(
                ui,
                map,
                [164.0, 369.0],
                "End",
                32.0,
                105.0,
                if focus == Focus::End { 255 } else { 220 },
            );
            self.paint(
                ui,
                map,
                [286.0, 375.0],
                "Restore Defaults",
                23.0,
                207.0,
                if focus == Focus::Defaults { 255 } else { 185 },
            );
            for (target, rect) in [
                (Focus::End, map.rect(155.0, 369.0, 111.0, 34.0)),
                (Focus::Defaults, map.rect(278.0, 373.0, 212.0, 29.0)),
            ] {
                let response = ui.interact(
                    rect,
                    ui.id().with(if target == Focus::End {
                        "settings-end"
                    } else {
                        "settings-defaults"
                    }),
                    egui::Sense::click(),
                );
                if armed && mouse_moved && response.hovered() {
                    self.current_mut().focus = target;
                }
                if armed
                    && (!controls.blocks_close() || target == Focus::Defaults)
                    && response.clicked()
                {
                    self.current_mut().focus = target;
                    self.activate_footer(target, &mut actions);
                }
            }
        }
        if input.confirm && !controls.blocks_close() && !input.back {
            match self.current().focus {
                Focus::Row(index) => activation = Some((index, 1, true)),
                target => self.activate_footer(target, &mut actions),
            }
        }
        if let Some((index, direction, confirm)) = activation {
            if let Some(row) = rows.get(index) {
                self.activate_row(
                    row,
                    direction,
                    session,
                    controls,
                    devices,
                    context,
                    confirm,
                    &mut actions,
                );
            }
        }
        self.paint_fade(ui);
        ui.ctx().request_repaint();
        actions
    }
    fn activate_footer(&mut self, focus: Focus, actions: &mut Vec<NativeSettingsAction>) {
        if focus == Focus::End {
            actions.push(NativeSettingsAction::Close(CloseIntent::End));
        } else if focus == Focus::Defaults {
            self.reset = Some(ResetTarget::Tab);
            self.input_armed = false;
        }
        sound(actions, crate::settings_audio::MenuSound::Confirm);
    }
    fn activate_row(
        &mut self,
        row: &Row,
        direction: i32,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        confirm: bool,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::{
            game_settings::{BindingSource, ControlsMode},
            settings_audio::MenuSound,
        };
        if !row.enabled {
            if confirm {
                sound(actions, MenuSound::Warning);
            }
            return;
        }
        match &row.action {
            RowAction::Setting(id) => {
                let mut edited = true;
                let mut sampling_changed = false;
                let game = &mut session.draft.game;
                let app = &mut session.draft.app;
                match id {
                    SettingId::AspectRatio => cycle(
                        &mut game.aspect_ratio,
                        &[
                            crate::game_settings::AspectRatio::Standard4x3,
                            crate::game_settings::AspectRatio::Wide16x9,
                        ],
                        direction,
                    ),
                    SettingId::Fullscreen => game.fullscreen = !game.fullscreen,
                    SettingId::Vibration if context.vibration_available => {
                        game.vibration = !game.vibration
                    }
                    SettingId::BattleCamera if context.battle_camera_available => {
                        game.battle_camera_homing = !game.battle_camera_homing;
                    }
                    SettingId::TextureFilter => {
                        cycle(
                            &mut app.texture_filter,
                            &[
                                crate::materials::TextureFilter::Nearest,
                                crate::materials::TextureFilter::Bilinear,
                            ],
                            direction,
                        );
                        if app.texture_filter == crate::materials::TextureFilter::Nearest
                            && matches!(
                                app.texture_filtering,
                                crate::materials::TextureFiltering::Anisotropic(_)
                            )
                        {
                            app.texture_filtering = crate::materials::TextureFiltering::Mipmapped;
                            sampling_changed = true;
                        }
                    }
                    SettingId::TextureSampling => {
                        let modes =
                            if app.texture_filter == crate::materials::TextureFilter::Nearest {
                                &crate::materials::TextureFiltering::ALL[..2]
                            } else {
                                &crate::materials::TextureFiltering::ALL[..]
                            };
                        cycle(&mut app.texture_filtering, modes, direction);
                    }
                    SettingId::DepthOfField => cycle(
                        &mut app.depth_of_field,
                        &[
                            crate::config::DepthOfFieldSetting::On,
                            crate::config::DepthOfFieldSetting::Off,
                        ],
                        direction,
                    ),
                    SettingId::AudioEnabled => app.audio.enabled = !app.audio.enabled,
                    SettingId::AudioMute => app.audio.mute = !app.audio.mute,
                    SettingId::AudioVolume => {
                        app.audio.volume = ((app.audio.volume + direction as f32 * 0.05) * 100.0)
                            .round()
                            .clamp(0.0, 100.0)
                            / 100.0
                    }
                    SettingId::AudioOutputMode => cycle(
                        &mut app.audio.output_mode,
                        &[
                            crate::audio_lane::AudioOutputMode::Mono,
                            crate::audio_lane::AudioOutputMode::Stereo,
                            crate::audio_lane::AudioOutputMode::Headphones,
                        ],
                        direction,
                    ),
                    SettingId::ControlBindings => {
                        let mode = if game.controls_mode() == ControlsMode::Simple {
                            ControlsMode::Advanced
                        } else {
                            ControlsMode::Simple
                        };
                        edited = controls.set_mode(game, mode);
                    }
                    SettingId::DialogueMode => cycle(
                        &mut app.dialogue_mode,
                        &[
                            lycoris_engine::game_state::DialogueMode::VoiceAndText,
                            lycoris_engine::game_state::DialogueMode::VoiceOnly,
                            lycoris_engine::game_state::DialogueMode::TextOnly,
                        ],
                        direction,
                    ),
                    SettingId::MessageFont => cycle(
                        &mut app.message_font.mode,
                        &lycoris_render::font_glyphs::MessageFont::ALL,
                        direction,
                    ),
                    SettingId::MessageFontCut => {
                        let mut value = app
                            .message_font
                            .cut
                            .unwrap_or(lycoris_render::font_glyphs::DEFAULT_CUT);
                        cycle(&mut value, context.available_font_cuts, direction);
                        app.message_font.cut = Some(value);
                    }
                    SettingId::MessageFontScale => cycle(
                        &mut app.message_font.cell_scale,
                        &[0, 1, 2, 4, 8],
                        direction,
                    ),
                    SettingId::RememberGameSource => {
                        game.remember_boot_source = !game.remember_boot_source;
                        if game.remember_boot_source && game.boot_source.is_none() {
                            game.boot_source = context.source.map(Path::to_path_buf);
                        }
                    }
                    SettingId::DualVoiceWait => {
                        app.audio.dual_voice_wait = !app.audio.dual_voice_wait
                    }
                    SettingId::PreloadTriggerMap => {
                        app.preload_trigger_map = !app.preload_trigger_map
                    }
                    SettingId::AccuracyPreview => app.accuracy_preview = !app.accuracy_preview,
                    _ => edited = false,
                }
                if edited {
                    changed(session, actions, *id);
                    if sampling_changed {
                        changed(session, actions, SettingId::TextureSampling);
                    }
                    sound(actions, MenuSound::Cursor);
                }
            }
            RowAction::Calibration(which) => {
                if let Some(profile) = session.draft.game.selected_profile() {
                    let mut values = [
                        profile.stick_deadzone,
                        profile.trigger_deadzone,
                        profile.direction_threshold,
                    ];
                    values[usize::from(*which)] = (values[usize::from(*which)]
                        + direction as f32 * 0.05)
                        .clamp(if *which == 2 { 0.05 } else { 0.0 }, 0.95);
                    if controls.set_calibration(
                        &mut session.draft.game,
                        values[0],
                        values[1],
                        values[2],
                    ) {
                        changed(session, actions, SettingId::ControlBindings);
                        sound(actions, MenuSound::Cursor);
                    }
                }
            }
            RowAction::Page(page) if confirm => {
                self.push_page(page.clone());
                if matches!(page, Page::AudioOutputs { .. }) {
                    actions.push(NativeSettingsAction::RefreshAudioOutputs);
                }
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Picker(picker) if confirm => {
                actions.push(NativeSettingsAction::Pick(*picker));
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::AudioOutput { second, name } if confirm => {
                if *second {
                    session.draft.app.audio.device_2 = name.clone();
                    changed(session, actions, SettingId::SecondAudioOutput);
                } else {
                    session.draft.game.audio_device = name.clone();
                    session.draft.app.audio.device = name.clone();
                    changed(session, actions, SettingId::AudioOutput);
                }
                self.nested.pop();
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Language(language) if confirm => {
                session.draft.app.audio.primary_language = Some(*language);
                changed(session, actions, SettingId::AudioLanguage);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Device(id) if confirm => {
                let device = id
                    .as_ref()
                    .and_then(|id| devices.iter().find(|device| &device.id == id));
                if controls.select_device(&mut session.draft.game, device) {
                    changed(session, actions, SettingId::ControllerDevice);
                    actions.push(NativeSettingsAction::BlockInputUntilRelease);
                }
                self.nested.pop();
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Binding(binding) if confirm => {
                let source = if self.binding_column == 0 {
                    BindingSource::Controller
                } else {
                    BindingSource::Keyboard
                };
                if (source == BindingSource::Controller && binding.controller_editable)
                    || (source == BindingSource::Keyboard && binding.keyboard_editable)
                {
                    self.push_page(Page::BindingDetails {
                        target: binding.target.clone(),
                        source,
                    });
                    sound(actions, MenuSound::Confirm);
                } else {
                    sound(actions, MenuSound::Warning);
                }
            }
            RowAction::BeginCapture {
                target,
                source,
                append,
                positive,
            } if confirm => {
                if let (crate::game_settings::BindingEditTarget::Advanced(action), Some(positive)) =
                    (target, positive)
                {
                    controls.begin_axis_key_capture(action.clone(), *positive);
                } else {
                    controls.begin_capture(target.clone(), *source, *append);
                }
                self.input_armed = false;
                actions.push(NativeSettingsAction::BlockInputUntilRelease);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::AssignBinding { target, binding } if confirm => {
                if controls.assign(
                    &mut session.draft.game,
                    target.clone(),
                    BindingSource::Controller,
                    Some(binding.clone()),
                    false,
                ) {
                    changed(session, actions, SettingId::ControlBindings);
                }
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearBinding { target, source } if confirm => {
                if controls.clear(&mut session.draft.game, target.clone(), *source) {
                    changed(session, actions, SettingId::ControlBindings);
                }
                self.input_armed = false;
                actions.push(NativeSettingsAction::BlockInputUntilRelease);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::InheritBinding { action, source } if confirm => {
                if controls.inherit(&mut session.draft.game, action, *source) {
                    changed(session, actions, SettingId::ControlBindings);
                }
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ResetBindings(group) if confirm => {
                self.reset = Some(
                    group
                        .map(ResetTarget::Group)
                        .unwrap_or(ResetTarget::Bindings),
                );
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearRememberedSource if confirm => {
                session.draft.game.remember_boot_source = false;
                session.draft.game.boot_source = None;
                changed(session, actions, SettingId::RememberGameSource);
                changed(session, actions, SettingId::BootSource);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearAlternateSource if confirm => {
                session.draft.app.audio.alternate_voice_source = None;
                changed(session, actions, SettingId::AlternateAudioSource);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearSecondVoice if confirm => {
                session.draft.app.audio.voice_source_2 = None;
                changed(session, actions, SettingId::SecondVoiceSource);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearFont if confirm => {
                session.draft.app.message_font.path = None;
                changed(session, actions, SettingId::MessageFontPath);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearTables if confirm => {
                session.draft.app.audio.tables = None;
                changed(session, actions, SettingId::SacTables);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::DecoderDefault if confirm => {
                session.draft.app.movie_decoder = crate::config::MovieDecoderSetting::default();
                changed(session, actions, SettingId::MovieDecoder);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ChooseBasePreset if confirm => {
                self.reset = Some(ResetTarget::BasePreset);
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ResetAll if confirm => {
                self.reset = Some(ResetTarget::All);
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            _ => {}
        }
    }
}

fn binding_detail_rows(
    target: &crate::game_settings::BindingEditTarget,
    source: crate::game_settings::BindingSource,
    group: Option<crate::game_actions::ActionGroup>,
    mode: crate::game_settings::ControlsMode,
) -> Vec<Row> {
    use crate::game_settings::{BindingEditTarget, BindingSource};
    let advanced = matches!(target, BindingEditTarget::Advanced(_));
    let key_axis = source == BindingSource::Keyboard
        && matches!(target, BindingEditTarget::Advanced(id) if crate::game_actions::action(id).is_some_and(|a| a.axis.is_some()));
    let mut rows = Vec::new();
    if key_axis {
        for (positive, label) in [
            (false, "Bind Negative Direction"),
            (true, "Bind Positive Direction"),
        ] {
            rows.push(Row::command(label, "Press key", "Bind an explicit digital stick direction. Opposite keys held together produce neutral output.", RowAction::BeginCapture { target: target.clone(), source, append: false, positive: Some(positive) }));
        }
    } else {
        rows.push(Row::command(
            "Replace Binding",
            "Capture",
            "Press the desired physical input. Escape and Cancel Capture remain available.",
            RowAction::BeginCapture {
                target: target.clone(),
                source,
                append: false,
                positive: None,
            },
        ));
        if advanced {
            rows.push(Row::command("Add Another Binding", "Capture", "Add a supported extra binding without replacing this action's other inputs. Conflicting active contexts require an explicit choice.", RowAction::BeginCapture { target: target.clone(), source, append: true, positive: None }));
        }
    }
    if source == BindingSource::Controller {
        rows.push(Row::page("Choose Reported Input", "Assign / invert", "Choose only reported controls. Analog axis choices include their actual inversion flag.", Page::BindingChoices { target: target.clone() }));
    }
    rows.push(Row::command(
        "Clear Binding",
        "Unassigned",
        "Clear this assignment only. Recovery navigation uses fixed keyboard and mouse inputs.",
        RowAction::ClearBinding {
            target: target.clone(),
            source,
        },
    ));
    if let BindingEditTarget::Advanced(id) = target {
        rows.push(Row::command("Use Base Mapping", "Inherit", "Remove the explicit override so this action follows its PS2 base mapping. Other overrides are retained.", RowAction::InheritBinding { action: id.clone(), source }));
    }
    if !advanced && mode == crate::game_settings::ControlsMode::Advanced {
        rows.push(Row::command(
            "Restore Base PS2 Defaults",
            "Confirm",
            "Restore the identified PS2 base preset while preserving Advanced overrides.",
            RowAction::ChooseBasePreset,
        ));
    } else {
        rows.push(Row::command(if group.is_some() { "Restore Group Defaults" } else { "Restore Defaults" }, "Confirm", "Restore this group or the current mode after confirmation. Group defaults replace conflicting inputs in other active groups; the base and other mapping mode remain saved.", RowAction::ResetBindings(group)));
    }
    rows
}
impl NativeSettings {
    #[allow(clippy::too_many_arguments)]
    fn draw_modal(
        &mut self,
        ui: &mut egui::Ui,
        map: MenuMap,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        _context: &NativeSettingsContext<'_>,
        input: MenuInput,
        armed: bool,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::settings_audio::MenuSound;
        let kind = self.modal_kind.unwrap_or(0);
        let selected = session
            .draft
            .game
            .selected_device
            .as_ref()
            .and_then(|id| devices.iter().find(|device| &device.id == id));
        let (title, body, labels): (String, String, Vec<&str>) = match kind {
            1 => {
                let seconds = session
                    .display_confirmation()
                    .map(|display| {
                        display
                            .remaining(std::time::Instant::now())
                            .as_secs_f64()
                            .ceil() as u64
                    })
                    .unwrap_or(0);
                (
                    "Keep this display?".into(),
                    format!("Reverts in {seconds} seconds."),
                    vec!["Keep Display", "Revert Display"],
                )
            }
            2 => (
                "Save changes?".into(),
                "Unsaved changes.".into(),
                vec!["Save Changes", "Discard Changes", "Keep Editing"],
            ),
            3 => {
                let target = self.reset.unwrap_or(ResetTarget::Tab);
                let label = match target {
                    ResetTarget::Tab => TABS[self.tab].label(),
                    ResetTarget::All => "all settings",
                    ResetTarget::Bindings => "controls",
                    ResetTarget::BasePreset => "the base PS2 mapping",
                    ResetTarget::Group(group) => group.label(),
                };
                let body = match target {
                    ResetTarget::Tab if TABS[self.tab] == SettingsTab::Controls => {
                        "Restore standard PS2 controls and Simple mode."
                    }
                    ResetTarget::Bindings => "Restore standard PS2 controls and Simple mode.",
                    ResetTarget::BasePreset => "Restore the PS2 base. Keep Advanced overrides.",
                    ResetTarget::Group(_) => {
                        "Restore group bindings and replace conflicts in other groups."
                    }
                    _ => "",
                };
                (
                    format!("Restore {label}?"),
                    body.into(),
                    vec!["Restore Defaults", "Keep Current Settings"],
                )
            }
            4 => {
                let capture = controls.capture().unwrap();
                let source = if capture.source == crate::game_settings::BindingSource::Controller {
                    "controller input"
                } else {
                    "keyboard key"
                };
                (
                    format!("Bind {}", capture.target.label()),
                    format!("Press {source}. Escape cancels."),
                    vec!["Cancel Capture", "Restore Mode Defaults"],
                )
            }
            5 => {
                let conflict = controls.pending_conflict().unwrap();
                (
                    "Binding conflict".into(),
                    format!(
                        "{} conflicts with {}.",
                        conflict.binding.label_for_device(selected),
                        conflict
                            .conflicts
                            .iter()
                            .map(|target| target.label())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    vec!["Replace Conflicting Bindings", "Keep Existing Bindings"],
                )
            }
            _ => return,
        };
        self.modal_focus = self.modal_focus.min(labels.len() - 1);
        if armed {
            if input.up || input.left {
                self.modal_focus = (self.modal_focus + labels.len() - 1) % labels.len();
                sound(actions, MenuSound::Cursor);
            }
            if input.down || input.right {
                self.modal_focus = (self.modal_focus + 1) % labels.len();
                sound(actions, MenuSound::Cursor);
            }
        }
        // Dialog text uses the existing parchment. Keeping the source pointer
        // visible avoids a replacement arrow or an opaque panel hiding it.
        self.paint(ui, map, [150.0, 126.0], &title, 34.0, 430.0, 255);
        self.lines(ui, map, [150.0, 169.0], &body, 21.0, 428.0, 3, 245);
        let mut choice = None;
        for (index, label) in labels.into_iter().enumerate() {
            let top = 235.0 + index as f32 * 30.0;
            self.paint(
                ui,
                map,
                [208.0, top],
                label,
                29.0,
                363.0,
                if index == self.modal_focus { 255 } else { 180 },
            );
            let response = ui.interact(
                map.rect(195.0, top + 2.0, 380.0, 29.0),
                ui.id().with(("settings-dialog", kind, index)),
                egui::Sense::click(),
            );
            if armed && response.clicked() {
                self.modal_focus = index;
                choice = Some(index);
            }
        }
        if input.back {
            choice = Some(match kind {
                2 => 2,
                4 => 0,
                _ => 1,
            });
            sound(actions, MenuSound::Cancel);
        } else if armed && input.confirm {
            choice = Some(self.modal_focus);
            sound(actions, MenuSound::Confirm);
        }
        if let Some(choice) = choice {
            match kind {
                1 => actions.push(if choice == 0 {
                    NativeSettingsAction::KeepDisplay
                } else {
                    NativeSettingsAction::RevertDisplay
                }),
                2 => actions.push(NativeSettingsAction::ChooseClose(match choice {
                    0 => CloseChoice::Save,
                    1 => CloseChoice::Discard,
                    _ => CloseChoice::KeepEditing,
                })),
                3 => {
                    let target = self.reset.take();
                    if choice == 0 {
                        match target {
                            Some(ResetTarget::Tab) if TABS[self.tab] == SettingsTab::Controls => {
                                controls
                                    .restore_controls_defaults(&mut session.draft.game, devices);
                                changed(session, actions, SettingId::ControllerDevice);
                                changed(session, actions, SettingId::ControlBindings);
                            }
                            Some(ResetTarget::Tab) => {
                                actions.push(NativeSettingsAction::ResetTab(TABS[self.tab]))
                            }
                            Some(ResetTarget::All) => actions.push(NativeSettingsAction::ResetAll),
                            Some(ResetTarget::BasePreset) => {
                                controls.choose_base_preset(&mut session.draft.game, selected);
                                changed(session, actions, SettingId::ControlBindings);
                            }
                            Some(ResetTarget::Bindings) => {
                                controls
                                    .restore_controls_defaults(&mut session.draft.game, devices);
                                changed(session, actions, SettingId::ControllerDevice);
                                changed(session, actions, SettingId::ControlBindings);
                            }
                            Some(ResetTarget::Group(group)) => {
                                controls.reset_group(&mut session.draft.game, group);
                                changed(session, actions, SettingId::ControlBindings);
                            }
                            None => {}
                        }
                    }
                }
                4 => {
                    controls.cancel_capture();
                    if choice == 1 {
                        self.reset = Some(ResetTarget::Bindings);
                    }
                }
                5 => {
                    if controls.resolve_conflict(&mut session.draft.game, choice == 0) {
                        changed(session, actions, SettingId::ControlBindings);
                    }
                }
                _ => {}
            }
            self.modal_kind = None;
            self.input_armed = false;
            actions.push(NativeSettingsAction::BlockInputUntilRelease);
        }
        if !session.error.is_empty() {
            self.lines(ui, map, [83.0, 342.0], &session.error, 20.0, 535.0, 2, 255);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session() -> SettingsSession {
        crate::settings_service::SettingsService::from_settings(
            crate::game_settings::GameSettings::default(),
            crate::config::AppSettings::default(),
            crate::settings_service::SettingsOverrides::default(),
        )
        .begin_session(crate::settings_service::SettingsCaller::Startup)
    }
    #[test]
    fn battle_camera_row_changes_the_native_draft_only_with_a_native_config_owner() {
        let mut menu = NativeSettings::new();
        menu.tab = 3;
        let mut session = session();
        session.bind_native_battle_camera(0);
        let mut controls = ControlsEditor::new();
        let mut context = NativeSettingsContext::default();
        let rows = menu.rows(&session, &controls, &[], &context);
        let row = rows
            .iter()
            .find(|row| row.label == "Battle Camera")
            .unwrap();
        assert!(!row.enabled);
        let mut actions = Vec::new();
        menu.activate_row(
            row,
            1,
            &mut session,
            &mut controls,
            &[],
            &context,
            true,
            &mut actions,
        );
        assert!(!session.native_battle_camera_changed());
        context.battle_camera_available = true;
        let rows = menu.rows(&session, &controls, &[], &context);
        let row = rows
            .iter()
            .find(|row| row.label == "Battle Camera")
            .unwrap();
        assert!(row.enabled);
        assert!(matches!(
            row.action,
            RowAction::Setting(SettingId::BattleCamera)
        ));
        menu.activate_row(
            row,
            1,
            &mut session,
            &mut controls,
            &[],
            &context,
            true,
            &mut actions,
        );
        assert!(session.draft.game.battle_camera_homing);
        assert!(actions.iter().any(|action| matches!(
            action,
            NativeSettingsAction::Edited(SettingId::BattleCamera)
        )));
    }
    #[test]
    fn controls_rows_hide_calibration_in_simple_and_keep_advanced_base_editable() {
        let mut menu = NativeSettings::new();
        menu.tab = 2;
        let mut session = session();
        let mut controls = ControlsEditor::new();
        let context = NativeSettingsContext::default();
        let rows = menu.rows(&session, &controls, &[], &context);
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row.action, RowAction::Page(Page::Calibration)))
        );
        assert!(controls.set_mode(
            &mut session.draft.game,
            crate::game_settings::ControlsMode::Advanced
        ));
        let rows = menu.rows(&session, &controls, &[], &context);
        assert!(
            rows.iter()
                .any(|row| matches!(row.action, RowAction::Page(Page::Calibration)))
        );
        menu.push_page(Page::AdvancedGroups);
        let rows = menu.rows(&session, &controls, &[], &context);
        assert!(
            rows.iter()
                .any(|row| matches!(row.action, RowAction::Page(Page::SimpleBindings)))
        );
        menu.push_page(Page::SimpleBindings);
        assert_eq!(
            session.draft.game.controls_mode(),
            crate::game_settings::ControlsMode::Advanced
        );
    }
    #[test]
    fn modal_pointer_and_native_move_reach_the_selected_option() {
        let mut menu = NativeSettings::new();
        menu.open();
        menu.modal_kind = Some(2);
        menu.modal_focus = 2;
        let target = menu.cursor_target().unwrap();
        assert_eq!(target, [208.0, 322.0]);
        for _ in 0..6 {
            menu.advance_ui(1.0);
        }
        assert_eq!(menu.cursor_current, Some(target));
        menu.begin_close();
        menu.advance_ui(15.0);
        assert_eq!(menu.closing_fade.as_ref().unwrap().corners, [0x80000000; 4]);
        assert!(
            !menu.close_ready(),
            "native time alone is not a painted endpoint"
        );
        assert!(!menu.input_armed);
    }
    #[test]
    fn fixed_escape_can_leave_a_waiting_controller_but_end_cannot() {
        let ctx = egui::Context::default();
        let mut menu = NativeSettings::new();
        menu.open();
        let mut session = session();
        let mut controls = ControlsEditor::new();
        controls.require_release();
        menu.current_mut().focus = Focus::End;
        let mut draw = |events: Vec<egui::Event>| {
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        actions = menu.show(
                            ui,
                            &mut session,
                            &mut controls,
                            &[],
                            NativeSettingsContext::default(),
                        );
                    });
                },
            );
            output.textures_delta.clear();
            actions
        };
        draw(Vec::new());
        let actions = draw(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, NativeSettingsAction::Close(CloseIntent::End)))
        );
        let actions = draw(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, NativeSettingsAction::Close(CloseIntent::Back)))
        );
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, NativeSettingsAction::Close(CloseIntent::End)))
        );
    }
    struct UiHarness {
        ctx: egui::Context,
        menu: NativeSettings,
        session: SettingsSession,
        controls: ControlsEditor,
    }
    impl UiHarness {
        fn new() -> Self {
            let mut menu = NativeSettings::new();
            menu.open();
            let mut harness = Self {
                ctx: egui::Context::default(),
                menu,
                session: session(),
                controls: ControlsEditor::new(),
            };
            harness.settle();
            harness
        }
        fn frame(
            &mut self,
            events: Vec<egui::Event>,
        ) -> (Vec<NativeSettingsAction>, egui::FullOutput) {
            let mut actions = Vec::new();
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        actions = self.menu.show(
                            ui,
                            &mut self.session,
                            &mut self.controls,
                            &[],
                            NativeSettingsContext::default(),
                        );
                    });
                },
            );
            output.textures_delta.clear();
            (actions, output)
        }
        fn settle(&mut self) {
            self.frame(Vec::new());
            self.frame(Vec::new());
        }
        fn position(&mut self, label: &str) -> egui::Pos2 {
            let (_, output) = self.frame(Vec::new());
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("rendered label {label} missing"))
        }
        fn click(
            &mut self,
            position: egui::Pos2,
            button: egui::PointerButton,
        ) -> Vec<NativeSettingsAction> {
            self.frame(vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos: position,
                button,
                pressed: false,
                modifiers: Default::default(),
            }])
            .0
        }
        fn click_text(&mut self, label: &str) -> Vec<NativeSettingsAction> {
            let position = self.position(label);
            self.click(position, egui::PointerButton::Primary)
        }
        fn key(&mut self, key: egui::Key) -> Vec<NativeSettingsAction> {
            let actions = self
                .frame(vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                }])
                .0;
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers: Default::default(),
            }]);
            actions
        }
    }
    fn close_intents(actions: &[NativeSettingsAction]) -> Vec<CloseIntent> {
        actions
            .iter()
            .filter_map(|action| {
                if let NativeSettingsAction::Close(intent) = action {
                    Some(*intent)
                } else {
                    None
                }
            })
            .collect()
    }
    #[test]
    fn camp_entry_uses_native_quantized_alpha_and_gates_navigation_until_painted() {
        let mut harness = UiHarness::new();
        harness.menu.open_from_camp();
        harness.settle();
        assert_eq!(
            harness.menu.opening_fade.as_ref().unwrap().corners,
            [0x80000000; 4]
        );
        assert!(harness.key(egui::Key::PageDown).is_empty());
        assert!(harness.click_text("Sound").is_empty());
        assert!(harness.click_text("Texture Filter").is_empty());
        assert_eq!(harness.menu.tab, 0);
        assert!(!harness.session.dirty());
        harness.menu.advance_ui(6.0);
        assert_eq!(
            harness.menu.opening_fade.as_ref().unwrap().corners,
            [0x4c000000; 4]
        );
        harness.menu.advance_ui(8.0);
        assert_eq!(
            harness.menu.opening_fade.as_ref().unwrap().corners,
            [0x08000000; 4]
        );
        harness.menu.advance_ui(1.0);
        assert_eq!(harness.menu.opening_fade.as_ref().unwrap().corners, [0; 4]);
        harness.menu.acknowledge_painted();
        assert!(
            harness.menu.opening_active(),
            "clock completion is not a clear paint"
        );
        assert!(harness.key(egui::Key::PageDown).is_empty());
        harness.menu.acknowledge_painted();
        assert!(!harness.menu.opening_active());
        harness.settle();
        harness.key(egui::Key::PageDown);
        assert_eq!(harness.menu.tab, 1);
    }
    #[test]
    fn camp_entry_does_not_accept_a_navigation_key_held_through_the_fade() {
        let mut harness = UiHarness::new();
        harness.menu.open_from_camp();
        harness.settle();
        let enter = |pressed, repeat| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed,
            repeat,
            modifiers: Default::default(),
        };
        assert!(harness.frame(vec![enter(true, false)]).0.is_empty());
        harness.menu.advance_ui(15.0);
        harness.frame(Vec::new());
        harness.menu.acknowledge_painted();
        assert!(harness.frame(vec![enter(true, true)]).0.is_empty());
        assert!(!harness.session.dirty());
        harness.frame(vec![enter(false, false)]);
        harness.settle();
        assert!(
            harness.key(egui::Key::Enter).iter().any(|action| matches!(
                action,
                NativeSettingsAction::Edited(SettingId::AspectRatio)
            ))
        );
    }
    #[test]
    fn native_close_waits_for_the_black_packet_and_successful_paint() {
        let mut harness = UiHarness::new();
        harness.menu.begin_close();
        assert_eq!(harness.menu.closing_fade.as_ref().unwrap().corners, [0; 4]);
        harness.menu.advance_ui(1.0);
        let (_, first_run) = harness.frame(Vec::new());
        assert!(
            matches!(first_run.shapes.last().map(|shape| &shape.shape),
                Some(egui::epaint::Shape::Rect(rect)) if rect.fill.a() == 16
            ),
            "native alpha 8/128 rounds to host alpha 16/255"
        );
        harness.menu.advance_ui(13.0);
        assert_eq!(
            harness.menu.closing_fade.as_ref().unwrap().fade.working(),
            3
        );
        assert_eq!(
            harness.menu.closing_fade.as_ref().unwrap().corners,
            [0x77000000; 4]
        );
        harness.frame(Vec::new());
        harness.menu.acknowledge_painted();
        assert!(
            !harness.menu.close_ready(),
            "held status precedes the black draw"
        );
        harness.menu.advance_ui(1.0);
        harness.menu.acknowledge_painted();
        assert!(
            !harness.menu.close_ready(),
            "the previous paint was not fully black"
        );
        let (_, output) = harness.frame(Vec::new());
        assert!(matches!(output.shapes.last().map(|shape| &shape.shape),
            Some(egui::epaint::Shape::Rect(rect)) if rect.fill == egui::Color32::BLACK
        ));
        assert!(
            !harness.menu.close_ready(),
            "drawing must still reach the surface"
        );
        harness.menu.acknowledge_painted();
        assert!(harness.menu.close_ready());
        harness.menu.begin_close();
        assert!(
            harness.menu.close_ready(),
            "repeated close requests cannot restart the fade"
        );
    }
    #[test]
    fn back_during_camp_entry_closes_from_the_current_visible_colour() {
        for keyboard in [true, false] {
            let mut harness = UiHarness::new();
            harness.menu.open_from_camp();
            harness.settle();
            harness.menu.advance_ui(6.0);
            let current = harness.menu.opening_fade.as_ref().unwrap().corners;
            let actions = if keyboard {
                harness.key(egui::Key::Escape)
            } else {
                let position = harness.position("End");
                harness.click(position, egui::PointerButton::Secondary)
            };
            assert_eq!(close_intents(&actions), vec![CloseIntent::Back]);
            harness.menu.begin_close();
            assert!(harness.menu.opening_fade.is_none());
            assert_eq!(harness.menu.closing_fade.as_ref().unwrap().corners, current);
            harness.menu.advance_ui(15.0);
            harness.frame(Vec::new());
            harness.menu.acknowledge_painted();
            assert!(harness.menu.close_ready());
        }
    }
    #[test]
    fn a_failed_close_restores_the_same_page_and_draft_with_fresh_input() {
        let mut harness = UiHarness::new();
        harness.click_text("Texture Filter");
        let draft = harness.session.draft.clone();
        harness.click_text("Sound");
        harness.click_text("Output Device");
        let page = harness.menu.current().clone();
        harness.menu.begin_close();
        harness.menu.advance_ui(15.0);
        harness.frame(Vec::new());
        harness.menu.acknowledge_painted();
        assert!(harness.menu.close_ready());
        harness.menu.cancel_close();
        assert!(!harness.menu.close_ready());
        assert!(!harness.menu.input_armed);
        assert_eq!(harness.menu.current().page, page.page);
        assert_eq!(harness.menu.current().focus, page.focus);
        assert_eq!(harness.session.draft, draft);
        harness.settle();
        assert!(close_intents(&harness.key(egui::Key::Escape)).is_empty());
        assert_eq!(harness.menu.tab, 1);
        assert_eq!(harness.menu.current().page, Page::Root);
    }
    #[test]
    fn mouse_end_and_right_click_back_emit_distinct_intents() {
        let mut end = UiHarness::new();
        assert_eq!(
            close_intents(&end.click_text("End")),
            vec![CloseIntent::End]
        );
        let mut back = UiHarness::new();
        let position = back.position("End");
        assert_eq!(
            close_intents(&back.click(position, egui::PointerButton::Secondary)),
            vec![CloseIntent::Back]
        );
    }
    #[test]
    fn mouse_tab_and_setting_click_edit_the_shared_draft() {
        let mut harness = UiHarness::new();
        let actions = harness.click_text("Sound");
        assert_eq!(harness.menu.tab, 1);
        assert!(!harness.session.dirty());
        assert!(actions.iter().any(|action| matches!(
            action,
            NativeSettingsAction::Sound(crate::settings_audio::MenuSound::WindowMove)
        )));
        harness.click_text("Screen");
        let before = harness.session.draft.app.texture_filter;
        let actions = harness.click_text("Texture Filter");
        assert_ne!(harness.session.draft.app.texture_filter, before);
        assert!(harness.session.dirty());
        assert!(actions.iter().any(|action| matches!(
            action,
            NativeSettingsAction::Edited(SettingId::TextureFilter)
        )));
        assert!(close_intents(&actions).is_empty());
    }
    #[test]
    fn keyboard_end_and_back_follow_the_visible_footer_path() {
        let mut harness = UiHarness::new();
        for _ in 0..5 {
            harness.key(egui::Key::ArrowDown);
        }
        assert_eq!(harness.menu.current().focus, Focus::End);
        assert_eq!(
            close_intents(&harness.key(egui::Key::Enter)),
            vec![CloseIntent::End]
        );
        let mut harness = UiHarness::new();
        assert_eq!(
            close_intents(&harness.key(egui::Key::Escape)),
            vec![CloseIntent::Back]
        );
    }
    #[test]
    fn footer_actions_navigate_horizontally_without_activating() {
        for tab in 0..TABS.len() {
            let mut harness = UiHarness::new();
            harness.menu.tab = tab;
            harness.menu.current_mut().focus = Focus::End;
            for direction in [egui::Key::ArrowLeft, egui::Key::ArrowRight] {
                for expected in [Focus::Defaults, Focus::End] {
                    let actions = harness.key(direction);
                    assert_eq!(harness.menu.current().focus, expected);
                    assert!(close_intents(&actions).is_empty());
                    assert!(harness.menu.reset.is_none());
                    assert!(!harness.session.dirty());
                    assert!(matches!(
                        actions.as_slice(),
                        [NativeSettingsAction::Sound(
                            crate::settings_audio::MenuSound::Cursor
                        )]
                    ));
                }
            }
            harness.key(egui::Key::ArrowRight);
            assert!(close_intents(&harness.key(egui::Key::Enter)).is_empty());
            assert!(matches!(harness.menu.reset, Some(ResetTarget::Tab)));
            assert!(!harness.session.dirty());
            harness.settle();
            harness.key(egui::Key::Escape);
            harness.settle();
            assert!(harness.menu.reset.is_none());
            harness.key(egui::Key::ArrowLeft);
            assert_eq!(
                close_intents(&harness.key(egui::Key::Enter)),
                vec![CloseIntent::End]
            );
        }
        let mut harness = UiHarness::new();
        harness.menu.current_mut().focus = Focus::End;
        harness.controls.require_release();
        for direction in [egui::Key::ArrowLeft, egui::Key::ArrowRight] {
            assert!(harness.key(direction).is_empty());
            assert_eq!(harness.menu.current().focus, Focus::End);
        }
    }
    #[test]
    fn mouse_nested_back_returns_one_page_and_preserves_tab() {
        let mut harness = UiHarness::new();
        harness.click_text("Sound");
        harness.click_text("Audio Language");
        assert_eq!(harness.menu.current().page, Page::AudioLanguage);
        harness.settle();
        let position = harness.position("English");
        let actions = harness.click(position, egui::PointerButton::Secondary);
        assert!(close_intents(&actions).is_empty());
        assert_eq!(harness.menu.current().page, Page::Root);
        assert_eq!(harness.menu.tab, 1);
        harness.settle();
        let position = harness.position("End");
        assert_eq!(
            close_intents(&harness.click(position, egui::PointerButton::Secondary)),
            vec![CloseIntent::Back]
        );
    }
    fn rendered_text_bounds(output: &egui::FullOutput, label: &str) -> egui::Rect {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.job.text == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("rendered text {label} missing"))
    }
    #[test]
    fn focused_arrows_follow_displayed_values_with_equal_small_gaps() {
        let mut harness = UiHarness::new();
        for (focus, value) in [
            (0, "16:9"),
            (1, "Off"),
            (2, "Bilinear"),
            (3, "Console"),
            (4, "On"),
        ] {
            harness.menu.current_mut().focus = Focus::Row(focus);
            let (_, output) = harness.frame(Vec::new());
            let value = rendered_text_bounds(&output, value);
            let left = rendered_text_bounds(&output, "<");
            let right = rendered_text_bounds(&output, ">");
            let left_gap = value.left() - left.right();
            let right_gap = right.left() - value.right();
            assert!(
                (left_gap - right_gap).abs() < 0.1,
                "unequal arrow gaps {left_gap}/{right_gap}"
            );
            assert!(
                right_gap > 0.0 && right_gap < value.height() * 0.5,
                "right arrow is detached from the displayed value"
            );
        }
    }
    #[test]
    fn ordinary_settings_have_no_subheading_or_explanatory_footer() {
        let mut harness = UiHarness::new();
        let (_, output) = harness.frame(Vec::new());
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!labels.contains(&"Display"));
        assert!(!labels.contains(&"Rendering"));
        assert!(!labels.iter().any(|label| label.starts_with("Preview")
            || label.starts_with("Save the draft")
            || label.starts_with("Restore this tab")));
        harness.click_text("Sound");
        harness.click_text("Audio Language");
        harness.settle();
        let (_, output) = harness.frame(Vec::new());
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.job.text == "Audio Language")));
    }
    #[test]
    fn held_input_guard_is_silent_and_capture_still_has_cancel_recovery() {
        use crate::game_settings::{BindingEditTarget, BindingSource, Ps2Button, Ps2Target};
        let mut harness = UiHarness::new();
        harness.controls.require_release();
        for tab in 0..TABS.len() {
            harness.menu.tab = tab;
            let (_, output) = harness.frame(Vec::new());
            assert!(harness.controls.waiting_for_release());
            assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::epaint::Shape::Text(text) if text.galley.job.text.contains("Release held"))));
        }
        harness.menu.tab = 2;
        harness.controls.begin_capture(
            BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
            BindingSource::Keyboard,
            false,
        );
        harness.settle();
        let (_, output) = harness.frame(Vec::new());
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(labels.contains(&"Press keyboard key. Escape cancels."));
        assert!(!labels.iter().any(|label| label.contains("Release held")));
        assert!(harness.controls.waiting_for_release());
        assert!(close_intents(&harness.key(egui::Key::Escape)).is_empty());
        assert!(!harness.controls.capturing());
        assert!(harness.controls.waiting_for_release());
    }
    #[test]
    fn choosing_nearest_removes_anisotropic_taps_and_records_both_edits() {
        use crate::materials::{TextureFilter, TextureFiltering};
        for sampling in TextureFiltering::ALL
            .into_iter()
            .filter(|sampling| matches!(sampling, TextureFiltering::Anisotropic(_)))
        {
            let mut harness = UiHarness::new();
            harness.session.draft.app.texture_filter = TextureFilter::Bilinear;
            harness.session.draft.app.texture_filtering = sampling;
            let actions = harness.click_text("Texture Filter");
            assert_eq!(
                harness.session.draft.app.texture_filter,
                TextureFilter::Nearest
            );
            assert_eq!(
                harness.session.draft.app.texture_filtering,
                TextureFiltering::Mipmapped
            );
            let edits = actions
                .iter()
                .filter_map(|action| {
                    if let NativeSettingsAction::Edited(id) = action {
                        Some(*id)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            assert_eq!(
                edits,
                vec![SettingId::TextureFilter, SettingId::TextureSampling]
            );
            let recorded = harness.session.edited_ids();
            assert!(recorded.contains(&SettingId::TextureFilter));
            assert!(recorded.contains(&SettingId::TextureSampling));
            for _ in 0..4 {
                harness.menu.current_mut().focus = Focus::Row(3);
                harness.key(egui::Key::ArrowRight);
                assert!(!matches!(
                    harness.session.draft.app.texture_filtering,
                    TextureFiltering::Anisotropic(_)
                ));
            }
        }
    }
    #[test]
    fn choosing_nearest_preserves_compatible_sampling_without_extra_edit() {
        use crate::materials::{TextureFilter, TextureFiltering};
        for sampling in [TextureFiltering::Console, TextureFiltering::Mipmapped] {
            let mut harness = UiHarness::new();
            harness.session.draft.app.texture_filter = TextureFilter::Bilinear;
            harness.session.draft.app.texture_filtering = sampling;
            let actions = harness.click_text("Texture Filter");
            assert_eq!(
                harness.session.draft.app.texture_filter,
                TextureFilter::Nearest
            );
            assert_eq!(harness.session.draft.app.texture_filtering, sampling);
            assert!(!actions.iter().any(|action| matches!(
                action,
                NativeSettingsAction::Edited(SettingId::TextureSampling)
            )));
        }
    }
    #[test]
    fn root_navigation_reaches_end_and_preserves_tab_focus() {
        let mut menu = NativeSettings::new();
        for _ in 0..5 {
            menu.move_focus(1, 5);
        }
        assert_eq!(menu.current().focus, Focus::End);
        menu.switch_tab(1);
        menu.move_focus(1, 6);
        menu.switch_tab(-1);
        assert_eq!(menu.current().focus, Focus::End);
        menu.current_mut().focus = Focus::Row(0);
        menu.move_focus(-1, 5);
        assert_eq!(menu.current().focus, Focus::Defaults);
        menu.move_focus(-1, 5);
        assert_eq!(menu.current().focus, Focus::End);
    }
    #[test]
    fn nested_back_preserves_caller_page_and_root_back_is_explicit() {
        let mut menu = NativeSettings::new();
        let mut actions = Vec::new();
        menu.push_page(Page::AdvancedGroups);
        menu.push_page(Page::AdvancedBindings(
            crate::game_actions::ActionGroup::Menus,
        ));
        menu.back(&mut actions);
        assert_eq!(menu.current().page, Page::AdvancedGroups);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, NativeSettingsAction::Close(_)))
        );
        menu.back(&mut actions);
        menu.back(&mut actions);
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, NativeSettingsAction::Close(CloseIntent::Back)))
        );
    }
    #[test]
    fn long_pages_keep_focused_row_visible_and_remember_nested_tab() {
        let mut menu = NativeSettings::new();
        menu.tab = 2;
        menu.push_page(Page::SimpleBindings);
        for _ in 0..15 {
            menu.move_focus(1, 28);
        }
        let position = menu.current().clone();
        if let Focus::Row(row) = position.focus {
            assert!(row >= position.first_row && row < position.first_row + PAGE_ROWS);
        } else {
            panic!("nested page must keep a row focus");
        }
        menu.switch_tab(1);
        menu.switch_tab(-1);
        assert_eq!(menu.current().focus, position.focus);
        assert_eq!(menu.current().first_row, position.first_row);
        assert_eq!(menu.current().page, position.page);
    }
}

/// The Settings child's source ColorFade and the host presentation barrier.
struct SettingsFade {
    fade: ColorFade,
    corners: [u32; 4],
    finished: bool,
    rendered: bool,
    painted: bool,
}
impl SettingsFade {
    fn new(start: u32, end: u32, flags: u32) -> Self {
        // USA CInitialSetting::Loading/Exit use duration 15, phase 0.
        // Camp runs after SceneAfter; its nested child setter Runs once,
        // publishing the start colour before advancing the source clock.
        let mut fade = ColorFade::new(start, end, 15.0, flags, 0)
            .expect("authored Settings fade parameters are valid");
        let corners = fade
            .run(1.0, false)
            .expect("authored Settings fade update is valid")
            .expect("new Settings fade is active");
        Self {
            fade,
            corners,
            finished: false,
            rendered: false,
            painted: false,
        }
    }
    fn advance(&mut self, mut sync: f32) {
        while sync > 0.0 && !self.finished {
            // Run draws the previous clock. A held working()==3 alone can
            // still describe the preceding, partly transparent packet.
            let step = sync.min(1.0);
            self.corners = self
                .fade
                .run(step, false)
                .expect("authored Settings fade update is valid")
                .unwrap_or([self.fade.target_color(); 4]);
            self.finished =
                self.fade.working() != 1 && self.corners == [self.fade.target_color(); 4];
            self.rendered = false;
            sync -= step;
        }
    }
    fn acknowledge_painted(&mut self) {
        if self.rendered {
            self.painted = true;
        }
    }
    fn ready(&self) -> bool {
        self.finished && self.painted
    }
}

impl NativeSettings {
    /// Host-owned 60 Hz UI Run; redraw never advances the native cursor.
    pub(crate) fn advance_ui(&mut self, sync: f32) {
        if !sync.is_finite() || sync <= 0.0 {
            return;
        }
        self.intro_ticks = (self.intro_ticks + sync).min(3.0);
        if let Some(fade) = self.opening_fade.as_mut().or(self.closing_fade.as_mut()) {
            fade.advance(sync);
        }
        let target = self.cursor_target();
        if target != self.cursor_destination {
            self.cursor_destination = target;
            self.cursor_frames = 6.0;
        }
        if let Some(target) = target {
            let current = self.cursor_current.unwrap_or(target);
            self.cursor_current = Some(lycoris_engine::cursor_orbit::moving_position(
                current,
                target,
                self.cursor_frames,
                sync,
            ));
            self.cursor_frames = (self.cursor_frames - sync).max(0.0);
        } else {
            self.cursor_current = None;
        }
    }
    /// Exit uses the original held 15-Run fade, including immediate Back during entry.
    pub(crate) fn begin_close(&mut self) {
        if self.closing_fade.is_some() {
            return;
        }
        let start = self.opening_fade.take().map_or(0, |fade| fade.corners[0]);
        self.closing_fade = Some(SettingsFade::new(start, 0x80000000, 0x11));
        self.input_armed = false;
    }
    /// The host calls this only after the Settings surface was successfully painted.
    pub(crate) fn acknowledge_painted(&mut self) {
        if let Some(fade) = &mut self.closing_fade {
            fade.acknowledge_painted();
        } else if let Some(fade) = &mut self.opening_fade {
            let was_ready = fade.ready();
            fade.acknowledge_painted();
            if !was_ready && fade.ready() {
                // Inputs held during entry must be released before normal navigation.
                self.input_armed = false;
            }
        }
    }
    pub(crate) fn close_ready(&self) -> bool {
        self.closing_fade.as_ref().is_some_and(SettingsFade::ready)
    }
    /// Completion errors restore the current page and require a fresh input edge.
    pub(crate) fn cancel_close(&mut self) {
        self.opening_fade = None;
        self.closing_fade = None;
        self.input_armed = false;
    }
    fn opening_active(&self) -> bool {
        self.opening_fade.as_ref().is_some_and(|fade| !fade.ready())
    }
    fn paint_fade(&mut self, ui: &egui::Ui) {
        if let Some(fade) = self.closing_fade.as_mut().or(self.opening_fade.as_mut()) {
            // Phase 0 is a uniform viewport quad. GS alpha 128 is fully opaque.
            let alpha = (((fade.corners[0] >> 24).min(128) * 255 + 64) / 128) as u8;
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, egui::Color32::from_black_alpha(alpha));
            fade.rendered = fade.finished;
        }
    }
    fn text_alpha(&self, alpha: u8) -> u8 {
        if self.artwork.is_none() {
            return alpha;
        }
        // PAF 0x1B4 adds source alpha 42,43,43 on the first three UI ticks.
        let source = if self.intro_ticks < 1.0 {
            0.0
        } else if self.intro_ticks < 2.0 {
            42.0
        } else if self.intro_ticks < 3.0 {
            85.0
        } else {
            128.0
        };
        (f32::from(alpha) * source / 128.0).round() as u8
    }
}
