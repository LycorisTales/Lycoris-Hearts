use crate::commands::DecodedCommand;
use std::io;

// ---------------------------------------------------------------------------
// The class table
// ---------------------------------------------------------------------------

pub const PROCESS_COUNT: u32 = 28;

pub const OBI_ID: u32 = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Overlay {
    /// `0` — `0002 - step0_00.bin`, resident for the whole game.
    Resident,
    /// `1` — the title overlay (`0027 - step1_00.bin`).
    Title,
    /// `2` — the field overlay (`0028 - step1_01.bin`).
    Field,
    /// `3` — the camp overlay (`0030 - step2_00.bin`).
    Camp,
    /// `4` — the battle overlay (`0029 - step1_02.bin`).
    Battle,
    /// `5` — `0031 - step2_01.bin`.
    BattleEnd,
}

impl Overlay {
    #[must_use]
    pub const fn argument(self) -> u8 {
        match self {
            Self::Resident => 0,
            Self::Title => 1,
            Self::Field => 2,
            Self::Camp => 3,
            Self::Battle => 4,
            Self::BattleEnd => 5,
        }
    }

    #[must_use]
    pub const fn image(self) -> &'static str {
        match self {
            Self::Resident => "0002 - step0_00.bin",
            Self::Title => "0027 - step1_00.bin",
            Self::Field => "0028 - step1_01.bin",
            Self::Camp => "0030 - step2_00.bin",
            Self::Battle => "0029 - step1_02.bin",
            Self::BattleEnd => "0031 - step2_01.bin",
        }
    }
}

/// How much of a window class this port owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowSupport {
    Modelled,

    Lifecycle,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowClass {
    pub id: u32,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub name: crate::snapshot::StaticName,
    pub overlay: Overlay,
    pub support: WindowSupport,
}

pub const CLASSES: &[WindowClass] = &[
    WindowClass {
        id: 1,
        name: "mission window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 2,
        name: "money window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 3,
        name: "battle end window",
        overlay: Overlay::BattleEnd,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 4,
        name: "battle analysis window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 5,
        name: "field map name disp window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 6,
        name: "chara name disp window",
        overlay: Overlay::Resident,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 7,
        name: "item select window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 8,
        name: "battle character status window",
        overlay: Overlay::Battle,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 9,
        name: "message box window",
        overlay: Overlay::Resident,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 10,
        name: "item get window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 12,
        name: "lottery window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 13,
        name: "party select window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 14,
        name: "battle damage window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 15,
        name: "count down window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 16,
        name: "battle upgrade window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 17,
        name: "training window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 18,
        name: "warp window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 19,
        name: "memory card window system",
        overlay: Overlay::Title,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 20,
        name: "event chr in out window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 21,
        name: "battle tactics window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
    WindowClass {
        id: 22,
        name: "frend dictionary window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 23,
        name: "frend get window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 24,
        name: "ev item get window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 25,
        name: "letterbox",
        overlay: Overlay::Resident,

        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 26,
        name: "clock window",
        overlay: Overlay::Field,
        support: WindowSupport::Modelled,
    },
    WindowClass {
        id: 27,
        name: "battle special damage window",
        overlay: Overlay::Battle,
        support: WindowSupport::Lifecycle,
    },
];

#[must_use]
pub fn class(id: u32) -> Option<&'static WindowClass> {
    CLASSES.iter().find(|row| row.id == id)
}

pub mod message {

    pub const START: i32 = 1;

    pub const STOP: i32 = 2;
    /// `OnShow`.
    pub const SHOW: i32 = 3;
    /// `OnHide`.
    pub const HIDE: i32 = 4;
    /// Publish the window's result into global event value 18.
    pub const PUBLISH_RESULT: i32 = 5;

    pub const SET_PARAMETER: i32 = 7;

    pub const SUSPEND: i32 = 8;

    pub const RESUME: i32 = 9;

    pub const OPEN: i32 = 0x0B;

    pub const CLOSE: i32 = 0x0C;

    pub const WINDOW_STATUS: i32 = 0x0D;
}

pub const WINDOW_RESULT_ABSENT: i32 = -1;

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

pub mod pad {

    pub const UP: u16 = 0x0010;

    pub const DOWN: u16 = 0x0040;

    pub const PREVIOUS_TAB: u16 = 0x0400;

    pub const NEXT_TAB: u16 = 0x0800;

    pub const CONFIRM: u16 = 0x4000;

    pub const CANCEL: u16 = 0x2000;
}

/// One session input, which is what a viewer's arrow keys and Enter/Escape
/// become. The four are exactly the four bits `pad` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum WindowInput {
    Up,
    Down,
    PreviousTab,
    NextTab,
    Confirm,
    Cancel,
}

impl WindowInput {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::PreviousTab => "previous-tab",
            Self::NextTab => "next-tab",
            Self::Confirm => "confirm",
            Self::Cancel => "cancel",
        }
    }

    #[must_use]
    pub const fn pad_bit(self) -> u16 {
        match self {
            Self::Up => pad::UP,
            Self::Down => pad::DOWN,
            Self::PreviousTab => pad::PREVIOUS_TAB,
            Self::NextTab => pad::NEXT_TAB,
            Self::Confirm => pad::CONFIRM,
            Self::Cancel => pad::CANCEL,
        }
    }
}

// ---------------------------------------------------------------------------
// Sound effects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowSe {
    pub bank: i32,
    pub id: u32,
    pub reason: WindowSeReason,
}

/// Which native window `PlaySe` wrapper a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowSeReason {
    Open,

    CampOpen,

    Move,

    Confirm,

    Cancel,

    CampCursor,
    CampDecide,
    CampCancel,
    CampWarning,
    /// Field McEnd wrapper: bank0 id4, native volume112/pan64.
    SaveLoadComplete,
    CampWindowMove,

    TrainingError,
    TrainingMove,
    TrainingDecide,
    TrainingCancel,

    LotteryReveal,

    LotteryWin,

    LotteryLose,
}

impl WindowSeReason {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::CampOpen => "camp-open",
            Self::Move => "move",
            Self::Confirm => "confirm",
            Self::Cancel => "cancel",
            Self::CampCursor => "camp-cursor",
            Self::CampDecide => "camp-decide",
            Self::CampCancel => "camp-cancel",
            Self::CampWarning => "camp-warning",
            Self::SaveLoadComplete => "save-load-complete",
            Self::CampWindowMove => "camp-window-move",
            Self::TrainingMove => "training-move",
            Self::TrainingDecide => "training-decide",
            Self::TrainingCancel => "training-cancel",
            Self::TrainingError => "training-error",
            Self::LotteryReveal => "lottery-reveal",
            Self::LotteryWin => "lottery-win",
            Self::LotteryLose => "lottery-lose",
        }
    }
}

/// `PlaySe`'s sixth argument at every window call site (`addiu t2, zero, 112`).
pub const WINDOW_SE_P6: u8 = 112;
/// `PlaySe`'s seventh argument at every window call site (`addiu t3, zero, 64`).
pub const WINDOW_SE_P7: u8 = 64;

pub mod box_kind {

    pub const PLAIN: u8 = 1;

    pub const CHOICE: u8 = 2;

    pub const CHOICE_CANCELABLE: u8 = 3;
}

// ---------------------------------------------------------------------------
// PAF slot 1 — the window frame
// ---------------------------------------------------------------------------

pub const WINDOW_PAF_SLOT: u32 = 1;

pub const WINDOW_PAF_ID: u32 = 6;

pub const WINDOW_FRAME_MEMBER: usize = 1;

pub const WINDOW_LIST_MEMBER: usize = 2;

pub const WINDOW_CURSOR_MEMBER: usize = 3;

pub const WINDOW_TEXTURE_SLOT: u16 = 1;

pub const WINDOW_FRAME_PRIORITY_BIAS: u32 = 5;

pub const WIDESCREEN_X_SCALE: f32 = 1.334_375;

pub const WIDESCREEN_FLAG_BIT: u8 = 1;

/// USA 2FF4D8..534: before the 16:9 pre-scale, `CMessageBoxWindow::Run` pushes
/// each slide point at or past a screen edge (x < -319 or x >= 320, y < -239
/// or y >= 240) out by half the frame, so an off-screen end clears the box.
#[must_use]
pub fn push_offscreen_points(points: [i16; 6], frame: [i32; 2]) -> [i16; 6] {
    // `sra 1` then the 16-bit sign extension at 2FF4C4..D0.
    let half = [(frame[0] >> 1) as i16, (frame[1] >> 1) as i16];
    let mut out = points;
    for point in out.chunks_exact_mut(2) {
        for (axis, value) in point.iter_mut().enumerate() {
            let (low, high) = if axis == 0 { (-319, 320) } else { (-239, 240) };
            if *value < low {
                *value = value.wrapping_sub(half[axis]);
            } else if *value >= high {
                *value = value.wrapping_add(half[axis]);
            }
        }
    }
    out
}

/// USA 2FF538..5CC: with config bit 1 set, the three x values (+0x80, +0x84,
/// +0x88) are multiplied by 0x3FAACCCD.
#[must_use]
pub fn squeeze_points(points: [i16; 6]) -> [i16; 6] {
    let mut out = points;
    for index in [0usize, 2, 4] {
        let scaled = WIDESCREEN_X_SCALE * f32::from(points[index]);
        out[index] = scaled as i16;
    }
    out
}

pub const FRAME_ANIMATION_FRAMES: f32 = 20.0;

pub const CURSOR_TRAVEL: f32 = 28.0;

pub const CURSOR_SLIDE_FRAMES: f32 = 6.0;

pub const BOX_CURSOR_CANCELLED: u8 = 255;

pub const MESSAGE_BOX_ID: u32 = 9;

pub const EVENT_ITEM_GET_ID: u32 = 24;

pub const BOX_TIMEOUT_RESULT: i32 = 255;

pub const BOX_LINE_PITCH: i32 = 28;

pub const BOX_LINE_TAIL: i32 = 4;

pub const BOX_TEXT_GAP: i32 = 12;

pub const BOX_MARGIN: i32 = 32;

pub const BOX_TEXT_INSET: i32 = 16;

pub const BOX_EMBLEM_INSET: i32 = 24;

pub const BOX_DECORATION_LIFT: i32 = 14;

pub const BOX_CURSOR_ORBIT_OFFSET: i32 = 19;
/// PAF archive [`WINDOW_PAF_ID`] member [`WINDOW_FRAME_MEMBER`] primitive 0 —
/// the parchment body, authored 256x256, which `Run` scales to the frame.
pub const BOX_FRAME_BODY_SIZE: [i32; 2] = [256, 256];
/// The same member's primitive 1 — the stone-face emblem, authored 64x128 and
/// never scaled.
pub const BOX_EMBLEM_SIZE: [i32; 2] = [64, 128];
/// PAF member 2 primitive 0 — the choice decoration, authored 44x44.
pub const BOX_DECORATION_SIZE: [i32; 2] = [44, 44];

pub const BOX_UNDERLINE_SIZE: [i32; 2] = [256, 15];

#[must_use]
pub fn box_underline_scale(width: i32) -> f32 {
    width as f32 / BOX_UNDERLINE_SIZE[0] as f32
}

pub const BOX_TEXT_COLOUR: u32 = 0x8000_0000;

pub const BOX_TEXT_CLUT_BANK: u8 = 2;

pub const BOX_TEXT_DIMENSIONS: [u16; 2] = [0x0B33, 0x1666];

#[must_use]
pub const fn box_text_dimensions(build: lycoris_core::GameBuild) -> [u16; 2] {
    match build {
        lycoris_core::GameBuild::Japan => [0x0D00, 0x0D00],
        _ => BOX_TEXT_DIMENSIONS,
    }
}

#[must_use]
pub const fn box_text_origin(build: lycoris_core::GameBuild) -> [i32; 2] {
    match build {
        lycoris_core::GameBuild::Japan => [0, 0],
        _ => [0, -4],
    }
}

pub const BOX_FRAME_ALTERNATE_CLUT: u32 = 2;

/// The first emitted sprite may be in an outer line stored after its ruby.
/// Native frame metrics read that sprite, not the first stored layout line.
#[must_use]
pub fn box_first_sprite_height(page: &super::layout::LaidPage) -> i32 {
    page.revealed_glyphs(usize::MAX)
        .filter(|glyph| glyph.kind == super::layout::DrawKind::Glyph)
        .min_by_key(|glyph| glyph.draw_index)
        .map_or(0, |glyph| super::layout::line_height(glyph.dimensions))
}

pub fn repitch_lines(page: &mut super::layout::LaidPage) -> u32 {
    let mut lines = 0u32;
    let mut base: Option<i32> = None;
    let mut delta = 0i32;
    for line in &mut page.lines {
        if !line.ruby {
            let first = *base.get_or_insert(line.y);
            let target = first + BOX_LINE_PITCH * lines as i32;
            delta = target - line.y;
            lines = lines.saturating_add(1);
        }
        line.y += delta;
        for glyph in &mut line.glyphs {
            glyph.y += delta;
        }
    }
    lines
}

pub fn translate_page(page: &mut super::layout::LaidPage, by: [i32; 2]) {
    for line in &mut page.lines {
        line.x += by[0];
        line.y += by[1];
        if let Some(x) = line.authored_x.as_mut() {
            *x += by[0];
        }
        if let Some(y) = line.authored_y.as_mut() {
            *y += by[1];
        }
        for glyph in &mut line.glyphs {
            glyph.x += by[0];
            glyph.y += by[1];
        }
    }
}

/// One text block of a message box, as `Run` measures it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BoxTextBlock {
    pub width: i32,
    /// How many lines the sprite loop counted; the option block's count is the
    /// same word `+0x5C` the down arm bounds the cursor with.
    pub lines: u32,

    pub first_line_height: i32,
}

impl BoxTextBlock {
    #[must_use]
    pub const fn height(&self) -> i32 {
        if self.lines == 0 {
            return 0;
        }
        BOX_LINE_PITCH * self.lines as i32 + BOX_LINE_TAIL
    }
}

/// Regional measurements retained from the text sprites before frame placement.
/// Japan keeps PutText's bounds and advances the cursor by the first option
/// sprite's height. USA repitches to 28 and lifts the decoration by 14.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BoxTextMetrics {
    pub main_height: i32,
    pub option_height: i32,
    pub line_pitch: i32,
    pub decoration_lift: i32,
}

impl BoxTextMetrics {
    #[must_use]
    pub const fn usa(main: BoxTextBlock, options: BoxTextBlock) -> Self {
        Self {
            main_height: main.height(),
            option_height: options.height(),
            line_pitch: BOX_LINE_PITCH,
            decoration_lift: BOX_DECORATION_LIFT,
        }
    }

    #[must_use]
    pub const fn for_build(
        build: lycoris_core::GameBuild,
        main: BoxTextBlock,
        options: BoxTextBlock,
        measured_heights: [i32; 2],
    ) -> Self {
        match build {
            lycoris_core::GameBuild::Japan => Self {
                main_height: if main.lines == 0 {
                    0
                } else {
                    measured_heights[0]
                },
                option_height: if options.lines == 0 {
                    0
                } else {
                    measured_heights[1]
                },
                line_pitch: options.first_line_height,
                decoration_lift: 0,
            },
            _ => Self::usa(main, options),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MessageBoxLayout {
    /// `s1` — the text column, the wider of the two blocks.
    pub column_width: i32,

    pub option_text_width: i32,
    /// `s0` — the two blocks stacked, gap included.
    pub text_height: i32,
    /// The frame body's drawn size: `s2` across and `s3 + 32` down.
    pub frame: [i32; 2],
    /// Whether the emblem primitive is drawn at all (`+0x79 != 0`).
    pub emblem: bool,
    /// The emblem's centre, relative to the window's.
    pub emblem_offset: [i32; 2],
    /// How far the emblem's source `U0` is shifted, which is what picks the
    /// symbol out of the 2-D page's strip.
    pub emblem_u_shift: i32,
    /// Whether the frame body takes [`BOX_FRAME_ALTERNATE_CLUT`] instead of the
    /// bank its PAF page word authored (`+0x78 != 0`).
    pub frame_alternate_clut: bool,
    /// Where the main text page's own origin lands.
    pub text_origin: [i32; 2],
    /// Where the option page's own origin lands.
    pub option_origin: [i32; 2],
    /// The choice decoration's centre for the current cursor row.
    pub decoration_origin: [i32; 2],

    pub cursor_anchor: [i32; 2],
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn message_box_layout(
    main: BoxTextBlock,
    options: BoxTextBlock,
    emblem_variant: u8,
    alternate_clut: bool,
    emblem: [i32; 2],
    decoration: [i32; 2],
    cursor: u8,
) -> MessageBoxLayout {
    message_box_layout_with_metrics(
        main,
        options,
        emblem_variant,
        alternate_clut,
        emblem,
        decoration,
        cursor,
        BoxTextMetrics::usa(main, options),
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn message_box_layout_with_metrics(
    main: BoxTextBlock,
    options: BoxTextBlock,
    emblem_variant: u8,
    alternate_clut: bool,
    emblem: [i32; 2],
    decoration: [i32; 2],
    cursor: u8,
    metrics: BoxTextMetrics,
) -> MessageBoxLayout {
    let has_emblem = emblem_variant != 0;
    let main_height = metrics.main_height;
    // USA 2FEB64 (Japan 2FE8A4): a box whose +0x7A is not 2 branches past the
    // option list with opt_h = 0, over the + 12 at USA 2FF1C0 (Japan 2FEEC8),
    // so a plain box is its main block alone and the gap only ever separates
    // a laid option block from the text.
    let option_gap = if main_height != 0 && options.lines != 0 {
        BOX_TEXT_GAP
    } else {
        0
    };
    let option_height = metrics.option_height + option_gap;

    let option_width = options.width + decoration[0];

    let column_width = main.width.max(option_width);

    let text_height = main_height + option_height;

    let mut frame_width = if column_width == 0 {
        0
    } else {
        column_width + BOX_MARGIN
    };
    let mut inner_height = text_height;
    if has_emblem {
        frame_width += emblem[0] + BOX_MARGIN;

        inner_height = inner_height.max(emblem[1]);
    }

    let frame = [frame_width, inner_height + BOX_MARGIN];

    let half_width = frame_width >> 1;

    let emblem_offset = [(emblem[0] >> 1) + BOX_EMBLEM_INSET - half_width, 0];

    let emblem_u_shift = i32::from(emblem_variant.saturating_sub(1)) * emblem[0];

    let mut text_left = BOX_TEXT_INSET - half_width;
    if has_emblem {
        text_left += emblem[0] + BOX_TEXT_INSET;
    }

    let text_top = -(text_height >> 1);

    let text_origin = [
        text_left + ((column_width - main.width) >> 1),
        text_top + main.first_line_height,
    ];

    let option_left = text_left + ((column_width - option_width) >> 1);

    let option_origin = [
        option_left + decoration[0],
        text_top
            + main_height
            + options.first_line_height
            + if main_height != 0 { BOX_TEXT_GAP } else { 0 },
    ];

    let decoration_origin = [
        option_left + (decoration[0] >> 1),
        text_top + main_height + options.first_line_height
            - (decoration[1] >> 1)
            - metrics.decoration_lift
            + if main_height != 0 { BOX_TEXT_GAP } else { 0 }
            + i32::from(cursor) * metrics.line_pitch,
    ];
    MessageBoxLayout {
        column_width,
        option_text_width: options.width,
        text_height,
        frame,
        emblem: has_emblem,
        emblem_offset,
        emblem_u_shift,
        frame_alternate_clut: alternate_clut,
        text_origin,
        option_origin,
        decoration_origin,
        cursor_anchor: [
            decoration_origin[0] + BOX_CURSOR_ORBIT_OFFSET,
            decoration_origin[1] + BOX_CURSOR_ORBIT_OFFSET,
        ],
    }
}

pub mod box_stage {

    pub const IDLE: u32 = 0;

    pub const BUILD: u32 = 1;

    pub const OPENING: u32 = 2;

    pub const ACTIVE: u32 = 3;

    pub const CLOSING: u32 = 4;

    pub const DELETING: u32 = 5;

    pub const FINISHED: u32 = 6;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MessageBoxParam {
    pub message_data: u32,
    /// `+0x08`, operand word 1's high halfword.
    pub field_08: u32,
    /// `+0x0C`, operand word 2.
    pub field_0c: u32,

    pub timeout: f32,

    pub field_14: u8,

    pub field_15: u8,
    /// `+0x16` — the window kind, see [`box_kind`].
    pub kind: u8,
    /// `+0x17` — the initial cursor row.
    pub cursor: u8,

    pub open_se_bank: u16,
    pub open_se_id: u16,

    pub points: [i16; 6],
}

impl MessageBoxParam {
    #[must_use]
    pub const fn defaults() -> Self {
        Self {
            message_data: 1,
            field_08: 1,
            field_0c: 40,
            timeout: 0.0,
            field_14: 1,
            field_15: 2,
            kind: 1,
            cursor: 0,
            open_se_bank: 0,
            open_se_id: 3,
            points: [-320, 0, 0, 0, 320, 0],
        }
    }
}

impl Default for MessageBoxParam {
    fn default() -> Self {
        Self::defaults()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageBoxWindow {
    /// USA 2FFB88/3003A4: retained orbit owned by this window's decoration.
    pub cursor_orbit: crate::cursor_orbit::CursorOrbit,
    decoration_row: u8,
    /// USA +44 controller and +54 accumulated integer displacement.
    cursor_motion: Option<(i16, i16)>,
    cursor_line_clock_bits: u32,
    /// `+0x0C`.
    pub stage: u32,
    /// `+0x10`: bit 0 running, bit 1 suspended, bit 2 cancel allowed.
    pub flags: u8,

    pub kind: u8,
    /// `+0x7B`, the cursor row; 255 is the cancelled marker.
    pub cursor: u8,

    pub rows: u32,
    /// `+0x4C`, the frame animation's clock.
    clock_bits: u32,

    elapsed_bits: u32,
    /// `+0x74`, the timeout in frames.
    timeout_bits: u32,
    /// `+0x68`, the attached message data handle.
    pub message_data: u32,

    pub priority: u32,

    pub alternate_clut: bool,
    /// `+0x79`, the emblem variant ([`MessageBoxParam::field_15`]).
    pub emblem_variant: u8,
    /// Whether [`MessageBoxWindow::attach_text`] has run, i.e. whether `+0x5C`
    /// and the two block measurements are the engine's own.
    pub text_owned: bool,
    /// The main message's block, as `Run` stage 1 measured it.
    pub main_block: BoxTextBlock,

    pub option_block: BoxTextBlock,
    text_metrics: Option<BoxTextMetrics>,
    /// `+0x7C`/`+0x7E`.
    pub open_se_bank: u16,
    pub open_se_id: u16,
    /// `+0x80`..`+0x8A`.
    pub points: [i16; 6],
    /// Port-only: how many Runs this window has spent in
    /// [`box_stage::ACTIVE`] with no session input. The auto-confirm policy
    /// reads it; the console has no such field and the value never reaches a
    /// transcribed rule.
    pub idle_runs: u32,

    frame_clock_bits: u32,
    /// Live config bit 1 (`[Radi+0x164]`), kept current by
    /// `WindowRuntime::set_display_mode`; the build stage reads it.
    pub widescreen: bool,
}

impl Default for MessageBoxWindow {
    fn default() -> Self {
        Self::new(MessageBoxParam::defaults())
    }
}

impl MessageBoxWindow {
    #[must_use]
    pub fn new(param: MessageBoxParam) -> Self {
        let cancelable = param.kind == box_kind::CHOICE_CANCELABLE;
        Self {
            stage: box_stage::IDLE,
            cursor_orbit: Default::default(),
            decoration_row: param.cursor,
            cursor_motion: None,
            cursor_line_clock_bits: 0,

            flags: if cancelable { 0x04 } else { 0x00 },
            kind: if cancelable {
                box_kind::CHOICE
            } else {
                param.kind
            },
            cursor: param.cursor,
            rows: 0,
            clock_bits: 0,
            elapsed_bits: 0,
            timeout_bits: param.timeout.to_bits(),
            priority: param.field_0c,
            alternate_clut: param.field_14 != 0,
            emblem_variant: param.field_15,
            text_owned: false,
            main_block: BoxTextBlock::default(),
            option_block: BoxTextBlock::default(),
            text_metrics: None,
            message_data: param.message_data,
            open_se_bank: param.open_se_bank,
            open_se_id: param.open_se_id,
            points: param.points,
            idle_runs: 0,
            frame_clock_bits: 0,
            widescreen: false,
        }
    }

    #[must_use]
    pub fn frame_clock(&self) -> f32 {
        f32::from_bits(self.frame_clock_bits)
    }

    #[must_use]
    pub const fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    #[must_use]
    pub fn elapsed(&self) -> f32 {
        f32::from_bits(self.elapsed_bits)
    }

    #[must_use]
    pub fn timeout(&self) -> f32 {
        f32::from_bits(self.timeout_bits)
    }

    #[must_use]
    pub const fn rows_owned(&self) -> bool {
        self.text_owned
    }

    pub const fn attach_text(&mut self, main: BoxTextBlock, options: BoxTextBlock) {
        self.attach_text_with_metrics(main, options, BoxTextMetrics::usa(main, options));
    }

    pub const fn attach_text_with_metrics(
        &mut self,
        main: BoxTextBlock,
        options: BoxTextBlock,
        metrics: BoxTextMetrics,
    ) {
        self.main_block = main;
        self.option_block = options;
        self.text_metrics = Some(metrics);
        self.rows = options.lines;
        self.text_owned = true;
    }

    /// `Run`'s layout for the current cursor row, with the two PAF primitives'
    /// authored sizes. The drawing side adds [`MessageBoxSnapshot::offset`].
    #[must_use]
    pub fn layout(&self) -> MessageBoxLayout {
        let mut layout = message_box_layout_with_metrics(
            self.main_block,
            self.option_block,
            self.emblem_variant,
            self.alternate_clut,
            BOX_EMBLEM_SIZE,
            if self.kind == box_kind::PLAIN {
                [0, 0]
            } else {
                BOX_DECORATION_SIZE
            },
            self.decoration_row,
            self.text_metrics
                .unwrap_or_else(|| BoxTextMetrics::usa(self.main_block, self.option_block)),
        );
        if let Some((_, applied)) = self.cursor_motion {
            layout.decoration_origin[1] += i32::from(applied);
            layout.cursor_anchor[1] += i32::from(applied);
        }
        layout
    }

    /// `+0x10` bit 0.
    #[must_use]
    pub const fn visible(&self) -> bool {
        self.flags & 1 != 0
    }

    #[must_use]
    pub const fn suspended(&self) -> bool {
        self.flags & 2 != 0
    }

    #[must_use]
    pub const fn cancelable(&self) -> bool {
        self.flags & 4 != 0
    }

    #[must_use]
    pub fn result(&self) -> i32 {
        if self.stage != box_stage::FINISHED {
            return 0;
        }
        if self.cursor == BOX_CURSOR_CANCELLED {
            -1
        } else {
            i32::from(self.cursor) + 1
        }
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        ((self.flags & 1) | (self.flags & 2)) as i32
    }

    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => {
                self.flags |= 1;
                true
            }
            4 => {
                self.flags &= !1;
                true
            }
            message::PUBLISH_RESULT => true,
            message::SET_PARAMETER => true,
            message::SUSPEND => {
                self.flags |= 2;
                true
            }
            message::RESUME => {
                self.flags &= !2;
                true
            }
            message::OPEN => {
                if self.stage == box_stage::IDLE {
                    self.stage = box_stage::BUILD;
                    self.flags |= 1;
                }
                true
            }
            message::WINDOW_STATUS => true,
            _ => false,
        }
    }

    pub fn run(&mut self, sync: f32, input: Option<WindowInput>, se: &mut Vec<WindowSe>) -> bool {
        if self.suspended() {
            return false;
        }
        let before = self.stage;

        if self.stage >= box_stage::OPENING && self.stage < box_stage::FINISHED {
            self.frame_clock_bits = (self.frame_clock() + sync).to_bits();
        }
        match self.stage {
            box_stage::BUILD => {
                if self.open_se_bank != 0xFFFF {
                    se.push(WindowSe {
                        bank: i32::from(self.open_se_bank),
                        id: u32::from(self.open_se_id),
                        reason: WindowSeReason::Open,
                    });
                }

                self.points = push_offscreen_points(self.points, self.layout().frame);
                if self.widescreen {
                    self.points = squeeze_points(self.points);
                }
                self.clock_bits = 0f32.to_bits();
                self.frame_clock_bits = 0f32.to_bits();
                self.stage = box_stage::OPENING;
            }
            box_stage::OPENING | box_stage::CLOSING => {
                if self.advance_clock(sync) {
                    self.stage += 1;
                }
            }
            box_stage::ACTIVE => {
                self.advance_cursor_motion(sync);
                let delivered = input.filter(|_| self.cursor_motion.is_none());
                if self.cursor_motion.is_none() {
                    self.cursor_line_clock_bits =
                        (f32::from_bits(self.cursor_line_clock_bits) + sync).to_bits();
                }
                if self.step_active(sync, delivered, se) {
                    self.clock_bits = 0f32.to_bits();
                    self.stage = box_stage::CLOSING;
                }
            }
            box_stage::DELETING => {
                self.stage = box_stage::FINISHED;
                self.cursor_orbit = Default::default();
            }
            _ => {}
        }
        if self.stage >= box_stage::OPENING
            && self.stage < box_stage::FINISHED
            && self.kind == box_kind::CHOICE
            && self.rows != 0
        {
            let snapshot = self.publish();
            let offset = snapshot.offset();
            let anchor = snapshot.layout.cursor_anchor;
            // USA 300388..3B0 samples the actual decoration +19 in each axis,
            // appends even when unchanged, then performs the decay Run.
            self.cursor_orbit.set_point([
                (anchor[0] + offset[0].round_ties_even() as i32) as i16,
                (anchor[1] + offset[1].round_ties_even() as i32) as i16,
            ]);
            self.cursor_orbit.decay();
        }
        self.stage != before
    }

    fn advance_cursor_motion(&mut self, sync: f32) {
        let Some((direction, applied)) = self.cursor_motion else {
            return;
        };
        let clock = self.clock();
        let t = (clock / CURSOR_SLIDE_FRAMES).clamp(0.0, 1.0);
        let travel = self
            .text_metrics
            .map_or(CURSOR_TRAVEL, |metrics| metrics.line_pitch as f32);
        let target = f32::from(direction) * travel * t * t * (3.0 - 2.0 * t);
        // USA 2FFDC4..E44 rounds each delta and accumulates the rounded result.
        let delta = (target - f32::from(applied)).round_ties_even() as i16;
        self.cursor_motion = Some((direction, applied.wrapping_add(delta)));
        if clock >= CURSOR_SLIDE_FRAMES {
            self.decoration_row = self.cursor;
            self.cursor_motion = None;
            self.cursor_line_clock_bits = 0;
        } else {
            self.clock_bits = (clock + sync).to_bits();
        }
    }

    fn advance_clock(&mut self, sync: f32) -> bool {
        let clock = self.clock();
        if clock < FRAME_ANIMATION_FRAMES {
            self.clock_bits = (clock + sync).to_bits();
            false
        } else {
            true
        }
    }

    fn step_active(
        &mut self,
        sync: f32,
        input: Option<WindowInput>,
        se: &mut Vec<WindowSe>,
    ) -> bool {
        let mut decided = false;
        match input {
            Some(WindowInput::Confirm) => {
                se.push(WindowSe {
                    bank: 0,
                    id: 1,
                    reason: WindowSeReason::Confirm,
                });
                decided = true;
            }
            Some(WindowInput::Cancel) => {
                if self.kind == box_kind::CHOICE && self.cancelable() {
                    self.cursor = BOX_CURSOR_CANCELLED;
                    se.push(WindowSe {
                        bank: 0,
                        id: 2,
                        reason: WindowSeReason::Cancel,
                    });
                    decided = true;
                }
            }
            Some(WindowInput::Up) => {
                if self.kind == box_kind::CHOICE && self.cursor > 0 {
                    self.cursol_up_down(false, se);
                }
            }

            Some(WindowInput::Down)
                if self.kind == box_kind::CHOICE
                    && self.rows > 0
                    && u32::from(self.cursor) + 1 < self.rows =>
            {
                self.cursol_up_down(true, se);
            }
            Some(WindowInput::Down | WindowInput::PreviousTab | WindowInput::NextTab) => {}
            None => {}
        }
        if decided {
            self.idle_runs = 0;
            return true;
        }
        self.idle_runs = self.idle_runs.saturating_add(1);

        let timeout = self.timeout();
        if timeout > 0.0 {
            let elapsed = self.elapsed() + sync;
            self.elapsed_bits = elapsed.to_bits();
            if elapsed >= timeout {
                return true;
            }
        }
        false
    }

    fn cursol_up_down(&mut self, down: bool, se: &mut Vec<WindowSe>) {
        self.cursor_motion = Some((if down { 1 } else { -1 }, 0));
        self.cursor_line_clock_bits = 0;
        if down {
            self.cursor = self.cursor.saturating_add(1);
        } else {
            self.cursor = self.cursor.saturating_sub(1);
        }

        self.clock_bits = 0f32.to_bits();
        se.push(WindowSe {
            bank: 0,
            id: 0,
            reason: WindowSeReason::Move,
        });
    }

    /// Whether the window is in the stage that reads the pad.
    #[must_use]
    pub const fn accepting_input(&self) -> bool {
        self.stage == box_stage::ACTIVE
            && self.flags & 2 == 0
            && (self.cursor_motion.is_none() || self.clock() >= CURSOR_SLIDE_FRAMES)
    }

    pub fn fold_cursor_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.decoration_row));
        fold(self.clock_bits);
        fold(self.cursor_line_clock_bits);
        fold(u32::from(self.cursor_motion.is_some()));
        if let Some((direction, applied)) = self.cursor_motion {
            fold(direction as u16 as u32);
            fold(applied as u16 as u32);
        }
        if let Some(metrics) = self.text_metrics
            && metrics != BoxTextMetrics::usa(self.main_block, self.option_block)
        {
            // The default USA path keeps its established digest. Regional
            // bounds and cursor stride affect future runs even before moving.
            fold(0x4D42_4D32);
            fold(metrics.main_height as u32);
            fold(metrics.option_height as u32);
            fold(metrics.line_pitch as u32);
            fold(metrics.decoration_lift as u32);
        }
        self.cursor_orbit.fold_digest(fold);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NameDispWindow {
    /// `+0x3D0`, the live record index (0 or 1).
    pub record: u32,
    /// `+0x3D4`, the suspend byte.
    pub suspended: bool,

    pub countdown: i32,
    pub finished: bool,
}

impl NameDispWindow {
    #[must_use]
    pub const fn countdown_owned(&self) -> bool {
        false
    }

    #[must_use]
    pub const fn result(&self) -> i32 {
        if self.countdown < 0 {
            self.countdown
        } else {
            self.countdown - 1
        }
    }
}

// ---------------------------------------------------------------------------
// Lifecycle-only windows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OpaqueWindow {
    /// `+0x10`-equivalent: bit 0 visible, bit 1 suspended.
    pub flags: u8,
    /// How many Runs the process has existed for, so a report can say the
    /// window was open and for how long.
    pub runs: u64,
}

/// What a live window process is.
///
/// Camp-style managers carry fixed native-sized selector and layout tables.
/// Keep that large state behind one stable allocation so every small message,
/// name, map-name, and opaque process does not inherit its size.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowProcessState {
    /// Window19: source menu model with explicit host IO and animation boundaries.
    SaveLoad(super::window_manager::SaveLoadRuntime),
    Mission(super::mission_window::MissionWindow),
    FieldItemGet(super::field_item_get::ItemGetWindow),
    MessageBox(MessageBoxWindow),

    ItemSelect(super::item_select_window::ItemSelectWindow),

    FriendDictionary(super::friend_dictionary_window::FriendDictionaryWindow),

    Lottery(super::lottery_window::LotteryWindow),

    Training(super::training_window::TrainingWindow),

    Clock(super::clock_window::ClockWindow),
    NameDisp(NameDispWindow),

    CampStyle(Box<super::window_camp::CampStyleWindow>),

    MapName(super::window_camp::MapNameWindow),
    Opaque(OpaqueWindow),
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowProcess {
    pub id: u32,
    pub state: WindowProcessState,

    pub opened_tick: u64,

    pub text: Vec<super::layout::LaidPage>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
}

impl WindowProcess {
    #[must_use]
    pub fn result(&self) -> i32 {
        match &self.state {
            WindowProcessState::SaveLoad(window) => window.result,
            WindowProcessState::Mission(window) => window.result,
            WindowProcessState::FieldItemGet(window) => window.result,
            WindowProcessState::MessageBox(window) => window.result(),
            WindowProcessState::ItemSelect(window) => window.result,
            WindowProcessState::FriendDictionary(window) => window.result,
            WindowProcessState::Lottery(window) => window.result,
            WindowProcessState::Training(window) => window.result,
            WindowProcessState::Clock(window) => window.result(),
            WindowProcessState::NameDisp(window) => window.result(),

            WindowProcessState::CampStyle(window) => window.window_result(),
            WindowProcessState::MapName(window) => window.window_result(),
            // A class with no transcription answers `+0x24`, which its own
            // manager writes; unowned, so zero.
            WindowProcessState::Opaque(_) => 0,
        }
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        match &self.state {
            WindowProcessState::SaveLoad(window) => window.result != 0,
            WindowProcessState::Mission(window) => {
                window.phase == super::mission_window::MissionPhase::Finished
            }
            WindowProcessState::FieldItemGet(window) => {
                window.phase == super::field_item_get::ItemGetPhase::Finished
            }
            WindowProcessState::MessageBox(window) => window.stage == box_stage::FINISHED,
            WindowProcessState::ItemSelect(window) => {
                window.phase == super::item_select_window::ItemSelectPhase::Finished
            }
            WindowProcessState::FriendDictionary(window) => {
                window.phase == super::friend_dictionary_window::DictionaryPhase::Finished
            }
            WindowProcessState::Lottery(window) => {
                window.phase == super::lottery_window::LotteryPhase::Finished
            }
            WindowProcessState::Training(window) => {
                window.phase == super::training_window::TrainingPhase::Finished
            }
            WindowProcessState::Clock(_) => false,
            WindowProcessState::NameDisp(window) => window.finished,
            WindowProcessState::CampStyle(window) => window.answered(),
            WindowProcessState::MapName(window) => window.hidden,
            WindowProcessState::Opaque(_) => false,
        }
    }

    #[must_use]
    pub fn accepting_input(&self) -> bool {
        match &self.state {
            WindowProcessState::SaveLoad(window) => window.accepting_input(),
            WindowProcessState::Mission(window) => window.accepting_input(),
            WindowProcessState::FieldItemGet(window) => window.accepting_input(),
            WindowProcessState::MessageBox(window) => window.accepting_input(),
            WindowProcessState::ItemSelect(window) => window.accepting_input(),
            WindowProcessState::FriendDictionary(window) => window.accepting_input(),
            WindowProcessState::Lottery(window) => window.accepting_input(),
            WindowProcessState::Training(window) => window.accepting_input(),
            WindowProcessState::CampStyle(window) => window.accepting_input(),
            _ => false,
        }
    }

    /// The session button this window's own code reads, when it reads one.
    #[must_use]
    pub fn wanted_input(&self) -> Option<WindowInput> {
        match &self.state {
            WindowProcessState::Mission(_) => Some(WindowInput::Cancel),
            WindowProcessState::FieldItemGet(_) => Some(WindowInput::Confirm),
            WindowProcessState::MessageBox(_) => Some(WindowInput::Confirm),
            WindowProcessState::ItemSelect(_) => Some(WindowInput::Cancel),
            WindowProcessState::FriendDictionary(_) => Some(WindowInput::Cancel),
            WindowProcessState::Lottery(_) => Some(WindowInput::Confirm),
            WindowProcessState::Training(_) => Some(WindowInput::Cancel),
            WindowProcessState::CampStyle(window) => window.policy_input(),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Publication
// ---------------------------------------------------------------------------

/// What a Run publishes about the live window processes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowCursor {
    pub window: u32,
    pub opened_tick: u64,
    pub cursor: crate::cursor_orbit::CampCursor,

    pub held_list_line: Option<HeldListLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeldListLine {
    pub visible_row: usize,
    clock_bits: u32,
}

impl HeldListLine {
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

impl WindowCursor {
    pub fn hold_list_line(&mut self, row: Option<usize>, sync: f32) {
        self.held_list_line = row.map(|visible_row| {
            let mut line = self.held_list_line.unwrap_or(HeldListLine {
                visible_row,
                clock_bits: self.cursor.line_clock().to_bits(),
            });
            line.clock_bits = (line.clock() + sync.max(0.)).to_bits();
            line
        });
    }

    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(self.window);
        word(self.opened_tick as u32);
        word((self.opened_tick >> 32) as u32);
        self.cursor.fold_digest(word);
        word(u32::from(self.held_list_line.is_some()));
        if let Some(line) = self.held_list_line {
            word(line.visible_row as u32);
            word(line.clock_bits);
        }
    }
}

/// What a Run publishes about the live window processes.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowsSnapshot {
    pub card_cursors: Vec<WindowCursor>,
    /// Window19 retained host request and menu state; presentation timing remains host-owned.
    pub save_load: Option<super::window_manager::SaveLoadRuntime>,
    pub event_item_replacement: Option<super::event_item_replace::Replacement>,
    pub mission: Option<super::mission_window::MissionSnapshot>,
    pub field_item_get: Option<super::field_item_get::ItemGetSnapshot>,

    pub open: Vec<u32>,

    pub result: i32,

    pub message_box: Option<MessageBoxSnapshot>,

    pub message_box_text: Vec<super::layout::LaidPage>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub message_box_local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
    /// The live id-7 item selector (bookshelf/library/record/present/shop).
    pub item_select: Option<super::item_select_window::ItemSelectSnapshot>,
    /// The live id-22 Friend Dictionary.
    pub friend_dictionary: Option<super::friend_dictionary_window::FriendDictionarySnapshot>,
    pub lottery: Option<super::lottery_window::LotterySnapshot>,
    pub training: Option<super::training_window::TrainingSnapshot>,
    /// Event-script RMF packets attached once when window 17 opens.
    pub training_packets: std::collections::BTreeMap<u16, super::MessageAsset>,
    pub clock: Option<super::clock_window::ClockWindowSnapshot>,
    /// Whether a live window is in the stage that reads the pad, so a viewer
    /// can say "press Enter".
    pub accepting_input: bool,

    pub item_get: Option<super::item_window::ItemGetSnapshot>,

    pub camp_cards: Vec<super::camp_windows::CampCardState>,
    /// What the camp cards' and dictionary's SetCharaName read this Run.
    pub personal_names: super::camp_windows::PersonalNames,

    pub map_name: Option<super::window_camp::MapNameSnapshot>,
    pub warp: Option<super::warp::WarpSnapshot>,
}

impl WindowsSnapshot {
    pub fn card_cursor(&self, window: u32) -> Option<&crate::cursor_orbit::CampCursor> {
        self.card_cursors
            .iter()
            .find(|owner| owner.window == window)
            .map(|owner| &owner.cursor)
    }
    /// Whether anything here can be drawn at all.
    #[must_use]
    pub fn drawable(&self) -> bool {
        self.save_load.is_some()
            || self.message_box.is_some_and(|window| window.drawable())
            || self.item_select.as_ref().is_some_and(|window| {
                !matches!(
                    window.phase,
                    super::item_select_window::ItemSelectPhase::WaitingParameter
                        | super::item_select_window::ItemSelectPhase::Finished
                )
            })
            || self.friend_dictionary.as_ref().is_some_and(|window| {
                !matches!(
                    window.phase,
                    super::friend_dictionary_window::DictionaryPhase::WaitingFrame
                        | super::friend_dictionary_window::DictionaryPhase::Finished
                )
            })
            || self.lottery.as_ref().is_some_and(|window| {
                !matches!(
                    window.phase,
                    super::lottery_window::LotteryPhase::Waiting
                        | super::lottery_window::LotteryPhase::Finished
                )
            })
            || self.training.as_ref().is_some_and(|window| {
                window.phase != super::training_window::TrainingPhase::Finished
            })
            || self.mission.is_some()
            || self.field_item_get.is_some()
            || self.clock.is_some_and(|window| window.visible)
            || self.camp_cards.iter().any(|card| card.visible)
            || self.map_name.is_some()
            || self.warp.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageBoxSnapshot {
    pub cursor_orbit: crate::cursor_orbit::CursorOrbit,
    pub cursor_moving: bool,
    pub cursor_line_clock_bits: u32,
    pub stage: u32,
    pub kind: u8,
    pub cursor: u8,
    pub rows: u32,
    pub visible: bool,
    /// The frame animation's clock over [`FRAME_ANIMATION_FRAMES`], clamped to
    /// `0.0..=1.0`, held as bits so the whole snapshot is `Eq`.
    progress_bits: u32,

    frame_clock_bits: u32,

    pub points: [i16; 6],
    pub result: i32,
    /// `+0x70`, the helper priority base ([`MessageBoxWindow::priority`]).
    pub priority: u32,

    pub frame_owned: bool,

    pub layout: MessageBoxLayout,
}

impl MessageBoxSnapshot {
    #[must_use]
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress_bits)
    }

    /// The PAF sequence clock every member of this window is drawn at.
    #[must_use]
    pub fn frame_clock(&self) -> f32 {
        f32::from_bits(self.frame_clock_bits)
    }

    /// The window is on screen once it is visible and past the build stage.
    #[must_use]
    pub const fn drawable(&self) -> bool {
        self.visible && self.stage >= box_stage::OPENING && self.stage < box_stage::FINISHED
    }

    #[must_use]
    pub fn offset(&self) -> [f32; 2] {
        let t = self.progress().clamp(0.0, 1.0);
        let (from, to) = if self.stage >= box_stage::CLOSING {
            (1usize, 2usize)
        } else if self.stage == box_stage::OPENING {
            (0usize, 1usize)
        } else {
            (1usize, 1usize)
        };
        let lerp = |a: i16, b: i16| f32::from(a) + (f32::from(b) - f32::from(a)) * t;
        [
            lerp(self.points[from * 2], self.points[to * 2]),
            lerp(self.points[from * 2 + 1], self.points[to * 2 + 1]),
        ]
    }
}

impl MessageBoxWindow {
    /// The published form.
    #[must_use]
    pub fn publish(&self) -> MessageBoxSnapshot {
        MessageBoxSnapshot {
            cursor_orbit: self.cursor_orbit,
            cursor_moving: self.cursor_motion.is_some(),
            cursor_line_clock_bits: self.cursor_line_clock_bits,
            stage: self.stage,
            kind: self.kind,
            cursor: self.cursor,
            rows: self.rows,
            visible: self.visible(),
            progress_bits: (self.clock() / FRAME_ANIMATION_FRAMES)
                .clamp(0.0, 1.0)
                .to_bits(),
            frame_clock_bits: self.frame_clock_bits,
            points: self.points,
            result: self.result(),
            priority: self.priority,
            frame_owned: self.text_owned,
            layout: self.layout(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlainAttach {
    TrainingMapMessages,

    WarpCharacterActData,
}

/// The parameter block one message-7 arm builds.
///
/// Only the fields the arm actually writes are named. Every arm is a fixed
/// operand walk; the operand indices below are relative to the command's own
/// operand list, whose word 0 is always `id | message << 16`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum WindowParam {
    /// Caller-created kind20 parameter (USA Camp Load40FA20..4C).
    MemoryCard {
        load: bool,
    },

    Name {
        character: u16,
        variant: u16,
        explicit_character: bool,

        flag_1: bool,

        attach_mode: u8,

        flag_7: bool,

        words: [u32; 2],
    },

    ItemSelect {
        character_a: u16,
        character_b: u16,

        field_08: u8,

        field_09: u8,
    },

    MessageBox(MessageBoxParam),

    ItemGet {
        abstraction: u8,
        /// `+0x04`, word 2.
        item: u32,
    },

    BattleDamage {
        character: u16,
        variant: u16,
        explicit_character: bool,

        field_c0: u8,

        amount: u32,
        amount_from_event_value: bool,
    },

    Warp {
        /// `+0x04`, word 1's low halfword.
        point: u16,
    },

    BattleAnalysis {
        character: u16,
        variant: u16,
    },

    EventChrInOut {
        character: u16,

        flags: [bool; 3],
    },

    FriendGet {
        character: u16,
    },

    EventItemGet {
        item: u16,
        /// `+0x06`, `word1 >> 16`.
        field_06: u8,
    },

    VoltyDamage {
        amount: u16,
        amount_from_event_value: bool,

        field_06: u8,
    },

    Plain {
        attach: Option<PlainAttach>,
    },

    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowSend {
    pub message: i32,
    pub with_param: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowDispatch {
    pub window: u32,

    pub message: i32,

    pub argument: u8,
    pub param: WindowParam,
    /// How many operand words the handler's own walk consumed, word 0 included.
    pub operands_read: usize,
}

impl WindowDispatch {
    /// Decode one `0x1B`.
    ///
    /// `slot_default` is `SCR_DATA+0x10`/`+0x12`, the interpreter's default
    /// character and variant, which four arms fall back to.
    pub fn decode(command: &DecodedCommand, slot_default: (u16, u16)) -> io::Result<Self> {
        if command.opcode != 0x1b {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("opcode {:#04x} is not 0x1b", command.opcode),
            ));
        }
        let word0 = command.word(0)?;
        let window = word0 & 0xFFFF;
        let message = ((word0 >> 16) & 0xFFFF) as i32;
        let argument = command.argument;
        let mut cursor = Cursor::new(command, 1);
        let param = if message != message::SET_PARAMETER || argument & 1 == 0 {
            WindowParam::Plain {
                attach: plain_attach(window, message),
            }
        } else {
            decode_param(window, &mut cursor, slot_default)?
        };
        Ok(Self {
            window,
            message,
            argument,
            param,
            operands_read: cursor.read,
        })
    }

    #[must_use]
    pub fn sends(&self) -> Vec<WindowSend> {
        let with = |message: i32, with_param: bool| WindowSend {
            message,
            with_param,
        };
        match self.param {
            WindowParam::Name { .. }
            | WindowParam::MessageBox(_)
            | WindowParam::ItemGet { .. }
            | WindowParam::FriendGet { .. } => vec![
                with(message::START, false),
                with(message::SET_PARAMETER, true),
                with(message::OPEN, false),
            ],

            WindowParam::ItemSelect { .. } | WindowParam::BattleDamage { .. } => vec![
                with(message::START, false),
                with(message::SET_PARAMETER, true),
            ],

            WindowParam::Warp { .. }
            | WindowParam::MemoryCard { .. }
            | WindowParam::BattleAnalysis { .. }
            | WindowParam::EventChrInOut { .. }
            | WindowParam::EventItemGet { .. }
            | WindowParam::VoltyDamage { .. } => vec![with(message::SET_PARAMETER, true)],

            WindowParam::Plain { .. } => vec![with(self.message, false)],
            WindowParam::Ignored => Vec::new(),
        }
    }
}

fn plain_attach(window: u32, message: i32) -> Option<PlainAttach> {
    match (window, message) {
        (17, 1) => Some(PlainAttach::TrainingMapMessages),
        (18, 1) => Some(PlainAttach::WarpCharacterActData),
        _ => None,
    }
}

/// A sequential operand reader, because every arm's reads depend on the bits of
/// the words it has already read — exactly as the handler advances `s3`.
struct Cursor<'a> {
    command: &'a DecodedCommand,
    next: usize,
    read: usize,
}

impl<'a> Cursor<'a> {
    fn new(command: &'a DecodedCommand, next: usize) -> Self {
        Self {
            command,
            next,
            read: next,
        }
    }

    /// Read the word at the cursor and advance.
    fn take(&mut self) -> io::Result<u32> {
        let word = self.command.word(self.next)?;
        self.next += 1;
        self.read = self.read.max(self.next);
        Ok(word)
    }

    /// Read the word at the cursor without advancing.
    fn peek(&mut self) -> io::Result<u32> {
        let word = self.command.word(self.next)?;
        self.read = self.read.max(self.next + 1);
        Ok(word)
    }

    fn at(&mut self, offset: usize) -> io::Result<u32> {
        let word = self.command.word(self.next + offset)?;
        self.read = self.read.max(self.next + offset + 1);
        Ok(word)
    }
}

fn decode_param(
    window: u32,
    cursor: &mut Cursor<'_>,
    slot_default: (u16, u16),
) -> io::Result<WindowParam> {
    match window {
        5 | 6 => {
            let control = cursor.take()?;
            let (character, variant) = if control & 1 != 0 {
                let word = cursor.take()?;
                ((word & 0xFFFF) as u16, ((word >> 16) & 0xFF) as u16)
            } else {
                slot_default
            };
            let words = [cursor.take()?, cursor.take()?];
            Ok(WindowParam::Name {
                character,
                variant,
                explicit_character: control & 1 != 0,
                flag_1: (control >> 1) & 1 != 0,
                attach_mode: ((control >> 4) & 7) as u8,
                flag_7: (control >> 7) & 1 != 0,
                words,
            })
        }
        7 => {
            let control = cursor.take()?;
            let character_a = if control & 1 != 0 {
                (cursor.take()? & 0xFFFF) as u16
            } else {
                slot_default.0
            };
            let character_b = if control & 2 != 0 {
                (cursor.peek()? & 0xFFFF) as u16
            } else {
                slot_default.0
            };
            Ok(WindowParam::ItemSelect {
                character_a,
                character_b,
                field_08: ((control >> 2) & 0xF) as u8,
                field_09: (control >> 8) as u8,
            })
        }
        9 => {
            let word1 = cursor.take()?;
            let word2 = cursor.take()?;
            let word3 = cursor.take()?;
            let word4 = cursor.take()?;
            let word5 = cursor.take()?;
            let word6 = cursor.take()?;
            let word7 = cursor.take()?;
            let word8 = cursor.take()?;
            Ok(WindowParam::MessageBox(MessageBoxParam {
                message_data: word1 & 0xFFFF,
                field_08: (word1 >> 16) & 0xFFFF,
                field_0c: word2,
                timeout: f32::from_bits(word3),
                field_14: (word4 & 0xFF) as u8,
                field_15: ((word4 >> 8) & 0xFF) as u8,
                kind: ((word4 >> 16) & 0xFF) as u8,
                cursor: ((word4 >> 24) & 0xFF) as u8,
                open_se_bank: (word5 & 0xFFFF) as u16,
                open_se_id: ((word5 >> 16) & 0xFFFF) as u16,
                points: [
                    (word6 & 0xFFFF) as i16,
                    ((word6 >> 16) & 0xFFFF) as i16,
                    (word7 & 0xFFFF) as i16,
                    ((word7 >> 16) & 0xFFFF) as i16,
                    (word8 & 0xFFFF) as i16,
                    ((word8 >> 16) & 0xFFFF) as i16,
                ],
            }))
        }
        10 => {
            let word1 = cursor.peek()?;
            let word2 = cursor.at(1)?;
            Ok(WindowParam::ItemGet {
                abstraction: (word1 & 0xFF) as u8,
                item: word2,
            })
        }
        14 => {
            let control = cursor.peek()?;
            let explicit = control & 1 != 0;
            let (character, variant) = if explicit {
                let word = cursor.at(1)?;
                ((word & 0xFFFF) as u16, ((word >> 16) & 0xFF) as u16)
            } else {
                slot_default
            };
            Ok(WindowParam::BattleDamage {
                character,
                variant,
                explicit_character: explicit,
                field_c0: ((control >> 8) & 0xFF) as u8,
                amount: control >> 16,
                amount_from_event_value: control & 2 != 0,
            })
        }
        18 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::Warp {
                point: (word1 & 0xFFFF) as u16,
            })
        }
        4 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::BattleAnalysis {
                character: (word1 & 0xFFFF) as u16,
                variant: 0,
            })
        }
        20 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::EventChrInOut {
                character: (word1 & 0xFFFF) as u16,
                flags: [
                    (word1 >> 16) & 1 != 0,
                    (word1 >> 17) & 1 != 0,
                    (word1 >> 18) & 1 != 0,
                ],
            })
        }
        23 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::FriendGet {
                character: (word1 & 0xFFFF) as u16,
            })
        }
        24 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::EventItemGet {
                item: (word1 & 0xFFFF) as u16,
                field_06: ((word1 >> 16) & 0xFF) as u8,
            })
        }
        27 => {
            let word1 = cursor.peek()?;
            Ok(WindowParam::VoltyDamage {
                amount: ((word1 >> 16) & 0xFFFF) as u16,
                amount_from_event_value: word1 & 1 != 0,
                field_06: ((word1 >> 8) & 0xFF) as u8,
            })
        }

        _ => Ok(WindowParam::Ignored),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/window/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window/regional_choice_tests.rs"]
mod regional_choice_tests;
