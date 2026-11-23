//! The upscaled texture bake: every map's and model's decoded images, run
//! through the built-in upscaler once and kept as cache files.
//!
//! A solid image is upscaled as it stands. An image with transparency is
//! upscaled in two parts: its colour, with the hidden area first filled from
//! the nearest visible colour so no hidden colour is mixed into an edge, and
//! its alpha as a picture of its own, so the outline gains detail as the
//! colour does. The upscaled alpha is kept only where the disc's own alpha
//! steps between neighbouring texels; where it fades a little at a time, a
//! bilinear enlargement of the disc's alpha takes its place, so a soft layer
//! drawn large stays soft.
use crate::{
    map_view::{self, EnvironmentControls},
    materials::{PredecodeLimits, PreparedMaterialSource, PreparedMaterials},
    upscale::{Edge, Model, SCALE, Upscaler, tiling},
};
use lycoris_formats::source::AssetSource;
use std::{io, path::Path, sync::Arc};

/// The stored alpha that is fully opaque.
const OPAQUE: u8 = 0x80;
const PACKAGE_LIMIT: usize = 16 * 1024 * 1024;

pub struct Baker {
    upscaler: Upscaler,
}

/// Fill every fully transparent texel with the colour of the nearest visible
/// ones, spreading outward a texel at a time and wrapping at the edges as a
/// tiling picture does. A picture with nothing visible is left as it is.
fn fill_hidden(dimensions: [u32; 2], pixels: &[[u8; 4]]) -> Vec<[u8; 3]> {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let mut colour: Vec<[f32; 3]> = pixels
        .iter()
        .map(|pixel| [pixel[0], pixel[1], pixel[2]].map(f32::from))
        .collect();
    let mut known: Vec<bool> = pixels.iter().map(|pixel| pixel[3] != 0).collect();
    let neighbours = |at: usize| {
        let (x, y) = (at % width, at / width);
        let (left, right) = ((x + width - 1) % width, (x + 1) % width);
        let (up, down) = ((y + height - 1) % height, (y + 1) % height);
        [
            y * width + left,
            y * width + right,
            up * width + x,
            down * width + x,
            up * width + left,
            up * width + right,
            down * width + left,
            down * width + right,
        ]
    };
    // The hidden texels that touch a visible one; each pass fills them and
    // queues the hidden texels they in turn touch.
    let mut queued = vec![false; pixels.len()];
    let mut front: Vec<usize> = (0..pixels.len())
        .filter(|at| !known[*at] && neighbours(*at).iter().any(|near| known[*near]))
        .collect();
    while !front.is_empty() {
        let filled: Vec<(usize, [f32; 3])> = front
            .iter()
            .map(|&at| {
                let (mut sum, mut count) = ([0.0f32; 3], 0.0f32);
                for near in neighbours(at) {
                    if known[near] {
                        for lane in 0..3 {
                            sum[lane] += colour[near][lane];
                        }
                        count += 1.0;
                    }
                }
                (at, sum.map(|lane| lane / count))
            })
            .collect();
        for (at, value) in &filled {
            colour[*at] = *value;
            known[*at] = true;
        }
        front.clear();
        for (at, _) in filled {
            for near in neighbours(at) {
                if !known[near] && !queued[near] {
                    queued[near] = true;
                    front.push(near);
                }
            }
        }
    }
    colour
        .into_iter()
        .map(|pixel| pixel.map(|lane| (lane + 0.5) as u8))
        .collect()
}

/// The step in alpha, as a share of the image's highest, across the four
/// original texels around an upscaled one: up to `SOFT_STEP` the disc's alpha
/// fades there and is enlarged as it stands; from `HARD_STEP` it is an edge
/// and keeps the upscaler's; between, the two are mixed.
const SOFT_STEP: f32 = 0.3;
const HARD_STEP: f32 = 0.7;

/// The two original texels an upscaled one lies between on one axis, and the
/// second's bilinear weight, wrapping or clamping at the ends as `edge` says.
fn between(at: usize, length: usize, edge: Edge) -> (usize, usize, f32) {
    let position = (at as f32 + 0.5) / SCALE as f32 - 0.5;
    let first = position.floor();
    let place = |index: f32| match edge {
        Edge::Wrap => (index as isize).rem_euclid(length as isize) as usize,
        Edge::Clamp => (index.max(0.0) as usize).min(length - 1),
    };
    (place(first), place(first + 1.0), position - first)
}

/// Mix the upscaled alpha `big` (one value per upscaled texel) with the
/// bilinear enlargement of `alpha`, the original, by how sharply the original
/// steps around each upscaled texel (see [`SOFT_STEP`]).
fn keep_soft_alpha(dimensions: [u32; 2], alpha: &[f32], edges: [Edge; 2], big: &mut [f32]) {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let scale = SCALE as usize;
    let highest = alpha.iter().copied().fold(0.0, f32::max);
    if highest <= 0.0 {
        return;
    }
    let across: Vec<_> = (0..width * scale)
        .map(|x| between(x, width, edges[0]))
        .collect();
    let down: Vec<_> = (0..height * scale)
        .map(|y| between(y, height, edges[1]))
        .collect();
    for (y, &(y0, y1, lower)) in down.iter().enumerate() {
        for (x, &(x0, x1, right)) in across.iter().enumerate() {
            let four = [
                alpha[y0 * width + x0],
                alpha[y0 * width + x1],
                alpha[y1 * width + x0],
                alpha[y1 * width + x1],
            ];
            let step = (four.iter().copied().fold(f32::MIN, f32::max)
                - four.iter().copied().fold(f32::MAX, f32::min))
                / highest;
            let kept = ((step - SOFT_STEP) / (HARD_STEP - SOFT_STEP)).clamp(0.0, 1.0);
            if kept >= 1.0 {
                continue;
            }
            let smooth = four[0] * (1.0 - right) * (1.0 - lower)
                + four[1] * right * (1.0 - lower)
                + four[2] * (1.0 - right) * lower
                + four[3] * right * lower;
            let texel = &mut big[y * width * scale + x];
            *texel = kept * *texel + (1.0 - kept) * smooth;
        }
    }
}

impl Baker {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> io::Result<Self> {
        Ok(Self {
            upscaler: Upscaler::new(device, queue, &Model::built_in()?),
        })
    }

    /// The 4x image of `pixels`, whose alpha is on the stored scale (0x80
    /// opaque), with its alpha on that scale too.
    pub fn bake(&self, dimensions: [u32; 2], pixels: &[[u8; 4]]) -> io::Result<Vec<[u8; 4]>> {
        let [width, height] = dimensions;
        if width as usize * height as usize != pixels.len() || pixels.is_empty() {
            return Err(io::Error::other("bake: the size disagrees with the pixels"));
        }
        let scale = SCALE as usize;
        let solid = pixels.iter().all(|pixel| pixel[3] >= OPAQUE);
        if solid {
            let rgb: Vec<[u8; 3]> = pixels.iter().map(|p| [p[0], p[1], p[2]]).collect();
            let edges = tiling(dimensions, &rgb);
            let big = self.upscaler.upscale_edged(dimensions, &rgb, edges)?;
            // A solid image keeps its stored alpha exactly, texel for texel.
            let wide = width as usize * scale;
            return Ok(big
                .into_iter()
                .enumerate()
                .map(|(at, [r, g, b])| {
                    let source = (at / wide / scale) * width as usize + (at % wide) / scale;
                    [r, g, b, pixels[source][3]]
                })
                .collect());
        }
        let rgb = fill_hidden(dimensions, pixels);
        let mut seen = [false; 256];
        for pixel in pixels {
            seen[usize::from(pixel[3])] = true;
        }
        let top = seen.iter().rposition(|seen| *seen).unwrap_or(0) as u8;
        // Alpha as a grey picture. Up to opaque it is doubled to fill the
        // range; an image with alpha above opaque is carried as stored.
        let doubled = top <= OPAQUE;
        let grey = |stored: u8| {
            if doubled {
                (u16::from(stored) * 2).min(255) as u8
            } else {
                stored
            }
        };
        let alpha: Vec<[u8; 3]> = pixels.iter().map(|pixel| [grey(pixel[3]); 3]).collect();
        let edges = tiling(dimensions, &rgb);
        let big = self.upscaler.upscale_edged(dimensions, &rgb, edges)?;
        let big_alpha = self.upscaler.upscale_edged(dimensions, &alpha, edges)?;
        // A cut-out has two alpha values: its upscaled edge is steepened
        // about their middle so it stays a line.
        let cut_out = seen.iter().filter(|seen| **seen).count() <= 2;
        let low = f32::from(grey(seen.iter().position(|seen| *seen).unwrap_or(0) as u8));
        let high = f32::from(grey(top));
        let mut big_alpha: Vec<f32> = big_alpha.iter().map(|grey| f32::from(grey[1])).collect();
        if cut_out {
            let middle = (low + high) / 2.0;
            for alpha in &mut big_alpha {
                *alpha = ((*alpha - middle) * 4.0 + middle).clamp(low, high);
            }
        } else {
            let original: Vec<f32> = alpha.iter().map(|grey| f32::from(grey[0])).collect();
            keep_soft_alpha(dimensions, &original, edges, &mut big_alpha);
        }
        Ok(big
            .into_iter()
            .zip(big_alpha)
            .map(|([r, g, b], alpha)| {
                let host = (alpha + 0.5) as u16;
                let stored = if doubled { host.div_ceil(2) } else { host };
                [r, g, b, stored as u8]
            })
            .collect())
    }
}

/// What a bake has done so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BakeProgress {
    /// Maps and model packages read.
    pub sources: usize,
    /// Images upscaled and written by this run.
    pub baked: usize,
    /// Images whose cache file was already there.
    pub kept: usize,
    /// Sources that could not be read or prepared.
    pub failed: usize,
    /// How far through the disc the bake is, in thousandths. Each kind of
    /// source has the share of the whole its pixels were measured to be.
    pub permille: u16,
    /// The bake was asked to stop before it reached the end.
    pub stopped: bool,
}

/// The thousandth at which each kind of source ends: maps, models, the
/// menus' pictures, and the glyphs after them.
const MAPS_END: usize = 370;
const MODELS_END: usize = 530;
const PICTURES_END: usize = 990;

/// Bake every image of every map and every model entry on the disc into
/// `cache`. An image already there is kept, so an interrupted bake resumes.
/// `report` hears the running totals after each source, and the bake stops
/// at the next source once `cancel` is set.
pub fn bake_disc(
    source: &dyn AssetSource,
    baker: &Baker,
    cache: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut report: impl FnMut(BakeProgress),
) -> io::Result<BakeProgress> {
    let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
    std::fs::create_dir_all(cache)?;
    let limits = PredecodeLimits {
        max_pixels: usize::MAX,
        max_bytes: usize::MAX,
        max_references: usize::MAX,
        mip_chains: false,
    };
    let mut progress = BakeProgress::default();
    // A source that cannot be read or prepared is counted and passed over:
    // the game could not draw it either. An image that cannot be upscaled or
    // written ends the bake with its error, so a cache is never stamped
    // finished over a full disk or a lost device.
    let mut take =
        |materials: PreparedMaterialSource, progress: &mut BakeProgress| -> io::Result<()> {
            match PreparedMaterials::prepare(materials, limits, || false) {
                Ok(prepared) => {
                    let (baked, kept) = prepared.bake(baker, cache)?;
                    progress.sources += 1;
                    progress.baked += baked;
                    progress.kept += kept;
                }
                Err(_) => progress.failed += 1,
            }
            report(*progress);
            Ok(())
        };
    for map in 0..1000 {
        if cancelled() {
            progress.stopped = true;
            return Ok(progress);
        }
        progress.permille = (map as usize * MAPS_END / 1000) as u16;
        match map_view::prepare_map(source, map, &EnvironmentControls::default(), PACKAGE_LIMIT) {
            Ok(Some(prepared)) => take(
                PreparedMaterialSource::Map(Arc::new(prepared)),
                &mut progress,
            )?,
            Ok(None) => {}
            Err(_) => progress.failed += 1,
        }
    }
    let mut centre = lycoris_formats::datacenter::DataCenter::load(source, PACKAGE_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source, PACKAGE_LIMIT);
    // Every model entry is listed first, so the bake knows how far it is.
    let mut models = Vec::new();
    for disk in source.indices() {
        let Ok(size) = source.size(disk) else {
            continue;
        };
        let Ok(regions) = centre.regions_of_disk(disk, size) else {
            continue;
        };
        let Some(region) = regions.into_iter().find(|region| region.kind == 0) else {
            continue;
        };
        models.extend(
            region
                .entries
                .into_iter()
                .filter(|entry| entry.bytes != 0)
                .map(|entry| (disk, entry.slot)),
        );
    }
    for (at, (disk, slot)) in models.iter().enumerate() {
        if cancelled() {
            progress.stopped = true;
            return Ok(progress);
        }
        progress.permille = (MAPS_END + at * (MODELS_END - MAPS_END) / models.len().max(1)) as u16;
        let bytes = format!("{}#0.{slot}/1~0", disk.0)
            .parse()
            .map_err(io::Error::other)
            .and_then(|address| vfs.read(&address));
        match bytes {
            Ok(bytes) => take(
                PreparedMaterialSource::Entity(Arc::new(bytes)),
                &mut progress,
            )?,
            Err(_) => progress.failed += 1,
        }
    }
    bake_pictures(source, baker, cache, cancel, &mut progress, &mut report)?;
    if progress.stopped {
        return Ok(progress);
    }
    progress.permille = PICTURES_END as u16;
    report(progress);
    progress.baked += bake_glyphs(source, cache)?;
    progress.permille = 1000;
    report(progress);
    Ok(progress)
}

/// The 2-D texture banks on the disc: the menus' sheets and title art (0),
/// the common window sheet (1), the item pictures (2), the friend portraits
/// and their backdrops (3), the battle sheet (6) and the posters (10).
const PICTURE_BANKS: [u32; 6] = [0, 1, 2, 3, 6, 10];
const PAGE_BYTES: usize = 4 * 1024 * 1024;
const PAGE_TEXELS: usize = 1024 * 1024;

/// How a page's body is drawn: as one picture of whole bytes, as two
/// four-bit pictures in the halves of each byte, or (when the body does not
/// say clearly) possibly either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PageShape {
    whole: bool,
    halves: bool,
}

/// Judge [`PageShape`] from the body, since the draw that decides is not in
/// the page: in two packed pictures a texel's low half matches its
/// neighbour's far more often than the whole byte does; in one picture the
/// two rates are almost the same. A body between the two is baked both ways.
fn page_shape(page: &lycoris_formats::paf::TexturePageImage) -> io::Result<PageShape> {
    let image = page.image(PAGE_BYTES)?;
    if lycoris_formats::paf::is_four_bit_psm(image.psm as u8) {
        return Ok(PageShape {
            whole: false,
            halves: true,
        });
    }
    // Fewer than 256 colours cannot colour a whole byte.
    if image.palette_storage.len() / 4 < 256 {
        return Ok(PageShape {
            whole: false,
            halves: true,
        });
    }
    let [width, _] = image.dimensions()?;
    let indices = image.indices(page.bytes(), PAGE_TEXELS, PAGE_BYTES)?;
    let (mut pairs, mut whole, mut low) = (0u64, 0u64, 0u64);
    for row in indices.chunks(width.max(1) as usize) {
        for pair in row.windows(2) {
            pairs += 1;
            whole += u64::from(pair[0] == pair[1]);
            low += u64::from(pair[0] & 15 == pair[1] & 15);
        }
    }
    let excess = (low - whole) * 100 / pairs.max(1);
    Ok(PageShape {
        whole: excess < 6,
        halves: excess > 2,
    })
}

/// Bake every reading of one 2-D page. A page that is not a picture the
/// overlay can read counts as failed.
fn bake_page(
    page: &lycoris_formats::paf::TexturePageImage,
    baker: &Baker,
    cache: &Path,
    progress: &mut BakeProgress,
) -> io::Result<()> {
    let readings = page_shape(page).and_then(|shape| {
        let mut readings = page.readings(shape.halves, PAGE_BYTES)?;
        readings.retain(|reading| reading.four_bit || shape.whole);
        Ok(readings)
    });
    let Ok(readings) = readings else {
        progress.failed += 1;
        return Ok(());
    };
    progress.sources += 1;
    for binding in readings {
        // A reading that does not decode is passed over; one that cannot be
        // upscaled or written ends the bake, as an image of a map does.
        let Ok(rgba) = page.rgba(&binding, PAGE_BYTES, PAGE_TEXELS, PAGE_BYTES) else {
            progress.failed += 1;
            continue;
        };
        // A palette that shows nothing of the page draws nothing.
        if rgba.pixels.iter().all(|pixel| pixel[3] == 0) {
            continue;
        }
        match crate::materials::bake_image(baker, cache, rgba.dimensions, &rgba.pixels)? {
            Some(true) => progress.baked += 1,
            Some(false) => progress.kept += 1,
            None => {}
        }
    }
    Ok(())
}

/// Bake the flat pictures the menus draw: every page of [`PICTURE_BANKS`]
/// and every face icon.
fn bake_pictures(
    source: &dyn AssetSource,
    baker: &Baker,
    cache: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut BakeProgress,
    report: &mut impl FnMut(BakeProgress),
) -> io::Result<()> {
    use lycoris_core::DiskIndex;
    use lycoris_formats::{kods::Kods, paf};
    use lycoris_session_assets::item_window::{FaceIcons, read_texture_page};
    let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
    let index_size = source.size(DiskIndex(5))?;
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let top = Kods::parse(&index, 0)?;
    // Every page is listed first, so the bake knows how far it is. The face
    // icons after them are small: the last fiftieth of this part.
    let mut pages = Vec::new();
    for bank in PICTURE_BANKS {
        let table = paf::texture_index_slot(bank)
            .map(|slot| top.internal_address(slot))
            .transpose()?
            .flatten();
        if let Some(table) = table {
            pages.extend((0..Kods::parse(&index, table)?.count).map(|member| (bank, member)));
        }
    }
    let span = PICTURES_END - MODELS_END;
    let faces_start = MODELS_END + span * 49 / 50;
    for (at, (bank, member)) in pages.iter().enumerate() {
        if cancelled() {
            progress.stopped = true;
            return Ok(());
        }
        progress.permille =
            (MODELS_END + at * (faces_start - MODELS_END) / pages.len().max(1)) as u16;
        // An empty member is not a failure; the table has many.
        if let Ok(page) = read_texture_page(source, *bank, *member) {
            bake_page(&page, baker, cache, progress)?;
            report(*progress);
        }
    }
    let faces = FaceIcons::load(source)?;
    for character in 1..2000u16 {
        if cancelled() {
            progress.stopped = true;
            return Ok(());
        }
        progress.permille =
            (faces_start + usize::from(character) * (PICTURES_END - faces_start) / 2000) as u16;
        for selector in (1..16u8).step_by(2) {
            if let Ok(Some(page)) = faces.icon(character, selector) {
                bake_page(&page, baker, cache, progress)?;
            }
        }
        report(*progress);
    }
    Ok(())
}

/// The cache's one file of glyph fields.
pub const GLYPH_FIELDS_FILE: &str = "glyph-fields.ltg";
const GLYPH_FIELDS_MAGIC: [u8; 8] = *b"LTGLYPH1";

/// Every glyph tile on the disc, once each: the font file's pages and the
/// tiles each message file carries for its own text.
fn glyph_tiles(source: &dyn AssetSource) -> io::Result<Vec<Vec<u8>>> {
    use lycoris_formats::{font, rmf};
    use lycoris_session_assets::item_window::ItemDescriptions;
    let build = lycoris_formats::build::identify(source)?.build;
    let mut seen = std::collections::BTreeSet::new();
    let mut take = |page: &font::TilePage| {
        for index in 0..page.readable_tiles() {
            if let Some(tile) = page.tile(index)
                && tile.iter().any(|&byte| byte != 0)
            {
                seen.insert(tile.to_vec());
            }
        }
    };
    let font = font::Font::load(source, build, &font::Limits::default())?;
    for (_, page) in font.pages() {
        take(page);
    }
    lycoris_session_assets::every_message_block(source, |bytes| {
        // A block holds one collection or several; each opens with the
        // collection's own magic.
        let mut from = 0;
        while let Some(at) = bytes.get(from..).and_then(rmf::find_magic) {
            let start = from + at;
            if let Some(tiles) = bytes
                .get(start..)
                .and_then(|tail| ItemDescriptions::from_rmf(tail, build).ok())
                .and_then(|messages| messages.local_tiles_arc())
            {
                take(&tiles);
            }
            from = start + rmf::MAGIC.len();
        }
    })?;
    Ok(seen.into_iter().collect())
}

/// Measure the distance field of every glyph tile on the disc and write them
/// to the cache as one file, unless it is already there. Returns the glyphs
/// written. The file is the magic, the two cell scales and the count as
/// little-endian words, then for each glyph its 512 tile bytes and one
/// distance byte per field texel.
pub fn bake_glyphs(source: &dyn AssetSource, cache: &Path) -> io::Result<usize> {
    use lycoris_render::font_glyphs::{TILE_FIELD_SCALE, tile_field_cell};
    let target = cache.join(GLYPH_FIELDS_FILE);
    if target.exists() {
        return Ok(0);
    }
    std::fs::create_dir_all(cache)?;
    let tiles = glyph_tiles(source)?;
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let fields: Vec<Option<Vec<u8>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = tiles
            .chunks(tiles.len().div_ceil(workers).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|tile| {
                            let indices: Vec<u8> = tile
                                .iter()
                                .flat_map(|&byte| [byte & 0x0F, byte >> 4])
                                .collect();
                            tile_field_cell(&indices, TILE_FIELD_SCALE)
                                .map(|cell| cell.iter().map(|texel| texel[0]).collect())
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    // A worker that stopped early would leave the fields out of step with
    // their tiles; nothing is written then.
    if fields.len() != tiles.len() {
        return Err(io::Error::other("a glyph field worker stopped early"));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&GLYPH_FIELDS_MAGIC);
    let written = fields.iter().flatten().count();
    for word in [
        TILE_FIELD_SCALE[0],
        TILE_FIELD_SCALE[1],
        u32::try_from(written).map_err(io::Error::other)?,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (tile, field) in tiles.iter().zip(&fields) {
        if let Some(field) = field {
            out.extend_from_slice(tile);
            out.extend_from_slice(field);
        }
    }
    let partial = cache.join(format!("{GLYPH_FIELDS_FILE}.part"));
    std::fs::write(&partial, &out)?;
    std::fs::rename(&partial, &target)?;
    Ok(written)
}

/// Read the cache's glyph fields and hand each to the text drawer, so no
/// glyph the bake saw is measured while the game runs. Returns the glyphs
/// loaded; a missing or malformed file loads none.
pub fn load_glyphs(cache: &Path) -> usize {
    use lycoris_formats::font::{TILE_BYTES, TILE_HEIGHT, TILE_WIDTH};
    use lycoris_render::font_glyphs::{TILE_FIELD_SCALE, seed_tile_field};
    let Ok(bytes) = std::fs::read(cache.join(GLYPH_FIELDS_FILE)) else {
        return 0;
    };
    let Some(mut rest) = bytes.strip_prefix(&GLYPH_FIELDS_MAGIC) else {
        return 0;
    };
    let mut word = || -> Option<u32> {
        let (word, tail) = rest.split_first_chunk::<4>()?;
        rest = tail;
        Some(u32::from_le_bytes(*word))
    };
    let (Some(across), Some(down), Some(count)) = (word(), word(), word()) else {
        return 0;
    };
    if [across, down] != TILE_FIELD_SCALE {
        return 0;
    }
    let texels = TILE_WIDTH * across as usize * TILE_HEIGHT * down as usize;
    let record = TILE_BYTES + texels;
    if rest.len() != record * count as usize {
        return 0;
    }
    for glyph in rest.chunks_exact(record) {
        let (tile, field) = glyph.split_at(TILE_BYTES);
        seed_tile_field(tile, TILE_FIELD_SCALE, field);
    }
    count as usize
}

#[cfg(test)]
#[path = "../tests/unit/texture_bake/tests.rs"]
mod tests;
