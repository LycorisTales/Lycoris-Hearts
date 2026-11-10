use crate::overlay::{
    self, ColourScale, OverlayItem, OverlayKind, PlaneRect, Space, TextureKey, TextureRef,
};
use lycoris_engine::message::layout::{DrawKind, LaidPage, PlacedGlyph};
use lycoris_formats::font::{self, GlyphSlot, TILE_HEIGHT, TILE_WIDTH};
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ---------------------------------------------------------------- atlases --

/// Where one font page's tiles live in an uploaded atlas.
///
/// `first` is the tile index the atlas's cell 0 holds, so a partial upload —
/// the only kind that fits a page of 304 tiles into a bounded texture — still
/// addresses correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageAtlas {
    pub page: u8,
    pub half: u8,

    pub bank: usize,
    pub key: TextureKey,
    pub columns: u32,
    pub rows: u32,
    pub first: usize,
}

impl PageAtlas {
    /// The atlas dimensions [`overlay::font_page_atlas`] produces for it.
    #[must_use]
    pub fn dimensions(&self) -> [u32; 2] {
        [
            self.columns * TILE_WIDTH as u32,
            self.rows * TILE_HEIGHT as u32,
        ]
    }
    fn uv(&self, index: usize) -> io::Result<[f32; 4]> {
        let cell = index
            .checked_sub(self.first)
            .ok_or_else(|| invalid(format!("tile {index} is before atlas cell 0")))?;
        let cell = u32::try_from(cell).map_err(|_| invalid("atlas cell index overflows"))?;
        overlay::atlas_uv(cell, self.columns, self.rows)
    }
}

/// The atlases a frame has uploaded, in the order they were declared. The
/// lookup is a linear scan of a handful of entries, never a hash order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtlasSet {
    pages: Vec<PageAtlas>,
}

impl AtlasSet {
    #[must_use]
    pub fn new(pages: Vec<PageAtlas>) -> Self {
        Self { pages }
    }
    pub fn push(&mut self, atlas: PageAtlas) {
        self.pages.push(atlas);
    }
    #[must_use]
    pub fn pages(&self) -> &[PageAtlas] {
        &self.pages
    }
    /// The atlas holding `slot` in [`font::DIALOGUE_BANK`], or `None` when this
    /// frame did not upload it.
    #[must_use]
    pub fn find(&self, slot: GlyphSlot) -> Option<&PageAtlas> {
        self.find_in_bank(slot, font::DIALOGUE_BANK)
    }

    #[must_use]
    pub fn find_in_bank(&self, slot: GlyphSlot, bank: usize) -> Option<&PageAtlas> {
        let bank = font::glyph_clut_bank(slot, bank);
        self.pages.iter().find(|atlas| {
            atlas.page == slot.page
                && atlas.half == slot.half
                && atlas.bank == bank
                && slot.index >= atlas.first
                && slot.index < atlas.first + (atlas.columns as usize * atlas.rows as usize)
        })
    }
}

// ------------------------------------------------------------ glyph quads --

/// One placed glyph, resolved to a tile and a UV window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphQuad {
    pub rect: PlaneRect,

    pub slot: GlyphSlot,
    /// The glyph id, as the stream carries it.
    pub word: u16,
    /// `_MES_DATA+0x00`, the sprite's vertex colour on the MODULATE 128 scale.
    pub colour: u32,
    /// `_MES_DATA+0x04` at this glyph, the shadow sprite's vertex colour.
    pub shadow: u32,
    /// `_MES_DATA+0x0C` at this glyph.
    pub font_page: u8,
    pub texture: TextureRef,
    /// The page's drawn-token index, so a caller can key a cache on the reveal.
    pub draw_index: usize,
}

#[must_use]
pub fn glyph_rect(placed: &PlacedGlyph) -> PlaneRect {
    let [width, height] = placed.dimensions.box_size();
    PlaneRect {
        x: placed.x,
        y: placed.y - height,
        width,
        height,
    }
}

pub fn page_quads(
    page: &LaidPage,
    atlases: &AtlasSet,
    revealed: usize,
    missing: &mut Vec<(u16, Option<GlyphSlot>)>,
) -> io::Result<Vec<GlyphQuad>> {
    page_quads_in_bank(page, atlases, revealed, font::DIALOGUE_BANK, missing)
}

pub fn page_quads_in_bank(
    page: &LaidPage,
    atlases: &AtlasSet,
    revealed: usize,
    bank: usize,
    missing: &mut Vec<(u16, Option<GlyphSlot>)>,
) -> io::Result<Vec<GlyphQuad>> {
    let mut out = Vec::new();
    for placed in page.revealed_glyphs(revealed) {
        if placed.kind != DrawKind::Glyph {
            continue;
        }
        let Some(slot) = font::glyph_page_slot(placed.word, placed.font_page) else {
            missing.push((placed.word, None));
            continue;
        };
        let Some(atlas) = atlases.find_in_bank(slot, bank) else {
            missing.push((placed.word, Some(slot)));
            continue;
        };
        let uv = atlas.uv(slot.index)?;
        out.try_reserve(1).map_err(io::Error::other)?;
        out.push(GlyphQuad {
            rect: glyph_rect(placed),
            slot,
            word: placed.word,
            colour: placed.colour,
            shadow: placed.shadow,
            font_page: placed.font_page,
            texture: TextureRef { key: atlas.key, uv },
            draw_index: placed.draw_index,
        });
    }
    Ok(out)
}

impl GlyphQuad {
    /// `PutText`'s shadow sprite for this glyph, when it draws one.
    ///
    /// The pass is gated on `[mes+0x04] != 0`, the shadow helper `[mes+0x3C]`
    /// that `TextOut` creates beside the text's own (USA 0x002B9B18) and
    /// `[mes+0x0C] != 0` (0x002B96E0-0x002B96FC). Its sprite is the same tile,
    /// box and blend at `x + 3`, `y + 3` (0x002B9708/0x002B971C), one priority
    /// behind (`[mes+0x08] + 1`, 0x002B9724-0x002B9730), in `[mes+0x04]`
    /// (0x002B9734), created just before the glyph's own (0x002B9740).
    #[must_use]
    pub fn shadow_rect(&self) -> Option<PlaneRect> {
        (self.shadow != 0 && self.font_page != 0).then_some(PlaneRect {
            x: self.rect.x + SHADOW_OFFSET[0],
            y: self.rect.y + SHADOW_OFFSET[1],
            ..self.rect
        })
    }
}

/// `PutText`'s shadow sprite offset, `x + 3` and `y + 3` (USA 0x002B9708,
/// 0x002B971C).
pub const SHADOW_OFFSET: [i32; 2] = [3, 3];

/// The glyph quads as overlay items, at `priority::DIALOGUE_TEXT`.
///
/// `first_sequence` is the creation index of the first item; the caller keeps
/// the counter because the frame's other producers share it.
#[must_use]
pub fn glyph_items(quads: &[GlyphQuad], first_sequence: u32) -> Vec<OverlayItem> {
    quads
        .iter()
        .enumerate()
        .map(|(index, quad)| {
            overlay::glyph_quad(
                quad.rect,
                quad.colour,
                quad.texture,
                first_sequence + index as u32,
            )
        })
        .collect()
}

// ----------------------------------------------------------- talk  cursor --

pub const TALK_CURSOR_ORIGIN: [i32; 2] = [300, 220];

pub const TALK_CURSOR_ANCHOR: [i32; 2] = [12, 12];

pub const TALK_CURSOR_SIZE: [i32; 2] = [24, 24];

pub const TALK_CURSOR_TEXEL: [u32; 2] = [472, 128];

pub const TALK_CURSOR_COLOUR: u32 = 0x8080_8080;
/// PAF file slot 3 alias 2: `duration 30`, loop for ever (`seq+0x34 = -1`).
pub const TALK_CURSOR_CYCLE: f32 = 30.0;

pub const TALK_CURSOR_KEYFRAMES: [(f32, i32); 7] = [
    (0.0, 0),
    (5.0, -2),
    (10.0, -4),
    (15.0, -6),
    (20.0, -8),
    (25.0, -10),
    (29.0, -12),
];

/// The bob offset at a sequence clock, wrapping at 30 frames.
#[must_use]
pub fn talk_cursor_offset(clock: f32) -> i32 {
    if !clock.is_finite() {
        return 0;
    }
    let phase = clock.rem_euclid(TALK_CURSOR_CYCLE);
    let mut offset = 0;
    for (timestamp, y) in TALK_CURSOR_KEYFRAMES {
        if phase >= timestamp {
            offset = y;
        }
    }
    offset
}

/// The advance indicator's quad at a sequence clock.
///
/// `500_13_jacksreadyatlast.p2s` reads the live sprite as x 300, y 208,
/// origin (12, 12), 24x24, which is offset `-12` — the top of the bob — and
/// the predicted rectangle at offset 0 is plane x 288..312, y 208..232, i.e.
/// 640x480 pixels x 608..632, y 448..472.
#[must_use]
pub fn talk_cursor_rect(clock: f32) -> PlaneRect {
    PlaneRect {
        x: TALK_CURSOR_ORIGIN[0] - TALK_CURSOR_ANCHOR[0],
        y: TALK_CURSOR_ORIGIN[1] + talk_cursor_offset(clock) - TALK_CURSOR_ANCHOR[1],
        width: TALK_CURSOR_SIZE[0],
        height: TALK_CURSOR_SIZE[1],
    }
}

/// The talk cursor as an overlay item, at `priority::TALK_CURSOR` (50).
///
/// `texture` is the caller's 2-D page 0 upload; the UV window is
/// `TALK_CURSOR_TEXEL`..`+24` in that page's own texel space, which the caller
/// normalises because only it knows the upload's size.
#[must_use]
pub fn talk_cursor_item(clock: f32, texture: TextureRef, sequence: u32) -> OverlayItem {
    OverlayItem {
        reach: crate::overlay::Reach::Layout,
        helper_priority: None,
        kind: OverlayKind::Quad,
        priority: overlay::priority::TALK_CURSOR,
        sequence,
        space: Space::Plane,
        rect: {
            let rect = talk_cursor_rect(clock);
            [
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            ]
        },
        corners: [TALK_CURSOR_COLOUR; 4],
        texture: Some(texture),
        alpha: overlay::fade_alpha(),
        blend: crate::blend::BlendMode::Alpha,
        scale: ColourScale::Modulate128,
        note: None,
    }
}

/// The UV window for the cursor tile inside a page-0 upload of `dimensions`.
pub fn talk_cursor_uv(dimensions: [u32; 2]) -> io::Result<[f32; 4]> {
    let [width, height] = dimensions;
    if width == 0 || height == 0 {
        return Err(invalid("2-D page 0 upload has a zero dimension"));
    }
    let [u, v] = TALK_CURSOR_TEXEL;
    let (w, h) = (TALK_CURSOR_SIZE[0] as u32, TALK_CURSOR_SIZE[1] as u32);
    if u + w > width || v + h > height {
        return Err(invalid(format!(
            "the talk cursor tile at ({u}, {v}) 24x24 is outside a {width}x{height} page"
        )));
    }
    Ok([
        u as f32 / width as f32,
        v as f32 / height as f32,
        (u + w) as f32 / width as f32,
        (v + h) as f32 / height as f32,
    ])
}

// ---------------------------------------------------------------- the pass --

/// What a frame contributes to the dialogue group besides its glyphs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DialogueFurniture {
    pub message_box: Option<(PlaneRect, u32, Option<TextureRef>)>,

    pub portrait: Option<(PlaneRect, u32, TextureRef)>,

    pub talk_cursor: Option<(f32, TextureRef)>,
}

/// Assemble the dialogue group in the engine's submission order.
///
/// Items are created box, portrait, glyphs, cursor and then sorted by
/// [`overlay::submission_order`], so within priority 50 the cursor's higher
/// creation index puts it last — on top of the text, which is what the console
/// shows.
pub fn dialogue_items(
    quads: &[GlyphQuad],
    furniture: &DialogueFurniture,
    first_sequence: u32,
) -> Vec<OverlayItem> {
    let mut items = Vec::new();
    let mut sequence = first_sequence;
    if let Some((rect, colour, texture)) = furniture.message_box {
        items.push(overlay::message_box(rect, [colour; 4], texture, sequence));
        sequence += 1;
    }
    if let Some((rect, colour, texture)) = furniture.portrait {
        items.push(overlay::portrait_quad(rect, [colour; 4], texture, sequence));
        sequence += 1;
    }
    items.extend(glyph_items(quads, sequence));
    sequence += quads.len() as u32;
    if let Some((clock, texture)) = furniture.talk_cursor {
        items.push(talk_cursor_item(clock, texture, sequence));
    }
    overlay::submission_order(&mut items);
    items
}
