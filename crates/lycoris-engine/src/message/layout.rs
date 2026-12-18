use super::tokens::Token;
use lycoris_formats::font::{Font, default_advance};

/// The `03 20` record's two full halfwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Dimensions {
    pub width: u16,
    pub height: u16,
}

impl Dimensions {
    pub const DIALOGUE_2005: Self = Self {
        width: 0x0B33,
        height: 0x1666,
    };

    pub const DIALOGUE_JAPANESE: Self = Self {
        width: 0x0E66,
        height: 0x1000,
    };
    #[must_use]
    pub const fn box_size(self) -> [i32; 2] {
        [
            ((self.width as u32) << 5 >> 12) as i32,
            ((self.height as u32) << 5 >> 12) as i32,
        ]
    }
}

/// `$fp` / `$s7`: the glyph box, `(dim << 5) >> 12` on each axis.
#[must_use]
pub const fn glyph_box(dimensions: Dimensions) -> [i32; 2] {
    dimensions.box_size()
}

#[must_use]
pub const fn line_height(dimensions: Dimensions) -> i32 {
    ((dimensions.height as u32) << 5 >> 12) as i32
}

#[must_use]
pub const fn centre_x(width: i32) -> i32 {
    -(width >> 1)
}

/// One advance, with whether the width is the engine's own answer or a lower
/// bound because the spacing table could not answer for this index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Advance {
    pub units: i32,
    pub measured: bool,
}

pub trait GlyphMetrics {
    /// One glyph's advance at the live dimension width and font page.
    fn glyph_advance(&self, dimension_width: u16, word: u16, font_page: u8) -> Advance;
    /// The `01` space built-in's advance.
    fn space_advance(&self, dimension_width: u16) -> Advance;
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct FixedPitch;

impl GlyphMetrics for FixedPitch {
    fn glyph_advance(&self, dimension_width: u16, _word: u16, _font_page: u8) -> Advance {
        Advance {
            units: default_advance(dimension_width) as i32,
            measured: true,
        }
    }
    fn space_advance(&self, dimension_width: u16) -> Advance {
        Advance {
            units: default_advance(dimension_width) as i32,
            measured: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpacingTable<'a> {
    pub font: &'a Font,
}

impl<'a> SpacingTable<'a> {
    #[must_use]
    pub fn new(font: &'a Font) -> Self {
        Self { font }
    }
}

impl GlyphMetrics for SpacingTable<'_> {
    fn glyph_advance(&self, dimension_width: u16, word: u16, font_page: u8) -> Advance {
        let Some(slot) = self.font.resolve(word, font_page) else {
            return Advance {
                units: 0,
                measured: false,
            };
        };
        let units = self
            .font
            .advance(dimension_width, slot.page, slot.half, slot.index) as i32;
        // A slot with no array at all is the engine's own fallback; one with an
        // array that is too short is not.
        let has_array = self.font.spacing(slot.page, slot.half).is_some();
        let measured = !has_array
            || self
                .font
                .spacing_byte(slot.page, slot.half, slot.index)
                .is_some();
        Advance { units, measured }
    }
    fn space_advance(&self, dimension_width: u16) -> Advance {
        if self.font.fixed_pitch() {
            return FixedPitch.space_advance(dimension_width);
        }
        Advance {
            units: (((u32::from(dimension_width) * 3) << 2) >> 12) as i32,
            measured: true,
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum FontMetrics {
    Attached(#[serde_as(as = "crate::snapshot::Shared")] std::sync::Arc<Font>),
    /// This provider has no font, and why. The caller falls back to
    /// [`FixedPitch`] under a named diagnostic; no advance is invented.
    Unavailable(String),
}

impl FontMetrics {
    /// The font, when one is attached.
    #[must_use]
    pub fn font(&self) -> Option<&Font> {
        match self {
            Self::Attached(font) => Some(font),
            Self::Unavailable(_) => None,
        }
    }
    /// Why no font is attached, when none is.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Attached(_) => None,
            Self::Unavailable(reason) => Some(reason),
        }
    }
}

/// The message template's style at a point in the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageStyle {
    pub colour: u32,

    pub shadow: u32,
    pub dimensions: Dimensions,

    pub speed: u32,

    pub font_page: u8,
}

impl Default for PageStyle {
    fn default() -> Self {
        Self {
            colour: 0,
            shadow: 0,
            dimensions: Dimensions::DIALOGUE_2005,
            speed: 0x0800,
            font_page: 1,
        }
    }
}

/// The single masked style record saved by `09`. A new begin replaces the
/// previous record; an end restores the intersection of both records' masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct SavedTextState {
    mask: u16,
    style: PageStyle,
    pen: [i32; 2],
}

impl SavedTextState {
    pub(super) fn new(mask: u16, style: PageStyle, pen: [i32; 2]) -> Self {
        Self { mask, style, pen }
    }

    pub(super) fn restore_style(self, mask: u16, style: &mut PageStyle) {
        let mask = mask & self.mask;
        if mask & 0x01 != 0 {
            style.colour = self.style.colour;
        }
        if mask & 0x02 != 0 {
            style.shadow = self.style.shadow;
        }
        if mask & 0x10 != 0 {
            style.dimensions.width = self.style.dimensions.width;
        }
        if mask & 0x20 != 0 {
            style.dimensions.height = self.style.dimensions.height;
        }
        if mask & 0x40 != 0 {
            style.font_page = self.style.font_page;
        }
        if mask & 0x80 != 0 {
            style.speed = self.style.speed;
        }
    }

    fn restore_pen(self, mask: u16, pen: &mut [i32; 2]) {
        let mask = mask & self.mask;
        if mask & 0x04 != 0 {
            pen[0] = self.pen[0];
        }
        if mask & 0x08 != 0 {
            pen[1] = self.pen[1];
        }
    }
}

/// Whether a drawn token is a glyph or the `01` space built-in. Both spend one
/// character of typewriter budget; only the glyph emits a sprite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DrawKind {
    Glyph,
    Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlacedGlyph {
    pub kind: DrawKind,
    pub word: u16,
    /// Left edge of the box, in plane units (the pen before the advance).
    pub x: i32,

    pub y: i32,
    pub dimensions: Dimensions,
    pub font_page: u8,
    pub colour: u32,
    /// The shadow colour when the token is reached: it is read per glyph for
    /// the shadow sprite, so a `02 21` mid-page changes only the glyphs after
    /// it.
    pub shadow: u32,
    /// Advance charged after drawing.
    pub advance: i32,
    /// Position in the page's drawn-token order, counting glyphs and spaces.
    pub draw_index: usize,
    /// The text pool found no glyph cell for it: no sprite, and the pen moved
    /// one glyph box (`advance` is that box).
    #[serde(default)]
    pub dropped: bool,
}

/// One laid-out line.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Line {
    /// The authored `04 20` x, when the line carries one.
    pub authored_x: Option<i32>,
    pub authored_y: Option<i32>,
    /// Where the pen actually started.
    pub x: i32,
    pub y: i32,
    /// Sum of the advances of every drawn token on the line.
    pub width: i32,
    pub glyph_count: usize,
    pub dimensions: Dimensions,
    /// A run between `09 10` and `09 11` — furigana, drawn above the line it
    /// annotates, positioned rather than centred.
    pub ruby: bool,
    /// Glyph ids the caller's table could not measure; the width is a lower
    /// bound while any are present.
    pub unmapped: Vec<u16>,
    pub glyphs: Vec<PlacedGlyph>,
}

impl Line {
    #[must_use]
    pub fn centre_x(&self) -> i32 {
        centre_x(self.width)
    }
    #[must_use]
    pub fn measured(&self) -> bool {
        self.unmapped.is_empty()
    }
    /// The line's text through a glyph table. Ids the table does not carry
    /// become `U+FFFD`, never a silent omission.
    #[must_use]
    pub fn text(&self, glyphs: &lycoris_formats::rmf::GlyphTable) -> String {
        let mut out = String::new();
        for placed in &self.glyphs {
            match placed.kind {
                DrawKind::Space => out.push(' '),
                DrawKind::Glyph => match glyphs.get(placed.word) {
                    Some(text) => out.push_str(text),
                    None => out.push('\u{FFFD}'),
                },
            }
        }
        out
    }
}

/// A page after layout: the lines, the running text bounds and the style the
/// page ended on.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LaidPage {
    pub lines: Vec<Line>,

    pub extent: [i32; 2],
    /// Drawn tokens on the page: glyphs plus `01` spaces.
    pub drawn: usize,
    /// The style at the end of the page's tokens.
    pub style: PageStyle,
}

impl LaidPage {
    /// The page's text, lines joined with `\n`, ruby runs excluded (their x is
    /// authored to sit over what they annotate, not centred).
    #[must_use]
    pub fn text(&self, glyphs: &lycoris_formats::rmf::GlyphTable) -> String {
        self.lines
            .iter()
            .filter(|line| !line.ruby)
            .map(|line| line.text(glyphs))
            .collect::<Vec<_>>()
            .join("\n")
    }
    /// Every placed glyph in draw order, ruby included, up to `revealed` drawn
    /// tokens. `usize::MAX` reveals the whole page. A glyph the text pool
    /// dropped has no sprite and is left out.
    pub fn revealed_glyphs(&self, revealed: usize) -> impl Iterator<Item = &PlacedGlyph> {
        self.lines
            .iter()
            .flat_map(|line| line.glyphs.iter())
            .filter(move |placed| placed.draw_index < revealed && !placed.dropped)
    }

    /// The placed token with this draw index, glyph or space.
    #[must_use]
    pub fn placed(&self, draw_index: usize) -> Option<&PlacedGlyph> {
        self.lines
            .iter()
            .flat_map(|line| line.glyphs.iter())
            .find(|placed| placed.draw_index == draw_index)
    }
}

pub fn layout_page(
    tokens: &[Token<'_>],
    style: PageStyle,
    origin: [i32; 2],
    metrics: &dyn GlyphMetrics,
) -> LaidPage {
    layout_page_dropping(
        tokens,
        style,
        origin,
        metrics,
        &std::collections::BTreeSet::new(),
    )
}

/// [`layout_page`] with the glyphs at `dropped` draw indices laid as a glyph
/// that found no cell: the pen advances by the glyph box,
/// `(dimension << 5) >> 12`, instead of the spacing byte.
pub fn layout_page_dropping(
    tokens: &[Token<'_>],
    style: PageStyle,
    origin: [i32; 2],
    metrics: &dyn GlyphMetrics,
    dropped: &std::collections::BTreeSet<usize>,
) -> LaidPage {
    let mut state = style;
    let mut pen = origin;
    // Where a newline returns the pen: the origin until a `04` sets or moves
    // it. Saving and restoring the text state leaves it alone.
    let mut line_start = origin[0];
    let mut lines: Vec<Line> = Vec::new();
    let mut saved: Option<(SavedTextState, Line)> = None;
    let mut current = new_line(pen, state.dimensions, false);
    let mut drawn = 0usize;
    let mut extent = [0i32, 0i32];
    let mut started = false;

    macro_rules! flush {
        () => {{
            let ruby = saved.is_some();
            extent[0] = extent[0].max(current.x + current.width);
            let done = std::mem::replace(&mut current, new_line(pen, state.dimensions, ruby));
            if done.glyph_count > 0 || done.authored_x.is_some() {
                lines.push(done);
            }
        }};
    }

    for token in tokens {
        let Some(opcode) = token.opcode() else {
            let Some(word) = token.glyph() else { continue };
            let is_dropped = dropped.contains(&drawn);
            let advance = if is_dropped {
                Advance {
                    units: glyph_box(state.dimensions)[0],
                    measured: true,
                }
            } else {
                metrics.glyph_advance(state.dimensions.width, word, state.font_page)
            };
            if !advance.measured {
                current.unmapped.push(word);
            }
            current.glyphs.push(PlacedGlyph {
                kind: DrawKind::Glyph,
                word,
                x: pen[0],
                y: pen[1],
                dimensions: state.dimensions,
                font_page: state.font_page,
                colour: state.colour,
                shadow: state.shadow,
                advance: advance.units,
                draw_index: drawn,
                dropped: is_dropped,
            });
            current.width += advance.units;
            current.glyph_count += 1;
            pen[0] += advance.units;
            drawn += 1;
            started = true;
            continue;
        };
        let subcode = token.subcode().unwrap_or(0);
        match (opcode, subcode) {
            (0x01, _) => {
                let advance = metrics.space_advance(state.dimensions.width);
                current.glyphs.push(PlacedGlyph {
                    kind: DrawKind::Space,
                    word: u16::from_le_bytes([token.raw.first().copied().unwrap_or(1), subcode]),
                    x: pen[0],
                    y: pen[1],
                    dimensions: state.dimensions,
                    font_page: state.font_page,
                    colour: state.colour,
                    shadow: state.shadow,
                    advance: advance.units,
                    draw_index: drawn,
                    dropped: false,
                });
                current.width += advance.units;
                current.glyph_count += 1;
                pen[0] += advance.units;
                drawn += 1;
                started = true;
            }

            (0x0A, _) => {
                flush!();
                pen[0] = line_start;
                pen[1] += line_height(state.dimensions);
                current.x = pen[0];
                current.y = pen[1];
            }
            (0x02, 0x20) => {
                if let Some(word) = read_word(token, 2) {
                    state.colour = word;
                }
            }
            (0x02, 0x21) => {
                if let Some(word) = read_word(token, 2) {
                    state.shadow = word;
                }
            }

            (0x03, _) => {
                if let (Some(width), Some(height)) = (token.half(2), token.half(4)) {
                    state.dimensions = if subcode & 1 == 0 {
                        Dimensions { width, height }
                    } else {
                        Dimensions {
                            width: scale_dimension(state.dimensions.width, width),
                            height: scale_dimension(state.dimensions.height, height),
                        }
                    };
                    if current.glyph_count == 0 {
                        current.dimensions = state.dimensions;
                    }
                }
            }

            (0x04, _) => {
                if current.glyph_count > 0 {
                    flush!();
                }
                let (Some(x), Some(y)) = (token.signed_half(2), token.signed_half(4)) else {
                    continue;
                };
                let (x, y) = (i32::from(x), i32::from(y));
                if subcode & 1 == 0 {
                    pen = [x, y];
                    line_start = x;
                } else {
                    pen = [pen[0] + x, pen[1] + y];
                    line_start += x;
                }
                current.authored_x = Some(pen[0]);
                current.authored_y = Some(pen[1]);
                current.x = pen[0];
                current.y = pen[1];
                current.dimensions = state.dimensions;
            }
            (0x05, _) => state.font_page = (subcode & 0x0F) % 3,
            (0x07, 0x10) => {
                if let Some(speed) = token.half(2) {
                    state.speed = u32::from(speed);
                }
            }

            (0x09, subcode) if subcode & 1 == 0 => {
                let Some(mask) = token.half(2) else { continue };
                if let Some((_, outer)) = saved.take() {
                    extent[0] = extent[0].max(outer.x + outer.width);
                    if outer.glyph_count > 0 || outer.authored_x.is_some() {
                        lines.push(outer);
                    }
                }
                let outer = std::mem::replace(&mut current, new_line(pen, state.dimensions, true));
                saved = Some((SavedTextState::new(mask, state, pen), outer));
            }
            (0x09, _) => {
                let Some(mask) = token.half(2) else { continue };
                if let Some((saved_state, outer)) = saved.take() {
                    let done = std::mem::replace(&mut current, outer);
                    if done.glyph_count > 0 || done.authored_x.is_some() {
                        extent[0] = extent[0].max(done.x + done.width);
                        lines.push(done);
                    }
                    saved_state.restore_style(mask, &mut state);
                    saved_state.restore_pen(mask, &mut pen);
                    current.ruby = false;
                    if current.glyph_count == 0 {
                        current.dimensions = state.dimensions;
                    }
                }
            }
            _ => {}
        }
    }
    flush!();
    if let Some((_, outer)) = saved.take() {
        if outer.glyph_count > 0 || outer.authored_x.is_some() {
            extent[0] = extent[0].max(outer.x + outer.width);
            lines.push(outer);
        }
    }
    lines.retain(|line| line.glyph_count > 0);
    // `CTextMessage::PutText` (JPN 0x002B8EC8, ENG 0x002B8F4C) writes
    // `extent_y = pen_y + line_height` at end of text, so blank `0x0A` lines
    // and vertical `0x04` shifts contribute directly to the measured height.
    extent[1] = (pen[1] - origin[1] + line_height(state.dimensions)).max(0);
    if !started {
        extent[0] = 0;
    }
    LaidPage {
        lines,
        extent,
        drawn,
        style: state,
    }
}

fn new_line(pen: [i32; 2], dimensions: Dimensions, ruby: bool) -> Line {
    Line {
        authored_x: None,
        authored_y: None,
        x: pen[0],
        y: pen[1],
        width: 0,
        glyph_count: 0,
        dimensions,
        ruby,
        unmapped: Vec::new(),
        glyphs: Vec::new(),
    }
}

fn scale_dimension(live: u16, record: u16) -> u16 {
    ((u32::from(live) * u32::from(record)) >> 12) as u16
}

fn read_word(token: &Token<'_>, at: usize) -> Option<u32> {
    let bytes = token.raw.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
