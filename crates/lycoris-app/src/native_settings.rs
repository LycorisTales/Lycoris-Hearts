//! Source-backed settings presentation. Host effects and persistence stay in settings_service.
//! The top menu, categories and option windows follow the game's initial-setting windows
//! (`settings_screens`); deeper pages (bindings, developer tools) keep a label/value list on
//! the same parchment.
use crate::{
    game_settings::{ControllerDeviceView, ControlsEditor},
    settings_draw::SettingsArtwork,
    settings_screens::{
        self as screens, Category, Entry, FrameRow, FrameWindow, OPTION_ROWS, OptionId, OptionKind,
        ScreenText, SettingsFrame, TOP_ROWS, WindowKind,
    },
    settings_service::{CloseChoice, CloseIntent, SettingId, SettingsCaller, SettingsSession},
    settings_text as words,
};
use lycoris_engine::fade::ColorFade;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeSettingsPicker {
    AlternateAudioIso,
    MessageFont,
}

#[derive(Debug)]
pub(crate) enum NativeSettingsAction {
    Edited(SettingId),
    Sound(crate::settings_audio::MenuSound),
    Close(CloseIntent),
    ChooseClose(CloseChoice),
    KeepDisplay,
    RevertDisplay,
    ResetAll,
    /// Close Settings and unload the game for the startup screen's list.
    ChangeGame,
    /// Mods: create the mods folder and show it in Explorer or Finder (on
    /// iOS only create it, for the Files app).
    OpenModsFolder,
    /// Upscaled Textures: carry out a change, confirmed where it restarts
    /// the loaded game.
    ApplyUpscaled(screens::UpscaledChange),
    /// Mods' restart prompt, Yes: write the switches, close Settings and
    /// load the current game again from the beginning.
    RestartForMods,
    Pick(NativeSettingsPicker),
    RefreshAudioOutputs,
    BlockInputUntilRelease,
    /// Speaker Settings: play one of Flau's lines from where she stands,
    /// relative to the listener in the room (x right, y down, z ahead).
    RoomVoice([f32; 3]),
}

/// Availability comes from the host. An unavailable choice never claims a working effect.
pub(crate) struct NativeSettingsContext<'a> {
    pub paused: bool,
    pub touch_back: bool,
    pub art: Option<egui::TextureId>,
    /// How far the art's page extends the menu's own frame, across and down
    /// (1 unless Fit to window shows more than the frame): the art is
    /// painted that much larger about the frame's centre.
    pub art_extent: [f32; 2],
    pub source: Option<&'a Path>,
    /// The loaded game's upscaled textures on disk, `None` with no game.
    pub upscaled_disk: Option<crate::upscaled::DiskUse>,
    pub audio_devices: &'a [String],
    pub audio_output_status: Option<&'a str>,
    pub pending_restart: &'a [SettingId],
    pub available_font_cuts: &'a [lycoris_render::font_glyphs::TektonCut],
    pub active_audio_language: Option<crate::audio_language::AudioLanguage>,
    pub english_voice_available: bool,
    pub japanese_voice_available: bool,
    pub audio_language_status: Option<&'a str>,
    pub message_font_supported: bool,
    pub vibration_available: bool,
    /// Output only: the option stays editable without a motor device.
    pub rumble_device_selected: bool,
    /// Set when HD Haptics are chosen but their audio endpoint is not open.
    pub haptics_unavailable: Option<&'a str>,
    pub battle_camera_available: bool,
    /// `--debug-menu`: shows the Developer category.
    pub developer: bool,
    pub error: Option<&'a str>,
    /// The left analog stick (x right, y down), kept apart from the
    /// directional buttons while the speaker room is up.
    pub stick: [f32; 2],
}
impl Default for NativeSettingsContext<'_> {
    fn default() -> Self {
        Self {
            art: None,
            paused: false,
            touch_back: crate::touch_overlay::TOUCH_CONTROLS,
            art_extent: [1.0; 2],
            source: None,
            upscaled_disk: None,
            audio_devices: &[],
            audio_output_status: None,
            pending_restart: &[],
            available_font_cuts: &[],
            active_audio_language: None,
            english_voice_available: false,
            japanese_voice_available: false,
            audio_language_status: None,
            message_font_supported: true,
            vibration_available: false,
            rumble_device_selected: false,
            haptics_unavailable: None,
            battle_camera_available: false,
            developer: false,
            error: None,
            stick: [0.0; 2],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// "Settings Menu": the categories and End.
    Top,
    Category(Category),
    Option(OptionId),
    /// An output device list: track 1 is the main mix, 2 to 4 the
    /// recording tracks.
    AudioOutputs {
        track: u8,
    },
    /// The game's pad controls; players capture straight away, Developer opens details.
    SimpleBindings {
        details: bool,
    },
    AdvancedControls,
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
    Recording,
}
impl Page {
    /// Pages drawn as the game's settings windows.
    fn native(&self) -> bool {
        matches!(self, Self::Top | Self::Category(_) | Self::Option(_))
    }
    /// Rows one screen shows before it scrolls.
    fn visible_rows(&self) -> usize {
        match self {
            Self::Top | Self::Category(_) => TOP_ROWS,
            Self::Option(_) => OPTION_ROWS,
            _ => PAGE_ROWS,
        }
    }
    fn title(&self) -> String {
        match self {
            Self::AudioOutputs { track } => return format!("Track {track} Output"),
            Self::SimpleBindings { .. } => return words::text("button_mapping.title"),
            Self::AdvancedControls => "Advanced Controls",
            Self::AdvancedGroups => "Context Bindings",
            Self::AdvancedBindings(group) => group.label(),
            Self::BindingDetails { .. } => "Binding",
            Self::BindingChoices { .. } => "Reported Inputs",
            Self::Calibration => "Calibration",
            Self::ControllerDetails => "Input Test",
            Self::MessageText => "Font Details",
            Self::Recording => "Recording",
            Self::Top | Self::Category(_) | Self::Option(_) => "",
        }
        .into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Row(usize),
    /// The top menu's End footer.
    End,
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
            page: Page::Top,
            focus: Focus::Row(0),
            first_row: 0,
        }
    }
}

const PAGE_ROWS: usize = 6;
/// How often Mods looks at the mods folder again while it is up.
const MODS_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);
/// Speaker Settings' four speakers; the row after them is Default Positions.
const ROOM_ROWS: usize = 4;
/// Mouse wheel travel (egui points) that moves a list one row: one notch.
const WHEEL_POINTS_PER_ROW: f32 = 40.0;
/// Flau's walk in room units per second at full tilt, the stick's dead
/// zone, and how near to and far from the listener she may stand.
const FLAU_SPEED: f32 = 260.0;
const FLAU_DEADZONE: f32 = 0.25;
const FLAU_NEAREST: f32 = 60.0;
const FLAU_FARTHEST: f32 = 430.0;

/// A continuous setting repeats on the same 60 Hz clock as the menu, after
/// 13 ticks and then every four, matching the controller's list navigation.
struct HeldStep {
    row: usize,
    left: bool,
    /// A touch or mouse press must stay over the same half of the value.
    pointer: Option<egui::Rect>,
    remaining: f32,
}

impl HeldStep {
    // Apply the first step on press. A click on release must not add another.
    fn pressed(response: &egui::Response) -> bool {
        (response.is_pointer_button_down_on() || response.clicked())
            && response.ctx.input(|input| input.pointer.primary_pressed())
    }

    fn new(row: usize, left: bool, pointer: Option<egui::Rect>) -> Self {
        Self {
            row,
            left,
            pointer,
            remaining: 13.0,
        }
    }

    fn held(&self, input: &egui::InputState) -> bool {
        if let Some(half) = self.pointer {
            input.pointer.primary_down()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|point| half.contains(point))
        } else {
            let left = input.key_down(egui::Key::ArrowLeft);
            let right = input.key_down(egui::Key::ArrowRight);
            left != right && left == self.left
        }
    }
}

/// Focus and page navigation are independent from the immutable committed snapshot.
pub(crate) struct NativeSettings {
    required_help: Option<&'static str>,
    artwork: Option<SettingsArtwork>,
    artwork_source: Option<PathBuf>,
    pub(crate) artwork_error: Option<String>,
    root: PageFocus,
    nested: Vec<PageFocus>,
    input_armed: bool,
    held_step: Option<HeldStep>,
    modal_focus: usize,
    modal_kind: Option<u8>,
    reset: Option<ResetTarget>,
    retired_artwork: Vec<SettingsArtwork>,
    cursor_current: Option<[f32; 2]>,
    cursor_destination: Option<[f32; 2]>,
    cursor_frames: f32,
    /// UI ticks since the shown window changed (PAF open/exit ramps).
    swap_ticks: f32,
    /// The page whose window is shown, the window it published last and
    /// the one cross-fading out.
    shown: Option<Page>,
    last_window: Option<FrameWindow>,
    outgoing: Option<FrameWindow>,
    /// Marker alphas per option row and the stored value's row.
    markers: Vec<f32>,
    marker_target: Option<usize>,
    frame: SettingsFrame,
    opening_fade: Option<SettingsFade>,
    closing_fade: Option<SettingsFade>,
    binding_column: usize,
    /// Wheel and finger travel not yet turned into a row, in rows.
    scroll_carry: f32,
    /// 16:9: the windows' objects are squeezed toward the centre.
    wide: bool,
    /// Where the art's page was last painted: the menu's frame, or the
    /// whole window under Fit to window. The fades cover it.
    page_rect: Option<egui::Rect>,
    /// Speaker Settings: the focused speaker is picked up and the
    /// directional buttons move it.
    room_held: bool,
    /// Where the player walked Flau (room x, z); `None` is her own place.
    flau: Option<[f32; 2]>,
}
impl Default for NativeSettings {
    fn default() -> Self {
        Self::new()
    }
}
impl NativeSettings {
    pub(crate) fn new() -> Self {
        Self {
            required_help: None,
            artwork: None,
            artwork_source: None,
            artwork_error: None,
            root: PageFocus::root(),
            nested: Vec::new(),
            input_armed: false,
            held_step: None,
            modal_focus: 0,
            modal_kind: None,
            reset: None,
            binding_column: 0,
            scroll_carry: 0.0,
            retired_artwork: Vec::new(),
            cursor_current: None,
            cursor_destination: None,
            cursor_frames: 0.0,
            swap_ticks: 0.0,
            shown: None,
            last_window: None,
            outgoing: None,
            markers: Vec::new(),
            marker_target: None,
            frame: SettingsFrame::default(),
            opening_fade: None,
            closing_fade: None,
            wide: false,
            page_rect: None,
            room_held: false,
            flau: None,
        }
    }
    pub(crate) fn open_required_mod(&mut self, failed: bool) {
        self.open();
        self.push_page(Page::Option(OptionId::Mods));
        self.required_help = Some(if failed {
            "mods.required_failed"
        } else {
            "mods.required"
        });
    }

    pub(crate) fn open(&mut self) {
        self.required_help = None;
        crate::mods_page::discard_pending();
        self.nested.clear();
        self.root = PageFocus::root();
        self.input_armed = false;
        self.held_step = None;
        self.reset = None;
        self.modal_kind = None;
        self.swap_ticks = 0.0;
        self.shown = None;
        self.last_window = None;
        self.outgoing = None;
        self.frame = SettingsFrame::default();
        self.opening_fade = None;
        self.closing_fade = None;
        self.room_held = false;
        self.flau = None;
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
    /// Follow the session's text font (the Smooth font travels with the
    /// overlay assets).
    pub(crate) fn set_glyphs(
        &mut self,
        glyphs: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    ) {
        if let Some(art) = &mut self.artwork {
            art.set_glyphs(glyphs);
        }
    }
    pub(crate) fn render_art(
        &mut self,
        render: &egui_wgpu::RenderState,
        mode: lycoris_render::view::DisplayMode,
        canvas: [u32; 2],
        page: [u32; 2],
    ) -> io::Result<Option<egui::TextureId>> {
        for mut old in self.retired_artwork.drain(..) {
            old.retire(render);
        }
        let target = self.cursor_current.or_else(|| self.cursor_target());
        let frame = &self.frame;
        self.artwork
            .as_mut()
            .map(|art| art.render(render, mode, canvas, page, target, frame))
            .transpose()
    }
    /// The loaded source's artwork, for glyphs drawn outside Settings.
    pub(crate) fn artwork_mut(&mut self) -> Option<&mut SettingsArtwork> {
        self.artwork.as_mut()
    }
    pub(crate) fn japanese(&self) -> bool {
        self.artwork.as_ref().is_some_and(SettingsArtwork::japanese)
    }
    /// Host requests can finish outside the draw call's language scope.
    pub(crate) fn host_text(&self, key: &str) -> String {
        words::with_japanese(self.japanese(), || words::text(key))
    }
    /// Keep the error detail verbatim in either language.
    pub(crate) fn error_message(&self, message: &str, error: impl std::fmt::Display) -> String {
        words::with_japanese(self.japanese(), || words::localize(message))
            .replace("{error}", &error.to_string())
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
        self.nested.last().unwrap_or(&self.root)
    }
    /// The room's listener and Flau's own place, when the room is drawn.
    fn room_places(&self) -> Option<([f32; 2], [f32; 2])> {
        self.artwork.as_ref()?.room_places()
    }
    fn flau_position(&self) -> [f32; 2] {
        self.flau
            .or_else(|| self.room_places().map(|(_, home)| home))
            .unwrap_or([0.0; 2])
    }
    /// Speaker Settings is up over the room: the host keeps the analog stick
    /// apart from the directional buttons for Flau.
    pub(crate) fn room_shown(&self) -> bool {
        self.current().page == Page::Option(OptionId::Speakers) && self.room_places().is_some()
    }

    /// Send the first directional edge when the page can consume it. Sending
    /// it during the fade would leave the UI waiting for that key to come up.
    pub(crate) fn controller_navigation(&self, mut held: u16, stick: [f32; 2]) -> (u16, [f32; 2]) {
        use lycoris_engine::pad::{DOWN, LEFT, RIGHT, UP};
        if !self.input_armed || self.opening_active() || self.closing_fade.is_some() {
            return (held & !(UP | DOWN | LEFT | RIGHT), [0.0; 2]);
        }
        // In the speaker room the left stick walks Flau independently.
        if self.room_shown() {
            return (held, stick);
        }
        for (axis, negative, positive) in [(stick[0], LEFT, RIGHT), (stick[1], UP, DOWN)] {
            if axis < -0.55 {
                held |= negative;
            } else if axis > 0.55 {
                held |= positive;
            }
        }
        (held, [0.0; 2])
    }
    /// The source's row objects, or USA's without artwork.
    fn layout(&self) -> screens::MenuLayout {
        self.artwork
            .as_ref()
            .map(|art| art.layout().clone())
            .unwrap_or_default()
    }
    fn current_mut(&mut self) -> &mut PageFocus {
        self.nested.last_mut().unwrap_or(&mut self.root)
    }
    fn push_page(&mut self, page: Page) {
        self.nested.push(PageFocus {
            page,
            focus: Focus::Row(0),
            first_row: 0,
        });
        self.input_armed = false;
    }
    /// An option window opens with the cursor on the stored value.
    fn push_option(
        &mut self,
        option: OptionId,
        session: &SettingsSession,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
    ) {
        // Mods: look at the folder as the window opens, with nothing
        // switched yet.
        if option == OptionId::Mods {
            crate::mods_page::discard_pending();
            crate::mods_page::refresh();
        }
        let row = screens::option_window(option, session, devices, context)
            .selected
            .unwrap_or(0);
        self.nested.push(PageFocus {
            page: Page::Option(option),
            focus: Focus::Row(row),
            first_row: row.saturating_sub(OPTION_ROWS - 1),
        });
        self.input_armed = false;
    }
    /// L2/R2 on a list longer than its window, as the Camp's lists page: the
    /// window moves a windowful and the cursor keeps its place in it; on the
    /// last windowful the cursor goes to the last row, and from there a fresh
    /// press wraps to the top (the mirror upward); a held button stops there.
    /// False when the list fits or nothing moved.
    fn page_focus(&mut self, next: bool, count: usize, fresh: bool) -> bool {
        let page = self.current_mut();
        let visible = page.page.visible_rows();
        let Focus::Row(cursor) = page.focus else {
            return false;
        };
        if visible == 0 || count <= visible {
            return false;
        }
        let last_first = count - visible;
        let first = page.first_row.min(last_first);
        let point = cursor.saturating_sub(first).min(visible - 1);
        let (first, cursor) = if next {
            if first < last_first {
                let first = (first + visible).min(last_first);
                (first, first + point)
            } else if point + 1 == visible {
                if !fresh {
                    return false;
                }
                (0, 0)
            } else {
                (first, count - 1)
            }
        } else if first > 0 {
            let first = first.saturating_sub(visible);
            (first, first + point)
        } else if point == 0 {
            if !fresh {
                return false;
            }
            (last_first, count - 1)
        } else {
            (0, 0)
        };
        page.first_row = first;
        page.focus = Focus::Row(cursor);
        true
    }
    /// The mouse wheel or a finger moves a list longer than its window by
    /// `rows` (down is positive), without wrapping. The cursor keeps its
    /// place in the window. False when the list fits or is at its end.
    fn scroll_rows(&mut self, rows: i32, count: usize) -> bool {
        let page = self.current_mut();
        let visible = page.page.visible_rows();
        if visible == 0 || count <= visible || rows == 0 {
            return false;
        }
        let last_first = count - visible;
        let before = page.first_row.min(last_first);
        let first = (before as i64 + i64::from(rows)).clamp(0, last_first as i64) as usize;
        if first == before {
            return false;
        }
        if let Focus::Row(cursor) = page.focus {
            let point = cursor.saturating_sub(before).min(visible - 1);
            page.focus = Focus::Row(first + point);
        }
        page.first_row = first;
        true
    }
    /// Up/Down walk a ring (each cursor point's previous/next link); the top
    /// menu's ring includes End.
    fn move_focus(&mut self, direction: i32, count: usize) {
        let page = self.current_mut();
        let end = page.page == Page::Top;
        let total = count + usize::from(end);
        if total == 0 {
            return;
        }
        let index = match page.focus {
            Focus::Row(i) => i.min(count.saturating_sub(1)),
            Focus::End => count,
        };
        let index = (index as i32 + direction).rem_euclid(total as i32) as usize;
        page.focus = if index < count {
            Focus::Row(index)
        } else {
            Focus::End
        };
        let visible = page.page.visible_rows();
        if let Focus::Row(row) = page.focus {
            if row < page.first_row {
                page.first_row = row;
            }
            if row >= page.first_row + visible {
                page.first_row = row + 1 - visible;
            }
        }
    }
    fn cursor_target(&self) -> Option<[f32; 2]> {
        if self.modal_kind.is_some() {
            return Some([208.0, 262.0 + self.modal_focus as f32 * 30.0]);
        }
        let page = self.current();
        let layout = self.layout();
        let [x, y] = match (page.focus, &page.page) {
            (Focus::End, _) => layout.end_cursor(),
            (Focus::Row(row), Page::Top | Page::Category(_)) => {
                layout.cursor_point(WindowKind::Top, row.saturating_sub(page.first_row))
            }
            (Focus::Row(row), Page::Option(_)) => {
                let [x, y] =
                    layout.cursor_point(WindowKind::Option, row.saturating_sub(page.first_row));
                [x + row_shift(&page.page), y]
            }
            (Focus::Row(row), list) => {
                return Some([
                    208.0,
                    row_top(list, row.saturating_sub(page.first_row)) + 27.0,
                ]);
            }
        };
        // The marker's target is the object's position, which 16:9 squeezes
        // with the text it belongs to; the stroke itself keeps its shape.
        let squeeze = if self.wide {
            lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale()
        } else {
            1.0
        };
        Some([320.0 + (x - 320.0) * squeeze, y])
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: NativeSettingsContext<'_>,
    ) -> Vec<NativeSettingsAction> {
        words::with_japanese(self.japanese(), || {
            self.show_inner(ui, session, controls, devices, &context)
        })
    }
}

/// One row of a native window, before it is drawn.
struct NativeRow {
    label: ScreenText,
    value: Option<String>,
    comment: Option<ScreenText>,
    enabled: bool,
    step: bool,
}
/// The current native page as the input and drawing code see it.
struct NativeView {
    kind: WindowKind,
    title: ScreenText,
    rows: Vec<NativeRow>,
    end: bool,
    selected: Option<usize>,
    /// Speaker Settings: what the room behind the window shows.
    room: Option<screens::RoomFrame>,
}
impl NativeSettings {
    fn native_view(
        &self,
        page: &Page,
        session: &SettingsSession,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
    ) -> NativeView {
        let label_row = |label: ScreenText| NativeRow {
            label,
            value: None,
            comment: None,
            enabled: true,
            step: false,
        };
        match page {
            Page::Category(category) => NativeView {
                kind: WindowKind::Top,
                title: category.label(),
                rows: screens::category_rows(*category, session, devices, context)
                    .into_iter()
                    .map(|row| label_row(row.label))
                    .collect(),
                end: false,
                selected: None,
                room: None,
            },
            Page::Option(option) => {
                let mut window = screens::option_window(*option, session, devices, context);
                if let Some(help) = self.required_help {
                    for (i, row) in window.rows.iter_mut().enumerate() {
                        if i == 0 && row.enabled {
                            row.comment = words::screen(help);
                        } else {
                            row.enabled = false;
                        }
                    }
                }
                NativeView {
                    kind: WindowKind::Option,
                    title: window.title,
                    rows: window
                        .rows
                        .into_iter()
                        .map(|row| NativeRow {
                            label: row.label,
                            value: row.value,
                            comment: Some(row.comment),
                            enabled: row.enabled,
                            step: matches!(row.kind, OptionKind::Step),
                        })
                        .collect(),
                    end: false,
                    selected: window.selected,
                    room: (*option == OptionId::Speakers).then(|| screens::RoomFrame {
                        angles: session.draft.app.audio.speaker_angles,
                        flau: self.flau_position(),
                        focus: focused_index(self.current())
                            .and_then(screens::speaker_slot)
                            .map(|slot| (slot, self.room_held)),
                    }),
                }
            }
            _ => NativeView {
                kind: WindowKind::Top,
                title: words::screen("menu.title"),
                rows: Category::visible(context.developer)
                    .into_iter()
                    .map(|category| label_row(category.label()))
                    .collect(),
                end: true,
                selected: None,
                room: None,
            },
        }
    }
    /// Publish this page's window: a new page cross-fades over three UI
    /// ticks (PAF 0x1B4/0x1B6, 0x1BA/0x1BC) and the stored value's marker
    /// follows the selection marker fade.
    fn publish(&mut self, page: &PageFocus, view: Option<&NativeView>) {
        if self.shown.as_ref() != Some(&page.page) {
            self.outgoing = self.last_window.take().filter(|_| self.shown.is_some());
            self.swap_ticks = 0.0;
            self.shown = Some(page.page.clone());
            self.markers = vec![0.0; view.map_or(0, |view| view.rows.len())];
            self.marker_target = view.and_then(|view| view.selected);
            if let Some(marker) = self.marker_target.and_then(|row| self.markers.get_mut(row)) {
                *marker = screens::MARKER_ALPHA;
            }
        } else if let Some(view) = view {
            self.markers.resize(view.rows.len(), 0.0);
            self.marker_target = view.selected;
        }
        let window = view.map(|view| {
            let resolve = |text: &ScreenText| match &self.artwork {
                Some(art) if art.japanese() && view.room.is_none() => art.window_text(text),
                _ => text.clone(),
            };
            let visible = page.first_row
                ..view
                    .rows
                    .len()
                    .min(page.first_row + page.page.visible_rows());
            let mut markers = [0; OPTION_ROWS];
            for (slot, row) in visible.clone().enumerate().take(OPTION_ROWS) {
                markers[slot] = self.markers.get(row).copied().unwrap_or(0.0).round() as u8;
            }
            let focused = match page.focus {
                Focus::Row(row) => view.rows.get(row),
                Focus::End => None,
            };
            FrameWindow {
                kind: view.kind,
                alpha: 128,
                title: resolve(&view.title),
                rows: view.rows[visible.clone()]
                    .iter()
                    .enumerate()
                    .map(|(slot, row)| FrameRow {
                        text: resolve(&row.label),
                        value: row.value.as_ref().map(|value| {
                            if row.step
                                && row.enabled
                                && Some(slot + page.first_row) == focused_index(page)
                            {
                                format!("< {value} >")
                            } else {
                                value.clone()
                            }
                        }),
                        dim: !row.enabled,
                    })
                    .collect(),
                end: view.end.then(|| resolve(&words::screen("menu.end"))),
                value_offset: value_offset(&page.page),
                row_shift: row_shift(&page.page),
                markers,
                // Over the room the floor's own prompts stand in for it.
                comment: focused
                    .filter(|_| view.room.is_none())
                    .and_then(|row| row.comment.as_ref().map(resolve)),
                more: [page.first_row > 0, visible.end < view.rows.len()],
                room: view.room,
            }
        });
        self.last_window = window.clone();
        let ramp = screens::window_ramp(self.swap_ticks);
        let mut windows = Vec::new();
        if let Some(mut outgoing) = self.outgoing.clone()
            && ramp < 128
        {
            outgoing.alpha = 128 - ramp;
            windows.push(outgoing);
        }
        if let Some(mut window) = window {
            window.alpha = ramp;
            windows.push(window);
        }
        self.frame = SettingsFrame {
            windows,
            show_version: false,
        };
    }
}
fn focused_index(page: &PageFocus) -> Option<usize> {
    match page.focus {
        Focus::Row(row) => Some(row),
        Focus::End => None,
    }
}

#[derive(Clone)]
pub(crate) enum RowAction {
    Setting(SettingId),
    Page(Page),
    Picker(NativeSettingsPicker),
    AudioOutput {
        track: u8,
        name: Option<String>,
    },
    Binding(crate::game_settings::ControlsBindingRow),
    Calibration(u8),
    ResetSpeakers,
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
    ClearAlternateSource,
    ClearFont,
    /// Change Game's window: unload the game, or go back to Settings.
    ChangeGame,
    /// Mods' Open Mods Folder.
    OpenModsFolder,
    /// Upscaled Textures' Rebuild or Remove.
    Upscaled(screens::UpscaledChange),
    /// The restart prompt's Restart: carry the change out.
    ConfirmUpscaled(screens::UpscaledChange),
    /// Mods' restart prompt: Yes restarts the game with the switches.
    RestartForMods,
    /// Mods' restart prompt: No drops the switches.
    DiscardMods,
    /// Restore Defaults' window: every setting back to its default.
    RestoreAll,
    /// Either window's No: back to the category.
    KeepPlaying,
    /// A Custom Voices shortcut's Yes.
    ApplyVoiceShortcut(screens::VoiceShortcut),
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

impl NativeSettings {
    fn rows(
        &self,
        session: &SettingsSession,
        controls: &ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
    ) -> Vec<Row> {
        use crate::game_settings::ControlsMode;
        let game = &session.draft.game;
        let app = &session.draft.app;
        let selected = game
            .selected_device
            .as_ref()
            .and_then(|id| devices.iter().find(|d| &d.id == id));
        match &self.current().page {
            Page::AdvancedControls => {
                let simple = game.controls_mode() == ControlsMode::Simple;
                vec![
                    Row::setting(
                        "Mapping Mode",
                        if simple { "Simple" } else { "Advanced" },
                        "Simple uses one-to-one PS2 mappings. Advanced adds contextual overrides. Switching modes preserves both mapping layers.",
                        "Mapping",
                        SettingId::ControlBindings,
                    ),
                    Row::page(
                        if simple {
                            "PS2 Mapping"
                        } else {
                            "Context Bindings"
                        },
                        "Edit",
                        "Edit the PS2 base mapping or the current contextual overrides.",
                        if simple {
                            Page::SimpleBindings { details: true }
                        } else {
                            Page::AdvancedGroups
                        },
                    ),
                    Row::page(
                        "Calibration",
                        "Edit",
                        "Adjust the selected controller's stick and trigger deadzones.",
                        Page::Calibration,
                    ),
                    Row::page(
                        "Input Test",
                        "Details",
                        "See the selected controller's reported controls and live input.",
                        Page::ControllerDetails,
                    ),
                ]
            }
            Page::Top | Page::Category(_) | Page::Option(_) => Vec::new(),
            Page::AudioOutputs { track } => {
                let main = *track == 1;
                let current = if main {
                    &app.audio.device
                } else {
                    &app.audio.track_devices[usize::from(*track - 2)]
                };
                let mut result = vec![Row::command(
                    if main { "System Default" } else { "Off" },
                    if current.is_none() { "Selected" } else { "" },
                    "",
                    RowAction::AudioOutput {
                        track: *track,
                        name: None,
                    },
                )];
                for name in context.audio_devices {
                    // A device another track plays on says which.
                    let other = (2..)
                        .zip(&app.audio.track_devices)
                        .map(|(other, device)| (other, device.as_ref()))
                        .chain([(1, app.audio.device.as_ref())])
                        .find(|(other, device)| *other != *track && *device == Some(name));
                    result.push(Row::command(
                        name,
                        if current.as_ref() == Some(name) {
                            "Selected".to_owned()
                        } else if let Some((other, _)) = other {
                            format!("Track {other}")
                        } else {
                            String::new()
                        },
                        "",
                        RowAction::AudioOutput {
                            track: *track,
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
            Page::SimpleBindings { details } => {
                let mut rows = controls
                    .simple_rows(game, selected)
                    .into_iter()
                    .map(binding_row)
                    .collect::<Vec<_>>();
                if !details {
                    rows.push(Row::command(
                        &words::text("button_mapping.restore"),
                        words::text("button_mapping.restore_value"),
                        &words::text("button_mapping.restore_help"),
                        RowAction::ResetBindings(None),
                    ));
                }
                rows
            }
            Page::AdvancedGroups => {
                let mut groups = Vec::new();
                if game.controls_base().is_none() {
                    groups.push(Row::command("Choose Base PS2 Preset", "Required for Simple", "This profile has no base mapping. Create one explicitly while retaining all Advanced overrides.", RowAction::ChooseBasePreset));
                }
                if game.controls_base().is_some() {
                    groups.push(Row::page("Base PS2 Mapping", "Edit", "Edit the base PS2 mapping independently while Advanced stays active. Existing contextual overrides remain saved.", Page::SimpleBindings { details: true }));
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
            Page::Recording => {
                let device = |device: Option<&String>, none: &str| {
                    device.map_or_else(|| none.to_owned(), Clone::clone)
                };
                let mut rows = vec![Row::page(
                    "Track 1: Main",
                    device(app.audio.device.as_ref(), "System Default"),
                    "",
                    Page::AudioOutputs { track: 1 },
                )];
                for ((track, mix), output) in (2..)
                    .zip(crate::audio_language::TrackMix::ALL)
                    .zip(&app.audio.track_devices)
                {
                    rows.push(Row::page(
                        &format!("Track {track}: {}", mix.label()),
                        device(output.as_ref(), "Off"),
                        "",
                        Page::AudioOutputs { track },
                    ));
                }
                rows.push(Row::setting(
                    "Wait for All Voices",
                    on_off(app.audio.wait_all_voices),
                    "",
                    "Recording",
                    SettingId::WaitAllVoices,
                ));
                rows
            }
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
    /// The pad's Triangle (the host sends it as Tab).
    triangle: bool,
    /// The pad's Select (the host sends it as Backspace).
    select: bool,
    /// The pad's L2 and R2 (the host sends them as Home and End): a list
    /// longer than its window pages; held, they keep paging.
    page_up: bool,
    page_down: bool,
    /// Whether that page key is newly down this frame, not a held repeat.
    page_fresh: bool,
}
impl MenuInput {
    fn read(ui: &egui::Ui, armed: bool) -> Self {
        // Keyboard auto-repeat varies by OS and must not also toggle switches.
        let fresh = |input: &egui::InputState, key| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { key: pressed, pressed: true, repeat: false, .. } if *pressed == key
                )
            })
        };
        ui.input(|input| Self {
            up: armed && input.key_pressed(egui::Key::ArrowUp),
            down: armed && input.key_pressed(egui::Key::ArrowDown),
            left: armed && fresh(input, egui::Key::ArrowLeft),
            right: armed && fresh(input, egui::Key::ArrowRight),
            confirm: armed
                && (input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Space)),
            back: input.key_pressed(egui::Key::Escape)
                || (armed && input.pointer.secondary_clicked()),
            triangle: armed && input.key_pressed(egui::Key::Tab),
            select: armed && input.key_pressed(egui::Key::Backspace),
            page_up: armed && input.key_pressed(egui::Key::Home),
            page_down: armed && input.key_pressed(egui::Key::End),
            page_fresh: fresh(input, egui::Key::Home) || fresh(input, egui::Key::End),
        })
    }
}
/// Where a page's rows put their values ([`screens::VALUE_OFFSET`]).
fn value_offset(page: &Page) -> f32 {
    match page {
        Page::Option(OptionId::VoiceCustom) => screens::VOICE_VALUE_OFFSET,
        Page::Option(OptionId::Mods) => screens::MODS_VALUE_OFFSET,
        _ => screens::VALUE_OFFSET,
    }
}
/// How far a page's rows move across from the window's own place
/// ([`screens::MODS_ROW_SHIFT`]): only Mods' do.
fn row_shift(page: &Page) -> f32 {
    if *page == Page::Option(OptionId::Mods) {
        screens::MODS_ROW_SHIFT
    } else {
        0.0
    }
}
const END_TEXT_SIZE: f32 = 31.0;

#[derive(Clone, Copy)]
struct MenuMap {
    rect: egui::Rect,
    startup: bool,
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
    /// Keep focus visible when every available choice uses solid black text.
    fn startup_cursor(self, ui: &egui::Ui, label: egui::Rect) {
        if self.startup {
            let tip = label.left_center() - egui::vec2(self.height(5.0), 0.0);
            let back = tip - egui::vec2(self.height(8.0), 0.0);
            let half = egui::vec2(0.0, self.height(6.0));
            ui.painter().add(egui::Shape::convex_polygon(
                vec![back - half, tip, back + half],
                egui::Color32::BLACK,
                egui::Stroke::new(self.height(0.8), egui::Color32::WHITE),
            ));
        }
    }
}
fn row_top(page: &Page, index: usize) -> f32 {
    if matches!(
        page,
        Page::SimpleBindings { .. } | Page::AdvancedBindings(_) | Page::ControllerDetails
    ) {
        122.0 + index as f32 * 30.0
    } else {
        100.0 + index as f32 * 34.0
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
        self.paint_row_text(ui, map, position, text, size, width, alpha, true)
    }
    fn paint_row_text(
        &mut self,
        ui: &egui::Ui,
        map: MenuMap,
        position: [f32; 2],
        text: &str,
        size: f32,
        width: f32,
        alpha: u8,
        enabled: bool,
    ) -> egui::Rect {
        let alpha = self.text_alpha(if enabled { alpha } else { 105 });
        let colour = if map.startup {
            if enabled {
                egui::Color32::BLACK
            } else {
                egui::Color32::from_gray(94)
            }
        } else if matches!(text, "Settings" | "End" | crate::VERSION_LABEL)
            || (self.japanese() && text == crate::JAPANESE_VERSION_LABEL.as_str())
        {
            egui::Color32::from_rgba_unmultiplied(39, 23, 13, alpha)
        } else {
            egui::Color32::from_rgba_unmultiplied(59, 43, 33, alpha)
        };
        let at = map.point(position[0], position[1]);
        let height = map.height(size);
        let width = map.width(width);
        if let Some(artwork) = self.artwork.as_mut() {
            return artwork.bitmap_text(ui.ctx()).paint(
                ui.painter(),
                at,
                text,
                height,
                width,
                colour,
            );
        }
        let bounds = crate::settings_draw::fallback_text(
            ui.painter(),
            at,
            text,
            height,
            width,
            colour,
            map.startup,
        );
        if map.startup && !enabled && bounds.width() > 0.0 {
            // Follow the displayed text, including any ellipsis, so the line
            // stops before the gap between a label and its value.
            ui.painter().line_segment(
                [bounds.left_center(), bounds.right_center()],
                egui::Stroke::new(map.height(1.0).max(1.0), colour),
            );
        }
        bounds
    }
    fn measure(
        &mut self,
        ui: &egui::Ui,
        map: MenuMap,
        text: &str,
        size: f32,
        width: f32,
    ) -> egui::Rect {
        if let Some(artwork) = self.artwork.as_mut() {
            artwork.bitmap_text(ui.ctx()).measure(
                ui.painter(),
                text,
                map.height(size),
                map.width(width),
            )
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
        let colour = if map.startup {
            egui::Color32::BLACK
        } else {
            egui::Color32::from_rgba_unmultiplied(59, 43, 33, self.text_alpha(alpha))
        };
        if let Some(artwork) = self.artwork.as_mut() {
            artwork.bitmap_text(ui.ctx()).lines(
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
                map.startup,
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
                    egui::Key::Home,
                    egui::Key::End,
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
    /// Keep Back and its tap padding in the margin left of the help text.
    fn touch_back(&mut self, ui: &mut egui::Ui, map: MenuMap) -> bool {
        let label = words::text("menu.back");
        let x = 32.0;
        let padding = 16.0;
        let width = screens::COMMENT_AT[0] - x - padding - 8.0;
        let at = [x, screens::END_AT[1] - 11.0];
        let painted = self.paint(ui, map, at, &label, 46.0, width, 245);
        let target = painted.expand2(egui::vec2(map.width(padding), map.height(12.0)));
        ui.interact(target, ui.id().with("touch back"), egui::Sense::click())
            .clicked()
    }
    /// Back, with Mods' switches settled first. Leaving Mods with switches
    /// changed asks to restart the game while one is loaded (the prompt
    /// takes Mods' place); with none loaded they are written now. Back on
    /// the prompt is its No.
    fn leave(
        &mut self,
        session: &mut SettingsSession,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        match self.current().page {
            Page::Option(OptionId::Mods) if crate::mods_page::has_pending() => {
                if context.source.is_some() {
                    self.nested.pop();
                    self.push_option(OptionId::ModsRestart, session, devices, context);
                    actions.push(NativeSettingsAction::BlockInputUntilRelease);
                    sound(actions, crate::settings_audio::MenuSound::Cancel);
                    return;
                }
                if let Err(error) = crate::mods_page::apply_pending() {
                    eprintln!("settings.mods stage=apply error={error}");
                    session.error =
                        self.error_message("The mod changes could not be saved: {error}", error);
                }
            }
            Page::Option(OptionId::ModsRestart) => crate::mods_page::discard_pending(),
            _ => {}
        }
        self.back(actions);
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
        let mut actions = Vec::new();
        let available = ui.max_rect();
        let ratio = if session.draft.game.aspect_ratio.wide_display() {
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
            startup: session.caller() == SettingsCaller::Startup,
        };
        // The page may be larger than the menu's frame (Fit to window); the
        // layout stays in the frame, the art and the fades cover the page.
        let page = egui::Rect::from_center_size(
            map.rect.center(),
            map.rect.size() * egui::vec2(context.art_extent[0], context.art_extent[1]),
        );
        self.page_rect = Some(page);
        if let Some(art) = context.art {
            ui.painter().with_clip_rect(egui::Rect::EVERYTHING).image(
                art,
                page,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter()
                .rect_filled(map.rect, 0.0, egui::Color32::from_rgb(225, 214, 192));
        }
        self.wide = session.draft.game.aspect_ratio.wide_display();
        // The windows the art above was drawn from (last frame's), so the
        // host's words change on the picture the art's do.
        if self
            .artwork
            .as_ref()
            .is_some_and(SettingsArtwork::host_words)
        {
            for window in self.frame.windows.clone() {
                self.paint_host_words(ui, map, &window);
            }
        }
        if context.paused {
            self.input_armed = false;
        }
        let recovery_armed = !context.paused && self.arm_input(ui);
        let armed = recovery_armed && !self.opening_active() && self.closing_fade.is_none();
        let mut input = if context.paused || self.closing_fade.is_some() {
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
        if !armed || kind.is_some() {
            self.held_step = None;
        }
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
        if kind.is_some() {
            // A dialog replaces the window; the window opens again after it.
            self.frame = SettingsFrame::default();
            self.shown = None;
            self.last_window = None;
            self.outgoing = None;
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
        // A touch screen has neither Escape nor a right-click, and the
        // on-screen pad hides in Settings. Deeper pages have their own Back.
        if self.required_help.is_some() {
            input = MenuInput {
                confirm: input.confirm,
                ..Default::default()
            };
        }
        if context.touch_back
            && self.required_help.is_none()
            && !context.paused
            && !self.nested.is_empty()
            && self.closing_fade.is_none()
        {
            input.back |= self.touch_back(ui, map);
        }
        if input.back && self.room_held && self.room_shown() {
            self.room_held = false;
            input.back = false;
            sound(&mut actions, crate::settings_audio::MenuSound::Cancel);
        }
        if input.back {
            self.held_step = None;
            self.leave(session, devices, context, &mut actions);
        }
        if self.current().page.native() {
            self.native_page(
                ui,
                map,
                session,
                controls,
                devices,
                context,
                input,
                armed,
                &mut actions,
            );
        } else {
            self.list_page(
                ui,
                map,
                session,
                controls,
                devices,
                context,
                input,
                armed,
                &mut actions,
            );
        }
        let error = if !session.error.is_empty() {
            Some(session.error.as_str())
        } else if !controls.error.is_empty() {
            Some(controls.error.as_str())
        } else {
            context.error
        };
        if let Some(error) = error {
            self.lines(
                ui,
                map,
                [156.0, 392.0],
                notice_text(error),
                19.0,
                460.0,
                2,
                245,
            );
        } else if self.current().page == Page::Top && map.rect.is_positive() {
            if self.artwork.as_ref().is_some_and(|art| !art.host_words()) {
                self.frame.show_version = true;
            } else {
                let label = if self.japanese() {
                    crate::JAPANESE_VERSION_LABEL.as_str()
                } else {
                    crate::VERSION_LABEL
                };
                let size = END_TEXT_SIZE * screens::VERSION_SCALE;
                let ink = self.measure(ui, map, label, size, 616.0);
                let at = [
                    12.0 - ink.left() / map.width(1.0),
                    436.0 - ink.bottom() / map.height(1.0),
                ];
                self.paint(ui, map, at, label, size, 616.0, 245);
            }
        }
        self.paint_fade(ui);
        ui.ctx().request_repaint();
        actions
    }
    fn repeat_step(&mut self, ui: &egui::Ui, input: &mut MenuInput, eligible: bool) {
        let previous = self.held_step.take();
        let Focus::Row(row) = self.current().focus else {
            return;
        };
        if !eligible
            || input.back
            || input.confirm
            || input.up
            || input.down
            || input.page_up
            || input.page_down
        {
            return;
        }
        if input.left != input.right {
            self.held_step = Some(HeldStep::new(row, input.left, None));
        } else if let Some(mut step) = previous
            && step.row == row
            && ui.input(|state| step.held(state))
        {
            if step.remaining <= 0.0 {
                input.left = step.left;
                input.right = !step.left;
                step.remaining = 4.0;
            }
            self.held_step = Some(step);
        }
    }

    /// The top menu, a category or an option window.
    #[allow(clippy::too_many_arguments)]
    fn native_page(
        &mut self,
        ui: &mut egui::Ui,
        map: MenuMap,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        input: MenuInput,
        armed: bool,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::settings_audio::MenuSound;
        let page = self.current().page.clone();
        // Mods added to or taken from the folder while the window is up show.
        if page == Page::Option(OptionId::Mods) {
            crate::mods_page::refresh_if_older(MODS_REFRESH);
        }
        let view = self.native_view(&page, session, devices, context);
        // The list remains visible, but only Open Mods Folder has a hit
        // area or accepts focus until the required archive is installed.
        let count = if self.required_help.is_some() {
            1
        } else {
            view.rows.len()
        };
        if let Focus::Row(index) = self.current().focus
            && index >= count
        {
            self.current_mut().focus = Focus::Row(count.saturating_sub(1));
        }
        let blocked = controls.blocks_close();
        let repeatable = |index: usize| {
            matches!(
                page,
                Page::Option(
                    OptionId::Volume
                        | OptionId::Speakers
                        | OptionId::HapticStrength
                        | OptionId::StickDeadzone
                )
            ) || (page == Page::Option(OptionId::TouchControls) && index < 2)
        };
        let mut input = input;
        let eligible = armed
            && !blocked
            && (!self.room_shown() || self.room_held)
            && focused_index(self.current()).is_some_and(|row| {
                repeatable(row) && view.rows.get(row).is_some_and(|r| r.step && r.enabled)
            });
        self.repeat_step(ui, &mut input, eligible);
        if page == Page::Option(OptionId::Speakers) && self.room_places().is_some() {
            if !blocked {
                self.room_page(
                    ui, session, controls, devices, context, input, armed, actions,
                );
            }
            let page = self.current().clone();
            let view = self.native_view(&page.page, session, devices, context);
            self.publish(&page, Some(&view));
            return;
        }
        // Sound Mode's Surround row: Triangle opens Speaker Settings, the
        // way tri-Ace's speaker setups open (Star Ocean 3's Initial
        // Settings), with the field's camp-menu opening cue.
        if page == Page::Option(OptionId::SoundMode)
            && input.triangle
            && !blocked
            && self.current().focus == Focus::Row(3)
        {
            self.room_held = false;
            self.push_option(OptionId::Speakers, session, devices, context);
            sound(actions, MenuSound::MenuOpen);
            let page = self.current().clone();
            let view = self.native_view(&page.page, session, devices, context);
            self.publish(&page, Some(&view));
            return;
        }
        // (row, direction, confirm); `None` row is End.
        let mut activation: Option<(Option<usize>, i32, bool)> = None;
        if !blocked && !input.back {
            if input.up || input.down {
                self.move_focus(if input.up { -1 } else { 1 }, count);
                sound(actions, MenuSound::Cursor);
            } else if (input.page_up || input.page_down)
                && self.page_focus(input.page_down, count, input.page_fresh)
            {
                sound(actions, MenuSound::Cursor);
            }
            if (input.left || input.right)
                && let Focus::Row(index) = self.current().focus
                && view
                    .rows
                    .get(index)
                    .is_some_and(|row| row.step && row.enabled)
            {
                activation = Some((Some(index), if input.left { -1 } else { 1 }, false));
            }
        }
        // Only the artwork renderer squeezes the window in 16:9. The startup
        // menu paints its text directly at the unsqueezed canvas coordinates.
        let squeeze = if self.artwork.is_some() && session.draft.game.aspect_ratio.wide_display() {
            lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale()
        } else {
            1.0
        };
        let wide = |x: f32| 320.0 + (x - 320.0) * squeeze;
        let layout = self.layout();
        // A list longer than its window also moves with the mouse wheel (a
        // notch a row) and with a finger or the mouse dragged over its rows
        // (a row's height a row). Rows under it still take their taps.
        let shown = self.current().page.visible_rows();
        if armed && !blocked && count > shown {
            let pitch = match view.kind {
                WindowKind::Top => 40.0,
                WindowKind::Option => 30.0,
            };
            let [_, top] = layout.row(view.kind, 0);
            let shift = row_shift(&self.current().page);
            let area = map.rect(
                wide(300.0 + shift),
                top + 2.0,
                (300.0 - shift) * squeeze,
                pitch * shown as f32,
            );
            let drag = ui.interact(
                area,
                ui.id().with("settings-native-scroll"),
                egui::Sense::drag(),
            );
            let wheel = ui.input(|input| input.smooth_scroll_delta.y);
            if drag.drag_started() {
                self.scroll_carry = 0.0;
            }
            // Both in rows, positive towards the list's end.
            let row_height = area.height() / shown as f32;
            if drag.dragged() && row_height > 0.0 {
                self.scroll_carry -= drag.drag_delta().y / row_height;
            }
            self.scroll_carry -= wheel / WHEEL_POINTS_PER_ROW;
            let rows = self.scroll_carry.trunc();
            if rows != 0.0 {
                self.scroll_carry -= rows;
                if self.scroll_rows(rows as i32, count) {
                    sound(actions, MenuSound::Cursor);
                } else {
                    self.scroll_carry = 0.0;
                }
            }
        } else {
            self.scroll_carry = 0.0;
        }
        let focus = self.current().clone();
        let mouse_moved = ui.input(|input| input.pointer.delta().length_sq() > 0.0)
            && !ui.input(|input| input.pointer.is_decidedly_dragging());
        let visible = focus.first_row..count.min(focus.first_row + focus.page.visible_rows());
        let shift = row_shift(&focus.page);
        for index in visible {
            let [row_x, top] = layout.row(view.kind, index - focus.first_row);
            let row_x = row_x + shift;
            let pitch = match view.kind {
                WindowKind::Top => 40.0,
                WindowKind::Option => 30.0,
            };
            let row = &view.rows[index];
            let response = ui.interact(
                map.rect(
                    wide(300.0 + shift),
                    top + 2.0,
                    (300.0 - shift) * squeeze,
                    pitch,
                ),
                ui.id().with(("settings-native-row", index)),
                egui::Sense::click(),
            );
            if armed && !blocked && mouse_moved && response.hovered() {
                self.current_mut().focus = Focus::Row(index);
            }
            let continuous = row.step && row.enabled && repeatable(index);
            let clicked = if continuous {
                HeldStep::pressed(&response)
            } else {
                response.clicked()
            };
            if !(armed && !blocked && clicked) || activation.is_some() {
                continue;
            }
            self.current_mut().focus = Focus::Row(index);
            if row.step {
                let x = ui
                    .input(|input| input.pointer.interact_pos())
                    .map_or(0.0, |pos| {
                        (pos.x - map.rect.left()) * 640.0 / map.rect.width()
                    });
                let value_at = value_offset(&focus.page);
                if x >= wide(row_x + value_at - 8.0) {
                    let middle = wide(row_x + value_at + 45.0);
                    if continuous {
                        let left = wide(row_x + value_at - 8.0);
                        let right = wide(600.0 + shift);
                        let (start, end) = if x < middle {
                            (left, middle)
                        } else {
                            (middle, right)
                        };
                        let half = map.rect(start, top + 2.0, end - start, pitch);
                        self.held_step = Some(HeldStep::new(index, x < middle, Some(half)));
                    }
                    activation = Some((Some(index), if x < middle { -1 } else { 1 }, false));
                }
            } else {
                activation = Some((Some(index), 1, true));
            }
        }
        if view.end {
            let response = ui.interact(
                map.rect(
                    wide(layout.end_at[0] - 5.0),
                    layout.end_at[1] + 2.0,
                    130.0 * squeeze,
                    40.0,
                ),
                ui.id().with("settings-end"),
                egui::Sense::click(),
            );
            if armed && !blocked && mouse_moved && response.hovered() {
                self.current_mut().focus = Focus::End;
            }
            if armed && !blocked && response.clicked() && activation.is_none() {
                self.current_mut().focus = Focus::End;
                activation = Some((None, 1, true));
            }
        }
        if input.confirm && !blocked && !input.back && activation.is_none() {
            activation = Some((focused_index(self.current()), 1, true));
        }
        if let Some((row, direction, confirm)) = activation {
            self.activate_native(
                &page, &view, row, direction, confirm, session, controls, devices, context, actions,
            );
        }
        // Draw what the input left: values and markers follow the draft.
        let page = self.current().clone();
        if page.page.native() {
            let view = self.native_view(&page.page, session, devices, context);
            self.publish(&page, Some(&view));
        } else {
            self.publish(&page, None);
        }
        if self.artwork.is_none()
            && let Some(window) = self.frame.windows.last().cloned()
        {
            self.paint_window(ui, map, &window);
        }
    }
    /// Speaker Settings over the room (Star Ocean 3's speaker setup): the
    /// directional buttons walk the cursor between the speakers, Confirm
    /// picks one up and the buttons then move it round the listener, the
    /// left stick walks Flau, and Triangle has her speak from where she is.
    #[allow(clippy::too_many_arguments)]
    fn room_page(
        &mut self,
        ui: &egui::Ui,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        input: MenuInput,
        armed: bool,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::settings_audio::MenuSound;
        let Some((listener, home)) = self.room_places() else {
            return;
        };
        if !armed {
            return;
        }
        // Flau walks at a fixed room speed; W/A/S/D stand in for the stick.
        let mut stick = context.stick;
        ui.input(|state| {
            for (key, axis, value) in [
                (egui::Key::A, 0, -1.0),
                (egui::Key::D, 0, 1.0),
                (egui::Key::W, 1, -1.0),
                (egui::Key::S, 1, 1.0),
            ] {
                if state.key_down(key) {
                    stick[axis] += value;
                }
            }
        });
        let tilt = stick[0].hypot(stick[1]);
        if tilt > FLAU_DEADZONE {
            let speed =
                FLAU_SPEED * tilt.min(1.0) / tilt * ui.input(|state| state.stable_dt).min(0.1);
            let flau = self.flau.unwrap_or(home);
            let mut offset = [
                flau[0] + stick[0] * speed - listener[0],
                flau[1] - stick[1] * speed - listener[1],
            ];
            let distance = offset[0].hypot(offset[1]);
            let kept = distance.clamp(FLAU_NEAREST, FLAU_FARTHEST);
            if distance > 0.0 {
                offset = offset.map(|value| value * kept / distance);
            }
            self.flau = Some([listener[0] + offset[0], listener[1] + offset[1]]);
        }
        let row = focused_index(self.current()).filter(|row| *row < ROOM_ROWS);
        if row.is_none() {
            self.current_mut().focus = Focus::Row(0);
        }
        if input.select {
            // The floor's own prompt: SELECT puts every speaker back.
            self.room_held = false;
            let page = self.current().page.clone();
            let view = self.native_view(&page, session, devices, context);
            self.activate_native(
                &page,
                &view,
                Some(ROOM_ROWS),
                1,
                true,
                session,
                controls,
                devices,
                context,
                actions,
            );
            return;
        }
        if self.room_held {
            let dx = i32::from(input.right) - i32::from(input.left);
            let dz = i32::from(input.up) - i32::from(input.down);
            if (dx != 0 || dz != 0)
                && let Some(row) = row
                && let Some(id) = screens::speaker_screen_step(row, dx, dz, session, controls)
            {
                changed(session, actions, id);
                sound(actions, MenuSound::Cursor);
            }
            if input.confirm {
                self.room_held = false;
                sound(actions, MenuSound::Confirm);
            }
        } else {
            // Rows 0..3 are front left, front right, rear left, rear right:
            // left/right cross the room, up/down go front to back.
            let row = row.unwrap_or(0);
            let next = if input.left || input.right {
                row ^ 1
            } else if input.up || input.down {
                row ^ 2
            } else {
                row
            };
            if next != row {
                self.current_mut().focus = Focus::Row(next);
                sound(actions, MenuSound::Cursor);
            }
            if input.confirm {
                self.room_held = true;
                sound(actions, MenuSound::Confirm);
            }
        }
        if input.triangle {
            let flau = self.flau.unwrap_or(home);
            actions.push(NativeSettingsAction::RoomVoice([
                flau[0] - listener[0],
                0.0,
                flau[1] - listener[1],
            ]));
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn activate_native(
        &mut self,
        page: &Page,
        view: &NativeView,
        row: Option<usize>,
        direction: i32,
        confirm: bool,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::settings_audio::MenuSound;
        let Some(index) = row else {
            // End (id 7) exits with result 2.
            if confirm {
                actions.push(NativeSettingsAction::Close(CloseIntent::End));
                sound(actions, MenuSound::Confirm);
            }
            return;
        };
        match page {
            Page::Top => {
                if let Some(category) = Category::visible(context.developer).get(index) {
                    self.push_page(Page::Category(*category));
                    sound(actions, MenuSound::Confirm);
                }
            }
            Page::Category(category) => {
                let Some(entry) = screens::category_rows(*category, session, devices, context)
                    .into_iter()
                    .nth(index)
                    .map(|row| row.entry)
                else {
                    return;
                };
                match entry {
                    Entry::Option(option) => {
                        self.push_option(option, session, devices, context);
                        if option == OptionId::OutputDevice {
                            actions.push(NativeSettingsAction::RefreshAudioOutputs);
                        }
                    }
                    Entry::Page(page) => self.push_page(page),
                }
                sound(actions, MenuSound::Confirm);
            }
            Page::Option(option) => {
                let window = screens::option_window(*option, session, devices, context);
                let Some(row) = window.rows.get(index) else {
                    return;
                };
                if !row.enabled {
                    if confirm {
                        sound(actions, MenuSound::Warning);
                    }
                    return;
                }
                match &row.kind {
                    // A mod's switch: pending until the page closes (not
                    // part of the settings draft; see `leave`).
                    OptionKind::Step if *option == OptionId::Mods => {
                        if screens::toggle_mod(index) {
                            sound(
                                actions,
                                if confirm {
                                    MenuSound::Confirm
                                } else {
                                    MenuSound::Cursor
                                },
                            );
                        }
                    }
                    OptionKind::Step if !confirm => {
                        if let Some(id) =
                            screens::step(*option, index, direction, session, controls)
                        {
                            changed(session, actions, id);
                            sound(actions, MenuSound::Cursor);
                        }
                    }
                    // Confirm on a Custom Voices row changes it too.
                    OptionKind::Step if *option == OptionId::VoiceCustom => {
                        if let Some(id) = screens::step(*option, index, 1, session, controls) {
                            changed(session, actions, id);
                            sound(actions, MenuSound::Confirm);
                        }
                    }
                    OptionKind::Step => {}
                    OptionKind::Choice if confirm => {
                        // Confirming the stored value fades its marker in
                        // again as acknowledgement.
                        if view.selected == Some(index)
                            && let Some(marker) = self.markers.get_mut(index)
                        {
                            *marker = 0.0;
                        }
                        let applied =
                            screens::choose(*option, index, session, controls, devices, context);
                        for id in applied.edited {
                            changed(session, actions, id);
                        }
                        if applied.block_input {
                            actions.push(NativeSettingsAction::BlockInputUntilRelease);
                        }
                        sound(actions, MenuSound::Confirm);
                        if let Some(next) = applied.open {
                            self.push_option(next, session, devices, context);
                        }
                    }
                    OptionKind::Choice => {}
                    OptionKind::Command(action) if confirm => {
                        let row = Row {
                            label: String::new(),
                            value: String::new(),
                            enabled: true,
                            action: action.clone(),
                        };
                        self.activate_row(
                            &row, 1, session, controls, devices, context, true, actions,
                        );
                    }
                    OptionKind::Command(_) => {}
                }
            }
            _ => {}
        }
    }
    /// Japanese text uses the combined disc glyph atlas. Track the artwork's
    /// frame, object centres, widescreen squeeze and fade.
    fn paint_host_words(&mut self, ui: &egui::Ui, map: MenuMap, window: &FrameWindow) {
        if window.alpha == 0 {
            return;
        }
        let layout = self.layout();
        let squeeze = if self.wide {
            lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale()
        } else {
            1.0
        };
        let fade = f32::from(window.alpha.min(128)) / 128.0;
        let colour = |alpha: f32| {
            egui::Color32::from_rgba_unmultiplied(59, 43, 33, (alpha * fade).round() as u8)
        };
        let option = window.kind == WindowKind::Option;
        let centre = map.rect.center();
        let across = map.rect.width() / 640.0;
        let down = map.rect.height() / 480.0;
        // The left end and the middle line of a window object's text box.
        let line = |object: usize, [x, y]: [f32; 2], offset: f32| {
            let boxes = if option {
                &layout.option_boxes
            } else {
                &layout.top_boxes
            };
            let tall = boxes.get(object).copied().unwrap_or(32.0);
            egui::pos2(
                centre.x + (x + offset - 320.0) * squeeze * across,
                centre.y + (y - 224.0 + tall / 2.0) * down,
            )
        };
        let painter = ui.painter();
        let Some(art) = self.artwork.as_mut() else {
            return;
        };
        let word = |art: &mut SettingsArtwork,
                    at: egui::Pos2,
                    text: &str,
                    size: f32,
                    width: f32,
                    alpha: f32| {
            let atlas = art.bitmap_text(ui.ctx());
            let height = size * down;
            let width = width * across * squeeze;
            let ink = atlas.measure(painter, text, height, width);
            atlas.paint(
                painter,
                egui::pos2(at.x, at.y - ink.center().y),
                text,
                height,
                width,
                colour(alpha),
            );
        };
        // Speaker Settings over the room shows its title at the room's own
        // anchor and no rows or comment; its title is a disc packet.
        let room = option && window.room.is_some();
        if let ScreenText::Plain(title) = &window.title
            && !room
        {
            let at = if option {
                layout.option_title
            } else {
                layout.top_title
            };
            word(art, line(0, at, 0.0), title.trim(), 40.0, 330.0, 255.0);
        }
        if room {
            return;
        }
        let (kind, limit, size) = if option {
            (WindowKind::Option, screens::OPTION_ROWS, 27.0)
        } else {
            (WindowKind::Top, layout.top_slots(), 31.0)
        };
        for (slot, row) in window.rows.iter().take(limit).enumerate() {
            let [x, y] = layout.row(kind, slot);
            let at = [x + window.row_shift, y];
            let alpha = if row.dim { 105.0 } else { 245.0 };
            // A character the disc's roster does not name falls to its
            // English name here.
            let unnamed = match &row.text {
                ScreenText::Name { character, english } => {
                    (!art.names(*character)).then_some(english)
                }
                _ => None,
            };
            if let Some(text) = unnamed.or(match &row.text {
                ScreenText::Plain(text) => Some(text),
                _ => None,
            }) {
                // A label beside a value keeps to its column.
                let width = if row.value.is_some() {
                    window.value_offset - 5.0
                } else {
                    330.0
                };
                word(
                    art,
                    line(1 + slot, at, 0.0),
                    text.trim(),
                    size,
                    width,
                    alpha,
                );
            }
            if let Some(value) = &row.value {
                word(
                    art,
                    line(1 + slot, at, window.value_offset),
                    value,
                    size,
                    150.0,
                    alpha,
                );
            }
        }
        if option && let Some(ScreenText::Plain(comment)) = &window.comment {
            let height = 24.0 * down;
            let first = line(7, layout.comment_at, 0.0);
            art.bitmap_text(ui.ctx()).lines(
                painter,
                egui::pos2(first.x, first.y - height / 2.0),
                comment,
                height,
                map.width(440.0 * squeeze),
                screens::COMMENT_LINES,
                colour(245.0),
            );
        }
        if !option && let Some(ScreenText::Plain(end)) = &window.end {
            word(
                art,
                line(layout.top_rows.len() + 1, layout.end_at, 0.0),
                end,
                END_TEXT_SIZE,
                105.0,
                245.0,
            );
        }
    }
    /// Host text for a native window when the source artwork is absent.
    fn paint_window(&mut self, ui: &egui::Ui, map: MenuMap, window: &FrameWindow) {
        let [x, y] = screens::TITLE_AT;
        self.paint(
            ui,
            map,
            [x, y],
            window.title.english().trim(),
            40.0,
            320.0,
            255,
        );
        let option = window.kind == WindowKind::Option;
        for (slot, row) in window.rows.iter().enumerate() {
            let top = if option {
                screens::OPTION_ROW_Y + slot as f32 * screens::OPTION_PITCH
            } else {
                screens::TOP_ROW_Y + slot as f32 * screens::TOP_PITCH
            };
            let size = if option { 27.0 } else { 31.0 };
            let row_x = screens::ROW_X + window.row_shift;
            let label = self.paint_row_text(
                ui,
                map,
                [row_x, top],
                row.text.english().trim(),
                size,
                165.0 - window.row_shift,
                245,
                !row.dim,
            );
            if self.current().focus == Focus::Row(self.current().first_row + slot) {
                map.startup_cursor(ui, label);
            }
            if let Some(value) = &row.value {
                self.paint_row_text(
                    ui,
                    map,
                    [row_x + window.value_offset, top],
                    value,
                    size,
                    150.0,
                    245,
                    !row.dim,
                );
            }
            if option && window.markers.get(slot).is_some_and(|alpha| *alpha > 0) {
                ui.painter().line_segment(
                    [
                        map.point(row_x - 7.0, top + 30.0),
                        map.point(row_x + 160.0, top + 30.0),
                    ],
                    egui::Stroke::new(map.height(2.0), egui::Color32::from_rgb(140, 70, 30)),
                );
            }
        }
        if let Some(end) = &window.end {
            let label = self.paint(
                ui,
                map,
                screens::END_AT,
                end.english(),
                END_TEXT_SIZE,
                105.0,
                245,
            );
            if self.current().focus == Focus::End {
                map.startup_cursor(ui, label);
            }
        }
        if let Some(comment) = &window.comment {
            let text = comment.english().replace('\n', " ");
            self.lines(
                ui,
                map,
                screens::COMMENT_AT,
                &text,
                screens::COMMENT_PITCH,
                440.0,
                screens::COMMENT_LINES,
                245,
            );
        }
    }
    /// Deeper pages: a label/value list on the parchment.
    #[allow(clippy::too_many_arguments)]
    fn list_page(
        &mut self,
        ui: &mut egui::Ui,
        map: MenuMap,
        session: &mut SettingsSession,
        controls: &mut ControlsEditor,
        devices: &[ControllerDeviceView],
        context: &NativeSettingsContext<'_>,
        input: MenuInput,
        armed: bool,
        actions: &mut Vec<NativeSettingsAction>,
    ) {
        use crate::settings_audio::MenuSound;
        let page = self.current().clone();
        self.publish(&page, None);
        // Where the option windows have their title.
        let [title_x, title_y] = self
            .artwork
            .as_ref()
            .map_or(screens::TITLE_AT, |artwork| artwork.layout().option_title);
        self.paint(
            ui,
            map,
            [title_x, title_y],
            &page.page.title(),
            40.0,
            330.0,
            255,
        );
        let mut rows = self.rows(session, controls, devices, context);
        let count = rows.len();
        if let Focus::Row(index) = self.current().focus {
            if index >= count {
                self.current_mut().focus = Focus::Row(count.saturating_sub(1));
            }
        }
        let mut input = input;
        let calibration = focused_index(self.current())
            .and_then(|index| rows.get(index))
            .is_some_and(|row| row.enabled && matches!(row.action, RowAction::Calibration(_)));
        self.repeat_step(
            ui,
            &mut input,
            armed && !controls.blocks_close() && calibration,
        );
        if !controls.blocks_close() && !input.back {
            if input.up || input.down {
                self.move_focus(if input.up { -1 } else { 1 }, count);
                sound(actions, MenuSound::Cursor);
            }
            if let Focus::Row(index) = self.current().focus
                && (input.left || input.right)
            {
                if let Some(row) = rows.get(index) {
                    if let RowAction::Binding(binding) = &row.action {
                        let next = if input.left { 0 } else { 1 };
                        if (next == 0 && binding.controller_editable)
                            || (next == 1 && binding.keyboard_editable)
                        {
                            self.binding_column = next;
                            sound(actions, MenuSound::Cursor);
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
                            actions,
                        );
                    }
                }
                rows = self.rows(session, controls, devices, context);
            }
        }
        let page = self.current().clone();
        let bindings = matches!(
            page.page,
            Page::SimpleBindings { .. } | Page::AdvancedBindings(_)
        );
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
                        words::localize("Selected controller disconnected").into()
                    } else {
                        words::localize("Keyboard profile - no controller").into()
                    }
                });
            self.paint(ui, map, [78.0, 80.0], &name, 20.0, 525.0, 245);
            if bindings {
                self.paint(
                    ui,
                    map,
                    [208.0, 106.0],
                    &if matches!(page.page, Page::SimpleBindings { .. }) {
                        words::text("button_mapping.control_column")
                    } else {
                        "Action".into()
                    },
                    17.0,
                    198.0,
                    220,
                );
                self.paint(
                    ui,
                    map,
                    [406.0, 106.0],
                    &words::text("button_mapping.controller_column"),
                    16.0,
                    107.0,
                    220,
                );
                self.paint(
                    ui,
                    map,
                    [518.0, 106.0],
                    &words::text("button_mapping.keyboard_column"),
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
            let top = row_top(&page.page, local);
            let focused = page.focus == Focus::Row(index);
            let alpha = if focused { 255 } else { 215 };
            // A pad button the game's font has a glyph for is shown as it.
            let glyph = match &row.action {
                RowAction::Binding(binding) => match binding.target {
                    crate::game_settings::BindingEditTarget::Simple(
                        crate::game_settings::Ps2Target::Button(button),
                    ) => button.glyph_word(),
                    _ => None,
                },
                _ => None,
            };
            let text_alpha = self.text_alpha(if row.enabled { alpha } else { 105 });
            let drawn = glyph.is_some_and(|word| {
                self.artwork.as_mut().is_some_and(|artwork| {
                    artwork.paint_pad_glyph(
                        ui.painter(),
                        map.point(208.0, top + 1.0),
                        word,
                        map.height(26.0),
                        text_alpha,
                    )
                })
            });
            if !drawn {
                let label = self.paint_row_text(
                    ui,
                    map,
                    [208.0, top],
                    &row.label,
                    if bindings { 26.0 } else { 32.0 },
                    if bindings { 195.0 } else { 237.0 },
                    alpha,
                    row.enabled,
                );
                if focused {
                    map.startup_cursor(ui, label);
                }
            }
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
                        self.paint_row_text(
                            ui,
                            map,
                            [x, top + 2.0],
                            value,
                            24.0,
                            if column == 0 { 105.0 } else { 103.0 },
                            if active || (focused && self.binding_column == column) {
                                255
                            } else {
                                215
                            },
                            editable,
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
                } else {
                    self.paint_row_text(
                        ui,
                        map,
                        [461.0, top],
                        &row.value,
                        30.0,
                        151.0,
                        alpha,
                        row.enabled,
                    );
                    if armed && !controls.blocks_close() && response.clicked() {
                        self.current_mut().focus = Focus::Row(index);
                        activation = Some((index, 1, true));
                    }
                }
            } else {
                let value_bounds = self.paint_row_text(
                    ui,
                    map,
                    [461.0, top],
                    &row.value,
                    30.0,
                    151.0,
                    alpha,
                    row.enabled,
                );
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
                        if armed && !controls.blocks_close() {
                            let target = arrow_bounds.expand(map.height(3.0));
                            let response = ui.interact(
                                target,
                                ui.id().with(("settings-adjust", index, direction)),
                                egui::Sense::click(),
                            );
                            if matches!(row.action, RowAction::Calibration(_)) {
                                if HeldStep::pressed(&response) {
                                    self.held_step =
                                        Some(HeldStep::new(index, direction < 0, Some(target)));
                                    activation = Some((index, direction, false));
                                }
                            } else if response.clicked() {
                                activation = Some((index, direction, false));
                            }
                        }
                    }
                }
                if armed && !controls.blocks_close() && response.clicked() && activation.is_none() {
                    self.current_mut().focus = Focus::Row(index);
                    activation = Some((index, 1, true));
                }
            }
        }
        let paged = page.first_row > 0 || rows.len() > PAGE_ROWS;
        // Binding lists scroll with the cursor and wheel, with no page count.
        if paged && !bindings {
            let page_number = page.first_row / PAGE_ROWS + 1;
            let pages = rows.len().div_ceil(PAGE_ROWS);
            self.paint(
                ui,
                map,
                [515.0, 352.0],
                &words::localize("Page {page_number} / {pages}")
                    .replace("{page_number}", &page_number.to_string())
                    .replace("{pages}", &pages.to_string()),
                20.0,
                105.0,
                200,
            );
            if armed
                && !controls.blocks_close()
                && ui
                    .interact(
                        map.rect(512.0, 351.0, 112.0, 29.0),
                        ui.id().with("settings-page-next"),
                        egui::Sense::click(),
                    )
                    .clicked()
            {
                let next = ((page.first_row / PAGE_ROWS + 1) % pages) * PAGE_ROWS;
                self.current_mut().first_row = next;
                self.current_mut().focus = Focus::Row(next);
                sound(actions, MenuSound::Cursor);
            }
        }
        if paged
            && armed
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
            sound(actions, MenuSound::Cursor);
        }
        let mut help = String::new();
        if let Focus::Row(index) = self.current().focus
            && let Some(row) = rows.get(index)
        {
            match &row.action {
                RowAction::Setting(id) if context.pending_restart.contains(id) => {
                    help = words::localize("Applies next session.").into();
                }
                _ if !row.enabled && row.value == "Unavailable" => {
                    help = words::localize("Unavailable.").into()
                }
                _ => {}
            }
        }
        self.lines(ui, map, [83.0, 340.0], &help, 19.0, 535.0, 1, 245);
        if input.confirm && !controls.blocks_close() && !input.back && activation.is_none() {
            if let Focus::Row(index) = self.current().focus {
                activation = Some((index, 1, true));
            }
        }
        if let Some((index, direction, confirm)) = activation
            && let Some(row) = rows.get(index)
        {
            self.activate_row(
                row, direction, session, controls, devices, context, confirm, actions,
            );
        }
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
                let game = &mut session.draft.game;
                let app = &mut session.draft.app;
                match id {
                    SettingId::ControlBindings => {
                        let mode = if game.controls_mode() == ControlsMode::Simple {
                            ControlsMode::Advanced
                        } else {
                            ControlsMode::Simple
                        };
                        edited = controls.set_mode(game, mode);
                    }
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
                    SettingId::WaitAllVoices => {
                        app.audio.wait_all_voices = !app.audio.wait_all_voices
                    }
                    _ => edited = false,
                }
                if edited {
                    changed(session, actions, *id);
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
            // A Custom Voices shortcut asks first, with the cursor on No.
            RowAction::Page(Page::Option(option @ OptionId::VoiceShortcut(_))) if confirm => {
                self.nested.push(PageFocus {
                    page: Page::Option(*option),
                    focus: Focus::Row(1),
                    first_row: 0,
                });
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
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
            RowAction::AudioOutput { track, name } if confirm => {
                if *track == 1 {
                    session.draft.game.audio_device = name.clone();
                    session.draft.app.audio.device = name.clone();
                    changed(session, actions, SettingId::AudioOutput);
                } else {
                    session.draft.app.audio.track_devices[usize::from(*track - 2)] = name.clone();
                    changed(session, actions, SettingId::RecordingTracks);
                }
                self.nested.pop();
                self.input_armed = false;
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Binding(binding) if confirm => {
                let column_editable = [binding.controller_editable, binding.keyboard_editable];
                // Without a controller only the keyboard column can change.
                if !column_editable[self.binding_column] && column_editable[1 - self.binding_column]
                {
                    self.binding_column = 1 - self.binding_column;
                }
                let source = if self.binding_column == 0 {
                    BindingSource::Controller
                } else {
                    BindingSource::Keyboard
                };
                let editable = column_editable[self.binding_column];
                if editable && self.current().page == (Page::SimpleBindings { details: false }) {
                    // Button Mapping: pick a control, press the new input.
                    controls.begin_capture(binding.target.clone(), source, false);
                    self.input_armed = false;
                    actions.push(NativeSettingsAction::BlockInputUntilRelease);
                    sound(actions, MenuSound::Confirm);
                } else if editable {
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
            RowAction::ChangeGame if confirm => {
                actions.push(NativeSettingsAction::ChangeGame);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::OpenModsFolder if confirm => {
                actions.push(NativeSettingsAction::OpenModsFolder);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::Upscaled(change) if confirm => {
                // A change that restarts the loaded game, or deletes its
                // cache, is confirmed first.
                if change.restarts(context.source.is_some())
                    || *change == screens::UpscaledChange::Remove
                {
                    self.push_option(
                        OptionId::UpscaledRestart(*change),
                        session,
                        devices,
                        context,
                    );
                } else {
                    actions.push(NativeSettingsAction::ApplyUpscaled(*change));
                }
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ConfirmUpscaled(change) if confirm => {
                let restarts = change.restarts(context.source.is_some());
                actions.push(NativeSettingsAction::ApplyUpscaled(*change));
                sound(actions, MenuSound::Confirm);
                // A change that leaves the game running returns to the
                // option it was chosen from.
                if !restarts {
                    self.nested.pop();
                    self.input_armed = false;
                    actions.push(NativeSettingsAction::BlockInputUntilRelease);
                }
            }
            RowAction::RestartForMods if confirm => {
                actions.push(NativeSettingsAction::RestartForMods);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::DiscardMods if confirm => {
                crate::mods_page::discard_pending();
                self.back(actions);
            }
            RowAction::RestoreAll if confirm => {
                actions.push(NativeSettingsAction::ResetAll);
                sound(actions, MenuSound::Confirm);
                // Back to Game, where the restore was chosen.
                self.nested.pop();
                self.input_armed = false;
                actions.push(NativeSettingsAction::BlockInputUntilRelease);
            }
            RowAction::KeepPlaying if confirm => self.back(actions),
            RowAction::ApplyVoiceShortcut(shortcut) if confirm => {
                shortcut.apply(&mut session.draft.app.audio.voice_custom_japanese);
                changed(session, actions, SettingId::AudioLanguage);
                sound(actions, MenuSound::Confirm);
                // Back to the list the shortcut was chosen from.
                self.nested.pop();
                self.input_armed = false;
                actions.push(NativeSettingsAction::BlockInputUntilRelease);
            }
            RowAction::ResetSpeakers if confirm => {
                session.draft.app.audio.speaker_angles = crate::config::DEFAULT_SPEAKER_DEGREES;
                changed(session, actions, SettingId::SpeakerAngles);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearAlternateSource if confirm => {
                // With the other source gone, the game speaks its own
                // language: no other-language choice and no mix.
                let audio = &mut session.draft.app.audio;
                audio.alternate_voice_source = None;
                audio.primary_language = None;
                audio.voice_mix = crate::audio_language::VoiceMix::Whole;
                changed(session, actions, SettingId::AudioLanguage);
                changed(session, actions, SettingId::AlternateAudioSource);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ClearFont if confirm => {
                session.draft.app.message_font.path = None;
                changed(session, actions, SettingId::MessageFontPath);
                sound(actions, MenuSound::Confirm);
            }
            RowAction::ChooseBasePreset if confirm => {
                self.reset = Some(ResetTarget::BasePreset);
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
        words::localize("Unassigned"),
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
        let (title, body, labels): (String, String, Vec<String>) = match kind {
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
                    words::localize("Keep this display?").into(),
                    words::localize("Reverts in {seconds} seconds.")
                        .replace("{seconds}", &seconds.to_string()),
                    vec![
                        words::localize("Keep Display").into(),
                        words::localize("Revert Display").into(),
                    ],
                )
            }
            2 => (
                words::localize("Save changes?").into(),
                words::localize("Unsaved changes.").into(),
                vec![
                    words::localize("Save Changes").into(),
                    words::localize("Discard Changes").into(),
                    words::localize("Keep Editing").into(),
                ],
            ),
            3 => {
                let Some(target) = self.reset else {
                    return;
                };
                // Advanced resets (developer pages) keep their wording here.
                let (title, body) = match target {
                    ResetTarget::Bindings => (
                        words::text("restore.controls_title"),
                        words::text("restore.controls_body"),
                    ),
                    ResetTarget::BasePreset => (
                        "Restore the base PS2 mapping?".into(),
                        "Restore the PS2 base. Keep Advanced overrides.".into(),
                    ),
                    ResetTarget::Group(group) => (
                        format!("Restore {}?", group.label()),
                        "Restore group bindings and replace conflicts in other groups.".into(),
                    ),
                };
                (
                    title,
                    body,
                    vec![words::text("restore.confirm"), words::text("restore.keep")],
                )
            }
            4 => {
                let capture = controls.capture().unwrap();
                let body = if capture.source == crate::game_settings::BindingSource::Controller {
                    "capture.controller_body"
                } else {
                    "capture.keyboard_body"
                };
                (
                    words::fill("capture.title", &[("control", &capture.target.label())]),
                    words::text(body),
                    vec![
                        words::text("capture.cancel"),
                        words::text("capture.restore_mode"),
                    ],
                )
            }
            5 => {
                let conflict = controls.pending_conflict().unwrap();
                let controls = conflict
                    .conflicts
                    .iter()
                    .map(|target| target.label())
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    words::text("conflict.title"),
                    words::fill(
                        "conflict.body",
                        &[
                            ("binding", &conflict.binding.label_for_device(selected)),
                            ("controls", &controls),
                        ],
                    ),
                    vec![
                        words::text("conflict.replace"),
                        words::text("conflict.keep"),
                    ],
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
        for (index, label) in labels.iter().enumerate() {
            let top = 235.0 + index as f32 * 30.0;
            let bounds = self.paint(
                ui,
                map,
                [208.0, top],
                label,
                29.0,
                363.0,
                if index == self.modal_focus { 255 } else { 180 },
            );
            if index == self.modal_focus {
                map.startup_cursor(ui, bounds);
            }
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
            self.lines(
                ui,
                map,
                [83.0, 342.0],
                notice_text(&session.error),
                20.0,
                535.0,
                2,
                255,
            );
        }
    }
}

/// The service adds an operation prefix to save errors. Only replace it when
/// the entire reason is a known UI prompt, preserving other diagnostics.
fn notice_text(message: &str) -> &str {
    let reason = message.strip_prefix("save failed: ").unwrap_or(message);
    let translated = words::localize(reason);
    if reason == translated {
        message
    } else {
        translated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session() -> SettingsSession {
        session_for(SettingsCaller::Startup)
    }
    fn session_for(caller: SettingsCaller) -> SettingsSession {
        crate::settings_service::SettingsService::from_settings(
            crate::game_settings::GameSettings::default(),
            crate::config::AppSettings::default(),
            crate::settings_service::SettingsOverrides::default(),
        )
        .begin_session(caller)
    }
    fn game_rows(session: &SettingsSession, loaded: bool) -> Vec<screens::CategoryRow> {
        let context = NativeSettingsContext {
            source: loaded.then_some(Path::new("game.iso")),
            ..Default::default()
        };
        screens::category_rows(Category::Game, session, &[], &context)
    }
    #[test]
    fn japanese_prompts_and_binding_labels_are_scoped_to_the_settings_view() {
        use crate::game_actions::PhysicalBinding;
        use crate::game_settings::{Ps2Button, Ps2Target};

        let target = Ps2Target::Button(Ps2Button::Up);
        let binding = PhysicalBinding::DigitalAxis {
            negative: Some("ShiftLeft".into()),
            positive: None,
        };
        let prompt = "save failed: Keep or revert the display change first.";
        words::with_japanese(true, || {
            assert_eq!(target.label(), "方向キー上");
            assert_eq!(
                binding.label_for_device(None),
                "左Shift／未設定（デジタル）"
            );
            assert_eq!(
                notice_text(prompt),
                "先に表示設定をこのまま使うか元に戻すか選んでください。"
            );
            assert_eq!(
                notice_text("save failed: OS error"),
                "save failed: OS error"
            );
        });
        assert_eq!(target.label(), "D-pad Up");
        assert_eq!(
            binding.label_for_device(None),
            "Left Shift / Unassigned (digital)"
        );
        assert_eq!(notice_text(prompt), prompt);
    }
    /// Change Game is in the Game category only while a game is loaded
    /// (opened from the startup screen there is nothing to change from), and
    /// opens a settings window like the others: Change Game and Keep Playing,
    /// each with its description under the window.
    #[test]
    fn change_game_shows_only_with_a_game_loaded() {
        let session = session();
        let listed = |loaded| {
            game_rows(&session, loaded)
                .iter()
                .any(|row| matches!(row.entry, screens::Entry::Option(OptionId::ChangeGame)))
        };
        assert!(listed(true));
        assert!(!listed(false));
        let context = NativeSettingsContext::default();
        let window = screens::option_window(OptionId::ChangeGame, &session, &[], &context);
        assert_eq!(window.rows.len(), 2);
        assert!(matches!(
            window.rows[0].kind,
            OptionKind::Command(RowAction::ChangeGame)
        ));
        assert!(matches!(
            window.rows[1].kind,
            OptionKind::Command(RowAction::KeepPlaying)
        ));
        assert!(
            window
                .rows
                .iter()
                .all(|row| !row.comment.english().is_empty())
        );
    }
    /// Mods is in Game with or without a game loaded, and its window starts
    /// with Open Mods Folder, which explains itself only on iOS. Only Mods'
    /// rows move left. The restart prompt is Yes then No, each with its line.
    #[test]
    fn mods_shows_with_or_without_a_game() {
        let session = session();
        for loaded in [false, true] {
            assert!(
                game_rows(&session, loaded)
                    .iter()
                    .any(|row| matches!(row.entry, screens::Entry::Option(OptionId::Mods)))
            );
        }
        let context = NativeSettingsContext::default();
        let window = screens::option_window(OptionId::Mods, &session, &[], &context);
        assert!(matches!(
            window.rows[0].kind,
            OptionKind::Command(RowAction::OpenModsFolder)
        ));
        assert_eq!(
            window.rows[0].comment.english().is_empty(),
            !cfg!(target_os = "ios") && crate::mods_page::view().dir.is_some()
        );
        assert!(row_shift(&Page::Option(OptionId::Mods)) < 0.0);
        assert_eq!(row_shift(&Page::Option(OptionId::TextFont)), 0.0);
        assert_eq!(row_shift(&Page::Option(OptionId::ModsRestart)), 0.0);

        let prompt = screens::option_window(OptionId::ModsRestart, &session, &[], &context);
        assert!(matches!(
            prompt.rows[..],
            [
                screens::OptionRow {
                    kind: OptionKind::Command(RowAction::RestartForMods),
                    ..
                },
                screens::OptionRow {
                    kind: OptionKind::Command(RowAction::DiscardMods),
                    ..
                },
            ]
        ));
        assert!(
            prompt
                .rows
                .iter()
                .all(|row| !row.comment.english().is_empty())
        );
    }
    /// Upscaled Textures is off until chosen, changes nothing by itself
    /// with no game loaded, and asks before a change restarts a loaded one.
    #[test]
    fn upscaled_textures_start_off_and_a_restart_is_confirmed() {
        use screens::UpscaledChange as C;
        let mut session = session();
        assert!(!session.draft.app.upscaled_textures.enabled());
        assert_eq!(
            crate::config::UpscaledTextures::parse("ask"),
            None,
            "the retired first-load question is no setting"
        );
        // With no game loaded nothing restarts: On is only stored.
        for change in [C::On, C::Off, C::Rebuild, C::Remove] {
            assert!(!change.restarts(false));
        }
        assert!(C::Rebuild.restarts(true));
        let context = NativeSettingsContext::default();
        let mut controls = ControlsEditor::default();
        let applied = screens::choose(
            OptionId::UpscaledTextures,
            0,
            &mut session,
            &mut controls,
            &[],
            &context,
        );
        assert!(applied.open.is_none());
        assert!(session.draft.app.upscaled_textures.enabled());
        // On needs a game: it prepares the loaded one. Rebuild and Remove
        // are offered only for a game that has a cache.
        let window = screens::option_window(OptionId::UpscaledTextures, &session, &[], &context);
        assert_eq!(
            window
                .rows
                .iter()
                .map(|row| row.enabled)
                .collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(window.rows[0].comment.english(), "Load a game first.");
        let cached = NativeSettingsContext {
            source: Some(std::path::Path::new("game.iso")),
            upscaled_disk: Some(crate::upscaled::DiskUse {
                held: 3 * 1024 * 1024 * 1024,
                to_prepare: 0,
            }),
            ..NativeSettingsContext::default()
        };
        let window = screens::option_window(OptionId::UpscaledTextures, &session, &[], &cached);
        assert_eq!(window.rows.len(), 4);
        let remove =
            screens::option_window(OptionId::UpscaledRestart(C::Remove), &session, &[], &cached);
        assert_eq!(
            remove.rows[0].comment.english(),
            "Delete the upscaled textures, freeing 3.0 GB of disk space."
        );
        // On says what it does; with a game loaded that still draws its own
        // textures, it also says they are not prepared. Off never does.
        let loaded = NativeSettingsContext {
            source: Some(std::path::Path::new("game.iso")),
            ..NativeSettingsContext::default()
        };
        let window = screens::option_window(OptionId::UpscaledTextures, &session, &[], &loaded);
        assert!(window.rows.iter().all(|row| row.enabled));
        assert_eq!(
            window.rows[0].comment.english(),
            "Sharper textures and text. Not prepared for this game yet."
        );
        session.draft.app.upscaled_textures = crate::config::UpscaledTextures::Off;
        let window = screens::option_window(OptionId::UpscaledTextures, &session, &[], &loaded);
        assert_eq!(
            window.rows[0].comment.english(),
            "Sharper textures and text."
        );
        assert_eq!(
            window.rows[1].comment.english(),
            "Original textures and text."
        );
        let prompt = screens::option_window(
            OptionId::UpscaledRestart(C::Rebuild),
            &session,
            &[],
            &context,
        );
        assert!(matches!(
            prompt.rows[..],
            [
                screens::OptionRow {
                    kind: OptionKind::Command(RowAction::ConfirmUpscaled(C::Rebuild)),
                    ..
                },
                screens::OptionRow {
                    kind: OptionKind::Command(RowAction::KeepPlaying),
                    ..
                },
            ]
        ));
        // Worded as the mods' restart prompt.
        assert_eq!(prompt.rows[0].label.english(), "Yes");
        assert_eq!(
            prompt.rows[0].comment.english(),
            "Restart the game and prepare the upscaled textures again. They take about 9.0 GB of \
             disk space. Any unsaved progress will be lost."
        );
        assert_eq!(prompt.rows[1].label.english(), "No");
        assert_eq!(prompt.rows[1].comment.english(), "Undo the change.");
    }
    /// Restore Defaults is Game's last row, game or not, and opens a window
    /// like the others: Yes restores, No goes back, each with its line.
    #[test]
    fn restore_defaults_is_last_and_a_settings_window() {
        let session = session();
        for loaded in [false, true] {
            let rows = game_rows(&session, loaded);
            assert!(matches!(
                rows.last().map(|row| &row.entry),
                Some(screens::Entry::Option(OptionId::RestoreDefaults))
            ));
        }
        let context = NativeSettingsContext::default();
        let window = screens::option_window(OptionId::RestoreDefaults, &session, &[], &context);
        assert_eq!(window.rows.len(), 2);
        assert!(matches!(
            window.rows[0].kind,
            OptionKind::Command(RowAction::RestoreAll)
        ));
        assert!(matches!(
            window.rows[1].kind,
            OptionKind::Command(RowAction::KeepPlaying)
        ));
        assert!(
            window
                .rows
                .iter()
                .all(|row| !row.comment.english().is_empty())
        );
    }
    #[test]
    fn text_font_visibility_follows_the_game_build_with_both_voice_languages() {
        use lycoris_core::GameBuild;

        for caller in [SettingsCaller::NewGame, SettingsCaller::Camp] {
            let session = session_for(caller);
            for build in [GameBuild::Japan, GameBuild::Usa] {
                let context = NativeSettingsContext {
                    source: Some(Path::new("game.iso")),
                    message_font_supported: lycoris_render::font_glyphs::switchable(build).is_ok(),
                    english_voice_available: true,
                    japanese_voice_available: true,
                    ..Default::default()
                };
                let show_font = build == GameBuild::Usa;
                let rows = screens::category_rows(Category::Game, &session, &[], &context);
                assert_eq!(
                    rows.iter()
                        .any(|row| row.entry == Entry::Option(OptionId::TextFont)),
                    show_font
                );
                let after_skip = if show_font {
                    OptionId::TextFont
                } else {
                    OptionId::SavePlaceNames
                };
                assert!(rows.windows(2).any(|pair| {
                    pair[0].entry == Entry::Option(OptionId::EventSkip)
                        && pair[1].entry == Entry::Option(after_skip)
                }));
                let extra = screens::category_rows(Category::Developer, &session, &[], &context);
                assert_eq!(
                    extra
                        .iter()
                        .any(|row| row.entry == Entry::Page(Page::MessageText)),
                    show_font
                );
            }
        }
    }
    /// Smooth needs the installed family. Keep the options disabled if
    /// font support changes with the window already open.
    #[test]
    fn smooth_text_font_greys_out_without_the_installed_font() {
        let session = session();
        let cuts = [lycoris_render::font_glyphs::DEFAULT_CUT];
        let enabled = |supported: bool, installed: &[lycoris_render::font_glyphs::TektonCut]| {
            let context = NativeSettingsContext {
                message_font_supported: supported,
                available_font_cuts: installed,
                ..NativeSettingsContext::default()
            };
            let window = screens::option_window(OptionId::TextFont, &session, &[], &context);
            let comment = window.rows[1].comment.english().to_owned();
            (window.rows[0].enabled, window.rows[1].enabled, comment)
        };
        let (original, smooth, why) = enabled(true, &[]);
        assert!(original && !smooth);
        assert!(why.contains("Tekton Pro"), "{why}");
        let (original, smooth, _) = enabled(true, &cuts);
        assert!(original && smooth);
        let (original, smooth, _) = enabled(false, &cuts);
        assert!(!original && !smooth);
    }
    #[test]
    fn battle_camera_changes_the_draft_only_when_a_config_owner_is_available() {
        let mut session = session();
        session.bind_native_battle_camera(0);
        let mut controls = ControlsEditor::new();
        let mut context = NativeSettingsContext::default();
        let window = screens::option_window(OptionId::BattleCamera, &session, &[], &context);
        assert!(window.rows.iter().all(|row| !row.enabled));
        let applied = screens::choose(
            OptionId::BattleCamera,
            1,
            &mut session,
            &mut controls,
            &[],
            &context,
        );
        assert!(applied.edited.is_empty());
        assert!(!session.native_battle_camera_changed());
        context.battle_camera_available = true;
        let window = screens::option_window(OptionId::BattleCamera, &session, &[], &context);
        assert!(window.rows.iter().all(|row| row.enabled));
        assert_eq!(window.selected, Some(0), "Manual is the stored value");
        let applied = screens::choose(
            OptionId::BattleCamera,
            1,
            &mut session,
            &mut controls,
            &[],
            &context,
        );
        assert!(session.draft.game.battle_camera_homing);
        assert_eq!(applied.edited, vec![SettingId::BattleCamera]);
    }
    /// Recording lists the main track's device, each recording track's
    /// device (Off until one is chosen) and Wait for All Voices. Choosing a
    /// device for a track edits only the recording tracks.
    #[test]
    fn recording_lists_each_track_device_and_the_wait() {
        let mut menu = NativeSettings::new();
        let mut session = session();
        let mut controls = ControlsEditor::new();
        let devices = ["Speakers".to_owned(), "CABLE-A Input".to_owned()];
        let context = NativeSettingsContext {
            audio_devices: &devices,
            ..NativeSettingsContext::default()
        };
        menu.push_page(Page::Recording);
        let rows = menu.rows(&session, &controls, &[], &context);
        assert!(rows.len() <= PAGE_ROWS);
        let labels: Vec<_> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Track 1: Main",
                "Track 2: Japanese",
                "Track 3: Mixed",
                "Track 4: Mixed-Inverse",
                "Wait for All Voices",
            ]
        );
        assert_eq!(rows[2].value, "Off");
        assert!(matches!(
            rows[2].action,
            RowAction::Page(Page::AudioOutputs { track: 3 })
        ));

        menu.push_page(Page::AudioOutputs { track: 3 });
        let outputs = menu.rows(&session, &controls, &[], &context);
        assert_eq!(outputs[0].label, "Off");
        assert_eq!(outputs[0].value, "Selected");
        let mut actions = Vec::new();
        menu.activate_row(
            &outputs[2],
            0,
            &mut session,
            &mut controls,
            &[],
            &context,
            true,
            &mut actions,
        );
        assert_eq!(
            session.draft.app.audio.track_devices,
            [None, Some("CABLE-A Input".to_owned()), None]
        );
        assert_eq!(edits(&actions), vec![SettingId::RecordingTracks]);
        assert_eq!(menu.current().page, Page::Recording);
        assert_eq!(
            menu.rows(&session, &controls, &[], &context)[2].value,
            "CABLE-A Input"
        );

        // Another track's list names the device track 3 took.
        menu.push_page(Page::AudioOutputs { track: 2 });
        assert_eq!(
            menu.rows(&session, &controls, &[], &context)[2].value,
            "Track 3"
        );
        menu.nested.pop();

        let rows = menu.rows(&session, &controls, &[], &context);
        let mut actions = Vec::new();
        menu.activate_row(
            &rows[4],
            1,
            &mut session,
            &mut controls,
            &[],
            &context,
            true,
            &mut actions,
        );
        assert!(session.draft.app.audio.wait_all_voices);
        assert_eq!(edits(&actions), vec![SettingId::WaitAllVoices]);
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
        paused: bool,
        touch_back: bool,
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
                paused: false,
                touch_back: false,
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
                            NativeSettingsContext {
                                paused: self.paused,
                                touch_back: self.touch_back,
                                ..Default::default()
                            },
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
        fn label_bounds(&mut self, label: &str) -> Option<egui::Rect> {
            let (_, output) = self.frame(Vec::new());
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text)
                    if text.override_text_color.is_none() && text.galley.job.text == label =>
                {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
        }
        fn position(&mut self, label: &str) -> egui::Pos2 {
            self.label_bounds(label)
                .unwrap_or_else(|| panic!("rendered label {label} missing"))
                .center()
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
        fn open_option(&mut self, option: OptionId) {
            self.menu.push_option(
                option,
                &self.session,
                &[],
                &NativeSettingsContext::default(),
            );
            self.settle();
        }
    }
    fn horizontal(left: bool, pressed: bool, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key: if left {
                egui::Key::ArrowLeft
            } else {
                egui::Key::ArrowRight
            },
            physical_key: None,
            pressed,
            repeat,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn volume_hold_uses_menu_ticks_and_stops_on_release_or_focus_change() {
        let mut h = UiHarness::new();
        h.session.draft.app.audio.volume = 1.0;
        h.session.draft.app.audio.voice_volume = 0.5;
        h.open_option(OptionId::Volume);
        let volume = [SettingId::AudioVolume];
        assert_eq!(
            edits(&h.frame(vec![horizontal(true, true, false)]).0),
            volume
        );
        assert_eq!(h.session.draft.app.audio.volume, 0.9);
        h.menu.advance_ui(12.0);
        assert!(edits(&h.frame(vec![horizontal(true, true, true)]).0).is_empty());
        h.menu.advance_ui(1.0);
        assert_eq!(edits(&h.frame(vec![]).0), volume);
        assert_eq!(h.session.draft.app.audio.volume, 0.8);
        h.menu.advance_ui(3.0);
        assert!(edits(&h.frame(vec![]).0).is_empty());
        h.menu.advance_ui(1.0);
        assert_eq!(edits(&h.frame(vec![]).0), volume);
        assert_eq!(h.session.draft.app.audio.volume, 0.7);
        h.menu.advance_ui(4.0);
        h.key(egui::Key::ArrowDown);
        h.menu.advance_ui(20.0);
        h.frame(vec![]);
        assert_eq!(h.session.draft.app.audio.voice_volume, 0.5);
        h.frame(vec![horizontal(true, false, false)]);
        h.frame(vec![horizontal(false, true, false)]);
        h.menu.advance_ui(13.0);
        h.frame(vec![horizontal(false, false, false)]);
        assert_eq!(h.session.draft.app.audio.voice_volume, 0.6);
    }

    #[test]
    fn touch_back_keeps_its_tap_area_left_of_event_skip_help() {
        use crate::game_settings::AspectRatio;

        for aspect in [AspectRatio::Standard4x3, AspectRatio::Wide16x9] {
            let mut h = UiHarness::new();
            h.touch_back = true;
            h.session.draft.game.aspect_ratio = aspect;
            h.session.draft.game.event_skip = true;
            let label = words::text("menu.back");
            assert!(h.label_bounds(&label).is_none());
            h.open_option(OptionId::EventSkip);
            let back = h.label_bounds(&label).unwrap();
            let page = h.menu.page_rect.unwrap();
            let map = MenuMap {
                rect: page,
                startup: true,
            };
            let help_x = map.point(screens::COMMENT_AT[0], 0.0).x;
            assert!(page.contains_rect(back));
            assert!(back.right() + map.width(16.0) < help_x);
            // A tap on the long fourth line must no longer dismiss Settings.
            h.click(
                egui::pos2(help_x + map.width(20.0), back.center().y),
                egui::PointerButton::Primary,
            );
            assert_eq!(h.menu.current().page, Page::Option(OptionId::EventSkip));
            h.click(back.center(), egui::PointerButton::Primary);
            assert_eq!(h.menu.current().page, Page::Top);
        }
    }

    #[test]
    fn holding_a_direction_repeats_calibration_until_paused() {
        let mut h = UiHarness::new();
        let game = &mut h.session.draft.game;
        game.selected_device = Some("test".into());
        game.profiles = vec![crate::game_settings::ControllerProfile::unmapped(
            "test".into(),
        )];
        h.menu.push_page(Page::Calibration);
        h.settle();
        let read = |h: &UiHarness| {
            h.session
                .draft
                .game
                .selected_profile()
                .unwrap()
                .stick_deadzone
        };
        let initial = read(&h);
        h.frame(vec![horizontal(false, true, false)]);
        h.menu.advance_ui(13.0);
        h.frame(vec![]);
        let adjusted = read(&h);
        assert!((adjusted - initial - 0.10).abs() < 0.0001);
        h.paused = true;
        h.frame(vec![]);
        h.paused = false;
        h.menu.advance_ui(20.0);
        h.frame(vec![]);
        assert_eq!(read(&h), adjusted);
    }

    #[test]
    fn holding_a_value_half_repeats_until_the_pointer_leaves_it() {
        let mut h = UiHarness::new();
        h.session.draft.app.audio.volume = 0.5;
        h.open_option(OptionId::Volume);
        let pos = h.label_bounds("< 50% >").unwrap().left_center() + egui::vec2(4.0, 0.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        h.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
        assert_eq!(h.session.draft.app.audio.volume, 0.4);
        h.menu.advance_ui(13.0);
        h.frame(vec![]);
        assert_eq!(h.session.draft.app.audio.volume, 0.3);
        h.menu.advance_ui(4.0);
        h.frame(vec![egui::Event::PointerMoved(egui::pos2(1.0, 1.0))]);
        h.frame(vec![button(false)]);
        assert_eq!(h.session.draft.app.audio.volume, 0.3);
    }

    #[test]
    fn a_held_direction_repeats_for_touch_size_but_not_for_a_switch() {
        let mut h = UiHarness::new();
        h.session.draft.game.touch.size = 100;
        h.open_option(OptionId::TouchControls);
        h.key(egui::Key::ArrowDown);
        h.frame(vec![horizontal(false, true, false)]);
        h.menu.advance_ui(13.0);
        h.frame(vec![]);
        assert_eq!(h.session.draft.game.touch.size, 120);
        h.frame(vec![horizontal(false, false, false)]);
        h.key(egui::Key::ArrowDown);
        let before = h.session.draft.game.touch.haptics;
        h.frame(vec![horizontal(true, true, false)]);
        assert_ne!(h.session.draft.game.touch.haptics, before);
        h.menu.advance_ui(13.0);
        h.frame(vec![horizontal(true, true, true)]);
        assert_ne!(h.session.draft.game.touch.haptics, before);
    }

    #[test]
    fn version_sits_below_end_only_on_the_main_settings_page() {
        use crate::game_settings::AspectRatio;

        let mut harness = UiHarness::new();
        for (caller, aspect) in [
            (SettingsCaller::Startup, AspectRatio::Standard4x3),
            (SettingsCaller::Camp, AspectRatio::Wide16x9),
        ] {
            harness.session = session_for(caller);
            harness.session.draft.game.aspect_ratio = aspect;
            let version = harness.label_bounds(crate::VERSION_LABEL).unwrap();
            let end = harness.label_bounds(&words::text("menu.end")).unwrap();
            let page = harness.menu.page_rect.unwrap();
            assert!(page.contains_rect(version));
            assert!(version.top() > end.bottom());
            assert!(version.height() < end.height());
            assert!((version.left() - (page.left() + page.width() * 12.0 / 640.0)).abs() < 1.0);
            assert!(
                (version.bottom() - (page.bottom() - page.height() * 12.0 / 448.0)).abs() < 1.0
            );
        }

        harness.session.error = "Unable to save settings".into();
        assert!(harness.label_bounds(crate::VERSION_LABEL).is_none());
        harness.session.error.clear();
        harness.menu.reset = Some(ResetTarget::BasePreset);
        assert!(harness.label_bounds(crate::VERSION_LABEL).is_none());
        harness.menu.reset = None;
        harness.open_option(OptionId::TextFont);
        assert!(harness.label_bounds(crate::VERSION_LABEL).is_none());
    }

    #[test]
    fn required_mod_only_accepts_the_folder_command() {
        let mut harness = UiHarness::new();
        crate::mods_page::refresh();
        harness.menu.open_required_mod(false);
        harness.settle();
        for key in [
            egui::Key::Escape,
            egui::Key::ArrowDown,
            egui::Key::End,
            egui::Key::ArrowRight,
        ] {
            let actions = harness.key(key);
            assert!(close_intents(&actions).is_empty());
            assert_eq!(harness.menu.current().page, Page::Option(OptionId::Mods));
            assert_eq!(harness.menu.current().focus, Focus::Row(0));
        }
        let actions = harness.key(egui::Key::Enter);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, NativeSettingsAction::OpenModsFolder))
        );
    }

    #[test]
    fn paused_settings_ignore_navigation_and_back_until_resumed() {
        let mut harness = UiHarness::new();
        harness.session = session_for(SettingsCaller::Camp);
        harness.paused = true;
        let focus = harness.menu.current().focus;
        harness.key(egui::Key::ArrowDown);
        harness.key(egui::Key::Enter);
        assert!(harness.key(egui::Key::Escape).is_empty());
        assert_eq!(harness.menu.current().page, Page::Top);
        assert_eq!(harness.menu.current().focus, focus);
        harness.paused = false;
        harness.settle();
        harness.key(egui::Key::ArrowDown);
        assert_ne!(harness.menu.current().focus, focus);
    }

    #[test]
    fn startup_outlines_text_and_crosses_out_only_disabled_options() {
        let mut harness = UiHarness::new();
        harness.open_option(OptionId::TextFont);
        let original = harness.position("Original");
        let enhanced = harness.position("Enhanced");
        let crossed = |output: &egui::FullOutput, centre: egui::Pos2| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::epaint::Shape::LineSegment { points, .. }
                    if points[0].x < centre.x && points[1].x > centre.x
                        && (points[0].y - centre.y).abs() < 1.0)
            })
        };
        let (_, startup) = harness.frame(Vec::new());
        assert!(crossed(&startup, enhanced));
        assert!(!crossed(&startup, original));
        let inks = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.override_text_color.unwrap_or(text.fallback_color))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let enabled = inks(&startup, "Original");
        assert!(enabled.contains(&egui::Color32::WHITE));
        assert_eq!(enabled.last(), Some(&egui::Color32::BLACK));
        assert_eq!(
            inks(&startup, "Enhanced").last(),
            Some(&egui::Color32::from_gray(94))
        );

        harness.session = session_for(SettingsCaller::Camp);
        let (_, camp) = harness.frame(Vec::new());
        assert!(!crossed(&camp, enhanced));
        assert_eq!(inks(&camp, "Original").len(), 1);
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
    fn edits(actions: &[NativeSettingsAction]) -> Vec<SettingId> {
        actions
            .iter()
            .filter_map(|action| {
                if let NativeSettingsAction::Edited(id) = action {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect()
    }
    #[test]
    fn camp_entry_uses_quantized_alpha_and_gates_navigation_until_painted() {
        let mut harness = UiHarness::new();
        harness.menu.open_from_camp();
        harness.settle();
        assert_eq!(
            harness.menu.opening_fade.as_ref().unwrap().corners,
            [0x80000000; 4]
        );
        assert!(harness.key(egui::Key::ArrowDown).is_empty());
        assert!(harness.click_text("Sound").is_empty());
        assert_eq!(harness.menu.current().page, Page::Top);
        assert_eq!(harness.menu.current().focus, Focus::Row(0));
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
        assert!(harness.key(egui::Key::ArrowDown).is_empty());
        harness.menu.acknowledge_painted();
        assert!(!harness.menu.opening_active());
        harness.settle();
        harness.key(egui::Key::ArrowDown);
        assert_eq!(harness.menu.current().focus, Focus::Row(1));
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
        assert_eq!(harness.menu.current().page, Page::Top);
        harness.frame(vec![enter(false, false)]);
        harness.settle();
        harness.key(egui::Key::Enter);
        assert_eq!(
            harness.menu.current().page,
            Page::Category(Category::Display)
        );
    }
    #[test]
    fn close_waits_for_the_black_packet_and_successful_paint() {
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
    fn a_failed_close_restores_the_same_window_and_draft_with_fresh_input() {
        let mut harness = UiHarness::new();
        harness.click_text("Display");
        assert_eq!(
            harness.menu.current().page,
            Page::Category(Category::Display)
        );
        harness.click_text("Texture Quality");
        assert_eq!(
            harness.menu.current().page,
            Page::Option(OptionId::TextureQuality)
        );
        harness.click_text("Sharp");
        let draft = harness.session.draft.clone();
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
        assert_eq!(
            harness.menu.current().page,
            Page::Category(Category::Display),
            "Back returns to the row the window came from"
        );
        // Aspect Ratio, Movie Aspect Ratio, Display Mode, Resolution,
        // Anti-Aliasing, then Texture Quality. Apple platforms have no Display
        // Mode row.
        let texture_quality = if crate::game_settings::WINDOW_MODE_SETTING {
            5
        } else {
            4
        };
        assert_eq!(harness.menu.current().focus, Focus::Row(texture_quality));
    }
    #[test]
    fn held_input_guard_is_silent_and_capture_still_has_cancel_recovery() {
        use crate::game_settings::{BindingEditTarget, BindingSource, Ps2Button, Ps2Target};
        let mut harness = UiHarness::new();
        harness.controls.require_release();
        let (_, output) = harness.frame(Vec::new());
        assert!(harness.controls.waiting_for_release());
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::epaint::Shape::Text(text) if text.galley.job.text.contains("Release held"))));
        harness
            .menu
            .push_page(Page::SimpleBindings { details: false });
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
        // The prompt comes from settings_text.toml, whose wording changes.
        let prompt = words::text("capture.keyboard_body");
        assert!(labels.contains(&prompt.as_str()));
        assert!(!labels.iter().any(|label| label.contains("Release held")));
        assert!(harness.controls.waiting_for_release());
        assert!(close_intents(&harness.key(egui::Key::Escape)).is_empty());
        assert!(!harness.controls.capturing());
        assert!(harness.controls.waiting_for_release());
    }
    #[test]
    fn texture_quality_sets_filter_and_sampling_together() {
        use crate::materials::{Anisotropy, TextureFilter, TextureFiltering};
        let mut harness = UiHarness::new();
        harness.session.draft.app.texture_filtering =
            TextureFiltering::Anisotropic(Anisotropy::X16);
        harness.open_option(OptionId::TextureQuality);
        assert_eq!(harness.menu.current().focus, Focus::Row(4));
        let actions = harness.click_text("Sharp");
        assert_eq!(
            harness.session.draft.app.texture_filter,
            TextureFilter::Nearest
        );
        assert_eq!(
            harness.session.draft.app.texture_filtering,
            TextureFiltering::Console
        );
        assert_eq!(
            edits(&actions),
            vec![SettingId::TextureFilter, SettingId::TextureSampling]
        );
        assert_eq!(
            harness.menu.current().page,
            Page::Option(OptionId::TextureQuality),
            "Decide applies and the window stays open"
        );
    }
    #[test]
    fn dolby_surround_stays_and_triangle_opens_the_speaker_window() {
        use crate::audio_lane::AudioOutputMode;
        let mut harness = UiHarness::new();
        harness.open_option(OptionId::SoundMode);
        assert_eq!(
            harness.menu.current().focus,
            Focus::Row(1),
            "the cursor starts on the stored value (Stereo)"
        );
        let actions = harness.click_text("Surround");
        assert_eq!(edits(&actions), vec![SettingId::AudioOutputMode]);
        assert_eq!(
            harness.session.draft.app.audio.output_mode,
            AudioOutputMode::Surround
        );
        assert_eq!(
            harness.menu.current().page,
            Page::Option(OptionId::SoundMode),
            "choosing Surround no longer opens Speaker Settings"
        );
        harness.settle();
        harness.key(egui::Key::Tab);
        assert_eq!(
            harness.menu.current().page,
            Page::Option(OptionId::Speakers),
            "Triangle on the Dolby row opens Speaker Settings"
        );
        harness.settle();
        harness.key(egui::Key::ArrowRight);
        assert_eq!(
            harness.session.draft.app.audio.speaker_angles,
            [45, 140, 220, 320],
            "front left moves 5 degrees outward"
        );
        harness.key(egui::Key::Escape);
        assert_eq!(
            harness.menu.current().page,
            Page::Option(OptionId::SoundMode)
        );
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
}

/// The Settings child's source ColorFade and whether the host has rendered and painted it.
struct SettingsFade {
    fade: ColorFade,
    corners: [u32; 4],
    finished: bool,
    rendered: bool,
    painted: bool,
}
impl SettingsFade {
    fn new(start: u32, end: u32, flags: u32) -> Self {
        // The settings' loading and exit fades use duration 15, phase 0. Camp
        // runs after the scene's window step; its nested child setter runs
        // once, publishing the start colour before advancing the source clock.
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
    /// Host-owned 60 Hz UI Run; redraw never advances the settings cursor.
    pub(crate) fn advance_ui(&mut self, sync: f32) {
        if !sync.is_finite() || sync <= 0.0 {
            return;
        }
        self.swap_ticks = (self.swap_ticks + sync).min(3.0);
        if let Some(step) = &mut self.held_step {
            step.remaining -= sync;
        }
        // Selection markers: other markers fade out at 3 alpha per frame; the
        // stored value's fades in once they are clear.
        let target = self.marker_target;
        let clearing = self
            .markers
            .iter()
            .enumerate()
            .any(|(row, alpha)| Some(row) != target && *alpha > 0.0);
        for (row, alpha) in self.markers.iter_mut().enumerate() {
            if Some(row) != target {
                *alpha = (*alpha - 3.0 * sync).max(0.0);
            } else if !clearing {
                *alpha = (*alpha + 3.0 * sync).min(screens::MARKER_ALPHA);
            }
        }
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
    /// Exit uses the held 15-Run fade, including immediate Back during entry.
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
                // Arm on a clean frame before sending held pad directions.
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
            // Over the whole page, which is the window under Fit to window.
            let page = self.page_rect.unwrap_or_else(|| ui.max_rect());
            ui.painter()
                .with_clip_rect(egui::Rect::EVERYTHING)
                .rect_filled(page, 0.0, egui::Color32::from_black_alpha(alpha));
            fade.rendered = fade.finished;
        }
    }
    fn text_alpha(&self, alpha: u8) -> u8 {
        if self.artwork.is_none() {
            return alpha;
        }
        // PAF 0x1B4 adds source alpha 42,43,43 on the first three UI ticks.
        let source = f32::from(screens::window_ramp(self.swap_ticks));
        (f32::from(alpha) * source / 128.0).round() as u8
    }
}
