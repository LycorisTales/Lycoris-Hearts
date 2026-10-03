use super::{AtlasRequest, CellFormat, CellSource};
use crate::overlay::OverlayImage;
use lycoris_formats::font::{BANK_ENTRIES, Clut, TILE_BYTES, TilePage};
use std::{
    collections::VecDeque,
    mem::{size_of, size_of_val},
};

/// Retained atlas pixels and source data, independently of the GPU texture budget.
const MAX_ATLAS_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct AtlasInputs {
    page: u8,
    half: u8,
    bank: usize,
    first: usize,
    count: usize,
    columns: u32,
    cell_scale: [u32; 2],
    format: CellFormat,
    palette: Option<[[u8; 4]; BANK_ENTRIES]>,
}

impl AtlasInputs {
    fn new(tiles: &TilePage, clut: &Clut, request: &AtlasRequest) -> Self {
        Self {
            page: tiles.page,
            half: tiles.half,
            bank: request.bank,
            first: request.first,
            count: request.count,
            columns: request.columns,
            cell_scale: request.cell_scale,
            format: request.format,
            palette: clut
                .bank(request.bank)
                .and_then(|bank| bank.try_into().ok()),
        }
    }
}

struct CachedAtlas {
    inputs: AtlasInputs,
    tiles: Vec<u8>,
    image: OverlayImage,
    sources: Vec<CellSource>,
    bytes: usize,
}

/// One font owns these entries: replacing its face or fit drops the cache.
/// Caller texture handles are publication metadata, not pixel identity.
pub(super) struct AtlasCache {
    entries: VecDeque<CachedAtlas>,
    retained_bytes: usize,
    byte_limit: usize,
}

impl Default for AtlasCache {
    fn default() -> Self {
        Self::with_byte_limit(MAX_ATLAS_BYTES)
    }
}

impl AtlasCache {
    fn with_byte_limit(byte_limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            retained_bytes: 0,
            byte_limit,
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.retained_bytes = 0;
    }

    pub(super) fn get(
        &mut self,
        tiles: &TilePage,
        clut: &Clut,
        request: &AtlasRequest,
    ) -> Option<(OverlayImage, Vec<CellSource>)> {
        let inputs = AtlasInputs::new(tiles, clut, request);
        let end = request.first.checked_add(request.count)?;
        let index = self.entries.iter().position(|entry| {
            entry.inputs == inputs
                && entry
                    .tiles
                    .chunks_exact(TILE_BYTES)
                    .zip(request.first..end)
                    .all(|(bytes, index)| tiles.tile(index) == Some(bytes))
        })?;
        let entry = self.entries.remove(index)?;
        let mut image = entry.image.clone();
        image.key = request.key;
        let sources = entry.sources.clone();
        self.entries.push_back(entry);
        Some((image, sources))
    }

    pub(super) fn insert(
        &mut self,
        tiles: &TilePage,
        clut: &Clut,
        request: &AtlasRequest,
        image: &OverlayImage,
        sources: &[CellSource],
    ) {
        let Some(end) = request.first.checked_add(request.count) else {
            return;
        };
        let Some(tile_bytes) = request.count.checked_mul(TILE_BYTES) else {
            return;
        };
        let bytes = image
            .pixels
            .len()
            .saturating_mul(size_of::<[u8; 4]>())
            .saturating_add(tile_bytes)
            .saturating_add(size_of_val(sources))
            .saturating_add(image.sdf.as_ref().map_or(0, |sdf| sdf.field.len()))
            .saturating_add(size_of::<CachedAtlas>())
            .saturating_add(2 * size_of::<usize>());
        // Large user-selected scales still render normally; they do not
        // evict the useful working set for an atlas we cannot retain.
        if bytes > self.byte_limit {
            return;
        }
        let mut source = Vec::new();
        if source.try_reserve_exact(tile_bytes).is_err() {
            return;
        }
        for index in request.first..end {
            let Some(bytes) = tiles.tile(index) else {
                return;
            };
            source.extend_from_slice(bytes);
        }
        while self.retained_bytes.saturating_add(bytes) > self.byte_limit {
            let Some(oldest) = self.entries.pop_front() else {
                break;
            };
            self.retained_bytes -= oldest.bytes;
        }
        self.entries.push_back(CachedAtlas {
            inputs: AtlasInputs::new(tiles, clut, request),
            tiles: source,
            image: image.clone(),
            sources: sources.to_vec(),
            bytes,
        });
        self.retained_bytes += bytes;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/font_glyphs/atlas_cache.rs"]
mod tests;
