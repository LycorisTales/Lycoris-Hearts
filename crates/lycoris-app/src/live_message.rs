use lycoris_engine::message::{
    Dimensions, LaidPage, MessagePacket, PageStyle, SpacingTable,
    live::{self, EeMemory, LiveMessageState, LiveSprite, LiveSpriteG},
    tokens::{Token, TokenKind, walk_tokens},
};
use lycoris_formats::{
    font::{self, Font, GlyphSlot},
    paf,
};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey},
    text_layout::{self, AtlasSet, PageAtlas},
};
use std::io;

fn other(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// `MessagePacket::parse`'s token budget for one live packet.
pub const MAX_TOKENS: usize = 4096;
/// Cells per atlas row. The atlas is exactly `columns*32 x rows*32`, so every
/// UV lands on a texel edge (`overlay::font_page_atlas`).
pub const ATLAS_COLUMNS: u32 = 16;
/// Tiles one atlas may cover. A dialogue page spans a contiguous id run of a
/// few dozen cells; this is the refusal point, not a target.
pub const MAX_ATLAS_TILES: usize = 1024;

pub const NAME_TEXT_X_OFFSET: i32 = 20;

fn name_text_geometry(build: lycoris_core::GameBuild) -> (Dimensions, i32) {
    match build {
        lycoris_core::GameBuild::Japan => (Dimensions::DIALOGUE_JAPANESE, -2),
        _ => (Dimensions::DIALOGUE_2005, -6),
    }
}

pub const NAME_TEXT_PRIORITY: u16 = 95;

pub const NAME_TEXT_FONT_PAGE: u8 = 1;
/// The first `TextureKey::id` this module claims for its glyph atlases. The
/// savestate-comparison path uploads nothing else, so the band only has to be
/// stable within one frame.
pub const ATLAS_FIRST_KEY: u64 = 0x0100;

pub const MAX_PRIM_ANIMS: usize = 256;

// ------------------------------------------------------- the optional font --

pub struct GlyphRaster<'a> {
    /// Behind a mutex because the rasterised-cell cache is a mutation and
    /// `OverlayAssets` is shared with the presenter through an `Arc`.
    pub font: &'a std::sync::Mutex<lycoris_render::font_glyphs::GlyphFont>,
    /// Texels per cell unit, `[across, down]`.
    pub cell_scale: [u32; 2],
    /// What an outline cell holds. `SignedDistance` is the option's own path:
    /// the cell stores the signed distance to the fill's edge and
    /// `overlay_pass.wgsl` reconstructs the fill, the ring and their
    /// antialiasing per pixel. `Colour` is the box-filtered raster, kept
    /// because it is the picture the cell-geometry law was measured on and the
    /// one the tests compare against.
    pub format: lycoris_render::font_glyphs::CellFormat,
}

impl GlyphRaster<'_> {
    /// Folded into the atlas revision so a mode, cut, supersample **or cell
    /// format** change is a different texture rather than a stale cache hit.
    /// Never zero, and never mixed in at all in `GameGlyphs`, whose revision is
    /// unchanged.
    #[must_use]
    pub fn revision_tag(&self) -> u64 {
        let cut = self
            .font
            .lock()
            .ok()
            .and_then(|font| font.cut())
            .map_or(0u64, |cut| cut as u64 + 1);
        let format = match self.format {
            lycoris_render::font_glyphs::CellFormat::Colour => 0u64,
            lycoris_render::font_glyphs::CellFormat::SignedDistance => 1,
        };
        0x5445_4B54_4F4E_0000u64
            ^ (u64::from(self.cell_scale[0]) << 8)
            ^ (u64::from(self.cell_scale[1]) << 16)
            ^ (cut << 24)
            ^ (format << 32)
    }
}

/// What a session asked its message text to be drawn from.
#[derive(Debug, Clone, Default)]
pub struct MessageFontRequest {
    pub mode: lycoris_render::font_glyphs::MessageFont,
    /// Which cut of the family. `None` takes
    /// [`lycoris_render::font_glyphs::DEFAULT_CUT`], the one the fit against
    /// `0026` picked, whenever it is present.
    pub cut: Option<lycoris_render::font_glyphs::TektonCut>,
    /// A file the user named. When absent, the family is looked for in the
    /// inventory and the system font directories.
    pub path: Option<std::path::PathBuf>,

    pub cell_scale: u32,
}

pub const NAME_PLATE_SPRITE_OFFSET: u32 = 0x18;

pub const NAME_PLATE_TEXTURE_PAGE: [u32; 4] = [1, 0, 1, 36];

pub const NAME_PLATE_TEXTURE_SLOT: u16 = 1;

pub const SPRITE_PRIMITIVE_OFFSET: u32 = 0x08;

pub const SPRITE_PRIM_TEXTURED_BLENDED: u64 = 0x0000_035C;

pub const SPRITE_VERTEX_STRIDE: u32 = 0x18;
/// First vertex `XYZ2`.
pub const SPRITE_XYZ_OFFSET: u32 = 0x38;

#[allow(dead_code)]
pub const NAME_PLATE_ATTRIBUTE: u32 = 0x5800_0000;

pub const NAME_TEXT_COLOUR: u32 = 0x8021_5A80;

pub const NAME_TEXT_SHADOW: u32 = 0x0001_0101;

pub const SHADOW_OFFSET: [i32; 2] = text_layout::SHADOW_OFFSET;

pub const NAME_TEXT_SHADOW_ALPHA_SCALE: f32 = 0.4;

pub const NAME_PLATE_CORNERS: [u32; 4] = [0x7880_8080, 0x1880_8080, 0x7880_8080, 0x1880_8080];

pub const CURSOR_PAF_MEMBER: usize = 2;

pub const CURSOR_SEQUENCE_OFFSET: [i16; 2] = [300, 220];

pub const CURSOR_TEXTURE_SLOT: u16 = paf::SYSTEM_TEXTURE_SLOT;

// ---------------------------------------------------------------------- runs

/// One laid-out run of glyphs the savestate was drawing, and how it was placed.
#[derive(Debug, Clone)]
pub struct TextRun {
    /// `dialogue`, `name-window`, ... — the producer, for the report.
    pub source: String,

    pub priority: u16,
    /// The origin handed to `layout_page`, in primitive-plane units.
    pub origin: [i32; 2],
    /// Drawn tokens revealed, and the page's total.
    pub revealed: usize,
    pub total: usize,
    /// The page's text through the English glyph table, when one loads.
    pub text: String,
    /// The glyph quads this run produced.
    pub quads: usize,
    /// Live sprites the savestate had for the same run.
    pub live_sprites: usize,
    /// Worst |computed - live| over every matched sprite edge, in draw-target
    /// pixels. `None` when there was nothing to compare against.
    pub placement_deviation: Option<f64>,
    /// The plane unit the savestate's own first sprite starts at, recovered from
    /// its GS 12.4 words by [`plane_unit_at`]. This is the *measurement* the
    /// computed origin is stated against, never an input to it.
    pub live_origin: Option<[i32; 2]>,
    /// Glyph ids whose page this frame did not upload.
    pub missing: Vec<u16>,
}

impl TextRun {
    /// One line for the savestate-comparison log.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} priority {}: origin {:?}, {} of {} drawn token(s) revealed, {} quad(s), {} live \
             sprite(s), placement deviation {}, text {:?}{}",
            self.source,
            self.priority,
            self.origin,
            self.revealed,
            self.total,
            self.quads,
            self.live_sprites,
            match (self.placement_deviation, self.live_origin) {
                (Some(value), Some(origin)) =>
                    format!("{value:.4} px against live sprite plane origin {origin:?}"),
                (Some(value), None) => format!("{value:.4} px"),
                (None, _) => "not compared".to_owned(),
            },
            self.text,
            if self.missing.is_empty() {
                String::new()
            } else {
                format!(", {} glyph(s) with no uploaded page", self.missing.len())
            }
        )
    }
}

/// What one savestate's live message runtime contributed.
#[derive(Debug, Clone, Default)]
pub struct LiveMessageOverlay {
    /// The items, already in `overlay::submission_order`.
    pub items: Vec<OverlayItem>,
    /// The atlases those items address.
    pub images: Vec<OverlayImage>,
    pub runs: Vec<TextRun>,
    /// Live 2-D sprite producers — the PAF sequences and the primitives the
    /// engine authors in code — evaluated and checked against the savestate's
    /// own primitives.
    pub sprite_sequences: Vec<SpriteSequenceReport>,
    /// Live state worth printing whether or not anything was drawn.
    pub state: Vec<String>,
    /// Typed reasons a readable producer was not composited.
    pub diagnostics: Vec<LiveMessageDiagnostic>,
}

/// A producer this path can read but does not draw, with the address that says
/// why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMessageDiagnostic {
    pub code: String,
    pub summary: String,
    pub evidence: String,
}

// ------------------------------------------------------------------ placement

#[must_use]
pub fn plane_unit_at(placement: &overlay::Placement, pixel: f64, axis: usize) -> Option<i32> {
    let (aa, denominator) = if axis == 0 {
        (
            f64::from(overlay::AA_SIZE[0]),
            f64::from(overlay::DISPLAY_BUFFER[0]),
        )
    } else {
        (
            f64::from(overlay::AA_SIZE[1]),
            f64::from(overlay::PLANE_HEIGHT),
        )
    };
    let guess = ((pixel - aa / 2.0) * denominator / aa).round();
    let guess = if guess.is_finite() { guess as i64 } else { 0 };
    (-4..=4).find_map(|delta| {
        let candidate = i32::try_from(guess + delta).ok()?;
        ((placement.plane_edge(f64::from(candidate), axis) - pixel).abs() < 1.0 / 64.0)
            .then_some(candidate)
    })
}

/// The worst distance, in draw-target pixels, between a run's computed quads and
/// the live sprites the savestate actually held.
///
/// Both rectangles are the same thing on two routes: the left/top pair from
/// `layout_page` through `Placement::plane_rect`, and the GS 12.4 words the
/// savestate froze. A zero here is the placement rule reproduced exactly.
#[must_use]
pub fn placement_check(
    quads: &[text_layout::GlyphQuad],
    sprites: &[LiveSprite],
    placement: &overlay::Placement,
    xyoffset: [u32; 2],
) -> Option<f64> {
    if quads.is_empty() || sprites.is_empty() {
        return None;
    }
    let mut worst: Option<f64> = None;
    for (quad, sprite) in quads.iter().zip(sprites) {
        let computed = placement.plane_rect(quad.rect);
        let live = sprite.draw_rect(xyoffset);
        for (a, b) in [
            (computed.x0, live[0]),
            (computed.y0, live[1]),
            (computed.x1, live[2]),
            (computed.y1, live[3]),
        ] {
            let deviation = (a - b).abs();
            worst = Some(worst.map_or(deviation, |value: f64| value.max(deviation)));
        }
    }
    worst
}

// -------------------------------------------------------------------- atlases

/// The game's glyphs keep their original contiguous publication. Optional font
/// cells use shared source chunks, so each label does not own a large copy of
/// the same supersampled glyph span.
pub(crate) fn build_atlases(
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    slots: &[BankedSlot],
    first_key: u64,
    raster: Option<&GlyphRaster<'_>>,
) -> io::Result<(AtlasSet, Vec<OverlayImage>)> {
    let slots = drawable_slots(font, local_tiles, slots);
    match raster {
        Some(raster) => build_shared_outline_atlases(font, local_tiles, &slots, raster),
        // Fields are drawn a run at a time: a spanning atlas of them would
        // be eight times the texels of every tile between the lowest and
        // the highest a label uses.
        None if crate::upscaled::active().is_some() => {
            build_chunked_atlases(font, local_tiles, &slots)
        }
        None => build_spanning_atlases(font, local_tiles, &slots, first_key, None),
    }
}

/// One run of the game's own glyphs to be redrawn as distance fields.
struct FieldRun {
    /// The cache the fields its bake measured are loaded from.
    cache: std::sync::Arc<std::path::Path>,
    retained: AtlasCacheKey,
    tiles: std::sync::Arc<lycoris_formats::font::TilePage>,
    clut: lycoris_formats::font::Clut,
    request: lycoris_render::font_glyphs::AtlasRequest,
}

/// The thread that draws field atlases, what has been asked of it and what
/// it drew: one for the process, so every thread building labels shares the
/// thread, its loaded glyphs and its atlases.
#[derive(Default)]
struct FieldRuns {
    ask: Option<std::sync::mpsc::Sender<FieldRun>>,
    done: Option<std::sync::mpsc::Receiver<(AtlasCacheKey, Option<OverlayImage>)>>,
    asked: std::collections::HashSet<AtlasCacheKey>,
    drawn: AtlasCache,
    /// Runs that could not be drawn as fields; they stay tiles.
    failed: std::collections::HashSet<AtlasCacheKey>,
    /// The pages asked about, shared with the thread and not copied a run.
    pages: std::collections::HashMap<[u8; 32], std::sync::Arc<lycoris_formats::font::TilePage>>,
}

/// The key prefix of a run's field atlas; its tiles' atlas has 0xFB.
const FIELD_RUN_KEY: u64 = 0xFC00_0000_0000_0000;

/// The most runs waiting on the field thread, and pages kept for it.
const PENDING_FIELD_RUNS: usize = 256;
const FIELD_PAGES: usize = 32;

static FIELD_RUNS: std::sync::LazyLock<std::sync::Mutex<FieldRuns>> =
    std::sync::LazyLock::new(Default::default);

fn draw_field_runs(
    runs: std::sync::mpsc::Receiver<FieldRun>,
    done: std::sync::mpsc::Sender<(AtlasCacheKey, Option<OverlayImage>)>,
) {
    let mut loaded: Option<std::sync::Arc<std::path::Path>> = None;
    for run in runs {
        // The fields the bake measured are read once a cache; a glyph it
        // lacks is measured here and kept.
        if loaded.as_deref() != Some(&*run.cache) {
            crate::texture_bake::load_glyphs(&run.cache);
            loaded = Some(std::sync::Arc::clone(&run.cache));
        }
        let image =
            lycoris_render::font_glyphs::tile_field_atlas(&run.tiles, &run.clut, &run.request).ok();
        if done.send((run.retained, image)).is_err() {
            return;
        }
    }
}

/// The field atlas of one run of the game's glyphs, once the field thread
/// has drawn it. Until then, and for a run it could not draw, `None`: the
/// caller draws the tiles as they are, so no frame waits on a field.
fn field_run_atlas(
    cache: &std::sync::Arc<std::path::Path>,
    tiles: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    bank: usize,
    first: usize,
    count: usize,
) -> io::Result<Option<OverlayImage>> {
    let retained = atlas_cache_key(
        tiles,
        clut,
        bank,
        first,
        count,
        AtlasSource::GameRun { fields: true },
    )?;
    {
        let Ok(mut runs) = FIELD_RUNS.lock() else {
            return Ok(None);
        };
        let runs = &mut *runs;
        let finished: Vec<_> = runs
            .done
            .as_ref()
            .map(|done| done.try_iter().collect())
            .unwrap_or_default();
        for (key, image) in finished {
            runs.asked.remove(&key);
            match image {
                Some(image) => runs.drawn.insert(key, &image, FIELD_ATLAS_CACHE_TEXELS),
                None => {
                    runs.failed.insert(key);
                }
            }
        }
        if let Some(image) = runs.drawn.get(&retained) {
            return Ok(Some(image));
        }
        if runs.failed.contains(&retained)
            || runs.asked.contains(&retained)
            || runs.asked.len() >= PENDING_FIELD_RUNS
        {
            return Ok(None);
        }
        if runs.ask.is_none() {
            let (ask, requests) = std::sync::mpsc::channel();
            let (answer, done) = std::sync::mpsc::channel();
            let started = std::thread::Builder::new()
                .name("glyph-fields".to_owned())
                .spawn(move || draw_field_runs(requests, answer));
            if started.is_err() {
                return Ok(None);
            }
            runs.ask = Some(ask);
            runs.done = Some(done);
        }
        if runs.pages.len() >= FIELD_PAGES && !runs.pages.contains_key(tiles.fingerprint()) {
            runs.pages.clear();
        }
        let page = std::sync::Arc::clone(
            runs.pages
                .entry(*tiles.fingerprint())
                .or_insert_with(|| std::sync::Arc::new(tiles.clone())),
        );
        // Its own key id: the tiles' atlas of the same run is another
        // texture, and a label drawn earlier may still publish it.
        let mut key = game_run_key(tiles, clut, bank, first, count)?;
        key.id = FIELD_RUN_KEY | (key.id & 0x00FF_FFFF_FFFF_FFFF);
        let run = FieldRun {
            cache: std::sync::Arc::clone(cache),
            retained: retained.clone(),
            tiles: page,
            clut: clut.clone(),
            request: lycoris_render::font_glyphs::AtlasRequest {
                bank,
                first,
                count,
                columns: ATLAS_COLUMNS,
                key,
                cell_scale: lycoris_render::font_glyphs::TILE_FIELD_SCALE,
                format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
            },
        };
        if runs.ask.as_ref().is_some_and(|ask| ask.send(run).is_ok()) {
            runs.asked.insert(retained);
        }
        Ok(None)
    }
}

/// The game's own glyphs in shared runs of [`ATLAS_COLUMNS`] cells keyed by
/// their texels, so labels drawing from one run share its atlas and upload,
/// and a label holds only the runs it touches.
pub(crate) fn build_chunked_atlases(
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    slots: &[BankedSlot],
) -> io::Result<(AtlasSet, Vec<OverlayImage>)> {
    let slots = drawable_slots(font, local_tiles, slots);
    let columns = ATLAS_COLUMNS as usize;
    let mut runs = Vec::new();
    for banked in &slots {
        let slot = banked.slot;
        let first = slot.index / columns * columns;
        let run = (banked.bank, slot.page, slot.half, first);
        if !runs.contains(&run) {
            runs.push(run);
        }
    }
    runs.sort_unstable();
    let clut = font
        .clut()
        .ok_or_else(|| other("live_message_font_clut: the font source carries no CLUT"))?;
    let mut set = AtlasSet::default();
    let mut images = Vec::new();
    let fields = crate::upscaled::active();
    for (bank, page, half, first) in runs {
        let tiles = slot_tiles(font, local_tiles, page, half).ok_or_else(|| {
            other(format!(
                "live_message_font_page: the font source has no page {page} half {half}"
            ))
        })?;
        let count = tiles.readable_tiles().saturating_sub(first).min(columns);
        if count == 0 {
            return Err(other(format!(
                "live_message_atlas_source: page {page} half {half} reads no tile at {first}"
            )));
        }
        // With upscaled textures the run is drawn from distance fields of
        // its tiles, once they have been drawn off this thread.
        let fields = match &fields {
            Some(cache) => field_run_atlas(cache, tiles, clut, bank, first, count)?,
            None => None,
        };
        let image = match fields {
            Some(image) => image,
            None => {
                let source = AtlasSource::GameRun { fields: false };
                let cache_key = atlas_cache_key(tiles, clut, bank, first, count, source)?;
                cached_atlas(cache_key, || {
                    let key = game_run_key(tiles, clut, bank, first, count)?;
                    overlay::font_page_atlas(tiles, clut, bank, first, count, ATLAS_COLUMNS, key)
                })?
            }
        };
        set.push(PageAtlas {
            page,
            half,
            bank,
            key: image.key,
            columns: ATLAS_COLUMNS,
            rows: 1,
            first,
        });
        images.push(image);
    }
    Ok((set, images))
}

/// A shared game-glyph run's texture key: the identity of its texels.
fn game_run_key(
    tiles: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    bank: usize,
    first: usize,
    count: usize,
) -> io::Result<TextureKey> {
    let mut digest = lycoris_core::digest::Digest::new();
    digest.update(b"lycoris-game-glyph-run-v1\0");
    digest.update(tiles.fingerprint());
    digest.update(&[tiles.page, tiles.half]);
    for value in [bank as u64, first as u64, count as u64] {
        digest.update(&value.to_le_bytes());
    }
    let palette = clut
        .bank(bank)
        .ok_or_else(|| other("live_message_font_clut: requested bank absent"))?;
    for pixel in palette {
        digest.update(pixel);
    }
    let identity = digest.finish();
    let word = |at: usize| {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&identity[at..at + 8]);
        u64::from_le_bytes(bytes)
    };
    Ok(TextureKey {
        id: 0xFB00_0000_0000_0000 | (word(0) & 0x00FF_FFFF_FFFF_FFFF),
        revision: word(8),
    })
}

/// The page a slot's tiles come from: a message file's own block stands in for
/// page 0 half 0 while it is attached.
fn slot_tiles<'a>(
    font: &'a Font,
    local_tiles: Option<&'a lycoris_formats::font::TilePage>,
    page: u8,
    half: u8,
) -> Option<&'a lycoris_formats::font::TilePage> {
    if page == 0 && half == 0 {
        local_tiles.or_else(|| font.page(page, half))
    } else {
        font.page(page, half)
    }
}

/// The slots whose tile the game's glyph path actually draws.
///
/// The text output takes the tile base from the page's pointer in the text
/// message object and skips a glyph whose page pointer is null, so an
/// unattached page draws nothing. The cache blit reads `base + (index << 9)`
/// with no bound, so an index past the member reads on into the memory that follows
/// it, which [`lycoris_formats::font::TilePage::tile`] answers where it is
/// known. A slot neither answers is left out here, so its one glyph finds no
/// atlas and is reported missing while the rest of its box is drawn.
fn drawable_slots(
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    slots: &[BankedSlot],
) -> Vec<BankedSlot> {
    slots
        .iter()
        .copied()
        .filter(|banked| {
            slot_tiles(font, local_tiles, banked.slot.page, banked.slot.half)
                .is_some_and(|tiles| tiles.tile(banked.slot.index).is_some())
        })
        .collect()
}

/// What decides one atlas's key and texels, short of the tiles themselves:
/// those enter by the page's fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AtlasCacheKey {
    tiles: [u8; 32],
    page: u8,
    half: u8,
    bank: usize,
    first: usize,
    count: usize,
    palette: [[u8; 4]; font::BANK_ENTRIES],
    source: AtlasSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AtlasSource {
    /// A spanning atlas: its `TextureKey::id` and raster tag (0 for the
    /// shipped glyphs).
    Spanning { id: u64, raster: u64 },
    /// A shared outline chunk: the outline font's pixel identity and cell law.
    SharedOutline {
        font: [u8; 32],
        cell_scale: [u32; 2],
        format: lycoris_render::font_glyphs::CellFormat,
    },
    /// A shared run of the game's own glyphs, keyed by its texels alone, as
    /// shipped tiles or as distance fields of them.
    GameRun { fields: bool },
}

/// Atlas images already built, for the overlays redrawn every frame. A label's
/// atlas spans its lowest to highest tile; a Japanese label's kanji span up to
/// [`MAX_ATLAS_TILES`] tiles, and decoding that span per label per frame held
/// the camp menus near 30 fps. Pixels are shared, so a hit costs a clone of
/// the `Arc`; the budget bounds what stays resident.
#[derive(Default)]
struct AtlasCache {
    /// Each atlas, and when it was last asked for.
    entries: std::collections::HashMap<AtlasCacheKey, (OverlayImage, u64)>,
    texels: usize,
    clock: u64,
}

impl AtlasCache {
    fn get(&mut self, key: &AtlasCacheKey) -> Option<OverlayImage> {
        self.clock += 1;
        let (image, used) = self.entries.get_mut(key)?;
        *used = self.clock;
        Some(image.clone())
    }

    /// Keep `image` under `key`. A full cache drops the atlases asked for
    /// least recently until a quarter of `budget` is free, so text on the
    /// screen keeps its atlases and the drop is not paid on every insert.
    fn insert(&mut self, key: AtlasCacheKey, image: &OverlayImage, budget: usize) {
        if let Some((old, _)) = self.entries.remove(&key) {
            self.texels -= old.pixels.len();
        }
        let size = image.pixels.len();
        if self.texels + size > budget {
            let mut by_age: Vec<_> = self
                .entries
                .iter()
                .map(|(key, (image, used))| (*used, key.clone(), image.pixels.len()))
                .collect();
            by_age.sort_unstable_by_key(|(used, ..)| *used);
            let target = (budget - budget / 4).saturating_sub(size);
            for (_, key, texels) in by_age {
                if self.texels <= target {
                    break;
                }
                self.entries.remove(&key);
                self.texels -= texels;
            }
        }
        self.clock += 1;
        self.texels += size;
        self.entries.insert(key, (image.clone(), self.clock));
    }
}

const ATLAS_CACHE_TEXELS: usize = 24 * 1024 * 1024;
/// The budget of the field atlases, whose runs are eight times the texels:
/// room for some 360 of them.
const FIELD_ATLAS_CACHE_TEXELS: usize = 48 * 1024 * 1024;

thread_local! {
    static ATLAS_CACHE: std::cell::RefCell<AtlasCache> =
        std::cell::RefCell::new(AtlasCache::default());
}

fn atlas_cache_key(
    tiles: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    bank: usize,
    first: usize,
    count: usize,
    source: AtlasSource,
) -> io::Result<AtlasCacheKey> {
    let palette = clut
        .bank(bank)
        .and_then(|palette| palette.try_into().ok())
        .ok_or_else(|| other("live_message_font_clut: requested bank absent"))?;
    Ok(AtlasCacheKey {
        tiles: *tiles.fingerprint(),
        page: tiles.page,
        half: tiles.half,
        bank,
        first,
        count,
        palette,
        source,
    })
}

/// The cached atlas for `key`, or `build`'s, which is then kept.
fn cached_atlas(
    key: AtlasCacheKey,
    build: impl FnOnce() -> io::Result<OverlayImage>,
) -> io::Result<OverlayImage> {
    if let Some(image) = ATLAS_CACHE.with(|cache| cache.borrow_mut().get(&key)) {
        return Ok(image);
    }
    let image = build()?;
    ATLAS_CACHE.with(|cache| cache.borrow_mut().insert(key, &image, ATLAS_CACHE_TEXELS));
    Ok(image)
}

fn build_shared_outline_atlases(
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    slots: &[BankedSlot],
    raster: &GlyphRaster<'_>,
) -> io::Result<(AtlasSet, Vec<OverlayImage>)> {
    let mut groups = Vec::new();
    for banked in slots {
        let slot = banked.slot;
        let first = slot.index / ATLAS_COLUMNS as usize * ATLAS_COLUMNS as usize;
        let group = (banked.bank, slot.page, slot.half, first);
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    groups.sort_unstable();
    let clut = font
        .clut()
        .ok_or_else(|| other("live_message_font_clut: the font source carries no CLUT"))?;
    let mut glyphs = raster
        .font
        .lock()
        .map_err(|_| other("live_message_glyph_font: the raster lock was poisoned"))?;
    let font_identity = glyphs.pixel_identity();
    let mut set = AtlasSet::default();
    let mut images = Vec::new();
    for (bank, page, half, first) in groups {
        let tiles = slot_tiles(font, local_tiles, page, half).ok_or_else(|| {
            other(format!(
                "live_message_font_page: the font source has no page {page} half {half}"
            ))
        })?;
        let high = slots
            .iter()
            .filter(|banked| {
                banked.bank == bank
                    && banked.slot.page == page
                    && banked.slot.half == half
                    && banked.slot.index / ATLAS_COLUMNS as usize * ATLAS_COLUMNS as usize == first
            })
            .map(|banked| banked.slot.index)
            .max()
            .ok_or_else(|| other("shared outline atlas chunk has no requested slots"))?;
        if high >= tiles.readable_tiles() {
            return Err(other(format!(
                "live_message_atlas_source: page {page} half {half} needs tile {high}, but its source reads {} tiles",
                tiles.readable_tiles(),
            )));
        }
        let count = (tiles.readable_tiles() - first).min(ATLAS_COLUMNS as usize);
        let cache_key = atlas_cache_key(
            tiles,
            clut,
            bank,
            first,
            count,
            AtlasSource::SharedOutline {
                font: font_identity,
                cell_scale: raster.cell_scale,
                format: raster.format,
            },
        )?;
        let image = cached_atlas(cache_key, || {
            let mut request = lycoris_render::font_glyphs::AtlasRequest {
                bank,
                first,
                count,
                columns: ATLAS_COLUMNS,
                key: TextureKey { id: 0, revision: 0 },
                cell_scale: raster.cell_scale,
                format: raster.format,
            };
            request.key = shared_outline_atlas_key(tiles, clut, &request, &font_identity)?;
            lycoris_render::font_glyphs::font_page_atlas_scaled(
                tiles,
                clut,
                &request,
                Some(&mut glyphs),
            )
            .map(|(image, _)| image)
        })?;
        set.push(PageAtlas {
            page,
            half,
            bank,
            key: image.key,
            columns: ATLAS_COLUMNS,
            rows: 1,
            first,
        });
        images.push(image);
    }
    Ok((set, images))
}

fn shared_outline_atlas_key(
    tiles: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    request: &lycoris_render::font_glyphs::AtlasRequest,
    font_identity: &[u8; 32],
) -> io::Result<TextureKey> {
    let mut digest = lycoris_core::digest::Digest::new();
    digest.update(b"lycoris-shared-outline-atlas-v1\0");
    digest.update(font_identity);
    digest.update(&[tiles.page, tiles.half]);
    for value in [
        request.bank as u64,
        request.first as u64,
        request.count as u64,
        u64::from(request.columns),
        u64::from(request.cell_scale[0]),
        u64::from(request.cell_scale[1]),
    ] {
        digest.update(&value.to_le_bytes());
    }
    digest.update(&[match request.format {
        lycoris_render::font_glyphs::CellFormat::Colour => 0,
        lycoris_render::font_glyphs::CellFormat::SignedDistance => 1,
    }]);
    let palette = clut
        .bank(request.bank)
        .ok_or_else(|| other("live_message_font_clut: requested bank absent"))?;
    for pixel in palette {
        digest.update(pixel);
    }
    for index in request.first..request.first + request.count {
        digest.update(
            tiles
                .tile(index)
                .ok_or_else(|| other("shared outline atlas source tile absent"))?,
        );
    }
    let identity = digest.finish();
    let id = u64::from_le_bytes([
        identity[0],
        identity[1],
        identity[2],
        identity[3],
        identity[4],
        identity[5],
        identity[6],
        identity[7],
    ]);
    let revision = u64::from_le_bytes([
        identity[8],
        identity[9],
        identity[10],
        identity[11],
        identity[12],
        identity[13],
        identity[14],
        identity[15],
    ]);
    Ok(TextureKey {
        id: 0xFA00_0000_0000_0000 | (id & 0x00FF_FFFF_FFFF_FFFF),
        revision,
    })
}

// Spanning atlases stay the exact GameGlyphs path and the optional-font pixel reference
// used by source tests; only optional live publication chooses shared chunks.
/// Texture keys of a label's second and later spanning atlases: this prefix
/// over the atlas's content hash.
const SPANNING_EXTRA_KEY: u64 = 0xF9A7_0000_0000_0000;
const SPANNING_EXTRA_KEY_MASK: u64 = 0xFFFF_0000_0000_0000;

fn build_spanning_atlases(
    font: &Font,
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    slots: &[BankedSlot],
    first_key: u64,
    raster: Option<&GlyphRaster<'_>>,
) -> io::Result<(AtlasSet, Vec<OverlayImage>)> {
    let mut groups: Vec<(usize, u8, u8, usize, usize)> = Vec::new();
    for banked in slots {
        let slot = banked.slot;
        match groups.iter_mut().find(|(bank, page, half, _, _)| {
            *bank == banked.bank && *page == slot.page && *half == slot.half
        }) {
            Some((_, _, _, low, high)) => {
                *low = (*low).min(slot.index);
                *high = (*high).max(slot.index);
            }
            None => groups.push((banked.bank, slot.page, slot.half, slot.index, slot.index)),
        }
    }
    groups.sort_unstable();
    let clut = font
        .clut()
        .ok_or_else(|| other("live_message_font_clut: the font source carries no CLUT"))?;
    let mut set = AtlasSet::default();
    let mut images = Vec::new();
    for (index, (bank, page, half, low, high)) in groups.into_iter().enumerate() {
        let count = high - low + 1;
        if count > MAX_ATLAS_TILES {
            return Err(other(format!(
                "live_message_atlas_span: page {page} half {half} bank {bank} needs tiles \
                 {low}..={high}, above the {MAX_ATLAS_TILES} tile cap"
            )));
        }

        let tiles = slot_tiles(font, local_tiles, page, half).ok_or_else(|| {
            other(format!(
                "live_message_font_page: the font source has no page {page} half {half}"
            ))
        })?;

        if high >= tiles.readable_tiles() {
            return Err(other(format!(
                "live_message_atlas_source: page {page} half {half} needs tile {high}, but its source reads {} tiles",
                tiles.readable_tiles(),
            )));
        }

        let raster_tag = raster.map_or(0, GlyphRaster::revision_tag);
        let revision =
            || atlas_revision(tiles, page, half, low, count) ^ raster_tag ^ bank_tag(bank);
        // A label's first atlas takes its own key. Further atlases are named
        // by their texels: `first_key + n` would be a neighbouring label's key
        // (the next item's name), and two images under one key drop the overlay.
        let id = if index == 0 {
            first_key
        } else {
            SPANNING_EXTRA_KEY | (revision() & !SPANNING_EXTRA_KEY_MASK)
        };
        let cache_key = atlas_cache_key(
            tiles,
            clut,
            bank,
            low,
            count,
            AtlasSource::Spanning {
                id,
                raster: raster_tag,
            },
        )?;
        let image = cached_atlas(cache_key, || {
            let key = TextureKey {
                id,
                revision: revision(),
            };
            build_spanning_atlas(tiles, clut, bank, low, count, key, raster)
        })?;
        let key = image.key;
        let rows = u32::try_from(count.div_ceil(ATLAS_COLUMNS as usize))
            .map_err(|_| other("live_message_atlas_rows: row count overflows"))?;
        set.push(PageAtlas {
            page,
            half,
            bank,
            key,
            columns: ATLAS_COLUMNS,
            rows,
            first: low,
        });
        images.push(image);
    }
    Ok((set, images))
}

fn build_spanning_atlas(
    tiles: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    bank: usize,
    low: usize,
    count: usize,
    key: TextureKey,
    raster: Option<&GlyphRaster<'_>>,
) -> io::Result<OverlayImage> {
    // `GameGlyphs` is this exact call and no other: the default mode's
    // texels, key and revision are the ones this path has always produced.
    Ok(match raster {
        None => overlay::font_page_atlas(tiles, clut, bank, low, count, ATLAS_COLUMNS, key)?,
        Some(raster) => {
            let mut guard = raster
                .font
                .lock()
                .map_err(|_| other("live_message_glyph_font: the raster lock was poisoned"))?;
            let (image, _sources) = lycoris_render::font_glyphs::font_page_atlas_scaled(
                tiles,
                clut,
                &lycoris_render::font_glyphs::AtlasRequest {
                    bank,
                    first: low,
                    count,
                    columns: ATLAS_COLUMNS,
                    key,
                    cell_scale: raster.cell_scale,
                    format: raster.format,
                },
                Some(&mut guard),
            )?;
            image
        }
    })
}

#[must_use]
fn bank_tag(bank: usize) -> u64 {
    if bank == font::DIALOGUE_BANK {
        return 0;
    }
    (bank as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(29)
}

/// The identity of one atlas's texels: its font page, half, first tile and
/// tile count. Two atlases with the same value hold the same pixels.
#[must_use]
fn atlas_revision(
    tiles: &lycoris_formats::font::TilePage,
    page: u8,
    half: u8,
    low: usize,
    count: usize,
) -> u64 {
    // A local page changes with the attached RMF. Hash the exact uploaded tile
    // bytes so OverlayPass cannot reuse another message file's page-0 texture.
    let mut content = 0xCBF2_9CE4_8422_2325u64;
    for index in low..low.saturating_add(count) {
        for byte in tiles.tile(index).unwrap_or_default() {
            content ^= u64::from(*byte);
            content = content.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    ((u64::from(page) << 56)
        | (u64::from(half) << 48)
        | ((low as u64 & 0xFF_FFFF) << 24)
        | (count as u64 & 0xFF_FFFF))
        ^ content.rotate_left(17)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BankedSlot {
    pub slot: GlyphSlot,
    pub bank: usize,
}

/// The tiles a laid page's revealed glyphs address, in the bank the run named.
pub(crate) fn page_slots(page: &LaidPage, revealed: usize, bank: usize) -> Vec<BankedSlot> {
    let mut out: Vec<BankedSlot> = Vec::new();
    for placed in page.revealed_glyphs(revealed) {
        if let Some(slot) = font::glyph_page_slot(placed.word, placed.font_page) {
            let banked = BankedSlot {
                slot,
                bank: font::glyph_clut_bank(slot, bank),
            };
            if !out.contains(&banked) {
                out.push(banked);
            }
        }
    }
    out
}

/// Drawn tokens — glyphs and `01` spaces, the two that spend budget — whose
/// offset is below the live stream cursor.
fn revealed_before(tokens: &[Token<'_>], cursor: Option<usize>) -> usize {
    let mut drawn = 0usize;
    for token in tokens {
        let is_drawn = match token.kind {
            TokenKind::Glyph(_) => true,
            TokenKind::Record { opcode, .. } => opcode == 0x01,
        };
        if !is_drawn {
            continue;
        }
        match cursor {
            Some(cursor) if token.offset >= cursor => continue,
            _ => drawn += 1,
        }
    }
    drawn
}

// ------------------------------------------------------------------ the build

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NameRequest {
    mode: u16,
    y: i16,
    character: u32,
}

/// One run before it has an atlas: the laid page, the live sprites it is
/// checked against, and the report row it will fill in.
struct Pending {
    page: LaidPage,
    revealed: usize,
    priority: u16,
    /// Whether the text output's shadow sprites are drawn here from the
    /// glyphs' shadow offset ([`text_layout::GlyphQuad::shadow_rect`]). The name text
    /// is not: the name window primitive moves its shadow sprites and
    /// rewrites their alpha every frame, so a published name run goes
    /// through [`push_name_glyph_items`] with its record's ramp instead.
    shadow_pass: bool,

    bank: usize,
    sprites: Vec<LiveSprite>,
    run: TextRun,
}

/// One run's glyph sprites in the text output's creation order: a glyph's
/// shadow sprite, when it draws one, just before the glyph's own, one
/// priority behind it.
fn push_glyph_items(
    items: &mut Vec<OverlayItem>,
    quads: &[text_layout::GlyphQuad],
    priority: u16,
    shadow_pass: bool,
    sequence: &mut u32,
) {
    for quad in quads {
        if shadow_pass && let Some(rect) = quad.shadow_rect() {
            items.push(overlay::glyph_quad_at(
                rect,
                quad.shadow,
                quad.texture,
                priority.saturating_add(1),
                *sequence,
            ));
            *sequence += 1;
        }
        items.push(overlay::glyph_quad_at(
            quad.rect,
            quad.colour,
            quad.texture,
            priority,
            *sequence,
        ));
        *sequence += 1;
    }
}

/// Read one extracted savestate's live message runtime and compose its items.
///
/// `xyoffset` is the savestate's own GS `XYOFFSET`, in the 12.4 units its
/// `gs.json` reports; it is used only to compare the computed placement against
/// the live primitives.
pub fn compose(
    memory: &[u8],
    font: &Font,
    placement: &overlay::Placement,
    xyoffset: [u32; 2],
    first_sequence: u32,
) -> io::Result<LiveMessageOverlay> {
    use lycoris_engine::message::live::LiveLimits;
    let image = EeMemory::new(memory)?;
    let state = LiveMessageState::read(&image, &LiveLimits::default())?;
    let mut out = LiveMessageOverlay::default();
    for note in &state.notes {
        out.state.push(format!("Live message: {note}"));
    }
    let glyphs = crate::profile_model::glyph_table();
    let text_of = |page: &LaidPage| match glyphs {
        Some(table) => page.text(table),
        None => String::new(),
    };

    match &state.talk {
        Some(talk) => out.state.push(format!(
            "Live dialogue runtime at {:#010X}: file slot {}, packet {}, text slot {}, signal {}, dwell {} flags {:#04X}, skip lock {:#04X}, speaker {} of {}, RMF {:#010X}",
            talk.address,
            talk.file_slot,
            talk.packet,
            talk.text_slot,
            talk.signal,
            talk.wait_remaining,
            talk.wait_flags,
            talk.skip_lock,
            talk.speaker,
            talk.speaker_count,
            talk.data,
        )),
        None => out
            .state
            .push("Live dialogue runtime: dialogue state is null, so no message runtime exists".to_owned()),
    }
    for slot in &state.slots {
        out.state
            .push(format!("Live message state {}", slot.summary()));
    }
    for window in &state.name_windows {
        out.state
            .push(format!("Live name window: {}", window.summary()));
    }

    let mut pending: Vec<Pending> = Vec::new();
    let mut slots: Vec<BankedSlot> = Vec::new();
    let mut name_request: Option<NameRequest> = None;

    // ---- the dialogue line ------------------------------------------------
    if let (Some(talk), Some(rmf)) = (state.talk, state.rmf.as_ref()) {
        for data in state.drawing_slots() {
            if data.cursor == 0 || data.owner != talk.address {
                continue;
            }
            let index = usize::try_from(talk.packet).map_err(io::Error::other)?;
            let Some(bytes) = rmf.packet(index) else {
                out.diagnostics.push(LiveMessageDiagnostic {
                    code: "message.live-packet-absent".to_owned(),
                    summary: format!(
                        "the dialogue names packet {index} and the attached RMF's offset table has no such packet"
                    ),
                    evidence: format!(
                        "the RMF at {:#010X} declares {} packet(s)",
                        rmf.address, rmf.packet_count
                    ),
                });
                continue;
            };
            let initial = PageStyle {
                colour: data.colour,
                shadow: data.shadow,
                dimensions: Dimensions {
                    width: data.dimensions[0],
                    height: data.dimensions[1],
                },
                speed: u32::from(data.speed),
                font_page: data.font_page,
            };
            let packet = MessagePacket::parse(index, bytes, initial, MAX_TOKENS)?;
            let cursor = state.cursor_offset(data);

            let page_index = match cursor {
                Some(cursor) => packet
                    .pages
                    .iter()
                    .rposition(|page| page.offset < cursor)
                    .unwrap_or(0),
                None => 0,
            };
            let origin = [i32::from(data.origin[0]), i32::from(data.origin[1])];
            let Some(page) = packet.layout(page_index, origin, &SpacingTable::new(font)) else {
                out.diagnostics.push(LiveMessageDiagnostic {
                    code: "message.live-page-absent".to_owned(),
                    summary: format!("packet {index} has no page {page_index} to lay out"),
                    evidence: format!("the packet declares {} page(s)", packet.pages.len()),
                });
                continue;
            };
            let revealed = match packet.pages.get(page_index) {
                Some(spec) => revealed_before(
                    packet.tokens.get(spec.tokens.clone()).unwrap_or_default(),
                    cursor,
                ),
                None => page.drawn,
            };
            // The page's own `0E 4E` record is what raised the name plate, and
            // its `0E 20` speaker selector names the roster character mode 1
            // draws — the primitive itself retains neither.
            if let Some(spec) = packet.pages.get(page_index)
                && let Some(mode) = spec.records.name_mode
                && let Some(character) = spec
                    .records
                    .speaker_selector
                    .and_then(|selector| packet.speaker(selector))
                    .map(|(_, entry)| u32::from(entry.character))
            {
                name_request = Some(NameRequest {
                    mode,
                    y: spec.records.name_y.unwrap_or_default(),
                    character,
                });
            }

            let bank = match usize::from(data.clut_bank) {
                live @ (font::DIALOGUE_BANK | font::MESSAGE_BOX_BANK) => live,
                _ => font::DIALOGUE_BANK,
            };
            slots.extend(page_slots(&page, revealed, bank));
            out.state.push(format!(
                "Live dialogue: packet {index}, page {page_index} of {}, stream cursor {}",
                packet.pages.len(),
                match cursor {
                    Some(cursor) => format!("packet offset {cursor}"),
                    None => "absent".to_owned(),
                },
            ));
            let run = TextRun {
                source: format!("dialogue slot {}", data.slot),
                priority: u16::try_from(data.priority).unwrap_or(u16::MAX),
                origin,
                revealed,
                total: page.drawn,
                text: text_of(&page),
                quads: 0,
                live_sprites: data.sprites.len(),
                placement_deviation: None,
                live_origin: None,
                missing: Vec::new(),
            };
            pending.push(Pending {
                shadow_pass: true,
                priority: run.priority,
                page,
                revealed,
                bank,
                sprites: data.sprites.clone(),
                run,
            });
        }
    }

    // ---- the name plate's text -------------------------------------------
    for window in &state.name_windows {
        if !window.drawing() {
            continue;
        }
        let Some(request) = name_request else {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "message.name-window-unattributed".to_owned(),
                summary: format!(
                    "the name plate at {:#010X} is drawing {} glyph(s) and the live page carries no 0E 4E name window record naming a speaker, so its roster character is unknown",
                    window.address, window.glyph_count
                ),
                evidence: "the speaker is passed in from the name window record when the plate is drawn, and the plate object keeps only its own id, so nothing in the object answers it"
                    .to_owned(),
            });
            continue;
        };
        if request.mode & 3 != 1 {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "message.name-window-mode-unsimulated".to_owned(),
                summary: format!(
                    "the live page's name window record asks for mode {} and only mode 1, the speaker's roster name, is reproduced here",
                    request.mode & 3
                ),
                evidence: "name window: cmd[4] & 3 chooses frame-out, the roster name or RMF message cmd[8]"
                    .to_owned(),
            });
            continue;
        }
        let name = lycoris_engine::message::live::roster_name(&image, request.character)
            .unwrap_or_default();
        if name.is_empty() {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "message.name-roster-unreadable".to_owned(),
                summary: format!(
                    "the live page names roster character {} and the character parameter table \
                     answered no glyph ids",
                    request.character
                ),
                evidence: "the name is read from the character parameter table: 880 bytes per character, glyph ids at byte 12 + 0x2C"
                    .to_owned(),
            });
            continue;
        }
        if i32::from(request.y) != window.position[1] {
            out.state.push(format!(
                "Live name window: the page's name window cmd[6] is {} and the primitive's own +0x180 is {}; the primitive's value is used",
                request.y, window.position[1]
            ));
        }
        let mut stream = Vec::new();
        stream
            .try_reserve_exact(name.len() * 2)
            .map_err(io::Error::other)?;
        for word in &name {
            stream.extend_from_slice(&word.to_le_bytes());
        }
        let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
        let (dimensions, y_offset) = name_text_geometry(font.build());
        let box_height = lycoris_engine::message::glyph_box(dimensions)[1];
        let mut origin = [
            window.position[0] + NAME_TEXT_X_OFFSET,
            window.position[1] + y_offset + box_height,
        ];

        let colour = window
            .sprites
            .first()
            .map_or(window.colour, |sprite| sprite.rgbaq);
        let style = PageStyle {
            colour,
            shadow: 0,
            dimensions,
            speed: 0,
            font_page: NAME_TEXT_FONT_PAGE,
        };
        let mut page = lycoris_engine::message::layout::layout_page(
            &tokens,
            style,
            origin,
            &SpacingTable::new(font),
        );
        if image.u8_at(window.address + 0x1B1)? & 1 != 0
            && let Some(delta) = right_justify_name_sprites(&mut page, window.position[0])
        {
            origin[0] += delta;
        }
        let revealed = page.drawn;

        let bank = font::DIALOGUE_BANK;
        slots.extend(page_slots(&page, revealed, bank));
        let run = TextRun {
            source: format!(
                "name window {:#010X} roster character {}",
                window.address, request.character
            ),
            priority: NAME_TEXT_PRIORITY,
            origin,
            revealed,
            total: page.drawn,
            text: text_of(&page),
            quads: 0,
            live_sprites: window.sprites.len(),
            placement_deviation: None,
            live_origin: None,
            missing: Vec::new(),
        };
        pending.push(Pending {
            shadow_pass: false,
            page,
            revealed,
            priority: NAME_TEXT_PRIORITY,
            bank,
            sprites: window.sprites.clone(),
            run,
        });
        out.state.push(format!(
            "Live name plate: the priority-97 helper is at {:#010X} with the plate at {:?}; its \
             own background sprite is composed below",
            window.helper, window.position
        ));
    }

    // ---- atlases, then quads, then the placement check --------------------
    if !pending.is_empty() {
        // The savestate-comparison path is the reference picture and always
        // draws the game's own glyph images.
        let (atlases, images) = build_atlases(font, None, &slots, ATLAS_FIRST_KEY, None)?;
        out.images = images;
        let mut sequence = first_sequence;
        for item in pending {
            let Pending {
                page,
                revealed,
                priority,
                shadow_pass,
                bank,
                sprites,
                mut run,
            } = item;
            let mut missing = Vec::new();
            let quads =
                text_layout::page_quads_in_bank(&page, &atlases, revealed, bank, &mut missing)?;
            run.quads = quads.len();
            run.missing = missing.iter().map(|(word, _)| *word).collect();
            run.placement_deviation = placement_check(&quads, &sprites, placement, xyoffset);
            run.live_origin = sprites.first().and_then(|sprite| {
                let rect = sprite.draw_rect(xyoffset);
                let box_height = lycoris_engine::message::glyph_box(page.style.dimensions)[1];
                Some([
                    plane_unit_at(placement, rect[0], 0)?,
                    plane_unit_at(placement, rect[1], 1)? + box_height,
                ])
            });
            push_glyph_items(&mut out.items, &quads, priority, shadow_pass, &mut sequence);
            out.runs.push(run);
        }
    }

    // ---- the balloon and the talk cursor ----------------------------------
    if let Some(control) = state.control {
        out.state.push(format!(
            "Live talk control at {:#010X}: balloon helper {:#010X} (type {}, mirror {}), cursor helper {:#010X} mode {}, cursor position {:?}",
            control.address,
            control.balloon,
            control.balloon_type,
            control.balloon_mirror,
            control.cursor,
            control.cursor_mode,
            control.cursor_position,
        ));

        let slots = live::paf_slots(&image)?;

        let pages = LivePageTable::read(&image)?;
        if let Some(pages) = &pages {
            out.state.push(format!(
                "Live primitive group at {:#010X}: {} texture slot(s), CLUT base block {}",
                pages.group, pages.count, pages.clut_base
            ));
            for slot in 0..pages.count {
                if let Some(entry) = pages.slot(&image, slot)?
                    && entry.loaded()
                {
                    out.state
                        .push(format!("Live 2-D texture {}", entry.summary()));
                }
            }
        }
        for slot in &slots {
            if let Some(data) = slot.data {
                out.state.push(format!(
                    "Live PAF slot {}: disc file {} sector {} ({} bytes) resident at {:#010X}",
                    slot.slot, slot.file, slot.sector, slot.size, data
                ));
            }
        }
        let anims = live::prim_anims(&image, MAX_PRIM_ANIMS)?;

        // ---- the message box ----------------------------------------------
        if control.balloon == 0 {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.message-box-absent".to_owned(),
                summary: "no balloon exists on this frame: the talk control's balloon pointer is null"
                    .to_owned(),
                evidence: "a balloon is built from PAF slot 3 members 3 and 4 (PAF1 magic checked) and placed through the balloon anchor table; with no balloon there is no sequence and no primitive to read, so nothing is invented for it"
                    .to_owned(),
            });
        } else {
            let balloons: Vec<_> = anims
                .iter()
                .filter(|anim| anim.primitive_array != 0 || anim.primitive_pointers != 0)
                .filter(|anim| {
                    matches!(
                        identify_paf(&image, &slots, anim.paf),
                        Ok(Some(id)) if id.slot as u32 == paf::TALK_PAF_SLOT
                            && (id.member == 3 || id.member == 4)
                    )
                })
                .collect();
            for anim in balloons {
                out.sprite_sequences.push(sequence_report(
                    &image,
                    &slots,
                    anim,
                    "message-box",
                    "not composited: the balloon's texels are a 2-D texture page allocated from the primitive group's own loaded files, which this path does not resolve",
                )?);
            }
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.message-box-not-composited".to_owned(),
                summary: format!(
                    "a balloon is live (balloon {:#010X}, type {}, mirror {}); its geometry is read from the resident PAF and its texels are not",
                    control.balloon, control.balloon_type, control.balloon_mirror
                ),
                evidence: "the balloon is PAF slot 3 members 3 and 4; its texels come from the primitive group's 2-D texture pages"
                    .to_owned(),
            });
        }

        // ---- the talk cursor ----------------------------------------------
        if control.cursor != 0 {
            match anims.iter().find(|anim| anim.id == control.cursor_slot) {
                Some(anim) => {
                    let composed = compose_sequence(
                        &image,
                        pages.as_ref(),
                        &slots,
                        anim,
                        paf::CURSOR_SEED_ATTRIBUTE,
                        overlay::priority::TALK_CURSOR,
                        first_sequence + u32::try_from(out.items.len()).unwrap_or(0),
                    )?;
                    let note = if composed.items.is_empty() {
                        format!(
                            "not composited: {}",
                            if composed.notes.is_empty() {
                                "no primitive of this sequence is visible on this frame".to_owned()
                            } else {
                                composed.notes.join("; ")
                            }
                        )
                    } else {
                        format!(
                            "composited: {} quad(s) sampling the cursor's 2-D texture page",
                            composed.items.len()
                        )
                    };
                    let report = sequence_report(&image, &slots, anim, "talk-cursor", &note)?;
                    if composed.items.is_empty() {
                        // A producer that is still only *read* belongs in the
                        // list `overlay.two-d-sprites-read-not-composited`
                        // counts; a composited one would make that line untrue,
                        // so its own field comparison travels in the diagnostic.
                        out.sprite_sequences.push(report.clone());
                        out.diagnostics.push(LiveMessageDiagnostic {
                            code: "overlay.talk-cursor-not-composited".to_owned(),
                            summary: format!(
                                "the talk cursor is live (cursor {:#010X}, mode {}) and no quad was produced: {}",
                                control.cursor,
                                control.cursor_mode,
                                composed.notes.join("; "),
                            ),
                            evidence: "the cursor is PAF slot 3, member = its mode; its texels are a 2-D texture page from the primitive group's loaded files"
                                .to_owned(),
                        });
                    } else {
                        out.diagnostics.push(LiveMessageDiagnostic {
                            code: "overlay.talk-cursor-composited".to_owned(),
                            summary: format!(
                                "the talk cursor is drawn from the savestate's own resident data: \
                                 {} quad(s) at priority {}, geometry from PAF slot 3 member \
                                 {} at clock {} and texels from the 2-D texture page; \
                                 {} field(s) of it still agree with the savestate's own \
                                 primitive and {} disagree — {}",
                                composed.items.len(),
                                overlay::priority::TALK_CURSOR,
                                control.cursor_mode,
                                anim.clock,
                                report
                                    .primitives
                                    .iter()
                                    .map(|primitive| primitive.agreements)
                                    .sum::<usize>(),
                                report.disagreements(),
                                report.summary(),
                            ),
                            evidence: "the cursor draws at priority 50 on its helper's texture slot 0, the system texture page; slot 8's word gives the PSM and CLUT selector that become TEX0"
                                .to_owned(),
                        });
                        out.items.extend(composed.items);
                        for image in composed.images {
                            if !out.images.iter().any(|held| held.key == image.key) {
                                out.images.push(image);
                            }
                        }
                    }
                }
                None => out.diagnostics.push(LiveMessageDiagnostic {
                    code: "overlay.talk-cursor-sequence-absent".to_owned(),
                    summary: format!(
                        "the talk control names cursor sequence id {:#010X} and no live primitive animation sequence carries it",
                        control.cursor_slot
                    ),
                    evidence: "a sequence is found by its id along the live primitive animation list"
                        .to_owned(),
                }),
            }
        }
    }

    for window in &state.name_windows {
        if window.helper == 0 {
            continue;
        }
        let sprite = LiveSpriteG::read(&image, window.address + NAME_PLATE_SPRITE_OFFSET)?;
        let mut composed = compose_name_plate(
            &image,
            &sprite,
            first_sequence + u32::try_from(out.items.len()).unwrap_or(0),
        )?;
        // The computed rectangle against the savestate's own submission, the same
        // measure the glyph runs take: `PRIM` and the four `XYZ2` words the
        // frame froze, never a picture.
        if let Some(item) = &composed.item
            && let Some((prim, worst)) =
                name_plate_placement_check(&image, &sprite, item, placement, xyoffset)?
        {
            if prim == SPRITE_PRIM_TEXTURED_BLENDED {
                composed.agreements += 1;
            } else {
                composed.disagreements.push(format!(
                    "PRIM computed {SPRITE_PRIM_TEXTURED_BLENDED:#06X} live {prim:#06X}"
                ));
            }
            if worst == 0.0 {
                composed.agreements += 1;
            } else {
                composed
                    .disagreements
                    .push(format!("placement deviates {worst:.4} draw-target px"));
            }
            composed.state.push(format!(
                "Live name plate: PRIM {prim:#06X}, placement deviation {worst:.4} draw-target \
                 pixel(s) against the savestate's own XYZ2 words"
            ));
        }
        let report = SpriteSequenceReport {
            source: "name-plate-background".to_owned(),
            anim: None,
            paf: None,
            clock: 0.0,
            duration: 0.0,
            loop_mode: "authored-in-code".to_owned(),
            reversed: false,
            pending_timestamp: None,
            pending_agrees: None,
            priority: Some(sprite.depth),
            flat: sprite.flat(),
            primitives: vec![SpritePrimitiveReport {
                index: 0,
                address: sprite.address,
                live_position: sprite.position,
                live_source_uv: sprite.source_uv,
                live_origin: sprite.origin,
                live_size: sprite.size,
                live_colours: sprite.colours.clone(),
                disagreements: composed.disagreements.clone(),
                agreements: composed.agreements,
            }],
            note: match &composed.item {
                Some(_) => format!(
                    "composited: this sprite is authored in code — it is not PAF data — and its texels are the 2-D texture page bound as (1, 0, 1, 36): slot {}, {}, {}",
                    composed.slot, composed.binding_summary, composed.geometry_summary,
                ),
                None => format!(
                    "not composited: {}",
                    if composed.notes.is_empty() {
                        "the primitive produced no quad on this frame".to_owned()
                    } else {
                        composed.notes.join("; ")
                    }
                ),
            },
        };
        // A producer that is still only *read* belongs in the list
        // `overlay.two-d-sprites-read-not-composited` counts; a composited one
        // would make that line untrue, so its own field comparison travels in
        // the diagnostic instead — the rule the talk cursor already follows.
        if composed.item.is_none() {
            out.sprite_sequences.push(report.clone());
        }
        for note in &composed.state {
            out.state.push(note.clone());
        }
        match composed.item {
            Some(item) => {
                out.diagnostics.push(LiveMessageDiagnostic {
                    code: "overlay.name-plate-background-composited".to_owned(),
                    summary: format!(
                        "the name plate's background at {:#010X} is drawn from the savestate's own \
                         resident page at priority {}: {}, {}; its four corners \
                         ({}) lie on one plane, so overlay::composite_pixel answers it with \
                         interpolated_corner and the strip's triangle split is unobservable. {} \
                         field(s) of it agree with the savestate's own primitive and {} disagree — \
                         {}",
                        sprite.address,
                        sprite.depth,
                        composed.binding_summary,
                        composed.geometry_summary,
                        sprite
                            .colours
                            .iter()
                            .map(|c| format!("{c:#010X}"))
                            .collect::<Vec<_>>()
                            .join("/"),
                        composed.agreements,
                        composed.disagreements.len(),
                        report.summary(),
                    ),
                    evidence: "the plate is created at priority 97 with its four corners seeded and texture page (1, 0, 1, 36) = TCC 1, TFX MODULATE, CLUT selector 1, PSMT4HL, on its helper's own texture slot, which becomes the TEX0 pair"
                        .to_owned(),
                });
                if !item.flat() {
                    out.diagnostics.push(LiveMessageDiagnostic {
                        code: "overlay.gouraud-corner-interpolation".to_owned(),
                        summary: format!(
                            "the name plate's alpha ramps {} across the quad and the GS colour \
                             DDA's sub-pixel accumulation is not transcribed; \
                             overlay::interpolated_corner evaluates the plane at the pixel centre \
                             and truncates",
                            ramp_axis(sprite.colours.as_slice()),
                        ),
                        evidence: "the sprite's PRIM base 0x020C sets IIP and a live packet holds PRIM 0x35C with four RGBAQ words; the name window animates them"
                            .to_owned(),
                    });
                }
                out.items.push(item);
                for page in composed.images {
                    if !out.images.iter().any(|held| held.key == page.key) {
                        out.images.push(page);
                    }
                }
            }
            None => out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-plate-background-not-composited".to_owned(),
                summary: format!(
                    "the name plate's background at {:#010X} is live and no quad was produced: {}",
                    sprite.address,
                    composed.notes.join("; "),
                ),
                evidence: "the plate's helper sits at priority 97 on texture page (1, 0, 1, 36)"
                    .to_owned(),
            }),
        }
    }

    // ---- the portrait -----------------------------------------------------
    if let Some(bustup) = state.bustup {
        out.state.push(format!(
            "Live bust-up control at {:#010X}: locked {}, cameras {:#010X}/{:#010X}, bust-ups {:#010X}/{:#010X}",
            bustup.address,
            bustup.locked,
            bustup.cameras[0],
            bustup.cameras[1],
            bustup.bustups[0],
            bustup.bustups[1],
        ));
        if bustup.live() != 0 {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.portrait-3d-not-drawn".to_owned(),
                summary: format!(
                    "{} live bust-up(s); the portrait is a character drawn through its own camera into the same draw target, not a 2-D quad",
                    bustup.live()
                ),
                evidence: "the bust-up camera takes fov 0x3F060A92 and aspect 4/3 * 15/14 * height / width, both multiplied by 4/3 in widescreen"
                    .to_owned(),
            });
        } else {
            // Not a gap: the *reason* nothing is composited for the portrait is
            // that the savestate had none, and that is worth stating by name so
            // an empty portrait region is never read as a missing feature.
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.portrait-absent".to_owned(),
                summary: format!(
                    "no bust-up exists on this frame: both bust-up slots of the bust-up control are null (locked {}, cameras {:#010X}/{:#010X}), so no portrait is composited and none is invented",
                    bustup.locked, bustup.cameras[0], bustup.cameras[1]
                ),
                evidence: "the bust-up mode byte hides (0), creates (1) or fades out over 2.0 (2) a bust-up; the drawn object is a character seen through the bust-up camera, in the same 576x416 target as the scene, so a bust-up would reach the picture through live_actors.rs and never as an OverlayItem"
                    .to_owned(),
            });
        }
    }

    overlay::submission_order(&mut out.items);
    Ok(out)
}

#[cfg(test)]
#[path = "../tests/unit/live_message/tests.rs"]
mod tests;

// ------------------------------------------------------- PAF sprite sequences

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PafIdentity {
    /// The PAF slot: a resident `Kods` archive.
    pub slot: usize,

    pub member: usize,
    /// The archive's resident base.
    pub archive: u32,
    /// The `PAF1` word's own address.
    pub address: u32,
    /// The disc file the slot was filled from — 203 for every PAF.
    pub disc_file: u32,
    /// The 2048-byte sector inside it.
    pub sector: u32,
}

/// One primitive of a live sequence, evaluated from the resident PAF and
/// compared field by field against the primitive the savestate actually held.
#[derive(Debug, Clone, PartialEq)]
pub struct SpritePrimitiveReport {
    pub index: usize,

    pub address: u32,
    /// The position as the savestate left it.
    pub live_position: [i16; 2],
    /// The source UV, origin and size halfword pairs.
    pub live_source_uv: [u16; 2],
    pub live_origin: [u16; 2],
    pub live_size: [u16; 2],
    /// The colour words: one on the 52-byte class, four on the 80-byte one.
    pub live_colours: Vec<u32>,
    /// `field: computed != live` for every field the PAF sets, empty when the
    /// evaluation reproduces the savestate's own words exactly.
    pub disagreements: Vec<String>,
    /// Fields the PAF set and the evaluation matched.
    pub agreements: usize,
}
impl SpritePrimitiveReport {
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "primitive {} at {:#010X}: pos {:?} uv {:?} origin {:?} size {:?} colours {}, {} \
             field(s) agree, {}",
            self.index,
            self.address,
            self.live_position,
            self.live_source_uv,
            self.live_origin,
            self.live_size,
            self.live_colours
                .iter()
                .map(|c| format!("{c:#010X}"))
                .collect::<Vec<_>>()
                .join("/"),
            self.agreements,
            if self.disagreements.is_empty() {
                "0 disagree".to_owned()
            } else {
                self.disagreements.join(", ")
            },
        )
    }
}

/// One live 2-D producer this path reads: either a PAF sequence evaluated at
/// the savestate's own clock, or a primitive the engine authored in code.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteSequenceReport {
    /// `talk-cursor`, `name-plate-background`, ... — the producer.
    pub source: String,

    pub anim: Option<u32>,
    pub paf: Option<PafIdentity>,

    pub clock: f32,
    pub duration: f32,
    /// The sequence flag byte's bits 6-7, and bit 5's direction.
    pub loop_mode: String,
    pub reversed: bool,
    /// The timestamp the pending pointer was left on, which is the first block the clock
    /// has not reached.
    pub pending_timestamp: Option<u16>,
    /// The block the pending pointer actually lands on, for the check that the
    /// walk rule is reproduced.
    pub pending_agrees: Option<bool>,

    pub priority: Option<u32>,
    /// Whether every corner colour is equal — `overlay::composite_pixel`
    /// refuses a gouraud quad, so this decides whether the integer oracle
    /// could ever finish the item.
    pub flat: bool,
    pub primitives: Vec<SpritePrimitiveReport>,
    /// Why the item is not composited, in one line.
    pub note: String,
}
impl SpriteSequenceReport {
    #[must_use]
    pub fn summary(&self) -> String {
        let paf = match self.paf {
            Some(paf) => format!(
                "PAF slot {} member {} at {:#010X} (disc {} sector {})",
                paf.slot, paf.member, paf.address, paf.disc_file, paf.sector
            ),
            None => "no PAF".to_owned(),
        };
        format!(
            "{}: {paf}, clock {:.3}/{:.3} {} {}, pending {}, priority {}, {} primitive(s), {} \
             disagreement(s); {}",
            self.source,
            self.clock,
            self.duration,
            self.loop_mode,
            if self.reversed { "reverse" } else { "forward" },
            match self.pending_timestamp {
                Some(value) => format!(
                    "t={value} ({})",
                    match self.pending_agrees {
                        Some(true) => "agrees",
                        Some(false) => "disagrees",
                        None => "unchecked",
                    }
                ),
                None => "past the end".to_owned(),
            },
            match self.priority {
                Some(value) => value.to_string(),
                None => "unset".to_owned(),
            },
            self.primitives.len(),
            self.disagreements(),
            self.note,
        )
    }
    #[must_use]
    pub fn disagreements(&self) -> usize {
        self.primitives.iter().map(|p| p.disagreements.len()).sum()
    }
}

fn compare_primitive(
    index: usize,
    computed: &paf::Primitive,
    live: &LiveSpriteG,
) -> SpritePrimitiveReport {
    let mut disagreements = Vec::new();
    let mut agreements = 0usize;
    let mut check = |name: &str, computed: String, live: String| {
        if computed == live {
            agreements += 1;
        } else {
            disagreements.push(format!("{name} computed {computed} live {live}"));
        }
    };
    if let Some(value) = computed.position {
        check(
            "position",
            format!("{value:?}"),
            format!("{:?}", live.position),
        );
    }
    if let Some(value) = computed.source_uv {
        check(
            "source_uv",
            format!("{value:?}"),
            format!("{:?}", live.source_uv),
        );
    }
    if let Some(value) = computed.origin {
        check("origin", format!("{value:?}"), format!("{:?}", live.origin));
    }
    if let Some(value) = computed.size {
        check("size", format!("{value:?}"), format!("{:?}", live.size));
    }
    if let Some(value) = computed.scale {
        check("scale", format!("{value:?}"), format!("{:?}", live.scale));
    }
    if let Some(value) = computed.depth {
        check("depth", value.to_string(), live.depth.to_string());
    }
    if let Some(value) = computed.colours {
        // The 52-byte class stores one colour; the 80-byte one stores four.
        let live_colours = &live.colours;
        let computed = &value[..live_colours.len().min(value.len())];
        check(
            "colours",
            format!("{computed:08X?}"),
            format!("{live_colours:08X?}"),
        );
    }
    SpritePrimitiveReport {
        index,
        address: live.address,
        live_position: live.position,
        live_source_uv: live.source_uv,
        live_origin: live.origin,
        live_size: live.size,
        live_colours: live.colours.clone(),
        disagreements,
        agreements,
    }
}

/// Which slot and member a live `PAF1` address is, from the resident slot table.
fn identify_paf(
    image: &EeMemory<'_>,
    slots: &[live::LivePafSlot],
    address: u32,
) -> io::Result<Option<PafIdentity>> {
    for slot in slots {
        let Some(archive) = slot.data else {
            continue;
        };
        let size = usize::try_from(slot.size).map_err(io::Error::other)?;
        if size == 0 || address < archive {
            continue;
        }
        let bytes = image.bytes(archive, size)?;
        let Ok(kods) = lycoris_formats::kods::Kods::parse(bytes, 0) else {
            continue;
        };
        for member in 0..kods.count {
            let Ok(Some(offset)) = kods.internal_address(member) else {
                continue;
            };
            let candidate = u32::try_from(offset).map_err(io::Error::other)? + archive;
            if candidate == address {
                return Ok(Some(PafIdentity {
                    slot: slot.slot,
                    member,
                    archive,
                    address,
                    disc_file: slot.file,
                    sector: slot.sector,
                }));
            }
        }
    }
    Ok(None)
}

/// Evaluate one live sequence out of the resident PAF and compare every
/// primitive against the savestate's own.
fn sequence_report(
    image: &EeMemory<'_>,
    slots: &[live::LivePafSlot],
    anim: &live::LivePrimAnim,
    source: &str,
    note: &str,
) -> io::Result<SpriteSequenceReport> {
    let identity = identify_paf(image, slots, anim.paf)?;
    let mode = paf::LoopMode::from_flags(anim.mode_flags);
    let mut report = SpriteSequenceReport {
        source: source.to_owned(),
        anim: Some(anim.address),
        paf: identity,
        clock: anim.clock,
        duration: anim.duration,
        loop_mode: format!("{mode:?}").to_lowercase(),
        reversed: anim.mode_flags & 0x20 != 0,
        pending_timestamp: None,
        pending_agrees: None,
        priority: None,
        flat: true,
        primitives: Vec::new(),
        note: note.to_owned(),
    };
    let Some(identity) = identity else {
        report.note = format!(
            "{note}; the PAF at {:#010X} is in no resident PAF slot, so it is reported and not \
             evaluated",
            anim.paf
        );
        return Ok(report);
    };
    let Some(slot) = slots.iter().find(|s| s.slot == identity.slot) else {
        return Ok(report);
    };
    let size = usize::try_from(slot.size).map_err(io::Error::other)?;
    let bytes = image.bytes(identity.archive, size)?;
    let offset = usize::try_from(identity.address - identity.archive).map_err(io::Error::other)?;
    let block = paf::Paf::parse(bytes, offset, &paf::Limits::default())?;
    let sequence = block.evaluate(anim.clock, anim.offset);
    report.pending_timestamp = block.pending_block(anim.clock).map(|b| b.timestamp);
    // The pending pointer is the block the savestate's own walk stopped on.
    let expected = block
        .pending_block(anim.clock)
        .map(|b| u32::try_from(b.offset).unwrap_or(u32::MAX) + identity.archive);
    report.pending_agrees = Some(match expected {
        Some(value) => value == anim.pending_block,
        None => anim.pending_block == 0,
    });
    for (index, computed) in sequence.primitives.iter().enumerate() {
        let Some(address) = anim.primitive_address(image, index)? else {
            continue;
        };
        let live = LiveSpriteG::read(image, address)?;
        if !live.flat() {
            report.flat = false;
        }
        if report.priority.is_none() {
            report.priority = Some(live.depth);
        }
        report
            .primitives
            .push(compare_primitive(index, computed, &live));
    }
    Ok(report)
}

pub const PRIMITIVE_GROUP: u32 = 0x003B_2CB8;
/// First `overlay::TextureKey::id` this module claims for 2-D texture pages.
/// Kept clear of [`ATLAS_FIRST_KEY`]'s glyph atlases.
pub const PAGE_FIRST_KEY: u64 = 0x0200;
/// Bytes one decoded page may occupy.
pub const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// Texels one decoded page may hold.
pub const MAX_PAGE_TEXELS: usize = 1024 * 1024;
/// Slots the table walk will accept, so a wild slot count is refused.
pub const MAX_PAGE_SLOTS: u16 = 256;

/// One 2-D texture slot as the savestate left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePageSlot {
    pub slot: u16,

    pub data: u32,

    pub status: u16,

    pub file: u32,
    /// The record's PSM byte, the PSM a `-1` argument falls back to.
    pub psm: u8,

    pub tex0: u64,
}
impl LivePageSlot {
    #[must_use]
    pub const fn loaded(&self) -> bool {
        self.status & 0x40 != 0 && self.data != 0
    }
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "slot {} resident at {:#010X} (disc file {}, status {:#06X}), PSM {:#04X}, TEX0 \
             {:#018X}",
            self.slot, self.data, self.file, self.status, self.psm, self.tex0
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePageTable {
    pub group: u32,
    pub files: u32,
    pub records: u32,
    pub count: u16,

    pub clut_base: u16,
}
impl LivePageTable {
    /// Read the table, or `None` when the primitive group pointer is null.
    pub fn read(memory: &EeMemory<'_>) -> io::Result<Option<Self>> {
        let group = memory.u32_at(PRIMITIVE_GROUP)?;
        let Some(group) = memory.pointer(group, 0x110) else {
            return Ok(None);
        };
        let count = memory.u16_at(group + 0xF8)?;
        if count > MAX_PAGE_SLOTS {
            return Err(other(format!(
                "the primitive group declares {count} texture slots, above the \
                 {MAX_PAGE_SLOTS} slot budget"
            )));
        }
        Ok(Some(Self {
            group,
            files: memory.u32_at(group + 0xE8)?,
            records: memory.u32_at(group + 0xEC)?,
            count,
            clut_base: memory.u16_at(group + 0xFC)?,
        }))
    }
    /// One slot, or `None` past the slot count.
    pub fn slot(&self, memory: &EeMemory<'_>, slot: u16) -> io::Result<Option<LivePageSlot>> {
        if slot >= self.count {
            return Ok(None);
        }
        let file = self.files + 32 * u32::from(slot);

        let record = (self.records.wrapping_add(127) & !127) + 384 * u32::from(slot);
        Ok(Some(LivePageSlot {
            slot,
            data: memory.u32_at(file + 0x14)?,
            status: memory.u16_at(file + 0x18)?,
            file: memory.u32_at(file + 0x04)?,
            psm: memory.u8_at(record + 0x17A)?,
            tex0: u64::from(memory.u32_at(record + 0x170)?)
                | (u64::from(memory.u32_at(record + 0x174)?) << 32),
        }))
    }
    /// The decoded page one slot holds.
    pub fn page(
        &self,
        memory: &EeMemory<'_>,
        slot: u16,
    ) -> io::Result<Option<(LivePageSlot, paf::TexturePageImage)>> {
        let Some(entry) = self.slot(memory, slot)? else {
            return Ok(None);
        };
        if !entry.loaded() {
            return Ok(None);
        }
        let page = read_texture_page(memory, entry.data)?;
        Ok(Some((entry, page)))
    }
}

/// Read the `FIS` at `address` out of EE RAM, sized from its own header.
///
/// The body ends at the image header's `+0x08` plus `0x90` plus its `+0x04`
/// byte count — `fis::parse`'s own arithmetic — so exactly the page is copied
/// and a wild pointer fails the bounded read instead of taking a fixed slab.
fn read_texture_page(memory: &EeMemory<'_>, address: u32) -> io::Result<paf::TexturePageImage> {
    let magic = memory.bytes(address, 4)?;
    if &magic[..3] != b"FIS" {
        return Err(other(format!(
            "the page at {address:#010X} is not an FIS, so it is refused"
        )));
    }
    let header = memory.u32_at(address + 0x1C)?;
    let image_header = address
        .checked_add(0x10)
        .and_then(|base| base.checked_add(header))
        .ok_or_else(|| other("FIS image header overflow"))?;
    let bytes = memory.u32_at(image_header + 4)?;
    let delta = memory.u32_at(image_header + 8)?;
    let total = delta
        .checked_add(0x90)
        .and_then(|end| end.checked_add(bytes))
        .ok_or_else(|| other("FIS body overflow"))?;
    let total = usize::try_from(total).map_err(io::Error::other)?;
    if total > MAX_PAGE_BYTES {
        return Err(other(format!(
            "the page at {address:#010X} is {total} bytes, above the {MAX_PAGE_BYTES} byte budget"
        )));
    }
    let bytes = memory.bytes(address, total)?.to_vec();
    paf::TexturePageImage::new(bytes, 0, MAX_PAGE_BYTES)
}

/// The primitives one live sequence leaves at its own clock, with the address
/// of each savestate primitive.
///
/// This is [`sequence_report`]'s evaluation, kept separate so the reporting
/// path stays exactly what it was.
fn sequence_primitives(
    image: &EeMemory<'_>,
    slots: &[live::LivePafSlot],
    anim: &live::LivePrimAnim,
) -> io::Result<Option<(paf::Sequence, Vec<Option<u32>>)>> {
    let Some(identity) = identify_paf(image, slots, anim.paf)? else {
        return Ok(None);
    };
    let Some(slot) = slots.iter().find(|s| s.slot == identity.slot) else {
        return Ok(None);
    };
    let size = usize::try_from(slot.size).map_err(io::Error::other)?;
    let bytes = image.bytes(identity.archive, size)?;
    let offset = usize::try_from(identity.address - identity.archive).map_err(io::Error::other)?;
    let block = paf::Paf::parse(bytes, offset, &paf::Limits::default())?;
    let sequence = block.evaluate(anim.clock, anim.offset);
    let mut addresses = Vec::new();
    addresses
        .try_reserve_exact(sequence.primitives.len())
        .map_err(io::Error::other)?;
    for index in 0..sequence.primitives.len() {
        addresses.push(anim.primitive_address(image, index)?);
    }
    Ok(Some((sequence, addresses)))
}

/// What one PAF sequence contributes to the frame.
#[derive(Debug, Clone, Default)]
pub struct SpriteComposition {
    pub items: Vec<OverlayItem>,
    pub images: Vec<OverlayImage>,
    /// Per primitive, why it is not here — never silent.
    pub notes: Vec<String>,
}

fn compose_sequence(
    image: &EeMemory<'_>,
    pages: Option<&LivePageTable>,
    slots: &[live::LivePafSlot],
    anim: &live::LivePrimAnim,
    seed: u32,
    priority: u16,
    first_sequence: u32,
) -> io::Result<SpriteComposition> {
    use lycoris_render::sprites;
    let mut out = SpriteComposition::default();
    // The same control the shadow and fog waves use, so a before column is
    // measured from one build rather than quoted from an earlier one.
    if std::env::var_os("LYCORIS_OVERLAY_SPRITES").is_some_and(|value| value == "off") {
        out.notes
            .push("LYCORIS_OVERLAY_SPRITES=off, so no 2-D sprite is composited".to_owned());
        return Ok(out);
    }
    let Some(pages) = pages else {
        out.notes
            .push("the primitive group is null, so no texture slot table exists".to_owned());
        return Ok(out);
    };
    let Some((sequence, addresses)) = sequence_primitives(image, slots, anim)? else {
        return Ok(out);
    };
    let base = image.u16_at(anim.address + 0x4E)?;
    let mut next = first_sequence;
    for (index, primitive) in sequence.primitives.iter().enumerate() {
        if primitive.hidden(seed) {
            continue;
        }
        let Some(page) = primitive.page() else {
            out.notes.push(format!(
                "primitive {index} was never given a texture page by this frame"
            ));
            continue;
        };
        let current = match addresses.get(index).copied().flatten() {
            Some(address) => {
                let helper = LiveSpriteG::read(image, address)?.helper;
                match image.pointer(helper, 0x10) {
                    Some(helper) => u16::from(image.u8_at(helper + 0x0C)?),
                    None => 0,
                }
            }
            None => 0,
        };
        let slot = page.texture_slot(base, current);
        let Some((entry, decoded)) = pages.page(image, slot)? else {
            out.notes.push(format!(
                "primitive {index} names texture slot {slot}, which carries no loaded page"
            ));
            continue;
        };
        let binding = page.binding(entry.psm);
        let rgba = decoded.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let (Some(source_uv), Some(size)) = (primitive.source_uv, primitive.size) else {
            out.notes.push(format!(
                "primitive {index} has no source uv or size, so it addresses no texels"
            ));
            continue;
        };
        let uv = sprites::page_uv(source_uv, size, rgba.dimensions)?;

        let key = TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(slot) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        };
        let Some(item) = sprites::paf_item(
            primitive,
            seed,
            Some(overlay::TextureRef { key, uv }),
            priority,
            next,
        )?
        else {
            continue;
        };
        if !out.images.iter().any(|existing| existing.key == key) {
            out.images.push(OverlayImage::new(key, &rgba)?);
        }
        out.items.push(item);
        next += 1;
    }
    Ok(out)
}

/// What the live name plate contributed, and what was checked on the way.
#[derive(Debug, Clone, Default)]
pub struct NamePlateComposition {
    pub item: Option<OverlayItem>,
    pub images: Vec<OverlayImage>,
    /// The texture slot the helper named.
    pub slot: u16,
    /// The resolved `TEX0` fields, in one line.
    pub binding_summary: String,
    /// The computed rectangle and the texels it addresses, in one line.
    pub geometry_summary: String,
    /// Fields compared against the savestate's own primitive that disagree.
    pub disagreements: Vec<String>,
    /// Fields compared that agree.
    pub agreements: usize,
    /// Live state worth printing.
    pub state: Vec<String>,
    /// Why no quad was produced.
    pub notes: Vec<String>,
}

/// Whether a four-corner colour set ramps in x, in y, or across both.
#[must_use]
fn ramp_axis(colours: &[u32]) -> &'static str {
    match colours {
        [tl, tr, bl, br] if tl == bl && tr == br => "horizontally (left to right)",
        [tl, tr, bl, br] if tl == tr && bl == br => "vertically (top to bottom)",
        _ => "across both axes",
    }
}

fn sprite_g_draw_rect(
    image: &EeMemory<'_>,
    sprite: &LiveSpriteG,
    xyoffset: [u32; 2],
) -> io::Result<Option<(u64, [f64; 4])>> {
    let block = image.u32_at(sprite.address + SPRITE_PRIMITIVE_OFFSET)?;
    if image.pointer(block, 0x90).is_none() {
        return Ok(None);
    }
    let prim = u64::from(image.u32_at(block + 0x10)?);
    let mut low = [f64::MAX; 2];
    let mut high = [f64::MIN; 2];
    for vertex in 0..4u32 {
        let at = block + SPRITE_XYZ_OFFSET + SPRITE_VERTEX_STRIDE * vertex;
        let word = image.u32_at(at)?;
        for axis in 0..2 {
            let fixed = f64::from((word >> (16 * axis)) & 0xFFFF);
            let value = (fixed - f64::from(xyoffset[axis])) / 16.0;
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    Ok(Some((prim, [low[0], low[1], high[0], high[1]])))
}

/// Compose the plate's background from the savestate's own fields.
///
/// Everything here is *read*: the sprite's own geometry and colours, the
/// helper's texture slot, the group's slot table and the decoded page. The one
/// value this path supplies is the interpolation of the four corner colours,
/// which [`lycoris_render::overlay::interpolated_corner`] names and every
/// capture declares as `overlay.gouraud-corner-interpolation`.
fn compose_name_plate(
    image: &EeMemory<'_>,
    sprite: &LiveSpriteG,
    sequence: u32,
) -> io::Result<NamePlateComposition> {
    use lycoris_render::sprites;
    let mut out = NamePlateComposition {
        slot: NAME_PLATE_TEXTURE_SLOT,
        ..NamePlateComposition::default()
    };
    // `LYCORIS_OVERLAY_SPRITES=off` turns off every 2-D sprite;
    // `LYCORIS_OVERLAY_NAME_PLATE=off` is narrower and leaves the talk cursor
    // composited.
    if std::env::var_os("LYCORIS_OVERLAY_SPRITES").is_some_and(|value| value == "off") {
        out.notes
            .push("LYCORIS_OVERLAY_SPRITES=off, so no 2-D sprite is composited".to_owned());
        return Ok(out);
    }
    if std::env::var_os("LYCORIS_OVERLAY_NAME_PLATE").is_some_and(|value| value == "off") {
        out.notes.push(
            "LYCORIS_OVERLAY_NAME_PLATE=off, so the plate's background is not drawn".to_owned(),
        );
        return Ok(out);
    }
    let Some(first) = sprite.colours.first().copied() else {
        out.notes
            .push("the sprite carries no corner colour at all".to_owned());
        return Ok(out);
    };
    let Some(pages) = LivePageTable::read(image)? else {
        out.notes
            .push("the primitive group is null, so no texture slot table exists".to_owned());
        return Ok(out);
    };
    // The group's extra x scale, which attribute bit 27 asks for. The overlay
    // item carries no second scale, so anything but the identity is refused.
    let wide = image.f32_at(pages.group + 0x118)?;
    if sprite.masked_word & lycoris_formats::paf::ATTRIBUTE_WIDE_SCALE != 0 && wide != 1.0 {
        out.notes.push(format!(
            "the sprite's attribute bit 27 asks for the group's own x scale {wide}, which is \
             not the identity and which the overlay item cannot carry"
        ));
        return Ok(out);
    }

    let Some(helper) = image.pointer(sprite.helper, 0x10) else {
        out.notes.push(format!(
            "the sprite's helper {:#010X} does not address a primitive helper",
            sprite.helper
        ));
        return Ok(out);
    };
    let slot = u16::from(image.u8_at(helper + 0x0C)?);
    out.slot = slot;
    let [tcc, tfx, selector, psm] = NAME_PLATE_TEXTURE_PAGE;
    let page = paf::TexturePage {
        page: None,
        psm: u8::try_from(psm).ok(),
        tcc: u8::try_from(tcc).unwrap_or_default(),
        tfx: u8::try_from(tfx).unwrap_or_default(),
        selector,
    };
    let Some((entry, decoded)) = pages.page(image, slot)? else {
        out.notes.push(format!(
            "the plate names texture slot {slot}, which carries no loaded page"
        ));
        return Ok(out);
    };
    let binding = page.binding(entry.psm);
    out.binding_summary = format!(
        "disc file {} through PSM {:#04X} CSA {} CBP group CLUT base + {} (TCC {}, TFX {})",
        entry.file, binding.psm, binding.csa, binding.clut_block, binding.tcc, binding.tfx
    );
    out.state.push(format!(
        "Live name plate: texture slot {slot} is {}, live TEX0 {:#018X}",
        out.binding_summary, entry.tex0
    ));
    let rgba = decoded.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    let uv = sprites::page_uv(sprite.source_uv, sprite.size, rgba.dimensions)?;
    let key = TextureKey {
        id: PAGE_FIRST_KEY
            + (u64::from(slot) << 16)
            + (u64::from(binding.psm) << 8)
            + u64::from(binding.csa),
        revision: 1,
    };
    let mut corners = [first; 4];
    for (slot, colour) in corners.iter_mut().zip(&sprite.colours) {
        *slot = *colour;
    }
    let Some(item) = (sprites::SpriteG {
        position: sprite.position,
        origin: sprite.origin,
        size: sprite.size,
        scale: sprite.scale,
        corners,
        attribute: sprite.masked_word,
        byte_pair: None,
    })
    .item(
        Some(overlay::TextureRef { key, uv }),
        overlay::priority::NAME_PLATE,
        sequence,
    )?
    else {
        out.notes.push(
            "the sprite's attribute word hides the primitive or its size is zero, so no rectangle is emitted"
                .to_owned(),
        );
        return Ok(out);
    };
    if !item.oracle_ready() {
        out.notes.push(format!(
            "the four corners {corners:08X?} do not lie on one plane, so which triangle of the \
             strip a pixel falls in decides its colour and overlay::composite_pixel refuses it"
        ));
        return Ok(out);
    }
    out.images.push(OverlayImage::new(key, &rgba)?);
    out.geometry_summary = format!(
        "plane {:?} at Z {} sampling texels ({}, {})..({}, {})",
        item.rect,
        sprite.depth,
        sprite.source_uv[0],
        sprite.source_uv[1],
        u32::from(sprite.source_uv[0]) + u32::from(sprite.size[0]),
        u32::from(sprite.source_uv[1]) + u32::from(sprite.size[1]),
    );
    out.item = Some(item);
    Ok(out)
}

pub fn name_plate_placement_check(
    image: &EeMemory<'_>,
    sprite: &LiveSpriteG,
    item: &OverlayItem,
    placement: &overlay::Placement,
    xyoffset: [u32; 2],
) -> io::Result<Option<(u64, f64)>> {
    let Some((prim, live)) = sprite_g_draw_rect(image, sprite, xyoffset)? else {
        return Ok(None);
    };
    let computed = item.pixels(placement);
    let worst = [
        (computed.x0 - live[0]).abs(),
        (computed.y0 - live[1]).abs(),
        (computed.x1 - live[2]).abs(),
        (computed.y1 - live[3]).abs(),
    ]
    .into_iter()
    .fold(0.0f64, f64::max);
    Ok(Some((prim, worst)))
}

// -------------------------------------------------- the published snapshot --
//
// The session's own path. Nothing in the viewer ticks a `MessageRuntime` into
// the overlay yet - `playback.rs` and `presentation.rs` are where that lands -
// so these entry points are exercised by this module's tests and by callers
// outside it; `dead_code` is silenced deliberately rather than by deleting a
// checked law.

#[allow(dead_code)]
pub const NAME_PLATE_X: i32 = -300;

#[allow(dead_code)]
pub const NAME_PLATE_X_MIRRORED: i32 = 300;

#[allow(dead_code)]
pub const NAME_PLATE_WIDTH: i32 = 256;

#[allow(dead_code)]
pub const NAME_PLATE_HEIGHT: u16 = 30;

#[allow(dead_code)]
pub const NAME_PLATE_SOURCE_UV: [u16; 2] = [0, 193];

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PublishedNamePlate<'a> {
    /// The speaker's name glyph ids, empty when the session resolved none.
    pub name: &'a [u16],
    /// `cmd[8]` from the same attached RMF for source modes 2 and 3.
    pub simple_packet: Option<&'a [u8]>,
    /// The attached RMF's page-0/half-0 tile block.
    pub local_tiles: Option<&'a lycoris_formats::font::TilePage>,

    pub mirrored: bool,
    /// The background's page, when the caller decoded 2-D texture slot 1.
    pub texture: Option<overlay::TextureRef>,
}

#[must_use]
#[allow(dead_code)]
pub fn name_plate_rect(y: i32, mirrored: bool) -> overlay::PlaneRect {
    let x = if mirrored {
        NAME_PLATE_X_MIRRORED - NAME_PLATE_WIDTH
    } else {
        NAME_PLATE_X
    };
    overlay::PlaneRect {
        x,
        y,
        width: NAME_PLATE_WIDTH,
        height: i32::from(NAME_PLATE_HEIGHT),
    }
}

fn right_justify_name_sprites(page: &mut LaidPage, position_x: i32) -> Option<i32> {
    let mut drawn = page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|placed| placed.kind == lycoris_engine::message::layout::DrawKind::Glyph)
        .map(|placed| {
            (
                placed.x,
                lycoris_engine::message::glyph_box(placed.dimensions)[0],
            )
        });
    let (first_x, first_width) = drawn.next()?;
    let mut last = (first_x, first_width);
    for glyph in drawn {
        last = glyph;
    }
    let span = (last.0 + last.1) - first_x;

    let delta = (position_x - NAME_TEXT_X_OFFSET - span) - first_x;
    for placed in page
        .lines
        .iter_mut()
        .flat_map(|line| line.glyphs.iter_mut())
    {
        if placed.kind == lycoris_engine::message::layout::DrawKind::Glyph {
            placed.x += delta;
        }
    }
    Some(delta)
}

/// Whether window 6 publishes a plate the talk's commands drive: the engine's
/// records are then the picture, whether or not the dialogue window is open.
#[must_use]
pub fn name_plates_live(snapshot: &lycoris_engine::message::MessageSnapshot) -> bool {
    snapshot.windows.name_disp_routed && snapshot.windows.name_disp.is_some()
}

/// The alphas the name window primitive's process writes into one name run's
/// glyph sprites and their shadows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NameTextRamp {
    record: usize,
    text: u8,
    shadow: u8,
}

/// One name run's sprites as the name window primitive leaves them: the
/// shadow sprite the text output created just before each glyph, one
/// priority behind it, moved by the position refresh to two plane units
/// right of and below the glyph, with the ramp's alpha
/// in the glyph and 0.4 of it in the shadow.
fn push_name_glyph_items(
    items: &mut Vec<OverlayItem>,
    quads: &[text_layout::GlyphQuad],
    priority: u16,
    ramp: NameTextRamp,
    sequence: &mut u32,
) {
    use lycoris_engine::message::window::name_disp;
    for quad in quads {
        let mut shadow = quad.rect;
        shadow.x += name_disp::TEXT_SHADOW_OFFSET[0];
        shadow.y += name_disp::TEXT_SHADOW_OFFSET[1];
        items.push(overlay::glyph_quad_at(
            shadow,
            (u32::from(ramp.shadow) << 24) | (quad.shadow & 0x00FF_FFFF),
            quad.texture,
            priority.saturating_add(1),
            *sequence,
        ));
        *sequence += 1;
        items.push(overlay::glyph_quad_at(
            quad.rect,
            (u32::from(ramp.text) << 24) | (quad.colour & 0x00FF_FFFF),
            quad.texture,
            priority,
            *sequence,
        ));
        *sequence += 1;
    }
}

/// What one name plate's text is drawn from.
#[derive(Debug, Clone, Copy)]
enum NameText<'a> {
    /// A speaker's name: the name glyph ids.
    Words(&'a [u16]),
    /// A packet of the attached RMF.
    Packet(u16, &'a [u8]),
    /// An anonymous name: three Shift-JIS 81 48 marks.
    Anonymous,
}

/// `None` only when the font has no Shift-JIS 81 48 entry for the marks.
fn lay_name_text(
    font: &Font,
    style: PageStyle,
    origin: [i32; 2],
    text: NameText<'_>,
) -> io::Result<Option<LaidPage>> {
    let metrics = SpacingTable::new(font);
    let mut stream: Vec<u8> = Vec::new();
    match text {
        NameText::Words(words) => {
            stream
                .try_reserve_exact(words.len() * 2)
                .map_err(io::Error::other)?;
            for word in words {
                stream.extend_from_slice(&word.to_le_bytes());
            }
        }
        NameText::Packet(id, raw) => {
            let packet =
                MessagePacket::parse(usize::from(id), raw, PageStyle::default(), MAX_TOKENS)?;
            return Ok(Some(packet.simple_page_with_style(origin, style, &metrics)));
        }
        NameText::Anonymous => {
            let Some(word) = font.glyph_for_shift_jis(0x4881) else {
                return Ok(None);
            };
            for _ in 0..3 {
                stream.extend_from_slice(&word.to_le_bytes());
            }
        }
    }
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    Ok(Some(lycoris_engine::message::layout::layout_page(
        &tokens, style, origin, &metrics,
    )))
}

/// The first glyph sprite's x and the span to the last one's right edge,
/// the text width the name window keeps. Spaces make no sprite.
fn name_glyph_span(page: &LaidPage) -> Option<(i32, i32)> {
    let mut drawn = page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|placed| placed.kind == lycoris_engine::message::layout::DrawKind::Glyph)
        .map(|placed| {
            (
                placed.x,
                lycoris_engine::message::glyph_box(placed.dimensions)[0],
            )
        });
    let (first_x, first_width) = drawn.next()?;
    let (last_x, last_width) = drawn.last().unwrap_or((first_x, first_width));
    Some((first_x, last_x + last_width - first_x))
}

fn shift_name_glyphs(page: &mut LaidPage, delta: i32) {
    for placed in page
        .lines
        .iter_mut()
        .flat_map(|line| line.glyphs.iter_mut())
    {
        if placed.kind == lycoris_engine::message::layout::DrawKind::Glyph {
            placed.x += delta;
        }
    }
}

/// A name whose right edge, measured from where it was laid, plus 60 passes
/// 256 stretches the plate to that width; `None` is a name with no glyph,
/// which keeps 256.
#[must_use]
pub fn name_plate_full_width(text_right_edge: Option<i32>) -> i32 {
    use lycoris_engine::message::window::name_disp;
    text_right_edge.map_or(name_disp::FULL_WIDTH, |edge| {
        edge.saturating_add(name_disp::TEXT_MARGIN)
            .max(name_disp::FULL_WIDTH)
    })
}

/// Where a name's first glyph sprite starts: 20 right of the anchor, or,
/// mirrored, the name's own text width and 20 left of it.
#[must_use]
pub fn name_text_start(anchor_x: i32, mirror: bool, text_span: i32) -> i32 {
    if mirror {
        anchor_x - NAME_TEXT_X_OFFSET - text_span
    } else {
        anchor_x + NAME_TEXT_X_OFFSET
    }
}

/// One record's plate sprite as the name window's process left it: `width`
/// texels of the page with the two corner alphas, drawn with an x scale of
/// `full_width / 256`; a mirrored sprite starts its full width left of the
/// anchor.
pub fn name_plate_sprite(
    record: &lycoris_engine::message::window::NamePlateSnapshot,
    full_width: i32,
) -> io::Result<lycoris_render::sprites::SpriteG> {
    use lycoris_engine::message::window::name_disp;
    let x = if record.mirror {
        record.x - full_width
    } else {
        record.x
    };
    let corner = |alpha: u8| (u32::from(alpha) << 24) | 0x0080_8080;
    let [left, right] = record.plate_alpha;
    Ok(lycoris_render::sprites::SpriteG {
        position: [
            i16::try_from(x).map_err(io::Error::other)?,
            i16::try_from(record.y).map_err(io::Error::other)?,
        ],
        origin: [0, 0],
        size: [record.width, NAME_PLATE_HEIGHT],
        scale: [full_width as f32 / name_disp::FULL_WIDTH as f32, 1.0],
        corners: [corner(left), corner(right), corner(left), corner(right)],
        attribute: NAME_PLATE_ATTRIBUTE,
        byte_pair: None,
    })
}

/// The part of the plate's 256-texel window a sprite `width` texels wide
/// samples: the wipe uncovers the page from its left edge.
#[must_use]
pub fn name_plate_wipe_uv(uv: [f32; 4], width: u16) -> [f32; 4] {
    let share = f32::from(width) / NAME_PLATE_WIDTH as f32;
    [uv[0], uv[1], uv[0] + (uv[2] - uv[0]) * share, uv[3]]
}

/// Window 6's plates from the engine's own name-display records: each live
/// record's sprite at the width and corner alphas its process left, and its
/// name run with the text ramp's alphas.
#[allow(clippy::too_many_arguments)]
fn compose_name_plates(
    out: &mut LiveMessageOverlay,
    pending: &mut Vec<Pending>,
    slots: &mut Vec<BankedSlot>,
    name_ramps: &mut Vec<(usize, NameTextRamp)>,
    snapshot: &lycoris_engine::message::MessageSnapshot,
    plate: &PublishedNamePlate<'_>,
    disp: &lycoris_engine::message::window::NameDispSnapshot,
    font: &Font,
    first_sequence: u32,
    text_of: &dyn Fn(&LaidPage) -> String,
) -> io::Result<()> {
    use lycoris_engine::message::NameSource;
    let live = (disp.record & 1) as usize;
    // Older snapshots only published the current request.
    let request = snapshot
        .name_window
        .filter(|window| snapshot.window_open() && window.window == 6);
    let (dimensions, y_offset) = name_text_geometry(font.build());
    let style = PageStyle {
        colour: NAME_TEXT_COLOUR,
        shadow: NAME_TEXT_SHADOW,
        dimensions,
        speed: 0,
        font_page: NAME_TEXT_FONT_PAGE,
    };
    let mut drawn = 0u32;
    // The leaving record first; both sprites share priority 97.
    for index in [live ^ 1, live] {
        let Some(record) = disp.plates[index] else {
            continue;
        };
        let param = record.text;
        let mut words: Vec<u16> = Vec::new();
        let source = if param.simple {
            snapshot.windows.name_packets[index]
                .as_ref()
                .map(|asset| asset.packet.as_ref())
                .or_else(|| {
                    request
                        .filter(|window| {
                            window.source() == NameSource::RmfPacket
                                && window.message == param.simple_packet
                                && snapshot.file_slot as u16 == param.simple_file
                        })
                        .and(plate.simple_packet)
                })
                .map(|raw| NameText::Packet(param.simple_packet, raw))
        } else if let Some(name) = param.name {
            words.extend(name.iter().copied().take_while(|word| *word != 0));
            Some(NameText::Words(&words))
        } else if index == live
            && request.is_some_and(|window| window.source() == NameSource::Roster)
            && !plate.name.is_empty()
        {
            Some(NameText::Words(plate.name))
        } else {
            None
        };
        let origin = [
            record.x + NAME_TEXT_X_OFFSET - if record.mirror { NAME_PLATE_WIDTH } else { 0 },
            record.y + y_offset + lycoris_engine::message::glyph_box(dimensions)[1],
        ];
        let named = match source {
            Some(source) => lay_name_text(font, style, origin, source)?,
            None => None,
        };
        if named.is_none() && !param.anonymous {
            let wanted = if param.simple {
                format!(
                    "packet {} of file slot {}",
                    param.simple_packet, param.simple_file
                )
            } else {
                format!("character {}", param.character)
            };
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-record-text-unresolved".to_owned(),
                summary: format!(
                    "window 6 record {index} (state {}) names {wanted} and this tick publishes no text for it, so the record is left out",
                    record.state,
                ),
                evidence: "the plate's text is either a message or a character's name, both named by the record; the saved plate has no matching text resource"
                    .to_owned(),
            });
            continue;
        }
        // The name itself is measured before the anonymous marks replace
        // its sprites.
        let measured = named.as_ref().and_then(name_glyph_span);
        let full_width =
            name_plate_full_width(measured.map(|(first, span)| first + span - origin[0]));
        let mut laid = if !param.anonymous {
            named
        } else if named.is_some() && measured.is_none() {
            // A name with no glyph returns before the marks.
            None
        } else {
            let marks = lay_name_text(font, style, origin, NameText::Anonymous)?;
            if marks.is_none() {
                out.diagnostics.push(LiveMessageDiagnostic {
                    code: "overlay.name-anonymous-glyph-unresolved".to_owned(),
                    summary: "the window requested the engine-generated full-width `???`, but the \
                              attached font has no Shift-JIS 81 48 entry, so no substitute glyph is \
                              drawn"
                        .to_owned(),
                    evidence: "the anonymous name is three Shift-JIS 81 48 characters in the font"
                        .to_owned(),
                });
            }
            marks
        };
        // The engine's text pool (TextPool::name_plate_text): a plate with no
        // message draws no text, and a glyph that found no cell draws no
        // sprite.
        if record.dropped_glyphs == u32::MAX {
            laid = None;
        } else if record.dropped_glyphs != 0
            && let Some(page) = laid.as_mut()
        {
            for line in &mut page.lines {
                for glyph in &mut line.glyphs {
                    if glyph.draw_index < 32 && record.dropped_glyphs & (1 << glyph.draw_index) != 0
                    {
                        glyph.dropped = true;
                    }
                }
            }
        }
        let mut run_origin = origin;
        if let Some(page) = laid.as_mut()
            && let Some((first, own_span)) = name_glyph_span(page)
        {
            let span = measured.map_or(own_span, |(_, span)| span);
            let delta = name_text_start(record.x, record.mirror, span) - first;
            shift_name_glyphs(page, delta);
            run_origin[0] += delta;
        }
        out.state.push(format!(
            "Published name window record {index}: state {}, anchor ({}, {}), mirrored {}, {} of {full_width} wide, corner alphas {:?}, text alpha {} and shadow {}",
            record.state,
            record.x,
            record.y,
            record.mirror,
            i32::from(record.width) * full_width / NAME_PLATE_WIDTH,
            record.plate_alpha,
            record.text_alpha,
            record.shadow_alpha,
        ));
        if let Some(laid) = laid {
            let revealed = laid.drawn;
            let bank = font::DIALOGUE_BANK;
            slots.extend(page_slots(&laid, revealed, bank));
            name_ramps.push((
                pending.len(),
                NameTextRamp {
                    record: index,
                    text: record.text_alpha,
                    shadow: record.shadow_alpha,
                },
            ));
            pending.push(Pending {
                shadow_pass: false,
                bank,
                priority: NAME_TEXT_PRIORITY,
                run: TextRun {
                    source: format!("published name window record {index}"),
                    priority: NAME_TEXT_PRIORITY,
                    origin: run_origin,
                    revealed,
                    total: laid.drawn,
                    text: text_of(&laid),
                    quads: 0,
                    live_sprites: 0,
                    placement_deviation: None,
                    live_origin: None,
                    missing: Vec::new(),
                },
                page: laid,
                revealed,
                sprites: Vec::new(),
            });
        }
        match plate.texture {
            Some(texture) => {
                let sprite = name_plate_sprite(&record, full_width)?;
                let texture = overlay::TextureRef {
                    key: texture.key,
                    uv: name_plate_wipe_uv(texture.uv, record.width),
                };
                if let Some(item) = sprite.item(
                    Some(texture),
                    overlay::priority::NAME_PLATE,
                    first_sequence + drawn,
                )? {
                    out.items.push(item);
                    drawn += 1;
                }
            }
            None => out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-plate-background-page-unresolved".to_owned(),
                summary: format!(
                    "the published plate record {index} at ({}, {}) has its geometry from the primitive's own state and no texels: its page is 2-D texture slot 1, which lives in GS memory and which a published snapshot does not carry",
                    record.x, record.y
                ),
                evidence: "the plate uses texture page (1, 0, 1, 36) on texture slot 1, which is filled from disc file 189 + 1"
                    .to_owned(),
            }),
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub fn compose_published(
    snapshot: &lycoris_engine::message::MessageSnapshot,
    page: Option<&LaidPage>,
    plate: &PublishedNamePlate<'_>,
    cursor: Option<&CursorPage>,
    balloon: Option<&BalloonPage>,
    font: &Font,
    first_key: u64,
    first_sequence: u32,
    raster: Option<&GlyphRaster<'_>>,
) -> io::Result<LiveMessageOverlay> {
    let (name, mirrored) = (plate.name, plate.mirrored);
    let mut out = LiveMessageOverlay::default();
    let glyphs = crate::profile_model::glyph_table();
    let text_of = |page: &LaidPage| match glyphs {
        Some(table) => page.text(table),
        None => String::new(),
    };
    out.state.push(format!(
        "Published message tick {}: file slot {}, packet {}, text slot {}, {} of {} drawn token(s) \
         revealed, signal {}, dwell {} flags {:#04X}, {}",
        snapshot.tick,
        snapshot.file_slot,
        snapshot.packet,
        snapshot.text_slot,
        snapshot.revealed,
        snapshot.total,
        snapshot.signal,
        snapshot.wait_remaining,
        snapshot.wait_flags,
        if snapshot.window_open() {
            "window open"
        } else {
            "no window"
        },
    ));

    let message_box_text = snapshot
        .windows
        .message_box
        .is_some_and(|window| window.drawable())
        && !snapshot.windows.message_box_text.is_empty();
    // Window 6 runs its plates out after the talk's end callback hides them, so
    // they can outlive the dialogue window by a few Runs.
    if !snapshot.window_open() && !message_box_text && !name_plates_live(snapshot) {
        return Ok(out);
    }
    let mut pending: Vec<Pending> = Vec::new();
    let mut slots: Vec<BankedSlot> = Vec::new();
    // Which pending rows are window 6 name runs, with their ramp's alphas.
    let mut name_ramps: Vec<(usize, NameTextRamp)> = Vec::new();

    // ---- the dialogue line -------------------------------------------------
    if let Some(page) = page {
        let revealed = snapshot.revealed.min(page.drawn);

        // A page authoring a non-zero `02 21` (no shipped one does; modded
        // pages can) gets the text output's shadow sprites from `push_glyph_items`.
        let bank = font::DIALOGUE_BANK;
        slots.extend(page_slots(page, revealed, bank));
        pending.push(Pending {
            shadow_pass: true,
            bank,
            priority: overlay::priority::DIALOGUE_TEXT,
            run: TextRun {
                source: format!("published dialogue slot {}", snapshot.text_slot),
                priority: overlay::priority::DIALOGUE_TEXT,
                origin: [0, 0],
                revealed,
                total: page.drawn,
                text: text_of(page),
                quads: 0,
                live_sprites: 0,
                placement_deviation: None,
                live_origin: None,
                missing: Vec::new(),
            },
            page: page.clone(),
            revealed,
            sprites: Vec::new(),
        });
    }

    // ---- the name plate ----------------------------------------------------
    // A name command with `cmd[4]` bit 3 goes to window 5, whose plate
    // `compose_presented_with_name_asset` draws from
    // `WindowsSnapshot::map_name`.
    if snapshot.windows.name_disp_routed {
        // The talk's name commands reach window 6, so its records are the
        // whole picture: the wipe,
        // both alpha ramps, the latched side and the shadow sprites.
        if let Some(disp) = snapshot.windows.name_disp {
            compose_name_plates(
                &mut out,
                &mut pending,
                &mut slots,
                &mut name_ramps,
                snapshot,
                plate,
                &disp,
                font,
                first_sequence,
                &text_of,
            )?;
        }
    } else if let Some(window) = snapshot.name_window.filter(|window| {
        snapshot.window_open()
            && window.window == 6
            && window.source() != lycoris_engine::message::NameSource::FrameOut
    }) {
        let rect = name_plate_rect(i32::from(window.resolved_y()), mirrored);
        out.state.push(format!(
            "Published name window: mode {}, window {}, plate {:?}",
            window.mode, window.window, rect
        ));
        let (dimensions, y_offset) = name_text_geometry(font.build());
        let style = PageStyle {
            colour: NAME_TEXT_COLOUR,
            shadow: NAME_TEXT_SHADOW,
            dimensions,
            speed: 0,
            font_page: NAME_TEXT_FONT_PAGE,
        };
        let mut origin = [
            rect.x + NAME_TEXT_X_OFFSET,
            rect.y + y_offset + lycoris_engine::message::glyph_box(dimensions)[1],
        ];
        let mut name_page = if window.anonymous() {
            font.glyph_for_shift_jis(0x4881).and_then(|word| {
                let mut stream = Vec::new();
                for _ in 0..3 {
                    stream.extend_from_slice(&word.to_le_bytes());
                }
                walk_tokens(&stream, 0, MAX_TOKENS).ok().map(|tokens| {
                    lycoris_engine::message::layout::layout_page(
                        &tokens,
                        style,
                        origin,
                        &SpacingTable::new(font),
                    )
                })
            })
        } else {
            match window.source() {
                lycoris_engine::message::NameSource::Roster if !name.is_empty() => {
                    let mut stream = Vec::new();
                    stream
                        .try_reserve_exact(name.len() * 2)
                        .map_err(io::Error::other)?;
                    for word in name {
                        stream.extend_from_slice(&word.to_le_bytes());
                    }
                    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
                    Some(lycoris_engine::message::layout::layout_page(
                        &tokens,
                        style,
                        origin,
                        &SpacingTable::new(font),
                    ))
                }
                lycoris_engine::message::NameSource::RmfPacket => plate
                    .simple_packet
                    .map(|raw| {
                        MessagePacket::parse(
                            usize::from(window.message),
                            raw,
                            PageStyle::default(),
                            MAX_TOKENS,
                        )
                        .map(|packet| {
                            packet.simple_page_with_style(origin, style, &SpacingTable::new(font))
                        })
                    })
                    .transpose()?,
                _ => None,
            }
        };
        if mirrored
            && let Some(laid) = name_page.as_mut()
            && let Some(delta) = right_justify_name_sprites(laid, rect.x + rect.width)
        {
            origin[0] += delta;
        }
        if window.anonymous() && name_page.is_none() {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-anonymous-glyph-unresolved".to_owned(),
                summary: "the window requested the engine-generated full-width `???`, but the \
                          attached font has no Shift-JIS 81 48 entry, so no substitute glyph is \
                          drawn"
                    .to_owned(),
                evidence: "the anonymous name is three Shift-JIS 81 48 characters in the font"
                    .to_owned(),
            });
        }

        // The side the caller hands in is already the bust-up side inverted
        // by the two Voice Only display modes (published as
        // `NameWindow::flipped`).
        out.diagnostics.push(LiveMessageDiagnostic {
            code: "overlay.name-transition-unresolved".to_owned(),
            summary: "the name text and plate are drawn at their settled geometry: no talk name command has reached window 6 through the window manager in this session, so its records (the 12-unit wipe and the alpha ramps) are not published for this plate"
                .to_owned(),
            evidence: "the name window owns the transition; WindowsSnapshot::name_disp_routed is false"
                .to_owned(),
        });
        if let Some(laid) = name_page {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-text-shadow-not-composited".to_owned(),
                summary: format!(
                    "the name run's text flags are {NAME_TEXT_SHADOW:#010X}, so the game draws a shadow pass behind it — the same glyph boxes offset by {:?} at priority {}, with the appear ramp's alpha scaled by {NAME_TEXT_SHADOW_ALPHA_SCALE} — and this fixed path, which has no ramp to scale, does not draw it; the routed window 6 path does",
                    lycoris_engine::message::window::name_disp::TEXT_SHADOW_OFFSET,
                    NAME_TEXT_PRIORITY + 1
                ),
                evidence: "setting the name text writes the flags 0x00010101 and the shadow output colour; each shadow sprite is created at z + 1 and moved to its glyph + 2 / + 2, and its alpha is scaled by 0x3ECCCCCD. A live name slot holds five shadow sprites"
                    .to_owned(),
            });
            let revealed = laid.drawn;

            let bank = font::DIALOGUE_BANK;
            slots.extend(page_slots(&laid, revealed, bank));
            pending.push(Pending {
                shadow_pass: false,
                bank,
                priority: NAME_TEXT_PRIORITY,
                run: TextRun {
                    source: format!("published name window mode {}", window.mode),
                    priority: NAME_TEXT_PRIORITY,
                    origin,
                    revealed,
                    total: laid.drawn,
                    text: text_of(&laid),
                    quads: 0,
                    live_sprites: 0,
                    placement_deviation: None,
                    live_origin: None,
                    missing: Vec::new(),
                },
                page: laid,
                revealed,
                sprites: Vec::new(),
            });
        }
        // The background: geometry from the plate's fixed layout, texels only when
        // the caller resolved the page. A published snapshot carries no VRAM.
        match plate.texture {
            Some(texture) => {
                let background = lycoris_render::sprites::SpriteG {
                    position: [
                        i16::try_from(rect.x).map_err(io::Error::other)?,
                        i16::try_from(rect.y).map_err(io::Error::other)?,
                    ],
                    origin: [0, 0],
                    size: [
                        u16::try_from(rect.width).map_err(io::Error::other)?,
                        NAME_PLATE_HEIGHT,
                    ],
                    scale: [1.0, 1.0],

                    corners: NAME_PLATE_CORNERS,
                    attribute: NAME_PLATE_ATTRIBUTE,
                    byte_pair: None,
                };
                if let Some(item) =
                    background.item(Some(texture), overlay::priority::NAME_PLATE, first_sequence)?
                {
                    out.items.push(item);
                }
            }
            None => out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.name-plate-background-page-unresolved".to_owned(),
                summary: format!(
                    "the published plate at {rect:?} has its geometry from its fixed layout and no texels: its page is 2-D texture slot 1, which lives in GS memory and which a published snapshot does not carry"
                ),
                evidence: "the plate uses texture page (1, 0, 1, 36) on texture slot 1, which is filled from disc file 189 + 1"
                    .to_owned(),
            }),
        }
    }

    // ---- the portraits -----------------------------------------------------
    for portrait in &snapshot.portraits {
        out.state.push(format!(
            "Published portrait: speaker {}, visible {}, create bustup parameter {:?}, last mode {:?}, release count {}, {} direction and {} position request(s)",
            portrait.speaker,
            portrait.visible,
            portrait.create_parameter,
            portrait.last_mode,
            portrait.release_count,
            portrait.direction_requests,
            portrait.position_requests,
        ));
    }
    if snapshot.portraits.iter().any(|portrait| portrait.visible) {
        out.diagnostics.push(LiveMessageDiagnostic {
            code: "overlay.portrait-3d-not-drawn".to_owned(),
            summary: "a published bust-up is visible; it is a character drawn through the bust-up camera into the same target as the scene, so it is not an OverlayItem at all"
                .to_owned(),
            evidence: "the portrait visibility record creates the bust-up and configures its camera"
                .to_owned(),
        });
    } else {
        out.diagnostics.push(LiveMessageDiagnostic {
            code: "overlay.portrait-absent".to_owned(),
            summary: "no bust-up is published for this window, and none is invented: both bust-up slots are null in every software-renderer savestate this repository holds"
                .to_owned(),
            evidence: "only the portrait visibility record creates a bust-up"
                .to_owned(),
        });
    }

    if let Some(live) = snapshot.balloon.live.as_ref() {
        out.state.push(format!(
            "Published choice: {} ({:#04X}) at packet offset {}, {} option(s), cursor {}, timer \
             {}, elapsed {}, open clock {}, mirror {}, {}",
            match live.kind {
                lycoris_engine::message::BalloonKind::Cursor => "choice cursor",
                lycoris_engine::message::BalloonKind::Balloon => "choice balloon",
            },
            live.dispatch,
            live.record_offset,
            live.count,
            live.cursor,
            live.timer,
            live.elapsed,
            live.open_clock,
            live.mirror,
            if live.accepting_input {
                "reading the pad"
            } else {
                "opening"
            },
        ));
        if live.kind == lycoris_engine::message::BalloonKind::Cursor
            && let Some(pages) = cursor
        {
            let composed = pages.compose_selection(
                live.cursor_position,
                live.cursor_animation_elapsed,
                first_sequence + 1 + u32::try_from(out.items.len()).unwrap_or(0),
            )?;
            out.items.extend(composed.items);
            for image in composed.images {
                if !out.images.iter().any(|held| held.key == image.key) {
                    out.images.push(image);
                }
            }
        }
        if let Some(refused) = live.frame_refused {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.balloon-count-refused".to_owned(),
                summary: format!(
                    "the record asked for {refused} option(s); a balloon takes only 2, 3 or 4 options and draws no bubble for any other count, while the choice still runs"
                ),
                evidence: "an option count outside 2..=4 raises error 250"
                    .to_owned(),
            });
        }
        match balloon {
            Some(pages) => {
                let mut next = first_sequence + 1 + u32::try_from(out.items.len()).unwrap_or(0);
                let mut drawn = 0usize;
                let frame_rgba = pages.page.rgba(
                    &pages.frame_binding,
                    MAX_PAGE_BYTES,
                    MAX_PAGE_TEXELS,
                    MAX_PAGE_BYTES,
                )?;
                let frame_key = BalloonPage::key(&pages.frame_binding);
                let frame_page = lycoris_render::paf_draw::PageRef {
                    key: frame_key,
                    dimensions: frame_rgba.dimensions,
                };
                for frame in &live.frames {
                    let draw = lycoris_render::paf_draw::SequenceDraw {
                        paf: &pages.frame,
                        clock: frame.sequence.clock,
                        offset: frame.sequence.offset,
                        seed: frame.sequence.seed,

                        priority: u16::try_from(frame.sequence.depth).unwrap_or(u16::MAX),
                        colour: frame.sequence.colour,
                        scale: None,
                        translate: [0, 0],
                    };
                    let composed =
                        lycoris_render::paf_draw::sequence_items(&draw, Some(frame_page), next)?;
                    next = lycoris_render::paf_draw::next_sequence(next, &composed);
                    drawn += composed.items.len();
                    out.items.extend(composed.items);
                }
                let decoration_rgba = pages.page.rgba(
                    &pages.decoration_binding,
                    MAX_PAGE_BYTES,
                    MAX_PAGE_TEXELS,
                    MAX_PAGE_BYTES,
                )?;
                let decoration_key = BalloonPage::key(&pages.decoration_binding);
                let decoration_page = lycoris_render::paf_draw::PageRef {
                    key: decoration_key,
                    dimensions: decoration_rgba.dimensions,
                };
                for decoration in &live.decorations {
                    let draw = lycoris_render::paf_draw::SequenceDraw {
                        paf: &pages.decoration,
                        clock: decoration.sequence.clock,
                        offset: decoration.sequence.offset,
                        seed: decoration.sequence.seed,
                        priority: u16::try_from(decoration.sequence.depth).unwrap_or(u16::MAX),
                        colour: Some(decoration.colour),
                        scale: Some(decoration.scale),
                        translate: [0, 0],
                    };
                    let composed = lycoris_render::paf_draw::sequence_items(
                        &draw,
                        Some(decoration_page),
                        next,
                    )?;
                    next = lycoris_render::paf_draw::next_sequence(next, &composed);
                    drawn += composed.items.len();
                    out.items.extend(composed.items);
                }
                if drawn != 0 {
                    for (key, rgba) in
                        [(frame_key, &frame_rgba), (decoration_key, &decoration_rgba)]
                    {
                        if !out.images.iter().any(|held| held.key == key) {
                            out.images.push(OverlayImage::new(key, rgba)?);
                        }
                    }
                }
                out.state.push(format!(
                    "Balloon sequences: {} quad(s) from PAF slot {} members \
                     {BALLOON_FRAME_MEMBER}/{BALLOON_DECORATION_MEMBER}",
                    drawn,
                    paf::TALK_PAF_SLOT
                ));
            }
            None => out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.balloon-page-unresolved".to_owned(),
                summary: format!(
                    "a choice with {} option(s) is live and this caller supplied no balloon \
                     page: the bubbles are PAF slot {} member {BALLOON_FRAME_MEMBER} and the \
                     decorations member {BALLOON_DECORATION_MEMBER}, both sampling 2-D texture \
                     slot {}. The state is published and no rectangle is invented",
                    live.count,
                    paf::TALK_PAF_SLOT,
                    paf::SYSTEM_TEXTURE_SLOT
                ),
                evidence: "the balloon is PAF slot 3 members 3 and 4 on helper texture slot 0"
                    .to_owned(),
            }),
        }

        for (index, laid) in snapshot.balloon_options.iter().enumerate() {
            let revealed = laid.drawn;

            let bank = font::MESSAGE_BOX_BANK;

            let mut laid = laid.clone();
            if let Some(frame) = live.frames.get(index) {
                lycoris_engine::message::balloon::recolour_page(&mut laid, frame.text_colour);
                let jitter = [frame.jitter[0] as i32, frame.jitter[1] as i32];
                if jitter != [0, 0] {
                    lycoris_engine::message::window::translate_page(&mut laid, jitter);
                }
            }
            let laid = &laid;
            slots.extend(page_slots(laid, revealed, bank));
            pending.push(Pending {
                shadow_pass: true,
                bank,
                priority: BALLOON_TEXT_PRIORITY,
                run: TextRun {
                    source: format!("published choice option {index}"),
                    priority: BALLOON_TEXT_PRIORITY,
                    origin: [0, 0],
                    revealed,
                    total: laid.drawn,
                    text: text_of(laid),
                    quads: 0,
                    live_sprites: 0,
                    placement_deviation: None,
                    live_origin: None,
                    missing: Vec::new(),
                },
                page: laid.clone(),
                revealed,
                sprites: Vec::new(),
            });
        }
        if snapshot.balloon_options.is_empty() && live.count != 0 {
            out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.balloon-options-absent".to_owned(),
                summary: format!(
                    "the choice declares {} option(s) and the runtime laid none: the balloon's option walk found no text past the record",
                    live.count
                ),
                evidence: "the option walk reads each option up to an opcode-0 record"
                    .to_owned(),
            });
        }
    }

    let message_box_first = pending.len();
    let message_box_slots_from = slots.len();
    if let Some(window) = snapshot.windows.message_box
        && window.drawable()
    {
        let slide = window.offset();
        let priority = u16::try_from(window.priority.saturating_add(3)).unwrap_or(u16::MAX);
        for (index, laid) in snapshot.windows.message_box_text.iter().enumerate() {
            if laid.lines.is_empty() {
                continue;
            }
            let mut laid = laid.clone();
            lycoris_engine::message::window::translate_page(
                &mut laid,
                [plane_i16(slide[0]).into(), plane_i16(slide[1]).into()],
            );
            let revealed = laid.drawn;

            let bank = font::MESSAGE_BOX_BANK;
            slots.extend(page_slots(&laid, revealed, bank));
            pending.push(Pending {
                shadow_pass: true,
                bank,
                priority,
                run: TextRun {
                    source: if index == 0 {
                        "message box text".to_owned()
                    } else {
                        "message box options".to_owned()
                    },
                    priority,
                    origin: [
                        laid.lines.first().map_or(0, |line| line.x),
                        laid.lines.first().map_or(0, |line| line.y),
                    ],
                    revealed,
                    total: laid.drawn,
                    text: text_of(&laid),
                    quads: 0,
                    live_sprites: 0,
                    placement_deviation: None,
                    live_origin: None,
                    missing: Vec::new(),
                },
                page: laid,
                revealed,
                sprites: Vec::new(),
            });
        }
    }

    // ---- atlases, then quads ----------------------------------------------
    if !pending.is_empty() {
        let box_slots = slots.split_off(message_box_slots_from);
        let (atlases, mut images) =
            build_atlases(font, plate.local_tiles, &slots, first_key, raster)?;
        let (box_atlases, box_images) = build_atlases(
            font,
            snapshot.windows.message_box_local_tiles.as_deref(),
            &box_slots,
            first_key + 0x1000,
            raster,
        )?;
        images.extend(box_images);
        // Extend, never replace: the balloon's own 2-D page was already
        // uploaded above and its quads name it.
        for image in images {
            if !out.images.iter().any(|held| held.key == image.key) {
                out.images.push(image);
            }
        }

        let mut sequence = out
            .items
            .iter()
            .map(|item| item.sequence)
            .max()
            .map_or(first_sequence + 1, |value| value.saturating_add(1));
        for (index, item) in pending.into_iter().enumerate() {
            let Pending {
                page,
                revealed,
                priority,
                shadow_pass,
                bank,
                mut run,
                ..
            } = item;
            let mut missing = Vec::new();
            let ramp = name_ramps
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, ramp)| *ramp);
            // A departing plate can still reference the preceding file's local font.
            let own_atlases;
            let source_atlases = if let Some(ramp) = ramp
                && let Some(asset) = snapshot.windows.name_packets[ramp.record].as_ref()
                && page
                    .revealed_glyphs(revealed)
                    .any(|glyph| glyph.font_page == 0)
                && asset.local_tiles.as_deref().map(std::ptr::from_ref)
                    != plate.local_tiles.map(std::ptr::from_ref)
            {
                let (set, images) = build_atlases(
                    font,
                    asset.local_tiles.as_deref(),
                    &page_slots(&page, revealed, bank),
                    first_key + 0x2000 + ramp.record as u64 * 0x1000,
                    raster,
                )?;
                own_atlases = set;
                for image in images {
                    if !out.images.iter().any(|held| held.key == image.key) {
                        out.images.push(image);
                    }
                }
                &own_atlases
            } else if index >= message_box_first {
                &box_atlases
            } else {
                &atlases
            };
            let quads = text_layout::page_quads_in_bank(
                &page,
                source_atlases,
                revealed,
                bank,
                &mut missing,
            )?;
            run.quads = quads.len();
            run.missing = missing.iter().map(|(word, _)| *word).collect();
            match ramp {
                Some(ramp) => {
                    push_name_glyph_items(&mut out.items, &quads, priority, ramp, &mut sequence);
                }
                None => {
                    push_glyph_items(&mut out.items, &quads, priority, shadow_pass, &mut sequence);
                }
            }
            out.runs.push(run);
        }
    }

    // ---- the talk cursor ---------------------------------------------------
    //
    // Created **after** the glyphs, exactly as the game creates it: the
    // cursor's helper and the dialogue text share priority 50, and
    // `overlay::submission_order`'s creation-index tie-break is what puts the
    // indicator on top of the line.
    if let Some(clock) = snapshot.cursor {
        let next = first_sequence + 1 + u32::try_from(out.items.len()).unwrap_or(0);
        match cursor {
            Some(page) => {
                let composed = page.compose(clock, next)?;
                if composed.items.is_empty() {
                    out.diagnostics.push(LiveMessageDiagnostic {
                        code: "overlay.talk-cursor-empty-frame".to_owned(),
                        summary: format!(
                            "cursor mode 2 is live at clock {clock} and PAF slot 3 member \
                             {CURSOR_PAF_MEMBER} produced no drawable primitive at that clock: {}",
                            composed.notes.join("; ")
                        ),
                        evidence: "the cursor is PAF slot 3, member = its mode; the seed attribute is 0x50000000"
                            .to_owned(),
                    });
                }
                out.items.extend(composed.items);
                for image in composed.images {
                    if !out.images.iter().any(|held| held.key == image.key) {
                        out.images.push(image);
                    }
                }
            }
            None => out.diagnostics.push(LiveMessageDiagnostic {
                code: "overlay.talk-cursor-page-unresolved".to_owned(),
                summary: format!(
                    "page wait has raised cursor mode 2 at clock {clock}; its geometry is PAF slot 3 member {CURSOR_PAF_MEMBER} and its texels 2-D texture slot {CURSOR_TEXTURE_SLOT}, and this caller supplied neither"
                ),
                evidence: "a page wait sets cursor mode 2; the cursor is PAF slot 3, member = its mode"
                    .to_owned(),
            }),
        }
    }

    overlay::submission_order(&mut out.items);
    Ok(out)
}

/// Disc file holding the character parameter records.
pub const ROSTER_FILE: lycoris_core::DiskIndex = lycoris_core::DiskIndex(18);

pub const ROSTER_RECORD_COUNT: usize = 305;

pub const PLATE_TEXTURE_INDEX: u32 = 1;
/// Bytes either overlay asset file may occupy.
pub const MAX_OVERLAY_ASSET_BYTES: usize = 8 * 1024 * 1024;
/// Laid pages the live channel retains. A picture is selected from a bounded
/// mailbox, so the presenter never asks for a tick older than this.
pub const LIVE_PAGE_HISTORY: usize = 256;
/// The first sequence the message half of a presented frame claims. The three
/// fade slots take 0..2; the gap keeps a later fade producer from colliding.
pub const FIRST_MESSAGE_SEQUENCE: u32 = 8;

/// The roster names, as glyph ids, indexed by character.
#[derive(Debug, Default)]
pub struct RosterNames {
    names: Vec<Vec<u16>>,
}

impl RosterNames {
    pub fn load(
        source: &dyn lycoris_formats::source::AssetSource,
        build: lycoris_core::GameBuild,
    ) -> io::Result<Self> {
        let layout = lycoris_session_assets::item_names::roster_layout(build);
        let size = source.size(ROSTER_FILE)?;
        if size > MAX_OVERLAY_ASSET_BYTES as u64 {
            return Err(other(format!(
                "disc file {} is {size} bytes, above the {MAX_OVERLAY_ASSET_BYTES} byte budget",
                ROSTER_FILE.0
            )));
        }
        let raw = source.read_range(ROSTER_FILE, 0, size)?;
        let image = decompressed_block(raw, "the roster file")?;
        let mut names = Vec::new();
        names
            .try_reserve_exact(ROSTER_RECORD_COUNT)
            .map_err(io::Error::other)?;
        for index in 0..ROSTER_RECORD_COUNT {
            let at = index * layout.stride + layout.offset;
            let mut name = Vec::new();
            for word in 0..layout.words {
                let Some(bytes) = image.get(at + word * 2..at + word * 2 + 2) else {
                    break;
                };
                let value = u16::from_le_bytes([bytes[0], bytes[1]]);
                if value == 0 {
                    break;
                }
                name.push(value);
            }
            names.push(name);
        }
        Ok(Self { names })
    }

    /// The glyph ids for one roster character, empty when there are none.
    #[must_use]
    pub fn name(&self, character: u32) -> &[u16] {
        usize::try_from(character)
            .ok()
            .and_then(|index| self.names.get(index))
            .map_or(&[][..], Vec::as_slice)
    }

    #[must_use]
    pub fn records(&self) -> usize {
        self.names.len()
    }

    /// Records that carry at least one glyph word, for the report.
    #[must_use]
    pub fn named_records(&self) -> usize {
        self.names.iter().filter(|name| !name.is_empty()).count()
    }
}

/// One disc member, decompressed when it is stored as an `SLZ`/`SLE` chain.
fn decompressed_block(raw: Vec<u8>, what: &str) -> io::Result<Vec<u8>> {
    if raw.starts_with(b"SLZ") || raw.starts_with(b"SLE") {
        lycoris_formats::slz::decode_chain(&raw, MAX_OVERLAY_ASSET_BYTES, 1)?
            .into_iter()
            .next()
            .ok_or_else(|| other(format!("{what} decompressed to no block")))
    } else {
        Ok(raw)
    }
}

/// The name plate's own 2-D page, decoded off the disc.
#[derive(Debug, Clone)]
pub struct PlatePage {
    pub image: OverlayImage,
    pub texture: overlay::TextureRef,
    pub summary: String,
}

impl PlatePage {
    /// Disc file 190 through the plate's own [`NAME_PLATE_TEXTURE_PAGE`] binding.
    pub fn load(source: &dyn lycoris_formats::source::AssetSource) -> io::Result<Self> {
        let file = paf::texture_disc_file(PLATE_TEXTURE_INDEX)
            .ok_or_else(|| other("2-D texture index 1 outside texture file table"))?;
        let size = source.size(file)?;
        if size > MAX_OVERLAY_ASSET_BYTES as u64 {
            return Err(other(format!(
                "disc file {} is {size} bytes, above the {MAX_OVERLAY_ASSET_BYTES} byte budget",
                file.0
            )));
        }
        let raw = source.read_range(file, 0, size)?;
        let bytes = decompressed_block(raw, "the name plate page")?;
        let decoded = paf::TexturePageImage::new(bytes, 0, MAX_PAGE_BYTES)?;
        let [tcc, tfx, selector, psm] = NAME_PLATE_TEXTURE_PAGE;
        let psm = u8::try_from(psm).map_err(io::Error::other)?;
        let page = paf::TexturePage {
            page: None,
            psm: Some(psm),
            tcc: u8::try_from(tcc).unwrap_or_default(),
            tfx: u8::try_from(tfx).unwrap_or_default(),
            selector,
        };
        // The slot PSM is only the fallback for a `0xFF` operand; the plate names
        // its own, so the binding does not depend on a resident `TEX0` here.
        let binding = page.binding(psm);
        let rgba = decoded.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let uv = lycoris_render::sprites::page_uv(
            NAME_PLATE_SOURCE_UV,
            [
                u16::try_from(NAME_PLATE_WIDTH).map_err(io::Error::other)?,
                NAME_PLATE_HEIGHT,
            ],
            rgba.dimensions,
        )?;
        let key = TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(PLATE_TEXTURE_INDEX) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        };
        let summary = format!(
            "disc file {} decoded {}x{} through PSM {:#04X} CSA {} (TCC {}, TFX {}), sampling \
             texels ({}, {})..({}, {})",
            file.0,
            rgba.dimensions[0],
            rgba.dimensions[1],
            binding.psm,
            binding.csa,
            binding.tcc,
            binding.tfx,
            NAME_PLATE_SOURCE_UV[0],
            NAME_PLATE_SOURCE_UV[1],
            u32::from(NAME_PLATE_SOURCE_UV[0]) + NAME_PLATE_WIDTH.unsigned_abs(),
            u32::from(NAME_PLATE_SOURCE_UV[1]) + u32::from(NAME_PLATE_HEIGHT),
        );
        Ok(Self {
            image: OverlayImage::new(key, &rgba)?,
            texture: overlay::TextureRef { key, uv },
            summary,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CursorPage {
    pub selection_sequence: paf::Paf,
    pub selection_binding: paf::PageBinding,
    /// The evaluated-per-tick sequence.
    pub sequence: paf::Paf,
    /// The decoded page, under the primitive's own slot-8 binding.
    pub page: paf::TexturePageImage,
    /// The `TEX0` fields that binding programs.
    pub binding: paf::PageBinding,
    pub summary: String,
}

impl CursorPage {
    /// Read the sequence and the page.
    pub fn load(
        source: &dyn lycoris_formats::source::AssetSource,
        build: lycoris_core::GameBuild,
    ) -> io::Result<Self> {
        let archive = paf::read_archive(source, paf::TALK_PAF_ID, MAX_PAGE_BYTES)?
            .ok_or_else(|| other(format!("PAF archive {} is absent", paf::TALK_PAF_ID)))?;
        let sequence = archive
            .member(CURSOR_PAF_MEMBER, &paf::Limits::default())?
            .ok_or_else(|| {
                other(format!(
                    "PAF archive {} has no member {CURSOR_PAF_MEMBER}",
                    paf::TALK_PAF_ID
                ))
            })?;
        let selection_sequence = archive
            .member(1, &paf::Limits::default())?
            .ok_or_else(|| other("the selection cursor PAF member 1 is absent"))?;
        let selection_binding = selection_sequence
            .evaluate(0.0, [0, 0])
            .primitives
            .iter()
            .find_map(paf::Primitive::page)
            .ok_or_else(|| other("the selection cursor names no texture page"))?
            .binding(paf::PSMT8H);
        let page = paf::read_system_page(build, MAX_PAGE_BYTES)?;

        let evaluated = sequence.evaluate(0.0, CURSOR_SEQUENCE_OFFSET);
        let texture_page = evaluated
            .primitives
            .iter()
            .find_map(paf::Primitive::page)
            .ok_or_else(|| other("the cursor sequence's first frame names no texture page"))?;

        let binding = texture_page.binding(paf::PSMT8H);
        let dimensions = page.dimensions(MAX_PAGE_BYTES)?;
        let summary = format!(
            "PAF archive {} member {CURSOR_PAF_MEMBER}: {} primitive(s), duration {}, texture slot \
             {} decoded {}x{} through PSM {:#04X} CSA {} (TCC {}, TFX {})",
            paf::TALK_PAF_ID,
            sequence.primitive_count,
            sequence.duration,
            texture_page.texture_slot(0, CURSOR_TEXTURE_SLOT),
            dimensions[0],
            dimensions[1],
            binding.psm,
            binding.csa,
            binding.tcc,
            binding.tfx,
        );
        Ok(Self {
            selection_sequence,
            selection_binding,
            sequence,
            page,
            binding,
            summary,
        })
    }

    #[must_use]
    pub fn key(&self) -> TextureKey {
        Self::binding_key(&self.binding)
    }

    fn binding_key(binding: &paf::PageBinding) -> TextureKey {
        TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(CURSOR_TEXTURE_SLOT) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        }
    }

    pub fn compose(&self, clock: f32, first_sequence: u32) -> io::Result<SpriteComposition> {
        self.compose_at(
            &self.sequence,
            &self.binding,
            CURSOR_SEQUENCE_OFFSET,
            false,
            clock,
            first_sequence,
        )
    }

    fn compose_selection(
        &self,
        position: [f32; 2],
        clock: f32,
        first_sequence: u32,
    ) -> io::Result<SpriteComposition> {
        self.compose_at(
            &self.selection_sequence,
            &self.selection_binding,
            [plane_i16(position[0]), plane_i16(position[1])],
            true,
            clock,
            first_sequence,
        )
    }

    fn compose_at(
        &self,
        sequence: &paf::Paf,
        binding: &paf::PageBinding,
        offset: [i16; 2],
        ping_pong: bool,
        clock: f32,
        first_sequence: u32,
    ) -> io::Result<SpriteComposition> {
        use lycoris_render::sprites;
        let mut out = SpriteComposition::default();
        let duration = f32::from(sequence.duration);
        let cycle = if clock.is_finite() && duration > 0.0 {
            clock.rem_euclid(duration * if ping_pong { 2.0 } else { 1.0 })
        } else {
            0.0
        };
        let reversed = ping_pong && cycle >= duration;
        let phase = if reversed {
            2.0 * duration - cycle
        } else {
            cycle
        };
        // Member 1 has mode 2 (ping-pong) and absolute scale keyframes.
        // A reverse run reapplies reached blocks from the last backward;
        // it does not restart the pulse or choose the preceding forward key.
        let evaluated = if reversed {
            let mut reflected = sequence.clone();
            reflected.blocks.extend(
                sequence
                    .blocks
                    .iter()
                    .rev()
                    .take_while(|block| f32::from(block.timestamp) >= phase)
                    .cloned(),
            );
            reflected.evaluate(duration, offset)
        } else {
            sequence.evaluate(phase, offset)
        };
        let rgba = self
            .page
            .rgba(binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let key = Self::binding_key(binding);
        let mut next = first_sequence;
        for (index, primitive) in evaluated.primitives.iter().enumerate() {
            if primitive.hidden(paf::CURSOR_SEED_ATTRIBUTE) {
                continue;
            }
            let (Some(source_uv), Some(size)) = (primitive.source_uv, primitive.size) else {
                out.notes.push(format!(
                    "primitive {index} has no source uv or size at clock {phase}, so it addresses \
                     no texels"
                ));
                continue;
            };
            let uv = sprites::page_uv(source_uv, size, rgba.dimensions)?;
            let Some(item) = sprites::paf_item(
                primitive,
                paf::CURSOR_SEED_ATTRIBUTE,
                Some(overlay::TextureRef { key, uv }),
                overlay::priority::TALK_CURSOR,
                next,
            )?
            else {
                continue;
            };
            if !out.images.iter().any(|held| held.key == key) {
                out.images.push(OverlayImage::new(key, &rgba)?);
            }
            out.items.push(item);
            next += 1;
        }
        Ok(out)
    }
}

#[derive(Debug, Clone)]
pub struct BalloonPage {
    pub frame: paf::Paf,

    pub decoration: paf::Paf,
    /// `ucSystemTextureDat`, 2-D texture slot 0.
    pub page: paf::TexturePageImage,
    /// The binding the bubble's own slot-8 word programs.
    pub frame_binding: paf::PageBinding,
    /// The decoration's.
    pub decoration_binding: paf::PageBinding,
    pub summary: String,
}

impl BalloonPage {
    pub fn load(
        source: &dyn lycoris_formats::source::AssetSource,
        build: lycoris_core::GameBuild,
    ) -> io::Result<Self> {
        let archive = paf::read_archive(source, paf::TALK_PAF_ID, MAX_PAGE_BYTES)?
            .ok_or_else(|| other(format!("PAF archive {} is absent", paf::TALK_PAF_ID)))?;
        let member = |index: usize| -> io::Result<paf::Paf> {
            archive
                .member(index, &paf::Limits::default())?
                .ok_or_else(|| {
                    other(format!(
                        "PAF archive {} has no member {index}",
                        paf::TALK_PAF_ID
                    ))
                })
        };
        let frame = member(BALLOON_FRAME_MEMBER)?;
        let decoration = member(BALLOON_DECORATION_MEMBER)?;
        let page = paf::read_system_page(build, MAX_PAGE_BYTES)?;
        let binding_of = |sequence: &paf::Paf| -> io::Result<paf::PageBinding> {
            let evaluated = sequence.evaluate(0.0, [0, 0]);
            let word = evaluated
                .primitives
                .iter()
                .find_map(paf::Primitive::page)
                .ok_or_else(|| other("a balloon sequence names no texture page"))?;
            Ok(word.binding(paf::PSMT8H))
        };
        let frame_binding = binding_of(&frame)?;
        let decoration_binding = binding_of(&decoration)?;
        let summary = format!(
            "PAF archive {} members {BALLOON_FRAME_MEMBER} ({} primitive(s), duration {}) and \
             {BALLOON_DECORATION_MEMBER} ({} primitive(s), duration {}); texels from 2-D texture \
             slot {} through PSM {:#04X}/{:#04X}",
            paf::TALK_PAF_ID,
            frame.primitive_count,
            frame.duration,
            decoration.primitive_count,
            decoration.duration,
            paf::SYSTEM_TEXTURE_SLOT,
            frame_binding.psm,
            decoration_binding.psm,
        );
        Ok(Self {
            frame,
            decoration,
            page,
            frame_binding,
            decoration_binding,
            summary,
        })
    }

    /// The [`TextureKey`] one of the two bindings uploads under, in the same
    /// band [`CursorPage::key`] uses so a frame holding both shares one upload.
    #[must_use]
    fn key(binding: &paf::PageBinding) -> TextureKey {
        TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(paf::SYSTEM_TEXTURE_SLOT) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        }
    }
}

pub const WINDOW_FRAME_ARCHIVE: u32 = lycoris_engine::message::window::WINDOW_PAF_ID;

#[derive(Debug, Clone)]
// Members 2 (list) and 3 (cursor) are loaded with the frame but are not yet drawn.
#[allow(dead_code)]
pub struct WindowFramePage {
    pub frame: paf::Paf,

    pub list: paf::Paf,

    pub cursor: paf::Paf,
    /// 2-D texture slot 1.
    pub page: paf::TexturePageImage,
    pub frame_binding: paf::PageBinding,

    pub frame_bindings: Vec<paf::PageBinding>,
    pub list_binding: paf::PageBinding,

    pub list_bindings: Vec<paf::PageBinding>,
    /// Member 3 names **no** slot-8 word at any clock, because it draws
    /// nothing of its own: its six frames write only member 2 primitive 1's
    /// four corner colours, the ramp that fades the choice underline in. It is
    /// composed onto the decoration's own primitive rather than drawn, so
    /// there is nothing to bind here and the field says so rather than
    /// inventing one.
    pub cursor_binding: Option<paf::PageBinding>,
    pub summary: String,
}

impl WindowFramePage {
    /// Archive [`WINDOW_FRAME_ARCHIVE`]'s members 1, 2 and 3 plus disc file
    /// 190.
    pub fn load(source: &dyn lycoris_formats::source::AssetSource) -> io::Result<Self> {
        use lycoris_engine::message::window;
        let archive = paf::read_archive(source, WINDOW_FRAME_ARCHIVE, MAX_PAGE_BYTES)?
            .ok_or_else(|| other(format!("PAF archive {WINDOW_FRAME_ARCHIVE} is absent")))?;
        let member = |index: usize| -> io::Result<paf::Paf> {
            archive
                .member(index, &paf::Limits::default())?
                .ok_or_else(|| {
                    other(format!(
                        "PAF archive {WINDOW_FRAME_ARCHIVE} has no member {index}"
                    ))
                })
        };
        let frame = member(window::WINDOW_FRAME_MEMBER)?;
        let list = member(window::WINDOW_LIST_MEMBER)?;
        let cursor = member(window::WINDOW_CURSOR_MEMBER)?;
        let file = paf::texture_disc_file(u32::from(window::WINDOW_TEXTURE_SLOT))
            .ok_or_else(|| other("2-D texture index 1 outside texture file table"))?;
        let size = source.size(file)?;
        if size > MAX_OVERLAY_ASSET_BYTES as u64 {
            return Err(other(format!(
                "disc file {} is {size} bytes, above the {MAX_OVERLAY_ASSET_BYTES} byte budget",
                file.0
            )));
        }
        let raw = source.read_range(file, 0, size)?;
        let bytes = decompressed_block(raw, "the window frame page")?;
        let page = paf::TexturePageImage::new(bytes, 0, MAX_PAGE_BYTES)?;
        let binding_of = |sequence: &paf::Paf| -> Option<paf::PageBinding> {
            let evaluated = sequence.evaluate(0.0, [0, 0]);
            let word = evaluated.primitives.iter().find_map(paf::Primitive::page)?;
            Some(word.binding(paf::PSMT8H))
        };
        let frame_binding =
            binding_of(&frame).ok_or_else(|| other("PAF slot 1 member 1 names no texture page"))?;
        let frame_bindings: Vec<paf::PageBinding> = frame
            .evaluate(0.0, [0, 0])
            .primitives
            .iter()
            .map(|primitive| {
                primitive
                    .page()
                    .map_or(frame_binding, |word| word.binding(paf::PSMT8H))
            })
            .collect();
        let list_binding =
            binding_of(&list).ok_or_else(|| other("PAF slot 1 member 2 names no texture page"))?;
        let list_bindings: Vec<paf::PageBinding> = list
            .evaluate(0.0, [0, 0])
            .primitives
            .iter()
            .map(|primitive| {
                primitive
                    .page()
                    .map_or(list_binding, |word| word.binding(paf::PSMT8H))
            })
            .collect();
        let cursor_binding = binding_of(&cursor);
        let summary = format!(
            "PAF archive {WINDOW_FRAME_ARCHIVE} members {} ({} primitive(s), duration {}), {} ({} \
             primitive(s), duration {}) and {} ({} primitive(s), duration {}); texels from 2-D \
             texture slot {} (disc file {}) through PSM {:#04X}",
            window::WINDOW_FRAME_MEMBER,
            frame.primitive_count,
            frame.duration,
            window::WINDOW_LIST_MEMBER,
            list.primitive_count,
            list.duration,
            window::WINDOW_CURSOR_MEMBER,
            cursor.primitive_count,
            cursor.duration,
            window::WINDOW_TEXTURE_SLOT,
            file.0,
            frame_binding.psm,
        );
        Ok(Self {
            frame,
            list,
            cursor,
            page,
            frame_binding,
            frame_bindings,
            list_binding,
            list_bindings,
            cursor_binding,
            summary,
        })
    }

    /// The upload key one of the three bindings takes, in the same band the
    /// other page producers use so a frame holding several shares one upload.
    #[must_use]
    fn key(binding: &paf::PageBinding) -> TextureKey {
        TextureKey {
            id: PAGE_FIRST_KEY
                + (u64::from(lycoris_engine::message::window::WINDOW_TEXTURE_SLOT) << 16)
                + (u64::from(binding.psm) << 8)
                + u64::from(binding.csa),
            revision: 1,
        }
    }
}

pub const BALLOON_FRAME_MEMBER: usize = 3;

pub const BALLOON_DECORATION_MEMBER: usize = 4;

pub const BALLOON_TEXT_PRIORITY: u16 = overlay::priority::DIALOGUE_TEXT;

/// Everything the presenter needs to draw a published message, read once per
/// session from the source the session itself was opened from.
///
/// A missing part is a **note**, never a failure: an event with no readable
/// plate page still shows its dialogue line, and the report says which producer
/// was left out and why.
pub struct OverlayAssets {
    pub font: Font,
    pub(crate) pause: Option<crate::pause_draw::PauseArtwork>,
    pub(crate) battle_in: Option<crate::battle_in_pass::BattleInArtwork>,
    #[cfg(feature = "step2-debug")]
    pub(crate) debug_font: Option<crate::debug_menu::DebugFont>,
    pub roster: Option<RosterNames>,
    pub plate: Option<PlatePage>,
    pub cursor: Option<CursorPage>,

    pub balloon: Option<BalloonPage>,

    pub window_frame: Option<WindowFramePage>,

    pub item_card: Option<crate::item_window_draw::CampCardPage>,
    pub camp_menu: Option<crate::camp_menu_draw::CampMenuPage>,
    pub camp_items: Option<crate::camp_items_draw::CampItemsPage>,
    pub(crate) battle_tactics: Option<crate::battle_tactics_draw::TacticsDrawPage>,
    pub(crate) battle_results: Option<crate::battle_results_draw::ResultsDrawPage>,
    pub link_camp: Option<crate::link_camp_draw::LinkCampPage>,
    pub warp_window: Option<crate::warp_window_draw::WarpWindowPage>,
    pub friend_dictionary: Option<crate::friend_dictionary_draw::FriendDictionaryPage>,
    pub clock_window: Option<crate::clock_window_draw::ClockWindowPage>,
    pub map_name_packets: Option<crate::item_window_draw::MapNamePackets>,

    pub obi: Option<lycoris_render::obi_mesh::ObiPackage>,
    /// The release this source identified as, so the font option can refuse the
    /// Japanese one by the disc's own contents rather than by a path or a file name.
    pub build: lycoris_core::GameBuild,
    /// The message font actually in force. `GameGlyphs` unless an outline font
    /// was both asked for and resolved.
    pub message_font: lycoris_render::font_glyphs::MessageFont,
    /// The resolved outline font, when one is in force.
    pub glyph_font: Option<std::sync::Mutex<lycoris_render::font_glyphs::GlyphFont>>,
    /// The cut in force, when the resolved file is one of the family's own.
    pub message_font_cut: Option<lycoris_render::font_glyphs::TektonCut>,
    /// Texels per cell unit the outline raster fills a cell at,
    /// `[across, down]`.
    pub cell_scale: [u32; 2],
    /// What the outline raster puts in a cell. The option's own path is
    /// [`lycoris_render::font_glyphs::CellFormat::SignedDistance`]; the colour
    /// raster stays reachable through `LYCORIS_MESSAGE_FONT_CELLS=colour` for
    /// a same-binary comparison.
    pub cell_format: lycoris_render::font_glyphs::CellFormat,
    /// One line for the settings panel and the report: what the option did,
    /// and — when it could not — what the session needs.
    pub message_font_status: String,
    pub notes: Vec<String>,
}

impl OverlayAssets {
    /// Open the source, identify the build from its own contents and read the
    /// font, the roster names and the plate page.
    ///
    /// The font is required — without it there is no glyph metric and no page
    /// can be laid out — so its failure is the only one that refuses.
    ///
    /// `request` is the session's message-font choice, resolved here because
    /// resolving it needs the release this source identifies as.
    pub fn load_with_font(
        path: &std::path::Path,
        request: &MessageFontRequest,
    ) -> io::Result<Self> {
        let mut assets = Self::load_parts(path)?;
        assets.attach_message_font(request);
        Ok(assets)
    }

    /// Resolve [`MessageFontRequest`] against this source's release and the
    /// installed fonts, and record what happened in
    /// [`Self::message_font_status`].
    ///
    /// Nothing here can fail the session: an unavailable font leaves the
    /// default raster in place and says what the session would need.
    pub fn attach_message_font(&mut self, request: &MessageFontRequest) {
        self.resolve_message_font(request);
        // The report and the diagnostics drawer read `notes`; the panel reads
        // `message_font_status`. Both say the same sentence.
        self.notes
            .retain(|note| !note.starts_with("overlay.message-font:"));
        self.notes.push(format!(
            "overlay.message-font: {}",
            self.message_font_status
        ));
    }

    fn resolve_message_font(&mut self, request: &MessageFontRequest) {
        use lycoris_render::font_glyphs::{self as glyphs, MessageFont};
        self.message_font = MessageFont::GameGlyphs;
        self.glyph_font = None;
        self.message_font_cut = None;
        let across = glyphs::round_cell_scale(match request.cell_scale {
            0 => glyphs::DEFAULT_CELL_SCALE,
            scale => scale.min(glyphs::MAX_CELL_SCALE),
        });
        self.cell_scale = [across, across * glyphs::CELL_ASPECT];
        // The measurement control the wave's rules ask for instead of a revert
        // build: the same binary can fill the cells the way the box-filtered
        // colour raster did, so the two can be compared without rebuilding.
        // Anything but `colour` — including the variable being absent, which is
        // every ordinary run — is the signed distance field.
        self.cell_format = match std::env::var_os("LYCORIS_MESSAGE_FONT_CELLS") {
            Some(value) if value == "colour" || value == "color" => glyphs::CellFormat::Colour,
            _ => glyphs::CellFormat::SignedDistance,
        };
        if request.mode == MessageFont::GameGlyphs {
            self.message_font_status =
                "message font: the game's own glyph images in disc file 26 (the default)"
                    .to_owned();
            return;
        }
        if let Err(reason) = glyphs::switchable(self.build) {
            self.message_font_status = format!(
                "message font: unavailable for this release — {reason}. The game's own glyph \
                 images in disc file 26 are drawn"
            );
            return;
        }
        // A file the user named wins, and its own name says which cut it is; a
        // face that is not one of the family's is drawn unfitted.
        let named = request.path.clone().filter(|path| path.is_file());
        let (cut, file) = match named {
            Some(path) => {
                let cut = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(glyphs::TektonCut::from_file_name);
                (cut, path)
            }
            None => match glyphs::resolve_cut(request.cut) {
                Some((cut, path)) => (Some(cut), path),
                None => {
                    self.message_font_status = format!(
                        "message font: no cut of {} was found. Install one, or name the file \
                         with --message-font-file: the font is not distributed with this \
                         workspace, and no substitute face is used. Searched {}",
                        glyphs::TEKTON_FAMILY,
                        glyphs::font_directories()
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>()
                            .join("; ")
                    );
                    return;
                }
            },
        };
        match glyphs::GlyphFont::load(&file, cut).and_then(|mut font| {
            // SDF cells ignore the text bank's palette. Prepare their mapped
            // repertoire once while assets load, before any moving window.
            if self.cell_format == glyphs::CellFormat::SignedDistance {
                font.prepare_mapped_cells(
                    self.cell_scale,
                    glyphs::BankPalette::DIALOGUE,
                    self.cell_format,
                )?;
            }
            Ok(font)
        }) {
            Ok(font) => {
                let asked = request.cut.unwrap_or(glyphs::DEFAULT_CUT);
                let substituted = match cut {
                    Some(cut) if cut != asked && request.path.is_none() => {
                        format!(
                            " ({} is not installed, so this cut was used)",
                            asked.label()
                        )
                    }
                    _ => String::new(),
                };
                self.message_font_status = format!(
                    "message font: {} {} at {}{substituted} — {} of {} mapped glyph(s) \
                     outlined, horizontal scale {:.4}, outline grown {:+.2} cell units, {}, {}x{} \
                     texels per cell unit, cells hold {}",
                    glyphs::TEKTON_FAMILY,
                    cut.map_or("(an unmeasured face)", glyphs::TektonCut::label),
                    file.display(),
                    font.mapped_glyphs(),
                    glyphs::GLYPH_CHARS.len(),
                    cut.map_or(1.0, glyphs::TektonCut::x_scale),
                    cut.map_or(0.0, glyphs::TektonCut::grow),
                    format!(
                        "each glyph scaled and placed on the shipped art's own fill box \
                         ({} measured rows)",
                        glyphs::SHIPPED_FILL.len()
                    ),
                    self.cell_scale[0],
                    self.cell_scale[1],
                    match self.cell_format {
                        glyphs::CellFormat::SignedDistance => format!(
                            "the signed distance to the fill's edge over \
                             +/-{:.0} cell units, antialiased per pixel by the overlay shader",
                            glyphs::SDF_RANGE
                        ),
                        glyphs::CellFormat::Colour =>
                            "the box-filtered CLUT colour (LYCORIS_MESSAGE_FONT_CELLS=colour)"
                                .to_owned(),
                    },
                );
                self.message_font = MessageFont::TektonPro;
                self.message_font_cut = cut;
                self.glyph_font = Some(std::sync::Mutex::new(font));
            }
            Err(error) => {
                self.message_font_status = format!(
                    "message font: {} did not load ({error}); the game's own glyph images in disc \
                     file 26 are drawn",
                    file.display()
                );
            }
        }
    }

    /// The raster the composer should use this frame.
    #[must_use]
    pub fn glyph_raster(&self) -> Option<GlyphRaster<'_>> {
        self.glyph_font.as_ref().map(|font| GlyphRaster {
            font,
            cell_scale: self.cell_scale,
            format: self.cell_format,
        })
    }

    fn load_parts(path: &std::path::Path) -> io::Result<Self> {
        let source = lycoris_formats::source::open_source(
            path,
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let build = lycoris_formats::build::identify(source.as_ref())?.build;
        let font = Font::load(source.as_ref(), build, &font::Limits::default())?;
        let mut notes = Vec::new();
        let roster = match RosterNames::load(source.as_ref(), build) {
            Ok(roster) => {
                notes.push(format!(
                    "overlay.roster: disc file {} gave {} record(s), {} of them named",
                    ROSTER_FILE.0,
                    roster.records(),
                    roster.named_records()
                ));
                Some(roster)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.roster-unreadable: disc file {} did not answer the character \
                     parameter records ({error}); a name plate is raised without its text rather \
                     than with an invented one",
                    ROSTER_FILE.0
                ));
                None
            }
        };
        let plate = match PlatePage::load(source.as_ref()) {
            Ok(page) => {
                notes.push(format!("overlay.plate: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.name-plate-page-unreadable: 2-D texture slot 1 (disc file {}) did not decode ({error}); the plate's geometry is still known from its fixed layout but no texel is substituted for it",
                    paf::texture_disc_file(PLATE_TEXTURE_INDEX).map_or(0, |file| file.0)
                ));
                None
            }
        };
        let cursor = match CursorPage::load(source.as_ref(), build) {
            Ok(page) => {
                notes.push(format!("overlay.talk-cursor: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.talk-cursor-unreadable: PAF archive {} member {CURSOR_PAF_MEMBER} or \
                     2-D texture slot {CURSOR_TEXTURE_SLOT} did not decode ({error}); the advance \
                     indicator is named every run rather than drawn from an invented rectangle",
                    paf::TALK_PAF_ID
                ));
                None
            }
        };
        let balloon = match BalloonPage::load(source.as_ref(), build) {
            Ok(page) => {
                notes.push(format!("overlay.balloon: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.balloon-unreadable: PAF archive {} members {BALLOON_FRAME_MEMBER} \
                     and {BALLOON_DECORATION_MEMBER} or 2-D texture slot {} did not decode \
                     ({error}); a live choice is reported rather than drawn from an invented \
                     rectangle",
                    paf::TALK_PAF_ID,
                    paf::SYSTEM_TEXTURE_SLOT
                ));
                None
            }
        };
        let window_frame = match WindowFramePage::load(source.as_ref()) {
            Ok(page) => {
                notes.push(format!("overlay.window-frame: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.window-frame-unreadable: PAF archive {WINDOW_FRAME_ARCHIVE} members 1, 2 and 3 or 2-D texture slot {} did not decode ({error}); a live message box window is reported rather than drawn from an invented rectangle",
                    lycoris_engine::message::window::WINDOW_TEXTURE_SLOT
                ));
                None
            }
        };
        let item_card = match crate::item_window_draw::CampCardPage::load(source.as_ref(), build) {
            Ok(page) => {
                notes.push(format!("overlay.item-window: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.item-window-unreadable: ev item get card's camp PAF members {}/{} or one of its three disc sources did not decode ({error}); a live card is reported rather than drawn from an invented rectangle",
                    lycoris_engine::message::item_window::CARD_SETUP_PAF,
                    lycoris_engine::message::item_window::CARD_ENTRY_PAF,
                ));
                None
            }
        };
        let warp_window =
            match crate::warp_window_draw::WarpWindowPage::load(source.as_ref(), build) {
                Ok(page) => {
                    notes.push(format!("overlay.warp-window: {}", page.summary));
                    Some(page)
                }
                Err(error) => {
                    notes.push(format!("overlay.warp-window-unreadable: {error}"));
                    None
                }
            };
        let camp_menu = match crate::camp_menu_draw::CampMenuPage::load(source.as_ref(), build) {
            Ok(page) => {
                notes.push(format!("overlay.camp-menu: {}", page.summary));
                Some(page)
            }
            Err(error) => {
                notes.push(format!("overlay.camp-menu-unreadable: {error}"));
                None
            }
        };
        let camp_items = match crate::camp_items_draw::CampItemsPage::load(source.as_ref(), build) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.camp-items-unreadable: {error}"));
                None
            }
        };
        let battle_tactics =
            match crate::battle_tactics_draw::TacticsDrawPage::load(source.as_ref(), build) {
                Ok(page) => Some(page),
                Err(error) => {
                    notes.push(format!("overlay.battle-tactics-unreadable: {error}"));
                    None
                }
            };
        let battle_results =
            match crate::battle_results_draw::ResultsDrawPage::load(source.as_ref(), build) {
                Ok(page) => Some(page),
                Err(error) => {
                    notes.push(format!("overlay.battle-results-unreadable: {error}"));
                    None
                }
            };
        let link_camp = match crate::link_camp_draw::LinkCampPage::load(source.as_ref(), build) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.camp-link-unreadable: {error}"));
                None
            }
        };
        let friend_dictionary = match crate::friend_dictionary_draw::FriendDictionaryPage::load(
            source.as_ref(),
            build,
            path.to_owned(),
        ) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.friend-dictionary-unreadable: {error}"));
                None
            }
        };
        let clock_window = match crate::clock_window_draw::ClockWindowPage::load(source.as_ref()) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.clock-unreadable: {error}"));
                None
            }
        };
        let obi = match Self::load_obi(source.as_ref()) {
            Ok(package) => {
                notes.push(format!("overlay.obi: {}", package.summary()));
                Some(package)
            }
            Err(error) => {
                notes.push(format!(
                    "overlay.obi-package-unreadable: letterbox run creates entity {} and loads modelling selector {} — {} — and this session could not read it ({error}); a raised obi falls back to overlay::obi_fallback_bars, two flat rectangles at the transcribed placement, and says so per picture",
                    lycoris_engine::message::obi::OBI_ENTITY,
                    lycoris_render::obi_mesh::OBI_MODEL_SELECTOR,
                    lycoris_render::obi_mesh::obi_package_address()
                        .unwrap_or_else(|| "no address".to_owned()),
                ));
                None
            }
        };
        let pause = match crate::pause_draw::PauseArtwork::load(build) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.pause-artwork-unreadable: {error}"));
                None
            }
        };
        let battle_in = match crate::battle_in_pass::BattleInArtwork::load(build) {
            Ok(artwork) => Some(artwork),
            Err(error) => {
                notes.push(format!("overlay.battle-entry-mask-unreadable: {error}"));
                None
            }
        };
        #[cfg(feature = "step2-debug")]
        let debug_font = match crate::debug_menu::DebugFont::load(source.as_ref()) {
            Ok(page) => Some(page),
            Err(error) => {
                notes.push(format!("overlay.debug-font-unreadable: {error}"));
                None
            }
        };
        Ok(Self {
            font,
            pause,
            battle_in,
            #[cfg(feature = "step2-debug")]
            debug_font,
            roster,
            plate,
            cursor,
            balloon,
            window_frame,
            item_card,
            camp_menu,
            camp_items,
            battle_tactics,
            battle_results,
            link_camp,
            warp_window,
            clock_window,
            friend_dictionary,
            map_name_packets: Some(crate::item_window_draw::MapNamePackets::new(
                path.to_owned(),
                build,
            )),
            obi,
            build,
            message_font: lycoris_render::font_glyphs::MessageFont::GameGlyphs,
            glyph_font: None,
            message_font_cut: None,
            cell_scale: [
                lycoris_render::font_glyphs::DEFAULT_CELL_SCALE,
                lycoris_render::font_glyphs::DEFAULT_CELL_SCALE
                    * lycoris_render::font_glyphs::CELL_ASPECT,
            ],
            cell_format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
            message_font_status: String::new(),
            notes,
        })
    }

    fn load_obi(
        source: &dyn lycoris_formats::source::AssetSource,
    ) -> io::Result<lycoris_render::obi_mesh::ObiPackage> {
        let address = lycoris_render::obi_mesh::obi_package_address().ok_or_else(|| {
            other(format!(
                "entity {} is outside entity file lookup' groups",
                lycoris_engine::message::obi::OBI_ENTITY
            ))
        })?;
        let parsed: lycoris_formats::vfs::Address = address.parse()?;
        let bytes = lycoris_formats::vfs::Vfs::new(
            source,
            lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
        )
        .read(&parsed)?;
        if bytes.len() > MAX_OVERLAY_ASSET_BYTES {
            return Err(other(format!(
                "{address} is {} bytes, above the {MAX_OVERLAY_ASSET_BYTES} byte budget",
                bytes.len()
            )));
        }
        lycoris_render::obi_mesh::ObiPackage::load(&address, &bytes)
    }
}

/// One Run's message layout, as the simulation worker published it.
#[derive(Debug, Clone)]
pub struct LivePage {
    pub epoch: u64,
    pub tick: u64,
    pub page: Option<LaidPage>,

    pub name_character: Option<u32>,

    pub name_packet: Option<std::sync::Arc<[u8]>>,

    pub local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
}

/// The name-only assets published for one Run. All three values are tied to
/// the same [`LivePage`] tick; in particular, `simple_packet` is never resolved
/// independently from the dialogue attachment.
#[derive(Debug, Clone, Copy, Default)]
pub struct PublishedNameAsset<'a> {
    pub character: Option<u32>,
    pub simple_packet: Option<&'a [u8]>,
    pub local_tiles: Option<&'a lycoris_formats::font::TilePage>,
}

#[derive(Debug, Default)]
pub struct LiveOverlayChannel {
    pages: std::sync::Mutex<std::collections::VecDeque<LivePage>>,
}

impl LiveOverlayChannel {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Publish one Run's page. A poisoned lock is dropped rather than
    /// propagated: a missing page is a stated absence, never a failed picture.
    pub fn publish(&self, page: LivePage) {
        let Ok(mut pages) = self.pages.lock() else {
            return;
        };
        while pages.len() >= LIVE_PAGE_HISTORY {
            pages.pop_front();
        }
        pages.push_back(page);
    }

    /// The page published for exactly `tick` under `epoch`, if it is still kept.
    #[must_use]
    pub fn page_at(&self, epoch: u64, tick: u64) -> Option<LivePage> {
        let pages = self.pages.lock().ok()?;
        pages
            .iter()
            .rev()
            .find(|entry| entry.epoch == epoch && entry.tick == tick)
            .cloned()
    }

    #[must_use]
    pub fn retained(&self) -> usize {
        self.pages.lock().map_or(0, |pages| pages.len())
    }
}

/// What one presented picture's 2-D pass draws.
#[derive(Debug, Default, Clone)]
pub struct PresentedOverlay {
    pub items: Vec<OverlayItem>,
    pub images: Vec<OverlayImage>,
    /// Fade slots that published a quad this tick.
    pub fades: usize,
    /// Glyph quads the dialogue line and the name plate contributed.
    pub glyphs: usize,

    pub cursors: usize,

    pub window_open: bool,

    pub obi_bands: usize,
    /// True when those quads came from `2140#0.4/1~0` rather than from
    /// [`overlay::obi_fallback_bars`].
    pub obi_mesh: bool,

    pub obi_ramp: f32,

    pub windows_open: Vec<u32>,

    pub message_box: Option<(u32, u8, u8)>,

    pub window_input_ready: bool,

    pub window_frame_quads: usize,

    pub item_card_quads: usize,
    /// One line per producer that was read and not drawn.
    pub diagnostics: Vec<String>,
}

/// The sequence-id band the window frame's own primitives take, clear of
/// [`FIRST_MESSAGE_SEQUENCE`]'s.
pub const WINDOW_FRAME_FIRST_SEQUENCE: u32 = 4096;

fn draw_window_frame(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    pages: &WindowFramePage,
    window: &lycoris_engine::message::window::MessageBoxSnapshot,
) -> io::Result<usize> {
    use lycoris_engine::message::window;
    let layout = window.layout;
    let offset = window.offset();
    let slide = [plane_i16(offset[0]), plane_i16(offset[1])];

    let clock = window.frame_clock();
    let mut drawn = 0usize;
    let upload = |images: &mut Vec<OverlayImage>,
                  binding: &paf::PageBinding|
     -> io::Result<lycoris_render::paf_draw::PageRef> {
        let rgba = pages
            .page
            .rgba(binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let key = WindowFramePage::key(binding);
        let reference = lycoris_render::paf_draw::PageRef {
            key,
            dimensions: rgba.dimensions,
        };
        if !images.iter().any(|held| held.key == key) {
            images.push(OverlayImage::new(key, &rgba)?);
        }
        Ok(reference)
    };

    let authored_body = pages
        .frame_bindings
        .first()
        .copied()
        .unwrap_or(pages.frame_binding);
    let body_binding = if layout.frame_alternate_clut {
        paf::PageBinding {
            clut_block: (window::BOX_FRAME_ALTERNATE_CLUT & 0xF0) >> 2,
            csa: (window::BOX_FRAME_ALTERNATE_CLUT & 0x0F) as u8,
            ..authored_body
        }
    } else {
        authored_body
    };
    let frame_size = window::BOX_FRAME_BODY_SIZE;
    let body = lycoris_render::paf_draw::PrimitiveOverride {
        scale: Some([
            layout.frame[0] as f32 / frame_size[0] as f32,
            layout.frame[1] as f32 / frame_size[1] as f32,
        ]),
        ..Default::default()
    };
    let emblem = lycoris_render::paf_draw::PrimitiveOverride {
        hide: !layout.emblem,
        translate: [
            i16::try_from(layout.emblem_offset[0]).unwrap_or(0),
            i16::try_from(layout.emblem_offset[1]).unwrap_or(0),
        ],
        source_u_shift: i16::try_from(layout.emblem_u_shift).unwrap_or(0),
        ..Default::default()
    };
    let draw = lycoris_render::paf_draw::SequenceDraw {
        paf: &pages.frame,
        clock,
        offset: slide,

        seed: 0,
        priority: frame_priority(window, 5),
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    // The body and the emblem sample **different palettes** of the same 2-D
    // page, so each is drawn with the other hidden and its own upload. The
    // pool order is preserved by the sequence numbers.
    let hidden = lycoris_render::paf_draw::PrimitiveOverride {
        hide: true,
        ..Default::default()
    };
    let mut sequence = WINDOW_FRAME_FIRST_SEQUENCE;
    for (slot, over) in [body, emblem].into_iter().enumerate() {
        if over.hide {
            continue;
        }
        let binding = if slot == 0 {
            body_binding
        } else {
            pages
                .frame_bindings
                .get(slot)
                .copied()
                .unwrap_or(pages.frame_binding)
        };
        let page = upload(images, &binding)?;
        let mut table = [hidden; 2];
        if let Some(entry) = table.get_mut(slot) {
            *entry = over;
        }
        let composed =
            lycoris_render::paf_draw::sequence_items_with(&draw, Some(page), sequence, &table)?;
        sequence = sequence.saturating_add(8);
        drawn += composed.items.len();
        items.extend(composed.items);
    }
    // Member 2, the choice decoration, at the cursor's own row.
    if window.rows != 0 {
        let list_page = upload(images, &pages.list_binding)?;
        // The underline is pool slot 1 and names its own page word; drawn
        // through the feather's binding it would take the feather's palette
        // and turn a solid line into a speckled band.
        let underline_page = match pages.list_bindings.get(1) {
            Some(binding) if *binding != pages.list_binding => Some(upload(images, binding)?),
            _ => None,
        };
        let list = lycoris_render::paf_draw::SequenceDraw {
            paf: &pages.list,
            clock,
            offset: [
                slide[0].saturating_add(i16::try_from(layout.decoration_origin[0]).unwrap_or(0)),
                slide[1].saturating_add(i16::try_from(layout.decoration_origin[1]).unwrap_or(0)),
            ],
            seed: 0,
            priority: frame_priority(window, 4),
            colour: None,
            scale: None,
            translate: [0, 0],
        };

        let shown = lycoris_render::paf_draw::PrimitiveOverride {
            show: true,
            ..Default::default()
        };

        let blink = f32::from_bits(window.cursor_line_clock_bits)
            .clamp(0.0, f32::from(pages.cursor.duration));
        let corner_colours = if window.cursor_moving {
            Some([0; 4])
        } else {
            pages
                .cursor
                .evaluate(blink, [0, 0])
                .primitives
                .get(1)
                .and_then(|primitive| primitive.colours)
        };
        let underline = lycoris_render::paf_draw::PrimitiveOverride {
            show: true,
            scale: Some([window::box_underline_scale(layout.option_text_width), 1.0]),
            corner_colours,
            page: underline_page,
            ..Default::default()
        };
        let composed = lycoris_render::paf_draw::sequence_items_with(
            &list,
            Some(list_page),
            WINDOW_FRAME_FIRST_SEQUENCE + 64,
            &[shown, underline],
        )?;
        drawn += composed.items.len();
        items.extend(composed.items);
        let before_orbit = items.len();
        let mut sequence = WINDOW_FRAME_FIRST_SEQUENCE + 128;
        // This family receives its one widescreen conversion from the common
        // message span after composition, just like its feather/decoration.
        crate::cursor_orbit_draw::draw(
            items,
            &window.cursor_orbit,
            frame_priority(window, 5),
            lycoris_render::view::DisplayMode::FourThree,
            &mut sequence,
        );
        drawn += items.len() - before_orbit;
    }
    Ok(drawn)
}

/// The shared detail-comment card keeps raw PAF depth (524 authors depths
/// at or below 0x363), while the shop windows submit at `depth - 950` from
/// depths near 0x3D6, so raw-depth ordering would put the card behind the
/// list it opens over. The game's GS depth puts it in front; keep its own
/// depth order as the tie-break and submit it ahead of every shop window,
/// behind only the full-screen colour fade.
pub(crate) const SHOP_DETAIL_HELPER_PRIORITY: u32 = overlay::priority::COLOUR_FADE as u32 + 1;

pub(crate) fn shop_detail_in_front(items: &mut [overlay::OverlayItem]) {
    for item in items {
        item.helper_priority = Some(SHOP_DETAIL_HELPER_PRIORITY);
    }
}

fn frame_priority(window: &lycoris_engine::message::window::MessageBoxSnapshot, step: u32) -> u16 {
    u16::try_from(window.priority.saturating_add(step)).unwrap_or(u16::MAX)
}

fn plane_i16(value: f32) -> i16 {
    let clamped = value.clamp(f32::from(i16::MIN), f32::from(i16::MAX));
    clamped as i16
}

/// The colour [`overlay::obi_fallback_bars`] paints when the obi package could
/// not be read.
///
/// It is **not** the game's band. `2140#0.4/1~0`'s two bars sample a
/// `256x128` material whose body is `(30, 29, 24)` and modulate it by a vertex
/// gradient from `0x808080` at the outer edge to `0x000000` at the inner one,
/// so the real band fades from `24` at the picture edge to `0` where it meets
/// the scene. This flat opaque black is the stand-in, and every item that
/// carries it says so in its own note. `A = 128` is 1.0 on the GS's straight
/// 0..255 alpha scale, which makes `(Cs - Cd) * 128 >> 7 + Cd` equal `Cs`.
pub const OBI_BAND_COLOUR: u32 = 0x8000_0000;

/// The `TextureKey::id` the obi's own material is published under. Kept clear
/// of [`ATLAS_FIRST_KEY`]'s glyph atlases and [`PAGE_FIRST_KEY`]'s 2-D pages.
pub const OBI_TEXTURE_KEY: TextureKey = TextureKey {
    id: 0x0300,
    revision: 1,
};

/// Sequence numbers reserved for the obi's two bands, below every message
/// producer's.
pub const OBI_FIRST_SEQUENCE: u32 = 0;

pub fn compose_presented_with_name_asset(
    assets: &OverlayAssets,
    snapshot: &lycoris_engine::message::MessageSnapshot,
    page: Option<&LaidPage>,
    name_asset: PublishedNameAsset<'_>,
    fade: &[Option<[u32; 4]>; 3],
    mode: lycoris_render::view::DisplayMode,
    black_bars: bool,
) -> io::Result<PresentedOverlay> {
    let mut out = PresentedOverlay {
        window_open: snapshot.window_open(),
        obi_ramp: snapshot.obi.ramp,
        ..PresentedOverlay::default()
    };

    // The Black Bars setting only stops drawing the bands; the obi itself
    // still runs, so scripts and windows see the same state.
    if black_bars && snapshot.obi.drawable() {
        let bands = match assets.obi.as_ref() {
            Some(package) => {
                let items = package.overlay_items(
                    snapshot.obi.ramp,
                    package.image_dimensions().map(|_| OBI_TEXTURE_KEY),
                    OBI_FIRST_SEQUENCE,
                );
                if !items.is_empty()
                    && let Some(image) = package.image(OBI_TEXTURE_KEY)
                {
                    out.images.push(image);
                }
                out.obi_mesh = true;
                items
            }
            None => {
                out.diagnostics.push(format!(
                    "[overlay.obi-package-absent] letterbox run draws the mesh nodes of entity {}; this session could not read {} and the band is overlay::obi_fallback_bars, two flat rectangles at the transcribed placement",
                    lycoris_engine::message::obi::OBI_ENTITY,
                    lycoris_render::obi_mesh::obi_package_address()
                        .unwrap_or_else(|| "its package".to_owned()),
                ));
                overlay::obi_fallback_bars(snapshot.obi.ramp, OBI_BAND_COLOUR, OBI_FIRST_SEQUENCE)
            }
        };
        out.obi_bands = bands.len();
        out.items.extend(bands);
        if out.obi_bands == 0 {
            out.diagnostics.push(format!(
                "[overlay.obi-below-window] letterbox is raising with ramp {:.3}: Run has not yet brought either bar inside the camera window, so no band is drawn",
                snapshot.obi.ramp
            ));
        }
    }
    for (slot, corners) in fade.iter().enumerate() {
        let Some(corners) = corners else {
            continue;
        };
        out.items.push(overlay::fade_quad(
            *corners,
            u32::try_from(slot).unwrap_or_default(),
        ));
        out.fades += 1;
    }

    let squeeze_from = out.items.len();

    let box_text_live = snapshot
        .windows
        .message_box
        .is_some_and(|window| window.drawable())
        && !snapshot.windows.message_box_text.is_empty();
    let plates_live = name_plates_live(snapshot);
    if snapshot.window_open() || box_text_live || plates_live {
        // Which raster this window's text is drawn from: the presenter's note
        // list dedupes, so it is one line per run, and a report that shows
        // glyph quads should say where their texels came from. A tick with no
        // window draws no glyph and says nothing.
        out.diagnostics.push(format!(
            "[overlay.message-font] {} - {}",
            assets.message_font.setting(),
            assets.message_font_status
        ));
        // The plate draws the personal name copied when its command ran; the
        // disc roster stands in only for a session without personal data.
        let live_name = snapshot.name_window.and_then(|window| window.name);
        let name = match live_name.as_ref() {
            Some(words) => &words[..words.iter().position(|word| *word == 0).unwrap_or(16)],
            None => name_asset
                .character
                .and_then(|character| assets.roster.as_ref().map(|roster| roster.name(character)))
                .unwrap_or(&[][..]),
        };
        let plate = PublishedNamePlate {
            name,
            simple_packet: name_asset.simple_packet,
            local_tiles: name_asset.local_tiles,

            // Voice Only inverts the bust-up side flag.
            mirrored: snapshot
                .name_window
                .and_then(|window| window.speaker)
                .and_then(|index| snapshot.speaker.filter(|(at, _)| *at == index))
                .is_some_and(|(_, entry)| snapshot.bustup.name_plate_mirrored(entry))
                ^ snapshot.name_window.is_some_and(|window| window.flipped),
            texture: assets.plate.as_ref().map(|plate| plate.texture),
        };
        let composed = compose_published(
            snapshot,
            page,
            &plate,
            assets.cursor.as_ref(),
            assets.balloon.as_ref(),
            &assets.font,
            ATLAS_FIRST_KEY,
            FIRST_MESSAGE_SEQUENCE,
            assets.glyph_raster().as_ref(),
        )?;
        out.glyphs = composed
            .runs
            .iter()
            .map(|run| run.quads)
            .fold(0usize, usize::saturating_add);
        out.cursors = composed
            .items
            .iter()
            .filter(|item| {
                item.priority == overlay::priority::TALK_CURSOR
                    && item.kind == overlay::OverlayKind::Quad
            })
            .count();
        out.items.extend(composed.items);
        out.images.extend(composed.images);
        if let Some(plate) = assets.plate.as_ref()
            && (plates_live
                || (!snapshot.windows.name_disp_routed
                    && snapshot.window_open()
                    && snapshot.name_window.is_some_and(|window| {
                        window.window == 6
                            && window.source() != lycoris_engine::message::NameSource::FrameOut
                    })))
        {
            out.images.push(plate.image.clone());
        }
        for diagnostic in composed.diagnostics {
            out.diagnostics
                .push(format!("[{}] {}", diagnostic.code, diagnostic.summary));
        }
        // An ended talk (its end flag set and its page released) stays open
        // with no page while it waits for its bars, so only a talk that has
        // not ended is missing its page.
        if page.is_none() && ((snapshot.window_open() && !snapshot.ended) || box_text_live) {
            out.diagnostics.push(
                "[overlay.published-page-absent] the tick's window is open and no laid page was \
                 published for it, so the dialogue line contributes no quad; the name plate and \
                 the fades are unaffected"
                    .to_owned(),
            );
        }
    }

    out.windows_open = snapshot.windows.open.clone();
    out.window_input_ready = snapshot.windows.accepting_input;
    if let Some(window) = snapshot.windows.message_box {
        out.message_box = Some((window.stage, window.kind, window.cursor));
        if window.drawable() {
            let offset = window.offset();
            match assets.window_frame.as_ref() {
                Some(pages) => {
                    out.window_frame_quads =
                        draw_window_frame(&mut out.items, &mut out.images, pages, &window)?;
                    let layout = window.layout;
                    out.diagnostics.push(format!(
                        "[overlay.window-frame] message box window stage {} kind {} cursor {} drew {} quad(s) from PAF slot {} archive {WINDOW_FRAME_ARCHIVE} members {}/{}: frame {}x{} (column {}, text {}), emblem {} at x {} u+{}, CLUT selector {}, text origin {:?}, options {:?}, decoration {:?}, slide x {:.1} y {:.1}, {} text page(s)",
                        window.stage,
                        window.kind,
                        window.cursor,
                        out.window_frame_quads,
                        lycoris_engine::message::window::WINDOW_PAF_SLOT,
                        lycoris_engine::message::window::WINDOW_FRAME_MEMBER,
                        lycoris_engine::message::window::WINDOW_LIST_MEMBER,
                        layout.frame[0],
                        layout.frame[1],
                        layout.column_width,
                        layout.text_height,
                        layout.emblem,
                        layout.emblem_offset[0],
                        layout.emblem_u_shift,
                        if layout.frame_alternate_clut {
                            lycoris_engine::message::window::BOX_FRAME_ALTERNATE_CLUT
                        } else {
                            u32::from(
                                pages
                                    .frame_bindings
                                    .first()
                                    .unwrap_or(&pages.frame_binding)
                                    .csa,
                            )
                        },
                        layout.text_origin,
                        layout.option_origin,
                        layout.decoration_origin,
                        offset[0],
                        offset[1],
                        snapshot.windows.message_box_text.len(),
                    ));
                    if !window.frame_owned {
                        out.diagnostics.push(
                            "[overlay.window-text-not-drawn] message box text packets are unavailable in this session, so the frame carries the empty extent and no glyph is placed"
                                .to_owned(),
                        );
                    }
                }
                None => out.diagnostics.push(format!(
                    "[overlay.window-frame-not-drawn] message box window is live (stage {}, kind {}, cursor {}, slide x {:.1} y {:.1}); its frame, its list decoration and its cursor are PAF slot 1 members 1, 2 and 3 out of archive {WINDOW_FRAME_ARCHIVE}, which this session could not decode, so no quad is placed for it",
                    window.stage, window.kind, window.cursor, offset[0], offset[1]
                )),
            }
        }
    }

    for card in snapshot.windows.camp_cards.iter().filter(|card| {
        card.visible && (card.window != 24 || snapshot.windows.event_item_replacement.is_none())
    }) {
        match assets.item_card.as_ref() {
            Some(page) => match crate::item_window_draw::lay_camp_card_for_display_pooled(
                page,
                &assets.font,
                card,
                mode == lycoris_render::view::DisplayMode::SixteenNine,
                &snapshot.windows.personal_names,
                Some(&snapshot.windows.field_text),
            ) {
                Ok(layout) => {
                    let mut notes = Vec::new();
                    let quads = crate::item_window_draw::draw_camp_card(
                        &mut out.items,
                        &mut out.images,
                        page,
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        card,
                        &layout,
                        &mut notes,
                        snapshot.windows.card_cursor(card.window),
                    )?;
                    out.item_card_quads += quads.total();
                    out.diagnostics.extend(notes);
                }
                Err(error) => out.diagnostics.push(format!(
                    "[overlay.camp-window-not-laid] {} (window {}) could not be laid ({error})",
                    card.class, card.window
                )),
            },
            None => out.diagnostics.push(format!(
                "[overlay.camp-window-not-drawn] {} is live on window {}; its plate is camp PAF slot {} archive {} (setup usa:) and this session could not read it",
                card.class,
                card.window,
                lycoris_engine::message::window_camp::CAMP_PAF_SLOT,
                lycoris_engine::message::window_camp::CAMP_PAF_ID,
            )),
        }
    }
    if let (Some(state), Some(page)) = (
        snapshot.windows.party_sort_type.as_ref(),
        assets.item_card.as_ref(),
    ) {
        let before = out.items.len();
        crate::item_window_draw::draw_party_sort_type(
            &mut out.items,
            &mut out.images,
            page,
            &assets.font,
            assets.glyph_raster().as_ref(),
            state,
            mode == lycoris_render::view::DisplayMode::SixteenNine,
            Some(&snapshot.windows.field_text),
        )?;
        out.item_card_quads += out.items.len() - before;
    }
    if let (Some(state), Some(page)) = (
        snapshot.windows.event_item_replacement.as_ref(),
        assets.item_card.as_ref(),
    ) {
        let before = out.items.len();
        crate::item_window_draw::draw_event_item_replacement_pooled(
            &mut out.items,
            &mut out.images,
            page,
            &assets.font,
            assets.glyph_raster().as_ref(),
            state,
            mode == lycoris_render::view::DisplayMode::SixteenNine,
            &mut out.diagnostics,
            snapshot
                .windows
                .card_cursors
                .iter()
                .find(|owner| owner.window == 24),
            Some(&snapshot.windows.field_text),
        )?;
        out.item_card_quads += out.items.len() - before;
    }
    // A field window manager's cursor outlives the windows that held its
    // point: once they are destroyed only the hand is left, where it stood,
    // until the window itself is deleted.
    if let Some(page) = assets.item_card.as_ref() {
        let before = out.items.len();
        let mut sequence = crate::item_window_draw::CARD_FIRST_SEQUENCE + 0x60000;
        for owner in &snapshot.windows.card_cursors {
            let cursor = &owner.cursor;
            if cursor.hand.alone() {
                crate::camp_cursor_draw::draw_card_hand_alone(
                    &mut out.items,
                    &mut out.images,
                    page,
                    cursor,
                    &mut sequence,
                )?;
            }
        }
        out.item_card_quads += out.items.len() - before;
    }
    if let Some(window) = snapshot.windows.item_select.as_ref() {
        if let Some(page) = assets.item_card.as_ref() {
            let before = out.items.len();
            crate::item_window_draw::draw_item_select_pooled(
                &mut out.items,
                &mut out.images,
                page,
                &assets.font,
                assets.glyph_raster().as_ref(),
                window,
                mode == lycoris_render::view::DisplayMode::SixteenNine,
                &mut out.diagnostics,
                snapshot
                    .windows
                    .card_cursors
                    .iter()
                    .find(|owner| owner.window == 7),
                Some(&snapshot.windows.field_text),
            )?;
            out.item_card_quads += out.items.len() - before;
        } else {
            out.diagnostics
                .push("[overlay.item-select-not-drawn] window 7 has no camp artwork".to_owned());
        }
    }
    if let Some(warp) = snapshot.windows.warp.as_ref() {
        if let Some(page) = assets.warp_window.as_ref() {
            let before = out.items.len();
            crate::warp_window_draw::draw(
                &mut out.items,
                &mut out.images,
                page,
                warp,
                &mut out.diagnostics,
            )?;
            if warp.region == 2
                && let Some(number) = warp
                    .base
                    .as_ref()
                    .and_then(|base| base.floor_number.as_ref())
            {
                crate::warp_window_draw::draw_castle_floor(
                    &mut out.items,
                    &mut out.images,
                    page,
                    number,
                    &mut out.diagnostics,
                )?;
            }
            if let Some(lycoris_engine::world::game_mode::MapName::Field(field)) =
                warp.base.as_ref().and_then(|base| base.name())
            {
                if let Some(packets) = &assets.map_name_packets
                    && let Some(raw) = packets.packet(field, 0)?
                {
                    // The warp window's base display map-name object 2, as
                    // the text pool left it.
                    crate::warp_window_draw::draw_map_camp_name_message(
                        &mut out.items,
                        &mut out.images,
                        page,
                        warp.region,
                        &raw.packet,
                        raw.local_tiles.as_deref(),
                        snapshot.windows.field_text.message(
                            18,
                            lycoris_engine::message::window_manager::field_text::FieldWindowKey::WarpMapName,
                            2,
                        ),
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        &mut out.diagnostics,
                    )?;
                }
            }
            crate::warp_window_draw::draw_warp_name_pooled(
                &mut out.items,
                &mut out.images,
                page,
                warp,
                &assets.font,
                assets.glyph_raster().as_ref(),
                &mut out.diagnostics,
                // The town/castle base display's point name is its own
                // map-name draw's; the world display's is its own.
                snapshot.windows.field_text.message(
                    18,
                    if warp.base.is_some() {
                        lycoris_engine::message::window_manager::field_text::FieldWindowKey::WarpMapName
                    } else {
                        lycoris_engine::message::window_manager::field_text::FieldWindowKey::WarpPointName
                    },
                    2,
                ),
            )?;
            out.item_card_quads += out.items.len() - before;
        } else {
            out.diagnostics.push(
                "[overlay.warp-window-not-drawn] source PAF5 map artwork is unavailable".to_owned(),
            );
        }
    }
    if let (Some(window), Some(page)) =
        (snapshot.windows.lottery.as_ref(), assets.item_card.as_ref())
    {
        let before = out.items.len();
        crate::lottery_window_draw::draw_lottery(
            &mut out.items,
            &mut out.images,
            page,
            window,
            mode == lycoris_render::view::DisplayMode::SixteenNine,
            &mut out.diagnostics,
        )?;
        out.item_card_quads += out.items.len() - before;
    }
    if let (Some(window), Some(page)) = (
        snapshot.windows.training.as_ref(),
        assets.item_card.as_ref(),
    ) {
        let before = out.items.len();
        crate::training_window_draw::draw_training_pooled(
            &mut out.items,
            &mut out.images,
            page,
            &assets.font,
            assets.glyph_raster().as_ref(),
            window,
            mode == lycoris_render::view::DisplayMode::SixteenNine,
            |number| {
                Ok(snapshot
                    .windows
                    .training_packets
                    .get(&number)
                    .map(|asset| asset.packet.clone()))
            },
            &mut out.diagnostics,
            snapshot.windows.card_cursor(17),
            Some(&snapshot.windows.field_text),
        )?;
        out.item_card_quads += out.items.len() - before;
    }
    if let (Some(window), Some(page)) = (
        snapshot.windows.friend_dictionary.as_ref(),
        assets.friend_dictionary.as_ref(),
    ) {
        out.item_card_quads += crate::friend_dictionary_draw::draw_friend_dictionary_pooled(
            &mut out.items,
            &mut out.images,
            page,
            &assets.font,
            assets.glyph_raster().as_ref(),
            window,
            &snapshot.windows.personal_names,
            mode == lycoris_render::view::DisplayMode::SixteenNine,
            &mut out.diagnostics,
            Some(&snapshot.windows.field_text),
        )?;
    }
    if let Some(page) = assets.item_card.as_ref() {
        let before = out.items.len();
        if let Some(window) = snapshot.windows.mission.as_ref() {
            crate::mission_window_draw::draw_mission_pooled(
                &mut out.items,
                &mut out.images,
                page,
                &assets.font,
                assets.glyph_raster().as_ref(),
                window,
                mode == lycoris_render::view::DisplayMode::SixteenNine,
                &mut out.diagnostics,
                snapshot.windows.card_cursor(1),
                Some(&snapshot.windows.field_text),
            )?;
        }
        if let Some(window) = snapshot.windows.field_item_get.as_ref() {
            crate::field_item_get_draw::draw_field_item_get_pooled(
                &mut out.items,
                &mut out.images,
                page,
                &assets.font,
                assets.glyph_raster().as_ref(),
                window,
                mode == lycoris_render::view::DisplayMode::SixteenNine,
                &mut out.diagnostics,
                Some(&snapshot.windows.field_text),
            )?;
        }
        out.item_card_quads += out.items.len() - before;
    }

    if let Some(plate) = snapshot.windows.map_name.as_ref() {
        match assets.item_card.as_ref() {
            Some(page) => {
                use crate::item_window_draw::{MapNameRun, map_name_words};
                use lycoris_engine::message::window_camp::MapNameSource;
                let mut notes = Vec::new();
                // The name window shows a packet as simple text and a talk's
                // speaker as a character name. Only a script's plate names a
                // packet of the map's own messages.
                let talk = plate.text.source == MapNameSource::Talk;
                let retained = snapshot.windows.name_packets[lycoris_engine::message::window::MAP_PLATE].as_ref();
                let raw = if talk || retained.is_some() {
                    None
                } else {
                    let name = assets.map_name_packets.as_ref().map(|packets| packets.packet(plate.map, plate.packet)).transpose();
                    match name {
                        Ok(raw) => raw.flatten(),
                        Err(error) => {
                            notes.push(format!("[overlay.map-name-text-unreadable] {error}"));
                            None
                        }
                    }
                };
                // Older snapshots can supply the current talk packet.
                let talk_packet = name_asset.simple_packet.filter(|_| {
                    snapshot.name_window.is_some_and(|window| {
                        window.window == 5 && window.message == plate.text.packet
                    })
                });
                // A roster name with no personal record falls back to the
                // disc roster, as window 6's plate does.
                let roster_name = plate
                    .text
                    .name
                    .as_ref()
                    .map(map_name_words)
                    .or_else(|| {
                        assets
                            .roster
                            .as_ref()
                            .map(|roster| roster.name(u32::from(plate.text.character)))
                    });
                // A retained title survives both a new request and a closed talk.
                let run = if let Some(asset) = retained {
                    Some(MapNameRun::Packet(&asset.packet))
                } else if !talk {
                    raw.as_ref().map(|raw| MapNameRun::Packet(&raw.packet[..]))
                } else if plate.text.simple {
                    talk_packet.map(MapNameRun::Packet)
                } else {
                    roster_name.map(MapNameRun::Words)
                };
                let local_tiles = if let Some(asset) = retained {
                    asset.local_tiles.as_deref()
                } else if talk {
                    name_asset.local_tiles
                } else {
                    raw.as_ref().and_then(|raw| raw.local_tiles.as_deref())
                };
                let full_width = run
                    .map(|run| crate::item_window_draw::map_name_run_full_width(&assets.font, run, plate.packet))
                    .transpose()?
                    .unwrap_or(256);
                let drawn = crate::item_window_draw::draw_map_name_plate(
                    &mut out.items, &mut out.images, page, plate, full_width, &mut notes,
                )?;
                out.item_card_quads += drawn;
                if let Some(run) = run {
                    out.item_card_quads += crate::item_window_draw::draw_map_name_run_with_drops(
                        &mut out.items, &mut out.images, &assets.font, run, local_tiles, plate, snapshot.windows.map_name_dropped,
                        assets.glyph_raster().as_ref(),
                    )?;
                }
                out.diagnostics.extend(notes);
            }
            None => out.diagnostics.push(
                "[overlay.map-name-not-drawn] field map name disp window is live and this session could not read 2-D texture slot 1"
                    .to_owned(),
            ),
        }
    }

    crate::camp_dynamic_draw::widen_plane_items(&mut out.items[squeeze_from..], mode);
    // The shared detail-comment window applies its own source bit 27 squeeze
    // and Kods aliases, just as the same card does in Camp equipment. The
    // event item list's Square detail is the same present-detail window.
    // Every detail window still in the manager draws: the open one and up
    // to two closing ones (the lists' Square guard).
    let event_details = snapshot
        .windows
        .event_item_replacement
        .as_ref()
        .map(|replacement| replacement.details())
        .unwrap_or_default();
    for detail in event_details.into_iter().rev() {
        if let (Some(source), Some(textures)) =
            (assets.camp_items.as_ref(), assets.camp_menu.as_ref())
        {
            let before = out.items.len();
            let mut detail_sequence = 0x1c000;
            crate::camp_items_draw::draw_item_detail(
                &mut out.items,
                &mut out.images,
                source,
                textures,
                Some(detail),
                mode,
                &assets.font,
                assets.glyph_raster().as_ref(),
                28,
                &mut detail_sequence,
                &mut out.diagnostics,
            )?;
            shop_detail_in_front(&mut out.items[before..]);
            out.item_card_quads += out.items.len() - before;
        } else {
            out.diagnostics
                .push("[overlay.event-item-detail-not-drawn] detail source unavailable".to_owned());
        }
    }
    // Every live detail element draws: the open one and up to two playing
    // their exit (the shop list's push handler counts them).
    let item_select_details: Vec<_> = snapshot
        .windows
        .item_select
        .iter()
        .flat_map(|window| {
            [
                window.detail_exit_older.map(|detail| {
                    (
                        (detail.item, detail.entry(), Some(detail.clock())),
                        detail.serial,
                    )
                }),
                window.detail_exit.map(|detail| {
                    (
                        (detail.item, detail.entry(), Some(detail.clock())),
                        detail.serial,
                    )
                }),
                window
                    .detail
                    .map(|detail| ((detail.item, detail.clock(), None), detail.serial)),
            ]
            .into_iter()
            .flatten()
            .map(move |detail| (window, detail))
        })
        .collect();
    let mut detail_sequence = 0x1c000;
    for (window, (detail, serial)) in item_select_details {
        // The present/shop detail windows' objects 3 and 5 as the engine's
        // text pool left them.
        let pooled = {
            use lycoris_engine::message::window_manager::field_text::FieldWindowKey;
            let key = FieldWindowKey::ItemDetail(serial);
            let name = snapshot.windows.field_text.find(key, 3).cloned();
            let details = snapshot.windows.field_text.find(key, 5).cloned();
            // Both objects resolved by the engine, or the drawing reads its
            // own (an object left unresolved would otherwise read as empty).
            name.zip(details).map(|(name, details)| {
                let mut text = lycoris_engine::message::text_pool::CampWindowText::new(6);
                text.messages[3] = name;
                text.messages[5] = details;
                lycoris_engine::world::game_mode::CampWindowState {
                    key: lycoris_engine::world::game_mode::CampWindowKey::CtrlInfo,
                    subject: u32::from(detail.0),
                    ops: Vec::new(),
                    window: text,
                }
            })
        };
        let detail = Some(detail);
        if detail.is_some() {
            if let (Some(source), Some(textures)) =
                (assets.camp_items.as_ref(), assets.camp_menu.as_ref())
            {
                let before = out.items.len();
                crate::camp_items_draw::draw_item_detail_pooled(
                    &mut out.items,
                    &mut out.images,
                    source,
                    textures,
                    detail,
                    pooled.as_ref(),
                    mode,
                    &assets.font,
                    assets.glyph_raster().as_ref(),
                    if window.kind
                        == lycoris_engine::message::item_select_window::ItemSelectKind::Shop
                    {
                        32
                    } else {
                        28
                    },
                    &mut detail_sequence,
                    &mut out.diagnostics,
                )?;
                shop_detail_in_front(&mut out.items[before..]);
                out.item_card_quads += out.items.len() - before;
            } else {
                out.diagnostics.push(
                    "[overlay.item-select-detail-not-drawn] shop detail source unavailable"
                        .to_owned(),
                );
            }
        }
    }
    // Clock26 applies Kods aliases and each primitive's bit27 itself,
    // including the rotated hand. Keep it out of the bulk window squeeze.
    if let (Some(window), Some(page)) = (
        snapshot.windows.clock.as_ref(),
        assets.clock_window.as_ref(),
    ) {
        out.item_card_quads += crate::clock_window_draw::draw_clock_window(
            &mut out.items,
            &mut out.images,
            page,
            window,
            mode,
        )?;
    }
    if let (Some(window), Some(page), Some(camp)) = (
        snapshot.windows.friend_dictionary.as_ref(),
        assets.friend_dictionary.as_ref(),
        assets.camp_menu.as_ref(),
    ) {
        crate::friend_dictionary_draw::draw_cursor(
            &mut out.items,
            &mut out.images,
            page,
            camp,
            window,
            mode,
            &mut out.diagnostics,
        )?;
    }
    overlay::submission_order(&mut out.items);
    Ok(out)
}

#[cfg(test)]
#[path = "../tests/unit/live_message/presented_tests.rs"]
mod presented_tests;

// ---------------------------------------------------------------------------
// The colours, the cursor, the balloon and the bust-up
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "../tests/unit/live_message/colour_and_furniture_tests.rs"]
mod colour_and_furniture_tests;

#[cfg(test)]
#[path = "../tests/unit/live_message/name_plate_tests.rs"]
mod name_plate_tests;

#[cfg(test)]
include!("../tests/unit/live_message/helpers.rs");

#[cfg(test)]
#[path = "../tests/unit/live_message/regional_windows.rs"]
mod regional_windows;
