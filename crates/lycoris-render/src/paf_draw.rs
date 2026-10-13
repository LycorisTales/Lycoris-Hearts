use crate::overlay::{OverlayItem, TextureKey, TextureRef};
use crate::sprites;
use lycoris_formats::paf;
use std::io;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// An uploaded 2-D texture page, as a sequence's sprites address it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRef {
    pub key: TextureKey,
    /// The decoded page's size in texels, for
    /// [`crate::sprites::page_uv`].
    pub dimensions: [u32; 2],
}

/// One sequence, ready to draw.
#[derive(Debug, Clone, Copy)]
pub struct SequenceDraw<'a> {
    pub paf: &'a paf::Paf,

    pub clock: f32,

    pub offset: [i16; 2],
    /// The `prim+0x0C` the caller seeded before the first frame ran.
    pub seed: u32,

    pub priority: u16,

    pub colour: Option<u32>,

    pub scale: Option<f32>,

    pub translate: [i16; 2],
}

impl<'a> SequenceDraw<'a> {
    #[must_use]
    pub fn phase(&self) -> f32 {
        let duration = f32::from(self.paf.duration);
        if duration > 0.0 && self.clock.is_finite() {
            self.clock.rem_euclid(duration)
        } else {
            0.0
        }
    }
}

/// What one sequence contributed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SequenceItems {
    pub items: Vec<OverlayItem>,
    /// Primitives the seed left hidden (`prim+0x0C` bit 31), which is how a
    /// sequence keeps a sprite off screen between frames.
    pub hidden: usize,

    pub empty: usize,
    /// Primitives placed with no page, because the caller had none.
    pub untextured: usize,

    pub scratch_records: usize,
    pub notes: Vec<String>,
}

/// Every drawable primitive of one sequence, in pool order.
///
/// `first_sequence` is the overlay's own submission counter: items are handed
/// back with consecutive sequence numbers from it, so a caller composing
/// several sequences keeps the engine's submission order by handing the next
/// call the number it stopped at.
pub fn sequence_items(
    draw: &SequenceDraw<'_>,
    page: Option<PageRef>,
    first_sequence: u32,
) -> io::Result<SequenceItems> {
    sequence_items_with(draw, page, first_sequence, &[])
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PrimitiveOverride {
    /// Drop the primitive entirely.
    pub hide: bool,
    /// Force `prim+0x0C` bit 31 — [`lycoris_formats::paf::ATTRIBUTE_HIDDEN`],
    /// the `XYZ3` rewrite — **clear**, whatever the frame authored.
    pub show: bool,
    /// `prim+0x24`/`prim+0x28`, per axis.
    pub scale: Option<[f32; 2]>,
    /// Owner-written sprite width/height; also bounds the source texel span.
    pub size: Option<[u16; 2]>,

    pub corner_colours: Option<[u32; 4]>,
    /// Added to `prim+0x14`/`prim+0x16` after the sequence's own offset.
    pub translate: [i16; 2],
    /// Added to `prim+0x18`, the source `U0` — which slides the sampling
    /// window along the 2-D page without changing its size.
    pub source_u_shift: i16,
    /// Owner-written source `U0`/`V0` (`prim+0x18`/`+0x1A`), e.g.
    /// `CCampObject::SetQueerIcon` 0x3256C0. Applied before the U shift.
    pub source_uv: Option<[u16; 2]>,

    pub page: Option<PageRef>,

    pub angle: Option<f32>,
}

/// [`sequence_items`] with a per-pool-slot override table. Slots past the
/// table's end take [`PrimitiveOverride::default`], which changes nothing.
pub fn sequence_items_with(
    draw: &SequenceDraw<'_>,
    page: Option<PageRef>,
    first_sequence: u32,
    overrides: &[PrimitiveOverride],
) -> io::Result<SequenceItems> {
    let mut out = SequenceItems::default();
    let phase = draw.phase();
    let evaluated = draw.paf.evaluate(phase, draw.offset);
    out.scratch_records = evaluated.scratch_records;
    let mut next = first_sequence;
    for (slot, primitive) in evaluated.primitives.iter().enumerate() {
        let over = overrides.get(slot).copied().unwrap_or_default();
        if over.hide {
            out.hidden += 1;
            continue;
        }
        if !over.show && primitive.hidden(draw.seed) {
            out.hidden += 1;
            continue;
        }
        let mut primitive = *primitive;
        if over.show {
            primitive.masked_word &= !paf::ATTRIBUTE_HIDDEN;
            primitive.attribute_mask |= paf::ATTRIBUTE_HIDDEN;
        }
        if let Some(scale) = over.scale {
            primitive.scale = Some(scale);
        }
        if let Some(size) = over.size {
            primitive.size = Some(size);
        }
        if let Some(colours) = over.corner_colours {
            primitive.colours = Some(colours);
        }
        if let Some(angle) = over.angle {
            primitive.angle = Some(angle);
        }
        if over.translate != [0, 0]
            && let Some(position) = primitive.position
        {
            primitive.position = Some([
                position[0].wrapping_add(over.translate[0]),
                position[1].wrapping_add(over.translate[1]),
            ]);
        }
        if let Some(uv) = over.source_uv {
            primitive.source_uv = Some(uv);
        }
        if over.source_u_shift != 0
            && let Some(uv) = primitive.source_uv
        {
            primitive.source_uv = Some([uv[0].wrapping_add_signed(over.source_u_shift), uv[1]]);
        }
        // The owner's overrides, applied where the console applies them: the
        // sprite object, after the frame wrote it.
        if let Some(colour) = draw.colour {
            primitive.colours = Some([colour; 4]);
        }
        if let Some(scale) = draw.scale {
            primitive.scale = Some([scale, scale]);
        }
        if draw.translate != [0, 0]
            && let Some(position) = primitive.position
        {
            primitive.position = Some([
                position[0].wrapping_add(draw.translate[0]),
                position[1].wrapping_add(draw.translate[1]),
            ]);
        }
        let (Some(source_uv), Some(size)) = (primitive.source_uv, primitive.size) else {
            out.empty += 1;
            continue;
        };
        if size[0] == 0 || size[1] == 0 {
            out.empty += 1;
            continue;
        }
        let texture = match over.page.or(page) {
            Some(page) => {
                let uv = sprites::page_uv(source_uv, size, page.dimensions)?;
                Some(TextureRef { key: page.key, uv })
            }
            None => {
                out.untextured += 1;
                None
            }
        };
        let Some(item) = sprites::paf_item(&primitive, draw.seed, texture, draw.priority, next)?
        else {
            out.empty += 1;
            continue;
        };
        out.items.push(item);
        next = next
            .checked_add(1)
            .ok_or_else(|| invalid("overlay sequence counter overflowed".to_owned()))?;
    }
    Ok(out)
}

/// The next submission number after `items`.
#[must_use]
pub fn next_sequence(first: u32, items: &SequenceItems) -> u32 {
    first.saturating_add(u32::try_from(items.items.len()).unwrap_or(u32::MAX))
}

#[cfg(test)]
#[path = "../tests/unit/paf_draw/tests.rs"]
mod tests;
