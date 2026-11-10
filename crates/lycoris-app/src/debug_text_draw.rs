use lycoris_engine::debug_text::{DebugTextLine, DebugTextState, OUTPUT_FONT_PAGE};
use lycoris_formats::font::{self, Font};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, PlaneRect},
    text_layout::AtlasSet,
    view::DisplayMode,
};
use std::io;

/// The first `overlay::TextureKey::id` this module claims for its glyph
/// atlases. Clear of [`crate::live_message::ATLAS_FIRST_KEY`] (`0x0100`),
/// `PAGE_FIRST_KEY` (`0x0200`) and `OBI_TEXTURE_KEY` (`0x0300`).
pub const DEBUG_TEXT_FIRST_KEY: u64 = 0x0400;

/// Sequence numbers for the debug text's quads, above every message
/// producer's, so the creation-index tie-break inside one priority is stable.
pub const DEBUG_TEXT_FIRST_SEQUENCE: u32 = 8192;

/// Glyph quads one picture may draw for the debug block, so a runaway state
/// cannot fill the overlay pass.
pub const MAX_DEBUG_GLYPHS: usize = 4096;

/// What one picture's debug text drew.
#[derive(Debug, Default)]
pub struct DebugTextOverlay {
    pub items: Vec<OverlayItem>,
    pub images: Vec<OverlayImage>,
    /// Glyph quads produced.
    pub glyphs: usize,
    /// Lines the state held.
    pub lines: usize,

    pub spaces: usize,
    pub diagnostics: Vec<String>,
}

impl DebugTextOverlay {
    /// One line for a capture's report: what the debug block put on screen.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} line(s), {} glyph quad(s), {} space record(s)",
            self.lines, self.glyphs, self.spaces
        )
    }
}

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

enum Converted {
    Glyph(font::GlyphSlot),

    Space,
    /// A single byte below `0x81`: `SetError(712)`.
    Error(u16),
}

fn convert(font: &Font, code: u16) -> Converted {
    if code < 0x81 {
        return Converted::Error(code);
    }
    if code == font::SJIS_IDEOGRAPHIC_SPACE {
        return Converted::Space;
    }
    match font
        .glyph_for_shift_jis(code)
        .and_then(|word| font::glyph_page_slot(word, OUTPUT_FONT_PAGE))
    {
        Some(slot) => Converted::Glyph(slot),

        None => Converted::Space,
    }
}

struct Placed {
    slot: font::GlyphSlot,
    rect: PlaneRect,
    colour: u32,
    priority: u16,
}

fn place_line(
    font: &Font,
    line: &DebugTextLine,
    out: &mut Vec<Placed>,
    report: &mut DebugTextOverlay,
) {
    let dimension = lycoris_engine::debug_text::OUTPUT_GLYPH_DIMENSION;
    let box_width = i32::try_from(font::glyph_box([dimension, dimension])[0]).unwrap_or(0);
    let box_height = i32::try_from(font::glyph_box([dimension, dimension])[1]).unwrap_or(0);
    let priority = u16::try_from(line.priority).unwrap_or(u16::MAX);
    let mut pen = i32::from(line.x);
    // Draw indices as `TextPool::text_out_sjis` counts them: glyphs and
    // spaces. A glyph the shared pool found no cell for has no sprite and
    // the pen moves one glyph box (PutText USA2B9408 -> 2B9850..2B9860).
    let mut draw = 0u16;
    for &code in &line.codes {
        match convert(font, code) {
            Converted::Glyph(slot) => {
                let index = draw;
                draw = draw.wrapping_add(1);
                if line.dropped_glyphs.contains(&index) {
                    pen += box_width;
                    continue;
                }
                if out.len() >= MAX_DEBUG_GLYPHS {
                    return;
                }
                out.push(Placed {
                    slot,
                    rect: PlaneRect {
                        x: pen,
                        y: i32::from(line.y) - box_height,
                        width: box_width,
                        height: box_height,
                    },
                    colour: line.colour,
                    priority,
                });
                pen += i32::try_from(font.advance(dimension, slot.page, slot.half, slot.index))
                    .unwrap_or(box_width);
            }
            Converted::Space => {
                draw = draw.wrapping_add(1);
                report.spaces += 1;

                pen += box_width;
            }
            Converted::Error(code) => {
                let message = format!(
                    "[overlay.debug-text-byte] Shift JIS text conversion has no arm for the single byte {code:#04x}: only a lead byte at or above 0x81 and the pair 0A 0A are written, and everything else reaches error(712); the byte is reported and no glyph is substituted"
                );
                if !report.diagnostics.contains(&message) {
                    report.diagnostics.push(message);
                }
            }
        }
    }
}

pub fn compose_debug_text(
    font: &Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    state: &DebugTextState,
    first_sequence: u32,
    mode: DisplayMode,
) -> io::Result<DebugTextOverlay> {
    let mut report = DebugTextOverlay {
        lines: state.lines().len(),
        ..DebugTextOverlay::default()
    };
    if state.lines().is_empty() {
        return Ok(report);
    }
    let mut placed = Vec::new();
    for line in state.lines() {
        place_line(font, line, &mut placed, &mut report);
    }
    if placed.is_empty() {
        return Ok(report);
    }

    let mut slots: Vec<crate::live_message::BankedSlot> = Vec::new();
    for entry in &placed {
        let banked = crate::live_message::BankedSlot {
            slot: entry.slot,
            bank: font::glyph_clut_bank(entry.slot, font::DIALOGUE_BANK),
        };
        if !slots.contains(&banked) {
            slots.push(banked);
        }
    }
    let (atlases, images): (AtlasSet, Vec<OverlayImage>) =
        crate::live_message::build_atlases(font, None, &slots, DEBUG_TEXT_FIRST_KEY, raster)?;
    let squeezed = mode.overlay_horizontal_scale() != 1.0;
    for (index, entry) in placed.iter().enumerate() {
        let Some(atlas) = atlases.find_in_bank(entry.slot, font::DIALOGUE_BANK) else {
            let message = format!(
                "[overlay.debug-text-page] font page {} half {} was not uploaded for the debug \
                 block's text; the glyph is reported rather than substituted",
                entry.slot.page, entry.slot.half
            );
            if !report.diagnostics.contains(&message) {
                report.diagnostics.push(message);
            }
            continue;
        };
        let cell = entry
            .slot
            .index
            .checked_sub(atlas.first)
            .ok_or_else(|| other("a debug-text tile is before its atlas cell 0"))?;
        let uv = overlay::atlas_uv(
            u32::try_from(cell).map_err(|_| other("debug-text atlas cell index overflows"))?,
            atlas.columns,
            atlas.rows,
        )?;
        let mut item = overlay::glyph_quad_at(
            entry.rect,
            entry.colour,
            overlay::TextureRef { key: atlas.key, uv },
            entry.priority,
            first_sequence + index as u32,
        );
        if squeezed && item.space == overlay::Space::Plane {
            item.rect = lycoris_render::view::overlay_wide_plane_rect(mode, item.rect);
        }
        report.items.push(item);
        report.glyphs += 1;
    }
    report.images = images;
    Ok(report)
}
