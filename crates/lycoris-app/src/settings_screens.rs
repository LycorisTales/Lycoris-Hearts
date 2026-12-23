//! The Settings menu in the shape of the game's own Config menu.
//!
//! The top menu and each category use the top-menu window's layout (PAF
//! 0x1B2: a title, up to six rows at 44 px pitch, End). Every option opens
//! the setting window (PAF 0x1B8): up to five choices at 32 px pitch,
//! an underline marker on the stored value and a three-line comment that
//! follows the cursor. Confirm applies at once and the window stays open;
//! Back returns to the row it came from. The game's own rows keep their
//! message data 9 packets; the app's own rows use the same layout with its
//! own text.
use crate::{
    game_settings::{ControllerDeviceView, ControlsEditor},
    native_settings::{NativeSettingsContext, NativeSettingsPicker, Page, RowAction},
    settings_service::{SettingId, SettingsSession},
    settings_text as words,
};

/// Text a window draws: a packet of message data 9, or the app's own words.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScreenText {
    Packet(u16),
    Plain(String),
    /// A character's name as the loaded disc's roster spells it (Japanese on
    /// the Japanese disc), with the English name for a host drawing without
    /// the disc.
    Name {
        character: u16,
        english: String,
    },
}
impl ScreenText {
    pub(crate) fn plain(text: &str) -> Self {
        Self::Plain(text.into())
    }
    /// The USA wording, for a host drawing without the source message file.
    pub(crate) fn english(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Name { english, .. } => english,
            Self::Packet(packet) => PACKETS.get(usize::from(*packet)).copied().unwrap_or(""),
        }
    }
}

/// USA message data 9 (disc file 204), packets 0..=33.
const PACKETS: [&str; 34] = [
    "Settings Menu",
    "Screen",
    "Vibration",
    "Sound",
    "Voices",
    "Battle Camera",
    "Event Skip",
    "End",
    " 4:3",
    "Standard television mode.\nUse this if you do not have a\nwide screen television.",
    " 16:9",
    "Wide screen television mode.\nChanges picture aspect ratio\nfor wide screen televisions.",
    "On",
    "Enable Vibration Mode.",
    "Off",
    "Disable Vibration Mode.",
    "Mono",
    "The simple choice if you have\na mono television.",
    "Stereo",
    "Choose this if you have a stereo\ntelevision or are playing the sound\nthrough a stereo system.",
    "Headphones",
    "Choose this if you are playing\nthe game with headphones.",
    "Speaker Settings",
    "Set up your speakers for use\nwith Dolby Surround.",
    "Voice Only",
    "Display subtitles for non-voiced\nevents only.",
    "Voice + Text",
    "Play all voices and display\nall subtitles.",
    "Text Only",
    "Disable voices and display\nsubtitles only.",
    "Manual",
    "Control the camera yourself.",
    "Homing",
    "Automatic camera that generally\nfollows your target.",
];

// ------------------------------------------------------------------ layout

/// The 640x448 plane positions of PAF 0x1B2/0x1B8 (PAF + (320, 224)).
pub(crate) const ROW_X: f32 = 307.0;
pub(crate) const TOP_ROW_Y: f32 = 94.0;
pub(crate) const TOP_PITCH: f32 = 44.0;
pub(crate) const TOP_ROWS: usize = 6;
pub(crate) const END_AT: [f32; 2] = [170.0, 369.0];
/// Size of the version label relative to End.
pub(crate) const VERSION_SCALE: f32 = 0.62;
pub(crate) const OPTION_ROW_Y: f32 = 116.0;
pub(crate) const OPTION_PITCH: f32 = 32.0;
pub(crate) const OPTION_ROWS: usize = 5;
pub(crate) const TITLE_AT: [f32; 2] = [291.0, 30.0];
pub(crate) const COMMENT_AT: [f32; 2] = [156.0, 282.0];
/// The option comment's line pitch, 0x1C.
pub(crate) const COMMENT_PITCH: f32 = 28.0;
pub(crate) const COMMENT_LINES: usize = 5;
/// Where a step row's value starts, right of its label.
pub(crate) const VALUE_OFFSET: f32 = 170.0;
/// Custom Voices' value column: past "Light Guardsman".
pub(crate) const VOICE_VALUE_OFFSET: f32 = 220.0;
/// Mods is the app's own window: its rows start this much further left
/// (near the comment's left edge) so longer mod names fit. Every other
/// window keeps the original layout.
pub(crate) const MODS_ROW_SHIFT: f32 = -140.0;
/// Mods' value column, from the shifted label: where Custom Voices' stands.
pub(crate) const MODS_VALUE_OFFSET: f32 = VOICE_VALUE_OFFSET - MODS_ROW_SHIFT;
/// The marker's alpha once faded in (PAF 0x1BA: +12 for three frames).
pub(crate) const MARKER_ALPHA: f32 = 36.0;

/// Where the source's PAF 0x1B2/0x1B8 put the row objects. The cursor reads
/// its target from the object, so a source that moves them (a modded top menu
/// with seven row slots and End as object 9) moves the cursor too.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuLayout {
    /// Top-menu rows: objects 2.. up to End, the last object.
    pub top_rows: Vec<[f32; 2]>,
    pub end_at: [f32; 2],
    /// Option rows: objects 2..6.
    pub option_rows: Vec<[f32; 2]>,
    /// The top menu's title (object 1) and the option window's (object 1).
    pub top_title: [f32; 2],
    pub option_title: [f32; 2],
    /// The option window's comment (object 8).
    pub comment_at: [f32; 2],
    /// Each window object's text box height in plane units (32 times its
    /// vertical scale), by object index: the top menu's and the option
    /// window's. Empty without a source.
    pub top_boxes: Vec<f32>,
    pub option_boxes: Vec<f32>,
}
impl Default for MenuLayout {
    /// USA PAF 0x1B2/0x1B8.
    fn default() -> Self {
        Self {
            top_rows: (0..TOP_ROWS)
                .map(|row| [ROW_X, TOP_ROW_Y + row as f32 * TOP_PITCH])
                .collect(),
            end_at: END_AT,
            option_rows: (0..OPTION_ROWS)
                .map(|row| [ROW_X, OPTION_ROW_Y + row as f32 * OPTION_PITCH])
                .collect(),
            top_title: TITLE_AT,
            option_title: TITLE_AT,
            comment_at: COMMENT_AT,
            top_boxes: Vec::new(),
            option_boxes: Vec::new(),
        }
    }
}
impl MenuLayout {
    /// A row slot's label position; slots past the authored ones continue
    /// the last pitch.
    pub(crate) fn row(&self, kind: WindowKind, slot: usize) -> [f32; 2] {
        let (rows, pitch) = match kind {
            WindowKind::Top => (&self.top_rows, TOP_PITCH),
            WindowKind::Option => (&self.option_rows, OPTION_PITCH),
        };
        match (rows.get(slot), rows.last()) {
            (Some(at), _) => *at,
            (None, Some(last)) => [last[0], last[1] + (slot + 1 - rows.len()) as f32 * pitch],
            (None, None) => [ROW_X, slot as f32 * pitch],
        }
    }
    /// The top menu's usable row slots.
    pub(crate) fn top_slots(&self) -> usize {
        self.top_rows.len().min(TOP_ROWS)
    }
    /// The cursor's target: the label's x and its 32-high box bottom at
    /// scale 1.4, minus five.
    pub(crate) fn cursor_point(&self, kind: WindowKind, slot: usize) -> [f32; 2] {
        let [x, y] = self.row(kind, slot);
        [x, y + 32.0 * 1.4 - 5.0]
    }
    pub(crate) fn end_cursor(&self) -> [f32; 2] {
        [self.end_at[0], self.end_at[1] + 32.0 * 1.4 - 5.0]
    }
}
/// PAF 0x1B4/0x1BA open (and 0x1B6/0x1BC exit) alpha: +42, +43, +43.
pub(crate) fn window_ramp(ticks: f32) -> u8 {
    if ticks < 1.0 {
        0
    } else if ticks < 2.0 {
        42
    } else if ticks < 3.0 {
        85
    } else {
        128
    }
}

// ------------------------------------------------------------------- frame

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowKind {
    /// The top-menu window, PAF 0x1B2.
    Top,
    /// The option window, PAF 0x1B8.
    Option,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameRow {
    pub text: ScreenText,
    pub value: Option<String>,
    pub dim: bool,
}

/// One window as the renderer draws it this frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameWindow {
    pub kind: WindowKind,
    /// The window's alpha on the GS 0..=128 scale.
    pub alpha: u8,
    pub title: ScreenText,
    pub rows: Vec<FrameRow>,
    /// The top menu's End footer.
    pub end: Option<ScreenText>,
    /// Value-marker alphas (0..=36) for the visible option rows.
    pub markers: [u8; OPTION_ROWS],
    pub comment: Option<ScreenText>,
    /// Rows hidden above and below the visible ones.
    pub more: [bool; 2],
    /// Where a row's value starts, right of its label ([`VALUE_OFFSET`];
    /// further for Custom Voices, whose names are long).
    pub value_offset: f32,
    /// How far the rows (labels, values, markers) move across from the
    /// window's own place: 0, or [`MODS_ROW_SHIFT`] for Mods.
    pub row_shift: f32,
    /// Speaker Settings draws the speaker room (object 127) behind itself.
    pub room: Option<RoomFrame>,
}

/// What the speaker room shows: the four configured speakers at their
/// stored angles, Flau where the player walked her (room x, z), and the
/// focused speaker's slot with whether it is picked up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoomFrame {
    pub angles: [u16; 4],
    pub flau: [f32; 2],
    pub focus: Option<(usize, bool)>,
}

/// What `SettingsArtwork` draws over the parchment, newest window last.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SettingsFrame {
    pub windows: Vec<FrameWindow>,
    pub show_version: bool,
}

// ------------------------------------------------------------------- model

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Display,
    Sound,
    Voices,
    Controls,
    Game,
    Developer,
}
impl Category {
    pub(crate) fn label(self) -> ScreenText {
        match self {
            Self::Display => words::screen("menu.display"),
            Self::Sound => words::screen("menu.sound"),
            Self::Voices => words::screen("menu.voices"),
            Self::Controls => words::screen("menu.controls"),
            Self::Game => words::screen("menu.game"),
            Self::Developer => words::screen("menu.developer"),
        }
    }
    /// The top menu's rows. Developer appears only with `--debug-menu`.
    pub(crate) fn visible(developer: bool) -> Vec<Self> {
        let mut all = vec![
            Self::Display,
            Self::Sound,
            Self::Voices,
            Self::Controls,
            Self::Game,
        ];
        if developer {
            all.push(Self::Developer);
        }
        all
    }
}

/// Custom Voices' shortcuts: a language for everyone, the humans or the
/// non-humans of the voice cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceShortcut {
    AllEnglish,
    AllJapanese,
    HumansEnglish,
    HumansJapanese,
    NonhumansEnglish,
    NonhumansJapanese,
}
impl VoiceShortcut {
    pub(crate) const ALL: [(Self, &'static str); 6] = [
        (Self::AllEnglish, "voice_custom.all_english"),
        (Self::AllJapanese, "voice_custom.all_japanese"),
        (Self::HumansEnglish, "voice_custom.humans_english"),
        (Self::HumansJapanese, "voice_custom.humans_japanese"),
        (Self::NonhumansEnglish, "voice_custom.nonhumans_english"),
        (Self::NonhumansJapanese, "voice_custom.nonhumans_japanese"),
    ];
    /// Which rows it sets (`None` is all, else humans or non-humans) and
    /// whether to Japanese.
    fn target(self) -> (Option<bool>, bool) {
        match self {
            Self::AllEnglish => (None, false),
            Self::AllJapanese => (None, true),
            Self::HumansEnglish => (Some(true), false),
            Self::HumansJapanese => (Some(true), true),
            Self::NonhumansEnglish => (Some(false), false),
            Self::NonhumansJapanese => (Some(false), true),
        }
    }
    /// Set the rows it names; the others keep their choice. Custom counts
    /// Genius with the humans.
    pub(crate) fn apply(self, japanese: &mut std::collections::BTreeSet<String>) {
        let (humans, to_japanese) = self.target();
        for row in lycoris_formats::voice_cast::cast().rows() {
            if humans.is_some_and(|humans| humans != row.human) {
                continue;
            }
            if to_japanese {
                japanese.insert(row.name.to_owned());
            } else {
                japanese.remove(row.name);
            }
        }
    }
}

/// Rows of the Custom Voices window above the cast: the shortcuts.
pub(crate) const VOICE_CUSTOM_SHORTCUTS: usize = VoiceShortcut::ALL.len();

/// What an Upscaled Textures row asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpscaledChange {
    On,
    Off,
    Rebuild,
    Remove,
}

impl UpscaledChange {
    /// Whether the change loads the loaded game again: every change to what
    /// it draws its textures from does, and a rebuild always.
    pub(crate) fn restarts(self, loaded: bool) -> bool {
        let drawn = crate::upscaled::active().is_some();
        loaded
            && match self {
                Self::On => !drawn,
                Self::Off | Self::Remove => drawn,
                Self::Rebuild => true,
            }
    }
}

/// The Yes and No rows confirming an Upscaled Textures change, with the
/// disk space it takes or frees where it writes or deletes the cache.
fn upscaled_confirm_rows(
    change: UpscaledChange,
    context: &NativeSettingsContext,
) -> Vec<OptionRow> {
    let disk = context.upscaled_disk.unwrap_or(crate::upscaled::DiskUse {
        held: 0,
        to_prepare: crate::upscaled::BAKE_BYTES,
    });
    let restarts = change.restarts(context.source.is_some());
    let sized = |key: &str, bytes: u64| {
        ScreenText::Plain(words::fill(
            key,
            &[("size", &crate::upscaled::gigabytes(bytes))],
        ))
    };
    let mut yes = OptionRow::keyed_command(
        "upscaled_restart.restart",
        RowAction::ConfirmUpscaled(change),
    );
    let mut no = OptionRow::keyed_command("upscaled_restart.keep", RowAction::KeepPlaying);
    match change {
        UpscaledChange::On if disk.to_prepare > 0 => {
            yes.comment = sized("upscaled_restart.prepare_help", disk.to_prepare);
        }
        UpscaledChange::Rebuild => {
            yes.comment = sized("upscaled_restart.rebuild_help", crate::upscaled::BAKE_BYTES);
        }
        UpscaledChange::Remove => {
            yes.comment = if restarts {
                sized("upscaled_remove.restart_help", disk.held)
            } else {
                sized("upscaled_remove.remove_help", disk.held)
            };
            no.comment = words::screen("upscaled_remove.keep_help");
        }
        _ => {}
    }
    vec![yes, no]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OptionId {
    Screen,
    KeepEventsFramed,
    MovieAspect,
    Fullscreen,
    Resolution,
    AntiAliasing,
    TextureQuality,
    /// The textures upscaled for the loaded game: on, off, made again or
    /// removed.
    UpscaledTextures,
    /// A change to them that restarts the loaded game: restart, or cancel.
    UpscaledRestart(UpscaledChange),
    DepthOfField,
    BlackBars,
    SoundMode,
    Speakers,
    Volume,
    Mute,
    OutputDevice,
    VoiceMode,
    VoiceLanguage,
    /// Custom's list: the shortcuts, then every voice cast row.
    VoiceCustom,
    /// A shortcut's "are you sure" window.
    VoiceShortcut(VoiceShortcut),
    Vibration,
    HapticStrength,
    TouchControls,
    Controller,
    /// The controller works while the window is not in focus, or not.
    BackgroundInput,
    /// Which of Cross and Circle confirms in menus.
    ConfirmButton,
    StickDeadzone,
    BattleCamera,
    /// Scenes offer a skip prompt, or not.
    EventSkip,
    TextFont,
    /// What the save and load lists name each save by.
    SavePlaceNames,
    /// Progress for apps on this device or the local network, or none.
    DataFeed,
    /// The mods in the mods folder, each with its switch.
    Mods,
    /// Leaving Mods with switches changed while a game is loaded: restart
    /// the game to apply them, or drop them.
    ModsRestart,
    /// Unload the game for the startup screen's list, or keep playing.
    ChangeGame,
    /// Every setting back to its default, or keep them.
    RestoreDefaults,
}
impl OptionId {
    pub(crate) fn title(self) -> ScreenText {
        words::screen(match self {
            Self::Screen => "aspect_ratio.title",
            Self::KeepEventsFramed => "keep_events.title",
            Self::MovieAspect => "movie_aspect.title",
            Self::Vibration => "vibration.title",
            Self::BattleCamera => "battle_camera.title",
            Self::EventSkip => "event_skip.title",
            Self::Speakers => "speakers.title",
            Self::Fullscreen => "display_mode.title",
            Self::Resolution => "resolution.title",
            Self::AntiAliasing => "anti_aliasing.title",
            Self::TextureQuality => "texture_quality.title",
            Self::UpscaledTextures => "upscaled_textures.title",
            Self::UpscaledRestart(UpscaledChange::Remove) => "upscaled_remove.title",
            Self::UpscaledRestart(_) => "upscaled_restart.title",
            Self::DepthOfField => "depth_of_field.title",
            Self::BlackBars => "black_bars.title",
            Self::SoundMode => "sound_mode.title",
            Self::Volume => "volume.title",
            Self::Mute => "mute.title",
            Self::OutputDevice => "output_device.title",
            Self::VoiceMode => "voice_mode.title",
            Self::VoiceLanguage => "voice_language.title",
            Self::VoiceCustom => "voice_custom.title",
            Self::VoiceShortcut(_) => "voice_shortcut.title",
            Self::HapticStrength => "haptic_strength.title",
            Self::TouchControls => "touch_controls.title",
            Self::Controller => "controller.title",
            Self::BackgroundInput => "background_input.title",
            Self::ConfirmButton => "confirm_button.title",
            Self::StickDeadzone => "stick_deadzone.title",
            Self::TextFont => "text_font.title",
            Self::SavePlaceNames => "save_place_names.title",
            Self::DataFeed => "data_feed.title",
            Self::Mods => "mods.title",
            Self::ModsRestart => "mods_restart.title",
            Self::ChangeGame => "change_game.title",
            Self::RestoreDefaults => "restore_defaults.title",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Option(OptionId),
    Page(Page),
}
#[derive(Clone, Debug)]
pub(crate) struct CategoryRow {
    pub label: ScreenText,
    pub entry: Entry,
}
impl CategoryRow {
    fn option(option: OptionId) -> Self {
        Self {
            label: option.title(),
            entry: Entry::Option(option),
        }
    }
    fn page(key: &str, page: Page) -> Self {
        Self {
            label: words::screen(key),
            entry: Entry::Page(page),
        }
    }
}

pub(crate) fn category_rows(
    category: Category,
    session: &SettingsSession,
    devices: &[ControllerDeviceView],
    context: &NativeSettingsContext<'_>,
) -> Vec<CategoryRow> {
    match category {
        Category::Display => [
            OptionId::Screen,
            OptionId::KeepEventsFramed,
            OptionId::MovieAspect,
            OptionId::Fullscreen,
            OptionId::Resolution,
            OptionId::AntiAliasing,
            OptionId::TextureQuality,
            OptionId::UpscaledTextures,
            OptionId::DepthOfField,
            OptionId::BlackBars,
        ]
        .into_iter()
        .filter(|&option| {
            (option != OptionId::Fullscreen || crate::game_settings::WINDOW_MODE_SETTING)
                // Only Fit to window extends the picture past the events'
                // 16:9 composition.
                && (option != OptionId::KeepEventsFramed
                    || session.draft.game.aspect_ratio.fit_window())
        })
        .map(CategoryRow::option)
        .collect(),
        Category::Sound => [
            OptionId::SoundMode,
            OptionId::Volume,
            OptionId::Mute,
            OptionId::OutputDevice,
        ]
        .into_iter()
        .filter(|&option| {
            option != OptionId::OutputDevice || crate::game_settings::OUTPUT_DEVICE_SETTING
        })
        .map(CategoryRow::option)
        .collect(),
        Category::Voices => vec![
            CategoryRow::option(OptionId::VoiceMode),
            CategoryRow::option(OptionId::VoiceLanguage),
        ],
        Category::Controls => {
            let game = &session.draft.game;
            let dualsense = selected_device(session, devices)
                .is_some_and(|device| device.kind == lycoris_input_windows::DeviceKind::DualSense)
                && crate::game_settings::DUALSENSE_HD_HAPTICS;
            let mut rows = vec![CategoryRow::option(OptionId::Vibration)];
            if dualsense
                && game.vibration
                && game.dualsense_feedback == crate::game_settings::DualSenseFeedback::Haptics
            {
                rows.push(CategoryRow::option(OptionId::HapticStrength));
            }
            rows.push(CategoryRow::option(OptionId::Controller));
            // The touch controls send pad buttons directly: no bindings to
            // remap and no stick to calibrate, only their own rows.
            if game.selected_device.as_deref() == Some(crate::touch_overlay::DEVICE_ID) {
                rows.push(CategoryRow::option(OptionId::ConfirmButton));
                rows.push(CategoryRow::option(OptionId::TouchControls));
            } else {
                rows.extend([
                    CategoryRow::page(
                        "button_mapping.title",
                        Page::SimpleBindings { details: false },
                    ),
                    CategoryRow::option(OptionId::StickDeadzone),
                    CategoryRow::option(OptionId::ConfirmButton),
                ]);
                // A phone or tablet has no window that loses focus.
                if !crate::touch_overlay::TOUCH_CONTROLS {
                    rows.push(CategoryRow::option(OptionId::BackgroundInput));
                }
                if crate::touch_overlay::TOUCH_CONTROLS {
                    rows.push(CategoryRow::option(OptionId::TouchControls));
                }
            }
            rows
        }
        Category::Game => {
            let mut rows = vec![
                CategoryRow::option(OptionId::BattleCamera),
                CategoryRow::option(OptionId::EventSkip),
            ];
            if context.message_font_supported {
                rows.push(CategoryRow::option(OptionId::TextFont));
            }
            rows.push(CategoryRow::option(OptionId::SavePlaceNames));
            if !cfg!(target_os = "ios") {
                rows.push(CategoryRow::option(OptionId::DataFeed));
            }
            // With a game or without one: changes apply at the next load.
            rows.push(CategoryRow::option(OptionId::Mods));
            // Back to the startup screen's game list, while a game is up.
            if context.source.is_some() {
                rows.push(CategoryRow::option(OptionId::ChangeGame));
            }
            // Last, after everything it restores.
            rows.push(CategoryRow::option(OptionId::RestoreDefaults));
            rows
        }
        Category::Developer => {
            let mut rows = Vec::new();
            // The recording tracks need both languages' voices.
            if context.english_voice_available && context.japanese_voice_available {
                rows.push(CategoryRow::page("developer.recording", Page::Recording));
            }
            rows.push(CategoryRow::page(
                "developer.advanced_controls",
                Page::AdvancedControls,
            ));
            if context.message_font_supported {
                rows.push(CategoryRow::page(
                    "developer.font_details",
                    Page::MessageText,
                ));
            }
            rows
        }
    }
}

#[derive(Clone)]
pub(crate) enum OptionKind {
    /// Confirm stores this row's value (`Decide`).
    Choice,
    /// Left and right change the value shown beside the label.
    Step,
    /// Confirm runs a command (file picker, restore, ...).
    Command(RowAction),
}
#[derive(Clone)]
pub(crate) struct OptionRow {
    pub label: ScreenText,
    pub comment: ScreenText,
    pub value: Option<String>,
    pub kind: OptionKind,
    pub enabled: bool,
}
impl OptionRow {
    /// A choice worded by `key` and `key_help` in settings_text.toml.
    fn keyed(key: &str) -> Self {
        Self {
            label: words::screen(key),
            comment: words::screen(&format!("{key}_help")),
            value: None,
            kind: OptionKind::Choice,
            enabled: true,
        }
    }
    fn keyed_step(key: &str, value: String) -> Self {
        Self {
            kind: OptionKind::Step,
            value: Some(value),
            ..Self::keyed(key)
        }
    }
    fn keyed_command(key: &str, action: RowAction) -> Self {
        Self {
            kind: OptionKind::Command(action),
            ..Self::keyed(key)
        }
    }
    /// A row named at run time (a device), with a worded description.
    fn choice(label: &str, comment: ScreenText) -> Self {
        Self {
            label: ScreenText::plain(label),
            comment,
            value: None,
            kind: OptionKind::Choice,
            enabled: true,
        }
    }
    /// Greyed out; `reason` (a settings_text.toml key) replaces the description.
    fn disabled(mut self, reason: Option<&str>) -> Self {
        self.enabled = false;
        if let Some(reason) = reason {
            self.comment = words::screen(reason);
        }
        self
    }
}
#[derive(Clone)]
pub(crate) struct OptionWindow {
    pub title: ScreenText,
    pub rows: Vec<OptionRow>,
    /// The stored value's row (the selection index minus one); `None` shows
    /// no marker.
    pub selected: Option<usize>,
}

/// Texture Quality merges the filter and sampling preferences.
const TEXTURE_QUALITY: [(
    &str,
    crate::materials::TextureFilter,
    crate::materials::TextureFiltering,
); 5] = {
    use crate::materials::{Anisotropy, TextureFilter, TextureFiltering};
    [
        (
            "texture_quality.original",
            TextureFilter::Bilinear,
            TextureFiltering::Console,
        ),
        (
            "texture_quality.sharp",
            TextureFilter::Nearest,
            TextureFiltering::Console,
        ),
        (
            "texture_quality.mipmapped",
            TextureFilter::Bilinear,
            TextureFiltering::Mipmapped,
        ),
        (
            "texture_quality.anisotropic4",
            TextureFilter::Bilinear,
            TextureFiltering::Anisotropic(Anisotropy::X4),
        ),
        (
            "texture_quality.anisotropic16",
            TextureFilter::Bilinear,
            TextureFiltering::Anisotropic(Anisotropy::X16),
        ),
    ]
};
/// The anti-aliasing levels this GPU can draw, in menu order: MSAA levels
/// above its picture sample ceiling are left out.
fn anti_aliasing_choices() -> Vec<crate::config::AntiAliasing> {
    let ceiling = crate::msaa_support::sample_ceiling();
    crate::config::AntiAliasing::ALL
        .into_iter()
        .filter(|value| value.samples() <= ceiling)
        .collect()
}

/// settings_text.toml keys in `Resolution::ALL` and `AntiAliasing::ALL` order.
const RESOLUTIONS: [&str; 4] = [
    "resolution.720p",
    "resolution.1080p",
    "resolution.1440p",
    "resolution.4k",
];
const ANTI_ALIASING: [&str; 5] = [
    "anti_aliasing.off",
    "anti_aliasing.fxaa",
    "anti_aliasing.msaa2",
    "anti_aliasing.msaa4",
    "anti_aliasing.msaa8",
];

/// Speaker Settings rows. The config stores atan2(z, x) angles in the order
/// front right, front left, rear left, rear right; the menu shows each as
/// degrees from straight ahead, limited so the four stay in pan order.
pub(crate) struct SpeakerRow {
    /// settings_text.toml keys: the row (with `_help`) and its value.
    key: &'static str,
    value: &'static str,
    slot: usize,
    /// Stored angle = base + sign * degrees from front.
    base: i32,
    sign: i32,
    range: [i32; 2],
}
impl SpeakerRow {
    fn from_front(&self, stored: u16) -> i32 {
        (i32::from(stored) - self.base) * self.sign
    }
    fn stored(&self, from_front: i32) -> u16 {
        (self.base + self.sign * from_front).rem_euclid(360) as u16
    }
}
const SPEAKERS: [SpeakerRow; 4] = [
    SpeakerRow {
        key: "speakers.front_left",
        value: "speakers.front_left_value",
        slot: 1,
        base: 90,
        sign: 1,
        range: [15, 75],
    },
    SpeakerRow {
        key: "speakers.front_right",
        value: "speakers.front_right_value",
        slot: 0,
        base: 90,
        sign: -1,
        range: [15, 75],
    },
    SpeakerRow {
        key: "speakers.rear_left",
        value: "speakers.rear_left_value",
        slot: 2,
        base: 90,
        sign: 1,
        range: [95, 165],
    },
    SpeakerRow {
        key: "speakers.rear_right",
        value: "speakers.rear_right_value",
        slot: 3,
        base: 450,
        sign: -1,
        range: [95, 165],
    },
];

/// Volume rows: master, then the timeline's speech, music and effects buses.
const VOLUMES: [&str; 4] = [
    "volume.master",
    "volume.voices",
    "volume.bgm",
    "volume.effects",
];

fn volume_slot(audio: &mut crate::config::AudioSettings, row: usize) -> Option<&mut f32> {
    Some(match row {
        0 => &mut audio.volume,
        1 => &mut audio.voice_volume,
        2 => &mut audio.music_volume,
        3 => &mut audio.effects_volume,
        _ => return None,
    })
}
fn volume_value(audio: &crate::config::AudioSettings, row: usize) -> f32 {
    [
        audio.volume,
        audio.voice_volume,
        audio.music_volume,
        audio.effects_volume,
    ]
    .get(row)
    .copied()
    .unwrap_or(1.0)
}

/// A Speaker Settings row's angle slot; `None` for Default Positions.
pub(crate) fn speaker_slot(row: usize) -> Option<usize> {
    SPEAKERS.get(row).map(|speaker| speaker.slot)
}

/// Move a held speaker in the room the way the directional button points on
/// screen: `dx` right, `dz` away from the camera. The speaker slides along
/// its circle round the listener, so the step's sign follows where on the
/// circle it stands (x = r cos, z = r sin of its atan2(z, x) angle).
pub(crate) fn speaker_screen_step(
    row: usize,
    dx: i32,
    dz: i32,
    session: &mut SettingsSession,
    controls: &mut ControlsEditor,
) -> Option<SettingId> {
    let speaker = SPEAKERS.get(row)?;
    let (sin, cos) = f32::from(session.draft.app.audio.speaker_angles[speaker.slot])
        .to_radians()
        .sin_cos();
    // d(x)/d(angle) = -r sin, d(z)/d(angle) = r cos.
    let turn = -(dx as f32) * sin + dz as f32 * cos;
    if turn.abs() < 0.2 {
        return None;
    }
    // Stored angle = base + sign * degrees from front.
    let direction = if turn > 0.0 {
        speaker.sign
    } else {
        -speaker.sign
    };
    step(OptionId::Speakers, row, direction, session, controls)
}

fn selected_device<'a>(
    session: &SettingsSession,
    devices: &'a [ControllerDeviceView],
) -> Option<&'a ControllerDeviceView> {
    session
        .draft
        .game
        .selected_device
        .as_ref()
        .and_then(|id| devices.iter().find(|device| &device.id == id))
}

fn on_off(on: bool) -> Option<usize> {
    Some(if on { 0 } else { 1 })
}

pub(crate) fn option_window(
    option: OptionId,
    session: &SettingsSession,
    devices: &[ControllerDeviceView],
    context: &NativeSettingsContext<'_>,
) -> OptionWindow {
    use crate::audio_language::AudioLanguage;
    let game = &session.draft.game;
    let app = &session.draft.app;
    let (rows, selected) = match option {
        OptionId::Screen => (
            vec![
                OptionRow::keyed("aspect_ratio.4:3"),
                OptionRow::keyed("aspect_ratio.16:9"),
                OptionRow::keyed("aspect_ratio.fit"),
            ],
            Some(match game.aspect_ratio {
                crate::game_settings::AspectRatio::Standard4x3 => 0,
                crate::game_settings::AspectRatio::Wide16x9 => 1,
                crate::game_settings::AspectRatio::FitWindow => 2,
            }),
        ),
        OptionId::KeepEventsFramed => (
            vec![
                OptionRow::keyed("keep_events.on"),
                OptionRow::keyed("keep_events.off"),
            ],
            on_off(game.keep_events_framed),
        ),
        OptionId::BackgroundInput => (
            vec![
                OptionRow::keyed("background_input.on"),
                OptionRow::keyed("background_input.off"),
            ],
            on_off(game.background_input),
        ),
        OptionId::EventSkip => (
            vec![
                OptionRow::keyed("event_skip.on"),
                OptionRow::keyed("event_skip.off"),
            ],
            on_off(game.event_skip),
        ),
        OptionId::ConfirmButton => {
            // Each choice names the button it confirms with on the loaded disc.
            let (default_help, swap_help) = if lycoris_engine::pad::circle_default() {
                ("confirm_button.circle", "confirm_button.cross")
            } else {
                ("confirm_button.cross", "confirm_button.circle")
            };
            (
                vec![
                    OptionRow {
                        comment: words::screen(default_help),
                        ..OptionRow::keyed("confirm_button.default")
                    },
                    OptionRow {
                        comment: words::screen(swap_help),
                        ..OptionRow::keyed("confirm_button.swap")
                    },
                ],
                Some(usize::from(game.confirm_swapped)),
            )
        }
        OptionId::MovieAspect => (
            vec![
                OptionRow::keyed("movie_aspect.4:3"),
                OptionRow::keyed("movie_aspect.16:9"),
            ],
            Some(usize::from(
                game.movie_display() == lycoris_render::view::DisplayMode::SixteenNine,
            )),
        ),
        OptionId::Fullscreen => (
            vec![
                OptionRow::keyed("display_mode.windowed"),
                OptionRow::keyed("display_mode.borderless"),
                OptionRow::keyed("display_mode.fullscreen"),
            ],
            Some(match (game.fullscreen, game.exclusive_fullscreen) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            }),
        ),
        OptionId::Resolution => (
            RESOLUTIONS
                .iter()
                .map(|key| OptionRow::keyed(key))
                .collect(),
            crate::config::Resolution::ALL
                .iter()
                .position(|value| *value == app.resolution),
        ),
        OptionId::AntiAliasing => {
            let choices = anti_aliasing_choices();
            // A saved level above this GPU's ceiling stays saved and shows
            // as the level the picture actually uses.
            let ceiling = crate::msaa_support::sample_ceiling();
            let shown = choices
                .iter()
                .position(|value| *value == app.anti_aliasing)
                .or_else(|| {
                    choices
                        .iter()
                        .rposition(|value| value.samples() > 1 && value.samples() <= ceiling)
                });
            (
                choices
                    .iter()
                    .filter_map(|value| {
                        crate::config::AntiAliasing::ALL
                            .iter()
                            .position(|known| known == value)
                            .map(|index| OptionRow::keyed(ANTI_ALIASING[index]))
                    })
                    .collect(),
                shown,
            )
        }
        OptionId::TextureQuality => (
            TEXTURE_QUALITY
                .iter()
                .map(|(key, _, _)| OptionRow::keyed(key))
                .collect(),
            TEXTURE_QUALITY.iter().position(|(_, filter, filtering)| {
                *filter == app.texture_filter && *filtering == app.texture_filtering
            }),
        ),
        OptionId::UpscaledTextures => {
            // Making the cache again or removing it is offered only for a
            // loaded game that has one: the cache is the game's own.
            let held = context
                .source
                .and(context.upscaled_disk)
                .is_some_and(|disk| disk.held > 0);
            // On prepares the loaded game, so it needs one. On, with a game
            // loaded that still draws its own textures: its pictures are not
            // prepared, and the row says so.
            let mut on = OptionRow::keyed("upscaled_textures.on");
            if context.source.is_none() {
                on = on.disabled(Some("upscaled_textures.unavailable_help"));
            } else if app.upscaled_textures.enabled() && crate::upscaled::active().is_none() {
                on.comment = words::screen("upscaled_textures.on_unprepared_help");
            }
            let mut rows = vec![on, OptionRow::keyed("upscaled_textures.off")];
            if held {
                rows.push(OptionRow::keyed_command(
                    "upscaled_textures.rebuild",
                    RowAction::Upscaled(UpscaledChange::Rebuild),
                ));
                rows.push(OptionRow::keyed_command(
                    "upscaled_textures.remove",
                    RowAction::Upscaled(UpscaledChange::Remove),
                ));
            }
            (rows, on_off(app.upscaled_textures.enabled()))
        }
        OptionId::UpscaledRestart(change) => (upscaled_confirm_rows(change, context), None),
        OptionId::DepthOfField => (
            vec![
                OptionRow::keyed("depth_of_field.on"),
                OptionRow::keyed("depth_of_field.off"),
            ],
            on_off(app.depth_of_field.enabled()),
        ),
        OptionId::BlackBars => (
            vec![
                OptionRow::keyed("black_bars.show"),
                OptionRow::keyed("black_bars.hide"),
            ],
            on_off(app.black_bars),
        ),
        OptionId::SoundMode => (
            vec![
                OptionRow::keyed("sound_mode.mono"),
                OptionRow::keyed("sound_mode.stereo"),
                OptionRow::keyed("sound_mode.headphones"),
                OptionRow::keyed("sound_mode.speakers"),
            ],
            Some(match app.audio.output_mode {
                crate::audio_lane::AudioOutputMode::Mono => 0,
                crate::audio_lane::AudioOutputMode::Stereo => 1,
                crate::audio_lane::AudioOutputMode::Headphones => 2,
                crate::audio_lane::AudioOutputMode::Surround => 3,
            }),
        ),
        OptionId::Speakers => {
            let mut rows = SPEAKERS
                .iter()
                .map(|speaker| {
                    let degrees = speaker
                        .from_front(app.audio.speaker_angles[speaker.slot])
                        .to_string();
                    OptionRow::keyed_step(
                        speaker.key,
                        words::fill(speaker.value, &[("degrees", &degrees)]),
                    )
                })
                .collect::<Vec<_>>();
            rows.push(OptionRow::keyed_command(
                "speakers.default",
                RowAction::ResetSpeakers,
            ));
            (rows, None)
        }
        OptionId::Volume => (
            VOLUMES
                .iter()
                .enumerate()
                .map(|(row, key)| {
                    let volume = volume_value(&app.audio, row);
                    OptionRow::keyed_step(key, format!("{}%", (volume * 100.0).round() as u32))
                })
                .collect(),
            None,
        ),
        OptionId::Mute => (
            vec![OptionRow::keyed("mute.on"), OptionRow::keyed("mute.off")],
            on_off(app.audio.mute || !app.audio.enabled),
        ),
        OptionId::OutputDevice => {
            let current = app.audio.device.as_ref();
            let mut default = OptionRow::keyed("output_device.default");
            if let Some(status) = context.audio_output_status {
                default.comment = ScreenText::Plain(words::fill(
                    "output_device.status_help",
                    &[("status", status)],
                ));
            }
            let mut rows = vec![default];
            rows.extend(
                context.audio_devices.iter().map(|name| {
                    OptionRow::choice(name, words::screen("output_device.device_help"))
                }),
            );
            let mut selected = match current {
                None => Some(0),
                Some(name) => context
                    .audio_devices
                    .iter()
                    .position(|device| device == name)
                    .map(|index| index + 1),
            };
            if let Some(name) = current.filter(|name| !context.audio_devices.contains(name)) {
                rows.push(
                    OptionRow::choice(name, ScreenText::plain(""))
                        .disabled(Some("output_device.missing_help")),
                );
                selected = Some(rows.len() - 1);
            }
            (rows, selected)
        }
        OptionId::VoiceMode => (
            vec![
                OptionRow::keyed("voice_mode.voice_only"),
                OptionRow::keyed("voice_mode.voice_text"),
                OptionRow::keyed("voice_mode.text_only"),
            ],
            Some(match app.dialogue_mode {
                lycoris_engine::game_state::DialogueMode::VoiceOnly => 0,
                lycoris_engine::game_state::DialogueMode::VoiceAndText => 1,
                lycoris_engine::game_state::DialogueMode::TextOnly => 2,
            }),
        ),
        OptionId::VoiceLanguage => {
            let language = app.audio.primary_language.or(context.active_audio_language);
            let mut rows = Vec::new();
            let both = context.english_voice_available && context.japanese_voice_available;
            for (key, available, missing) in [
                (
                    "voice_language.english",
                    context.english_voice_available,
                    "voice_language.english_missing",
                ),
                (
                    "voice_language.japanese",
                    context.japanese_voice_available,
                    "voice_language.japanese_missing",
                ),
                ("voice_language.mixed", both, "voice_language.both_missing"),
                (
                    "voice_language.mixed_inverse",
                    both,
                    "voice_language.both_missing",
                ),
                ("voice_language.custom", both, "voice_language.both_missing"),
            ] {
                let row = OptionRow::keyed(key);
                rows.push(if available {
                    row
                } else {
                    row.disabled(Some(missing))
                });
            }
            // Only a pending or failed check replaces the normal ISO help.
            if both && app.audio.alternate_voice_source.is_some() {
                rows.push(OptionRow::keyed_command(
                    "voice_language.clear",
                    RowAction::ClearAlternateSource,
                ));
            } else {
                let mut row = OptionRow::keyed_command(
                    "voice_language.locate_iso",
                    RowAction::Picker(NativeSettingsPicker::AlternateAudioIso),
                );
                row.comment = match (context.audio_language_status, context.active_audio_language) {
                    (Some(status), _) => ScreenText::plain(status),
                    (_, Some(active)) => {
                        let other = words::text(match active {
                            AudioLanguage::English => "voice_language.japanese",
                            AudioLanguage::Japanese => "voice_language.english",
                        });
                        ScreenText::Plain(words::fill(
                            "voice_language.locate_iso_help",
                            &[("language", &other)],
                        ))
                    }
                    (_, None) => words::screen("voice_language.game_required"),
                };
                rows.push(row);
            }
            use crate::audio_language::VoiceMix;
            let selected = match app.audio.voice_mix {
                VoiceMix::Whole => {
                    language.map(|language| usize::from(language == AudioLanguage::Japanese))
                }
                // A mix whose other source is not there plays the loaded
                // game's language; the list shows what plays.
                _ if !both => context
                    .active_audio_language
                    .map(|language| usize::from(language == AudioLanguage::Japanese)),
                VoiceMix::Mixed => Some(2),
                VoiceMix::MixedInverse => Some(3),
                VoiceMix::Custom => Some(4),
            };
            (rows, selected)
        }
        OptionId::VoiceCustom => {
            let mut rows: Vec<OptionRow> = VoiceShortcut::ALL
                .iter()
                .map(|(shortcut, key)| {
                    OptionRow::keyed_command(
                        key,
                        RowAction::Page(Page::Option(OptionId::VoiceShortcut(*shortcut))),
                    )
                })
                .collect();
            let (english, japanese) = (
                words::text("voice_custom.english"),
                words::text("voice_custom.japanese"),
            );
            for row in lycoris_formats::voice_cast::cast().rows() {
                let value = if app.audio.voice_custom_japanese.contains(row.name) {
                    &japanese
                } else {
                    &english
                };
                // The disc's own name for the row's first character; a
                // story-only speaker (Lucian) has no roster entry.
                let label = match row.characters.first() {
                    Some(character) => ScreenText::Name {
                        character: *character,
                        english: row.name.to_owned(),
                    },
                    None => ScreenText::plain(row.name),
                };
                rows.push(OptionRow {
                    label,
                    comment: words::screen("voice_custom.row_help"),
                    value: Some(value.clone()),
                    kind: OptionKind::Step,
                    enabled: true,
                });
            }
            (rows, None)
        }
        OptionId::VoiceShortcut(shortcut) => (
            vec![
                OptionRow::keyed_command(
                    "voice_shortcut.apply",
                    RowAction::ApplyVoiceShortcut(shortcut),
                ),
                OptionRow::keyed_command("voice_shortcut.keep", RowAction::KeepPlaying),
            ],
            None,
        ),
        OptionId::Vibration => {
            let dualsense = selected_device(session, devices)
                .is_some_and(|device| device.kind == lycoris_input_windows::DeviceKind::DualSense)
                && crate::game_settings::DUALSENSE_HD_HAPTICS;
            let (mut rows, selected) = if dualsense {
                let mut haptics = OptionRow::keyed("vibration.haptics");
                if let Some(reason) = context.haptics_unavailable {
                    haptics.comment = ScreenText::plain(reason);
                }
                (
                    vec![
                        OptionRow::keyed("vibration.rumble"),
                        haptics,
                        OptionRow::keyed("vibration.off"),
                    ],
                    Some(if !game.vibration {
                        2
                    } else if game.dualsense_feedback
                        == crate::game_settings::DualSenseFeedback::Haptics
                    {
                        1
                    } else {
                        0
                    }),
                )
            } else {
                (
                    vec![
                        OptionRow::keyed("vibration.on"),
                        OptionRow::keyed("vibration.off"),
                    ],
                    on_off(game.vibration),
                )
            };
            if !context.vibration_available {
                rows = rows
                    .into_iter()
                    .map(|row| row.disabled(Some("vibration.unavailable_help")))
                    .collect();
            } else if !context.rumble_device_selected && !dualsense {
                rows[0].comment = words::screen("vibration.no_motor_help");
            }
            (rows, selected)
        }
        OptionId::HapticStrength => (
            vec![OptionRow::keyed_step(
                "haptic_strength.strength",
                format!("{}%", game.haptic_strength),
            )],
            None,
        ),
        OptionId::TouchControls => {
            let touch = game.touch;
            let on = |value: bool| words::localize(if value { "On" } else { "Off" }).to_owned();
            (
                vec![
                    OptionRow::keyed_step("touch_controls.opacity", format!("{}%", touch.opacity)),
                    OptionRow::keyed_step("touch_controls.size", format!("{}%", touch.size)),
                    OptionRow::keyed_step("touch_controls.haptics", on(touch.haptics)),
                    OptionRow::keyed_step("touch_controls.left_handed", on(touch.left_handed)),
                    OptionRow::keyed_step("touch_controls.names", on(touch.names)),
                ],
                None,
            )
        }
        OptionId::Controller => {
            let mut rows = vec![OptionRow::keyed("controller.none")];
            for device in devices {
                // Discovery lists attached controllers only.
                rows.push(OptionRow::choice(
                    &device.display_name(devices),
                    words::screen("controller.device_help"),
                ));
            }
            let mut selected = match &game.selected_device {
                None => Some(0),
                Some(id) => devices
                    .iter()
                    .position(|device| &device.id == id)
                    .map(|index| index + 1),
            };
            if game.selected_device.is_some() && selected.is_none() {
                rows.push(OptionRow::keyed("controller.saved").disabled(None));
                selected = Some(rows.len() - 1);
            }
            (rows, selected)
        }
        OptionId::StickDeadzone => {
            let row = match game.selected_profile() {
                Some(profile) => OptionRow::keyed_step(
                    "stick_deadzone.deadzone",
                    format!("{}%", (profile.stick_deadzone * 100.0).round() as u32),
                ),
                None => OptionRow::keyed_step("stick_deadzone.deadzone", "-".into())
                    .disabled(Some("stick_deadzone.no_controller_help")),
            };
            (vec![row], None)
        }
        OptionId::BattleCamera => {
            let mut rows = vec![
                OptionRow::keyed("battle_camera.manual"),
                OptionRow::keyed("battle_camera.homing"),
            ];
            if !context.battle_camera_available {
                rows = rows
                    .into_iter()
                    .map(|row| row.disabled(Some("battle_camera.unavailable_help")))
                    .collect();
            }
            (rows, Some(usize::from(game.battle_camera_homing)))
        }
        OptionId::TextFont => {
            let mut rows = vec![
                OptionRow::keyed("text_font.original"),
                OptionRow::keyed("text_font.smooth"),
            ];
            // Smooth draws with the installed family (or an explicit file):
            // without one it is greyed and says where the font goes.
            let installed = !context.available_font_cuts.is_empty()
                || app
                    .message_font
                    .path
                    .as_deref()
                    .is_some_and(std::path::Path::is_file);
            if !context.message_font_supported {
                rows = rows
                    .into_iter()
                    .map(|row| row.disabled(Some("text_font.unavailable_help")))
                    .collect();
            } else if !installed {
                let reason = if cfg!(target_os = "ios") {
                    "text_font.missing_ios_help"
                } else {
                    "text_font.missing_help"
                };
                rows[1] = rows[1].clone().disabled(Some(reason));
            }
            (
                rows,
                Some(usize::from(
                    app.message_font.mode == lycoris_render::font_glyphs::MessageFont::TektonPro,
                )),
            )
        }
        OptionId::SavePlaceNames => (
            vec![
                OptionRow::keyed("save_place_names.save_point"),
                OptionRow::keyed("save_place_names.location"),
            ],
            Some(usize::from(app.save_place_names.location())),
        ),
        OptionId::DataFeed => (data_feed_rows(app.data_feed), Some(app.data_feed.index())),
        OptionId::Mods => (mods_rows(&crate::mods_page::view()), None),
        OptionId::ModsRestart => (
            vec![
                OptionRow::keyed_command("mods_restart.restart", RowAction::RestartForMods),
                OptionRow::keyed_command("mods_restart.keep", RowAction::DiscardMods),
            ],
            None,
        ),
        // Commands, not a stored value: each row says what it does below.
        OptionId::ChangeGame => (
            vec![
                OptionRow::keyed_command("change_game.change", RowAction::ChangeGame),
                OptionRow::keyed_command("change_game.keep", RowAction::KeepPlaying),
            ],
            None,
        ),
        OptionId::RestoreDefaults => (
            vec![
                OptionRow::keyed_command("restore_defaults.restore", RowAction::RestoreAll),
                OptionRow::keyed_command("restore_defaults.keep", RowAction::KeepPlaying),
            ],
            None,
        ),
    };
    OptionWindow {
        title: option.title(),
        rows,
        selected,
    }
}

/// Mods' rows above the mods: Open Mods Folder.
const MODS_FIRST_ROW: usize = 1;
/// A mod's name as a row label: longer names are cut short of the value
/// column ([`MODS_VALUE_OFFSET`]).
const MOD_LABEL_CHARS: usize = 26;

/// Mods: Open Mods Folder, then each mod in the folder (in the order they
/// apply) with its switch, or No Mods Found. A mod's description is its
/// manifest's own `description`; the comment shows five lines of it, about
/// 175 characters (roughly 35 to 40 a line), and cuts the rest. A mod that
/// cannot be read says why instead, and a switched-on mod the last game
/// load could not apply says so above its description.
/// Off, This Device and Local Network, each of the last two with the address
/// the feed listens on (or the port range it will try, while it is not the
/// one running).
fn data_feed_rows(setting: crate::config::DataFeedSetting) -> Vec<OptionRow> {
    let ports = crate::data_feed::PORTS;
    let status = crate::data_feed::status();
    let comment = |host: &str, running: bool| match status {
        crate::data_feed::FeedStatus::Listening(port) if running => words::fill(
            "data_feed.this_device_help",
            &[("address", &format!("{host}:{port}"))],
        ),
        crate::data_feed::FeedStatus::NoFreePort if running => {
            words::text("data_feed.no_port_help")
        }
        _ => words::fill(
            "data_feed.this_device_help",
            &[(
                "address",
                &format!("{host}:{}-{}", ports.start(), ports.end()),
            )],
        ),
    };
    let network_host = crate::data_feed::network_address()
        .unwrap_or(std::net::Ipv4Addr::UNSPECIFIED)
        .to_string();
    vec![
        OptionRow::keyed("data_feed.off"),
        OptionRow {
            comment: ScreenText::Plain(comment("127.0.0.1", !setting.network())),
            ..OptionRow::keyed("data_feed.this_device")
        },
        OptionRow {
            comment: ScreenText::Plain(comment(&network_host, setting.network())),
            ..OptionRow::keyed("data_feed.local_network")
        },
    ]
}

fn mods_rows(view: &crate::mods_page::ModsView) -> Vec<OptionRow> {
    let mut rows = Vec::new();
    // iOS cannot open a Files folder: the row creates it and says where it is.
    let folder = if cfg!(target_os = "ios") {
        OptionRow::keyed_command("mods.folder_ios", RowAction::OpenModsFolder)
    } else {
        OptionRow::keyed_command("mods.folder", RowAction::OpenModsFolder)
    };
    rows.push(if view.dir.is_some() {
        folder
    } else {
        folder.disabled(Some("mods.no_folder_help"))
    });
    let (on, off) = (words::text("mods.on"), words::text("mods.off"));
    for row in &view.mods {
        let comment = match (&row.error, &row.not_applied) {
            (Some(error), _) => words::fill("mods.unreadable", &[("error", error)]),
            (None, Some(reason)) => [
                Some(words::fill("mods.not_applied", &[("reason", reason)])),
                row.description.clone(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n"),
            (None, None) if row.key == crate::mods_page::REQUIRED_ID => {
                words::text("mods.required_on")
            }
            (None, None) => row.description.clone().unwrap_or_default(),
        };
        rows.push(OptionRow {
            label: ScreenText::Plain(mod_label(&row.name)),
            comment: ScreenText::Plain(comment),
            value: Some(if row.enabled { on.clone() } else { off.clone() }),
            kind: OptionKind::Step,
            enabled: row.key != crate::mods_page::REQUIRED_ID,
        });
    }
    if view.mods.is_empty() {
        rows.push(OptionRow {
            kind: OptionKind::Command(RowAction::Unsupported),
            ..OptionRow::keyed("mods.none")
        });
    }
    rows
}

/// A mod's name cut to [`MOD_LABEL_CHARS`], ending in "..." when cut.
fn mod_label(name: &str) -> String {
    let name = name.trim();
    if name.chars().count() > MOD_LABEL_CHARS {
        let cut: String = name.chars().take(MOD_LABEL_CHARS - 3).collect();
        format!("{}...", cut.trim_end())
    } else {
        name.to_owned()
    }
}

/// Left, right or Confirm on a Mods row: switch that mod on the page (it is
/// pending until the page closes). False when the row is not a mod.
pub(crate) fn toggle_mod(index: usize) -> bool {
    let view = crate::mods_page::view();
    let Some(row) = index
        .checked_sub(MODS_FIRST_ROW)
        .and_then(|at| view.mods.get(at))
    else {
        return false;
    };
    if row.key == crate::mods_page::REQUIRED_ID {
        return false;
    }
    crate::mods_page::switch(&row.key);
    true
}

/// What applying a row changed.
#[derive(Debug, Default)]
pub(crate) struct Applied {
    pub edited: Vec<SettingId>,
    /// A window the choice opens next (Speaker Settings).
    pub open: Option<OptionId>,
    /// Controller changes must see a neutral pad first.
    pub block_input: bool,
}

/// `Decide`: store the confirmed row's value at once.
pub(crate) fn choose(
    option: OptionId,
    index: usize,
    session: &mut SettingsSession,
    controls: &mut ControlsEditor,
    devices: &[ControllerDeviceView],
    context: &NativeSettingsContext<'_>,
) -> Applied {
    use crate::{
        audio_lane::AudioOutputMode, audio_language::AudioLanguage, game_settings::AspectRatio,
    };
    let mut edited = Vec::new();
    let mut open = None;
    let mut block_input = false;
    let game = &mut session.draft.game;
    let app = &mut session.draft.app;
    let mut edit = |id| edited.push(id);
    match option {
        OptionId::Screen => {
            game.aspect_ratio = [
                AspectRatio::Standard4x3,
                AspectRatio::Wide16x9,
                AspectRatio::FitWindow,
            ][index.min(2)];
            edit(SettingId::AspectRatio);
        }
        OptionId::KeepEventsFramed => {
            game.keep_events_framed = index == 0;
            edit(SettingId::KeepEventsFramed);
        }
        OptionId::BackgroundInput => {
            game.background_input = index == 0;
            edit(SettingId::BackgroundInput);
        }
        OptionId::EventSkip => {
            game.event_skip = index == 0;
            edit(SettingId::EventSkip);
        }
        OptionId::ConfirmButton => {
            game.confirm_swapped = index == 1;
            edit(SettingId::ConfirmButton);
        }
        OptionId::MovieAspect => {
            game.movie_aspect = Some(
                [
                    crate::game_settings::MovieAspect::Standard4x3,
                    crate::game_settings::MovieAspect::Wide16x9,
                ][index.min(1)],
            );
            edit(SettingId::MovieAspect);
        }
        OptionId::Fullscreen => {
            game.fullscreen = index > 0;
            if index > 0 {
                game.exclusive_fullscreen = index == 2;
            }
            edit(SettingId::Fullscreen);
        }
        OptionId::Resolution => {
            if let Some(value) = crate::config::Resolution::ALL.get(index) {
                app.resolution = *value;
                edit(SettingId::Resolution);
            }
        }
        OptionId::AntiAliasing => {
            if let Some(value) = anti_aliasing_choices().get(index) {
                app.anti_aliasing = *value;
                edit(SettingId::AntiAliasing);
            }
        }
        OptionId::TextureQuality => {
            if let Some((_, filter, filtering)) = TEXTURE_QUALITY.get(index) {
                app.texture_filter = *filter;
                app.texture_filtering = *filtering;
                edit(SettingId::TextureFilter);
                edit(SettingId::TextureSampling);
            }
        }
        OptionId::UpscaledTextures => {
            let (change, value) = if index == 0 {
                (UpscaledChange::On, crate::config::UpscaledTextures::On)
            } else {
                (UpscaledChange::Off, crate::config::UpscaledTextures::Off)
            };
            // A change that restarts the loaded game is confirmed first.
            if change.restarts(context.source.is_some()) {
                open = Some(OptionId::UpscaledRestart(change));
            } else {
                app.upscaled_textures = value;
                edit(SettingId::UpscaledTextures);
            }
        }
        OptionId::DepthOfField => {
            app.depth_of_field = if index == 0 {
                crate::config::DepthOfFieldSetting::On
            } else {
                crate::config::DepthOfFieldSetting::Off
            };
            edit(SettingId::DepthOfField);
        }
        OptionId::BlackBars => {
            app.black_bars = index == 0;
            edit(SettingId::BlackBars);
        }
        OptionId::SoundMode => {
            app.audio.output_mode = [
                AudioOutputMode::Mono,
                AudioOutputMode::Stereo,
                AudioOutputMode::Headphones,
                AudioOutputMode::Surround,
            ][index.min(3)];
            edit(SettingId::AudioOutputMode);
        }
        OptionId::Mute => {
            app.audio.mute = index == 0;
            edit(SettingId::AudioMute);
            if index == 1 && !app.audio.enabled {
                app.audio.enabled = true;
                edit(SettingId::AudioEnabled);
            }
        }
        OptionId::OutputDevice => {
            let name = if index == 0 {
                None
            } else {
                context.audio_devices.get(index - 1).cloned()
            };
            if index == 0 || name.is_some() {
                game.audio_device = name.clone();
                app.audio.device = name;
                edit(SettingId::AudioOutput);
            }
        }
        OptionId::VoiceMode => {
            use lycoris_engine::game_state::DialogueMode;
            app.dialogue_mode = [
                DialogueMode::VoiceOnly,
                DialogueMode::VoiceAndText,
                DialogueMode::TextOnly,
            ][index.min(2)];
            edit(SettingId::DialogueMode);
        }
        OptionId::VoiceLanguage => {
            use crate::audio_language::VoiceMix;
            match index {
                0 | 1 => {
                    app.audio.primary_language =
                        Some([AudioLanguage::English, AudioLanguage::Japanese][index]);
                    app.audio.voice_mix = VoiceMix::Whole;
                    edit(SettingId::AudioLanguage);
                }
                2 | 3 | 4 => {
                    app.audio.voice_mix =
                        [VoiceMix::Mixed, VoiceMix::MixedInverse, VoiceMix::Custom][index - 2];
                    edit(SettingId::AudioLanguage);
                    // Custom goes on to its list.
                    if index == 4 {
                        open = Some(OptionId::VoiceCustom);
                    }
                }
                _ => {}
            }
        }
        OptionId::Vibration => {
            let dualsense = game
                .selected_device
                .as_ref()
                .and_then(|id| devices.iter().find(|device| &device.id == id))
                .is_some_and(|device| device.kind == lycoris_input_windows::DeviceKind::DualSense)
                && crate::game_settings::DUALSENSE_HD_HAPTICS;
            if dualsense {
                use crate::game_settings::DualSenseFeedback;
                game.vibration = index < 2;
                edit(SettingId::Vibration);
                if index < 2 {
                    game.dualsense_feedback =
                        [DualSenseFeedback::Rumble, DualSenseFeedback::Haptics][index];
                    edit(SettingId::DualSenseFeedback);
                }
            } else {
                game.vibration = index == 0;
                edit(SettingId::Vibration);
            }
        }
        OptionId::Controller => {
            let device = index.checked_sub(1).and_then(|at| devices.get(at));
            if (index == 0 || device.is_some()) && controls.select_device(game, device) {
                edit(SettingId::ControllerDevice);
                block_input = true;
            }
        }
        OptionId::BattleCamera => {
            if context.battle_camera_available {
                game.battle_camera_homing = index == 1;
                edit(SettingId::BattleCamera);
            }
        }
        OptionId::TextFont => {
            app.message_font.mode = if index == 0 {
                lycoris_render::font_glyphs::MessageFont::GameGlyphs
            } else {
                lycoris_render::font_glyphs::MessageFont::TektonPro
            };
            edit(SettingId::MessageFont);
        }
        OptionId::DataFeed => {
            app.data_feed = match index {
                1 => crate::config::DataFeedSetting::ThisDevice,
                2 => crate::config::DataFeedSetting::LocalNetwork,
                _ => crate::config::DataFeedSetting::Off,
            };
            edit(SettingId::DataFeed);
        }
        OptionId::SavePlaceNames => {
            app.save_place_names = if index == 1 {
                crate::config::SavePlaceNames::Location
            } else {
                crate::config::SavePlaceNames::SavePoint
            };
            edit(SettingId::SavePlaceNames);
        }
        OptionId::Speakers
        | OptionId::Volume
        | OptionId::HapticStrength
        | OptionId::TouchControls
        | OptionId::StickDeadzone
        | OptionId::ChangeGame
        | OptionId::RestoreDefaults
        | OptionId::UpscaledRestart(_)
        | OptionId::Mods
        | OptionId::ModsRestart
        | OptionId::VoiceCustom
        | OptionId::VoiceShortcut(_) => {}
    }
    Applied {
        edited,
        open,
        block_input,
    }
}

/// Left/right on a step row.
pub(crate) fn step(
    option: OptionId,
    index: usize,
    direction: i32,
    session: &mut SettingsSession,
    controls: &mut ControlsEditor,
) -> Option<SettingId> {
    let game = &mut session.draft.game;
    let app = &mut session.draft.app;
    match option {
        OptionId::Speakers => {
            let speaker = SPEAKERS.get(index)?;
            let angles = &mut app.audio.speaker_angles;
            let degrees = (speaker.from_front(angles[speaker.slot]) + direction * 5)
                .clamp(speaker.range[0], speaker.range[1]);
            let stored = speaker.stored(degrees);
            (angles[speaker.slot] != stored).then(|| {
                angles[speaker.slot] = stored;
                SettingId::SpeakerAngles
            })
        }
        OptionId::VoiceCustom => {
            // Either direction is the other language.
            let _ = direction;
            let row = lycoris_formats::voice_cast::cast()
                .rows()
                .get(index.checked_sub(VOICE_CUSTOM_SHORTCUTS)?)?;
            let japanese = &mut app.audio.voice_custom_japanese;
            if !japanese.remove(row.name) {
                japanese.insert(row.name.to_owned());
            }
            Some(SettingId::AudioLanguage)
        }
        OptionId::Volume => {
            let slot = volume_slot(&mut app.audio, index)?;
            let volume = ((*slot * 10.0).round() + direction as f32).clamp(0.0, 10.0) / 10.0;
            (volume != *slot).then(|| {
                *slot = volume;
                SettingId::AudioVolume
            })
        }
        OptionId::HapticStrength => {
            let strengths = crate::game_settings::HAPTIC_STRENGTHS;
            let at = strengths
                .iter()
                .position(|value| *value == game.haptic_strength)
                .unwrap_or(2) as i32;
            let next = strengths[(at + direction).clamp(0, strengths.len() as i32 - 1) as usize];
            (next != game.haptic_strength).then(|| {
                game.haptic_strength = next;
                SettingId::HapticStrength
            })
        }
        OptionId::TouchControls => {
            use crate::game_settings::TouchSettings;
            let touch = &mut game.touch;
            let before = *touch;
            let percent = |value: &mut u8, range: std::ops::RangeInclusive<u8>| {
                *value = (i32::from(*value) + direction * 10)
                    .clamp(i32::from(*range.start()), i32::from(*range.end()))
                    as u8;
            };
            match index {
                0 => percent(&mut touch.opacity, TouchSettings::OPACITY),
                1 => percent(&mut touch.size, TouchSettings::SIZE),
                2 => touch.haptics = !touch.haptics,
                3 => touch.left_handed = !touch.left_handed,
                4 => touch.names = !touch.names,
                _ => return None,
            }
            (*touch != before).then_some(SettingId::TouchControls)
        }
        OptionId::StickDeadzone => {
            let profile = game.selected_profile()?;
            let stick = ((profile.stick_deadzone * 20.0).round() + direction as f32)
                .clamp(0.0, 19.0)
                / 20.0;
            let (trigger, threshold) = (profile.trigger_deadzone, profile.direction_threshold);
            controls
                .set_calibration(game, stick, trigger, threshold)
                .then_some(SettingId::ControlBindings)
        }
        _ => None,
    }
}
