//! Immutable, source-pinned material pixels prepared without a graphics device.
use super::{MAX_IMAGE_BYTES, MAX_VRAM_BYTES};
use lycoris_formats::{chain, fis, fps, gs, palette_morph, texture};
use lycoris_render::blend;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    mem::size_of,
    sync::Arc,
};

#[derive(Debug, Clone)]
pub enum PreparedMaterialSource {
    Entity(Arc<Vec<u8>>),
    Map(Arc<crate::map_view::PreparedMap>),
}

impl PreparedMaterialSource {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Entity(bytes) => bytes,
            Self::Map(map) => &map.scene,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PredecodeLimits {
    pub max_pixels: usize,
    pub max_bytes: usize,
    pub max_references: usize,
    /// Also build each decoded image's box-filtered mip chain, for a library
    /// whose filtering generates mips. Chains are built after every image and
    /// only into the bytes the images leave free, so a chain never displaces
    /// an image; an image without one has its chain built at upload.
    pub mip_chains: bool,
}

/// The loader shares one budget across every package and map it holds,
/// including the neighbouring maps it preloads (Jack's house alone names ~17,
/// ~35 M pixels). At 16 M pixels the neighbours used it up at field entry, and
/// the field's own textures, and maps entered later, were decoded on the
/// presentation thread (37 ms on a GTX 970 PC, 55 ms on an M1). Retained bytes
/// count toward the 512 MiB package cache, which still bounds the whole.
impl Default for PredecodeLimits {
    fn default() -> Self {
        Self {
            max_pixels: 64 * 1024 * 1024,
            max_bytes: 256 * 1024 * 1024,
            max_references: 65536,
            mip_chains: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PredecodeStats {
    pub decoded: usize,
    pub unresolved: usize,
    pub deferred: usize,
    pub scan_failures: usize,
    /// Decoded images that also carry their mip chain.
    pub mip_chains: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Reference {
    segment: usize,
    material: [u32; 2],
}

#[derive(Debug)]
pub(super) enum PreparedImage {
    Decoded(PreparedTexture),
    Unresolved(String),
}

/// One decoded image, ready to upload as it stands.
#[derive(Debug)]
pub(super) struct PreparedTexture {
    pub(super) dimensions: [u32; 2],
    /// Shared with the library's reuse comparison, so a bind copies nothing.
    pub(super) pixels: Arc<Vec<[u8; 4]>>,
    pub(super) alpha: fis::AlphaScale,
    /// The levels below level 0, when preparation had the bytes for them.
    pub(super) mips: Option<Vec<MipLevel>>,
}

/// The Arc counts and the vector header a shared pixel buffer adds.
const SHARED_PIXELS_HEADER: usize = 2 * size_of::<usize>() + size_of::<Vec<[u8; 4]>>();

impl PreparedTexture {
    fn new(image: fis::RgbaImage) -> Self {
        Self {
            dimensions: image.dimensions,
            pixels: Arc::new(image.pixels),
            alpha: image.alpha,
            mips: None,
        }
    }

    fn retained_bytes(&self) -> usize {
        SHARED_PIXELS_HEADER
            + self.pixels.capacity() * size_of::<[u8; 4]>()
            + self.mips.as_ref().map_or(0, |mips| {
                mips.capacity() * size_of::<MipLevel>()
                    + mips
                        .iter()
                        .map(|level| level.pixels.capacity() * size_of::<[u8; 4]>())
                        .sum::<usize>()
            })
    }
}

/// The bytes [`box_mip_chain`] retains for an image of these dimensions.
fn mip_chain_bytes(dimensions: [u32; 2]) -> usize {
    let [mut width, mut height] = dimensions;
    let mut bytes = 0usize;
    while width > 1 || height > 1 {
        width = (width / 2).max(1);
        height = (height / 2).max(1);
        bytes = bytes.saturating_add(size_of::<MipLevel>()).saturating_add(
            (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(size_of::<[u8; 4]>()),
        );
    }
    bytes
}

#[derive(Debug)]
pub struct PreparedMaterials {
    source: PreparedMaterialSource,
    digest: u64,
    entries: Vec<(Reference, PreparedImage)>,
    /// Unswizzled indices of the textures a palette morph can change, so a
    /// live palette costs a lookup on the presentation thread.
    planes: Vec<(Reference, Vec<u8>)>,
    pixels: usize,
    stats: PredecodeStats,
}

impl PreparedMaterials {
    pub fn empty(source: PreparedMaterialSource) -> Self {
        let digest = super::content_digest(source.bytes());
        Self {
            source,
            digest,
            entries: Vec::new(),
            planes: Vec::new(),
            pixels: 0,
            stats: PredecodeStats::default(),
        }
    }

    /// Includes the cache's Arc header and source-owner handle, not source data.
    pub fn empty_retained_bytes() -> usize {
        size_of::<Self>() + 2 * size_of::<usize>()
    }
    pub fn retained_bytes(&self) -> usize {
        Self::empty_retained_bytes()
            + self.entries.capacity() * size_of::<(Reference, PreparedImage)>()
            + self
                .entries
                .iter()
                .map(|(_, image)| match image {
                    PreparedImage::Decoded(texture) => texture.retained_bytes(),
                    PreparedImage::Unresolved(reason) => reason.capacity(),
                })
                .sum::<usize>()
            + self.planes.capacity() * size_of::<(Reference, Vec<u8>)>()
            + self
                .planes
                .iter()
                .map(|(_, plane)| plane.capacity())
                .sum::<usize>()
    }
    pub fn pixels(&self) -> usize {
        self.pixels
    }
    pub fn digest(&self) -> u64 {
        self.digest
    }
    pub fn stats(&self) -> PredecodeStats {
        self.stats
    }
    pub fn matches(&self, bytes: &[u8]) -> bool {
        let owner = self.source.bytes();
        owner.as_ptr() == bytes.as_ptr() && owner.len() == bytes.len()
    }
    /// Edit decoded pixels in place, by FPS segment and material reference.
    /// The source bytes and their digest are untouched; the caller owns the
    /// view these pixels are drawn in (Speaker Settings' localized prompts).
    /// An image that carries a mip chain has it built again from the edited
    /// pixels.
    pub fn edit_images(&mut self, mut edit: impl FnMut(usize, [u32; 2], &mut fis::RgbaImage)) {
        for (reference, image) in &mut self.entries {
            if let PreparedImage::Decoded(texture) = image {
                let mut owned = fis::RgbaImage {
                    dimensions: texture.dimensions,
                    pixels: std::mem::take(Arc::make_mut(&mut texture.pixels)),
                    alpha: texture.alpha,
                };
                edit(reference.segment, reference.material, &mut owned);
                texture.dimensions = owned.dimensions;
                texture.alpha = owned.alpha;
                *Arc::make_mut(&mut texture.pixels) = owned.pixels;
                if texture.mips.is_some() {
                    texture.mips = box_mip_chain(texture.dimensions, &texture.pixels).ok();
                }
            }
        }
    }
    pub(super) fn indices(&self, segment: usize, material: [u32; 2]) -> Option<&[u8]> {
        let key = Reference { segment, material };
        self.planes
            .binary_search_by_key(&key, |(key, _)| *key)
            .ok()
            .map(|index| self.planes[index].1.as_slice())
    }
    pub(super) fn get(&self, segment: usize, material: [u32; 2]) -> Option<&PreparedImage> {
        let key = Reference { segment, material };
        self.entries
            .binary_search_by_key(&key, |(key, _)| *key)
            .ok()
            .map(|index| &self.entries[index].1)
    }

    pub fn prepare(
        source: PreparedMaterialSource,
        limits: PredecodeLimits,
        mut cancelled: impl FnMut() -> bool,
    ) -> io::Result<Self> {
        check_cancelled(&mut cancelled)?;
        let mut result = Self::empty(source);
        check_cancelled(&mut cancelled)?;
        if limits.max_bytes < Self::empty_retained_bytes() || limits.max_references == 0 {
            return Ok(result);
        }
        // Keep a second handle while filling the cache; no source allocation is copied.
        let source = result.source.clone();
        let bytes = source.bytes();
        let segments = match chain::segments(bytes, 65536) {
            Ok(segments) => segments,
            Err(_) => {
                result.stats.scan_failures = 1;
                return Ok(result);
            }
        };
        let mut morph = BTreeMap::new();
        let mut visited = 0usize;
        for (segment_index, segment) in segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.magic == *b"FPS\0")
        {
            check_cancelled(&mut cancelled)?;
            // Only one segment's palette records are temporary at a time.
            morph.clear();
            let references = match references(segment) {
                Ok(references) => references,
                Err(_) => {
                    result.stats.scan_failures += 1;
                    continue;
                }
            };
            let entries = match texture::entries(bytes, segment, 65536) {
                Ok(entries) => entries,
                Err(_) => {
                    result.stats.scan_failures += 1;
                    continue;
                }
            };
            for material in references {
                check_cancelled(&mut cancelled)?;
                visited += 1;
                if visited > limits.max_references {
                    result.stats.deferred += 1;
                    continue;
                }
                if named_target(&entries, material) {
                    result.stats.deferred += 1;
                    continue;
                }
                let base = result.retained_bytes();
                let entry_bytes = size_of::<(Reference, PreparedImage)>();
                let available = limits.max_bytes.saturating_sub(base + entry_bytes);
                let pixels = limits
                    .max_pixels
                    .saturating_sub(result.pixels)
                    .min(available / 4);
                // Budget failure belongs to preparation, never to a material's
                // eventual error. Decode with the ordinary per-image ceiling,
                // but skip a known image whose dimensions exceed this allowance.
                if image_pixels(bytes, &entries, material).is_some_and(|needed| needed > pixels) {
                    result.stats.deferred += 1;
                    continue;
                }
                let decoded = decode_image(
                    bytes,
                    segment,
                    &entries,
                    material,
                    pixels,
                    &mut morph,
                    segment_index,
                    // Loader preparation is per package and knows no actor, so
                    // it decodes at the authored parameter. A live one decodes
                    // on the presentation thread instead
                    // (`MaterialLibrary::resolve_prepared`).
                    &palette_morph::LiveParameters::default(),
                    &[],
                    None,
                );
                let plane = match (
                    &decoded,
                    morph_target(
                        bytes,
                        segment,
                        &entries,
                        material,
                        &mut morph,
                        segment_index,
                    ),
                ) {
                    (Ok(_), MorphTarget::Affected(image)) => {
                        image.indices(bytes, pixels, MAX_VRAM_BYTES).ok()
                    }
                    _ => None,
                };
                let image = match decoded {
                    Ok(image) => PreparedImage::Decoded(PreparedTexture::new(image)),
                    Err(reason) => PreparedImage::Unresolved(reason),
                };
                let image_bytes = match &image {
                    PreparedImage::Decoded(texture) => texture.retained_bytes(),
                    PreparedImage::Unresolved(reason) => reason.capacity(),
                };
                if base.saturating_add(entry_bytes).saturating_add(image_bytes) > limits.max_bytes {
                    result.stats.deferred += 1;
                    continue;
                }
                // Exact capacity growth keeps persistent byte charging explicit.
                result
                    .entries
                    .try_reserve_exact(1)
                    .map_err(io::Error::other)?;
                match &image {
                    PreparedImage::Decoded(texture) => {
                        result.pixels += texture.pixels.len();
                        result.stats.decoded += 1;
                    }
                    PreparedImage::Unresolved(_) => result.stats.unresolved += 1,
                }
                let reference = Reference {
                    segment: segment_index,
                    material,
                };
                result.entries.push((reference, image));
                if let Some(plane) = plane
                    && result.retained_bytes()
                        + size_of::<(Reference, Vec<u8>)>()
                        + plane.capacity()
                        <= limits.max_bytes
                {
                    result
                        .planes
                        .try_reserve_exact(1)
                        .map_err(io::Error::other)?;
                    result.planes.push((reference, plane));
                }
            }
        }
        if limits.mip_chains {
            result.attach_mip_chains(limits.max_bytes, &mut cancelled)?;
        }
        check_cancelled(&mut cancelled)?;
        Ok(result)
    }

    /// Build each decoded image's mip chain in reference order while the
    /// retained bytes stay within `max_bytes`; an image left without one
    /// builds it at upload.
    fn attach_mip_chains(
        &mut self,
        max_bytes: usize,
        cancelled: &mut impl FnMut() -> bool,
    ) -> io::Result<()> {
        let mut retained = self.retained_bytes();
        for (_, image) in &mut self.entries {
            check_cancelled(&mut *cancelled)?;
            let PreparedImage::Decoded(texture) = image else {
                continue;
            };
            if retained.saturating_add(mip_chain_bytes(texture.dimensions)) > max_bytes {
                continue;
            }
            let Ok(mips) = box_mip_chain(texture.dimensions, &texture.pixels) else {
                continue;
            };
            let before = texture.retained_bytes();
            texture.mips = Some(mips);
            let after = retained.saturating_add(texture.retained_bytes().saturating_sub(before));
            if after > max_bytes {
                texture.mips = None;
                continue;
            }
            retained = after;
            self.stats.mip_chains += 1;
        }
        Ok(())
    }

    /// What [`Self::prepare`] would pre-decode from `source` with no budget:
    /// the pixels of every image whose size its header states, and the bytes
    /// they would retain. Reads texture headers only; nothing is decoded.
    /// Mip chains are not counted: they only use bytes the images leave free.
    pub fn estimate(source: &PreparedMaterialSource) -> (usize, usize) {
        let bytes = source.bytes();
        let entry_bytes = size_of::<(Reference, PreparedImage)>();
        let (mut pixels, mut retained) = (0usize, Self::empty_retained_bytes());
        let Ok(segments) = chain::segments(bytes, 65536) else {
            return (pixels, retained);
        };
        for segment in segments.iter().filter(|s| s.magic == *b"FPS\0") {
            let (Ok(references), Ok(entries)) =
                (references(segment), texture::entries(bytes, segment, 65536))
            else {
                continue;
            };
            for material in references {
                if named_target(&entries, material) {
                    continue;
                }
                if let Some(needed) = image_pixels(bytes, &entries, material) {
                    pixels = pixels.saturating_add(needed);
                    retained = retained
                        .saturating_add(entry_bytes)
                        .saturating_add(SHARED_PIXELS_HEADER)
                        .saturating_add(needed.saturating_mul(size_of::<[u8; 4]>()));
                }
            }
        }
        (pixels, retained)
    }
}

/// A multipass or filter target, which is drawn per picture and never
/// pre-decoded.
fn named_target(entries: &[texture::Entry<'_>], material: [u32; 2]) -> bool {
    texture::by_id(entries, material[0])
        .ok()
        .is_some_and(|entry| {
            matches!(
                entry.image,
                texture::ImageReference::Named(name)
                    if matches!(
                        texture::NamedTarget::from_name(name),
                        texture::NamedTarget::Multipass { .. }
                            | texture::NamedTarget::FilterTexture
                    )
            )
        })
}

#[cfg(test)]
#[path = "../../tests/unit/materials/decode/tests.rs"]
mod tests;

fn check_cancelled(cancelled: &mut impl FnMut() -> bool) -> io::Result<()> {
    if cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "material preparation cancelled",
        ))
    } else {
        Ok(())
    }
}

fn references(segment: &chain::Segment<'_>) -> io::Result<BTreeSet<[u32; 2]>> {
    let records = fps::records(segment, 65536)?;
    let draws = fps::draw_records(segment, 65536)?;
    let bindings = fps::draw_bindings(segment.data, &records, &draws)?;
    let states = blend::mesh_states(segment.data, &records, blend::UnnamedAlphaPolicy::default())?;
    let mut references = BTreeSet::new();
    for ((record, binding), state) in records.iter().zip(bindings).zip(states) {
        let inline;
        let draw = match binding {
            Some(fps::DrawBinding::Listed(index)) => draws.get(index),
            Some(fps::DrawBinding::Inline { offset }) => {
                inline = fps::DrawRecord::read_at(segment.data, offset)?;
                Some(&inline)
            }
            None => None,
        };
        let Some(draw) = draw else {
            continue;
        };
        if state.is_none_or(|state| state.textured) {
            references.insert(draw.texture);
        }
        if record.flags & blend::offsets::GEOMETRY_SECOND_PASS != 0
            && let Some(second) = blend::slot_b_state(
                draw,
                state.is_some_and(|state| state.slot_b_zmsk),
                blend::UnnamedAlphaPolicy::default(),
            )?
            && second.textured
        {
            references.insert(second.texture);
        }
    }
    Ok(references)
}

fn image_pixels(
    bytes: &[u8],
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
) -> Option<usize> {
    let entry = texture::by_id(entries, reference[0]).ok()?;
    let texture::ImageReference::ClutHeader { package_offset } = entry.image else {
        return None;
    };
    let image = fis::parse(bytes, package_offset.checked_sub(16)?, MAX_IMAGE_BYTES).ok()?;
    let [width, height] = image.dimensions().ok()?;
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)
}

fn clut_variant(psm: u16, csa: u32) -> Result<usize, String> {
    if psm == 0x13 {
        return Ok(0);
    }
    let csa = csa as usize;
    if csa > 15 {
        return Err("PSMT4 selector outside supported 32-bit CLUT slices".to_owned());
    }
    Ok(csa)
}

pub(super) fn decode_particle_image(
    package: &[u8],
    fis_offset: usize,
    csa: u8,
    max_pixels: usize,
) -> Result<fis::RgbaImage, String> {
    let image =
        fis::parse(package, fis_offset, MAX_IMAGE_BYTES).map_err(|error| error.to_string())?;
    match image.psm {
        1 => image
            .linear_rgb24_rgba(gs::Texa::initial_camera_profile(), max_pixels)
            .map_err(|e| e.to_string()),
        0 => image
            .direct_rgba(package, max_pixels)
            .map_err(|e| e.to_string()),
        0x13 | 0x14 => {
            let variant = clut_variant(image.psm, u32::from(csa))?;
            image
                .indexed_rgba(package, variant, max_pixels, MAX_VRAM_BYTES)
                .map_err(|e| e.to_string())
        }
        psm => Err(format!("PSM {psm:#x} has no decoder")),
    }
}

#[allow(clippy::too_many_arguments)]
enum MorphTarget<'a> {
    Unaffected,
    Affected(fis::Image<'a>),
    Unreadable,
}

/// The test [`decode_image`] makes before it applies a palette morph: an
/// indexed image whose slot opens a morph record.
fn morph_target<'a, K: Ord>(
    package: &'a [u8],
    segment: &chain::Segment<'_>,
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
    morph: &mut BTreeMap<K, Vec<palette_morph::Record>>,
    key: K,
) -> MorphTarget<'a> {
    let Ok(entry) = texture::by_id(entries, reference[0]) else {
        return MorphTarget::Unreadable;
    };
    let texture::ImageReference::ClutHeader { package_offset } = entry.image else {
        return MorphTarget::Unreadable;
    };
    let Some(start) = package_offset.checked_sub(16) else {
        return MorphTarget::Unreadable;
    };
    let Ok(image) = fis::parse(package, start, MAX_IMAGE_BYTES) else {
        return MorphTarget::Unreadable;
    };
    if !matches!(image.psm, 0x13 | 0x14) {
        return MorphTarget::Unaffected;
    }
    let records = match morph.entry(key) {
        std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
        std::collections::btree_map::Entry::Vacant(slot) => {
            match palette_morph::records(segment, palette_morph::Limits::default().records) {
                Ok(records) => slot.insert(records),
                Err(_) => return MorphTarget::Unreadable,
            }
        }
    };
    if records
        .iter()
        .any(|record| i32::from(record.slot) == i32::from(entry.id) && record.first_for_slot)
    {
        MorphTarget::Affected(image)
    } else {
        MorphTarget::Unaffected
    }
}

/// Whether a palette morph can change this texture's pixels. Anything the
/// test cannot read answers true, so the ordinary decode reports its own
/// diagnostic.
pub(super) fn morph_affects<K: Ord>(
    package: &[u8],
    segment: &chain::Segment<'_>,
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
    morph: &mut BTreeMap<K, Vec<palette_morph::Record>>,
    key: K,
) -> bool {
    !matches!(
        morph_target(package, segment, entries, reference, morph, key),
        MorphTarget::Unaffected
    )
}

pub(super) fn decode_image<K: Ord>(
    package: &[u8],
    segment: &chain::Segment<'_>,
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
    max_pixels: usize,
    morph: &mut BTreeMap<K, Vec<palette_morph::Record>>,
    key: K,
    live: &palette_morph::LiveParameters,
    record_live: &[palette_morph::RecordLiveValue],
    indices: Option<&[u8]>,
) -> Result<fis::RgbaImage, String> {
    let entry = texture::by_id(entries, reference[0]).map_err(|error| error.to_string())?;
    let start = match entry.image {
        texture::ImageReference::ClutHeader { package_offset } => package_offset
            .checked_sub(16)
            .ok_or_else(|| "FIS reference underflow".to_owned())?,
        texture::ImageReference::Named(name) => {
            return Err(format!(
                "named target {:?} requires a resolver outside the package",
                texture::NamedTarget::from_name(name)
            ));
        }
        texture::ImageReference::Unsupported { kind, .. } => {
            return Err(format!("unsupported reference kind {kind}"));
        }
    };
    let image = fis::parse(package, start, MAX_IMAGE_BYTES).map_err(|error| error.to_string())?;
    match image.psm {
        1 => image
            .linear_rgb24_rgba(gs::Texa::initial_camera_profile(), max_pixels)
            .map_err(|e| e.to_string()),
        0 => image
            .direct_rgba(package, max_pixels)
            .map_err(|e| e.to_string()),
        0x13 | 0x14 => {
            let variant = clut_variant(image.psm, reference[1])?;
            let records = match morph.entry(key) {
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => slot.insert(
                    palette_morph::records(segment, palette_morph::Limits::default().records)
                        .map_err(|e| e.to_string())?,
                ),
            };
            if records.iter().any(|record| {
                i32::from(record.slot) == i32::from(entry.id) && record.first_for_slot
            }) {
                let (storage, _) = palette_morph::effective_clut_with_record_values(
                    segment.payload(),
                    records,
                    entry.id,
                    image.palette_storage,
                    palette_morph::Limits::default(),
                    live,
                    record_live,
                )
                .map_err(|e| e.to_string())?;
                match indices {
                    Some(indices) => {
                        image.indexed_rgba_from_indices(package, &storage, variant, indices)
                    }
                    None => image.indexed_rgba_with_storage(
                        package,
                        &storage,
                        variant,
                        max_pixels,
                        MAX_VRAM_BYTES,
                    ),
                }
                .map_err(|e| e.to_string())
            } else {
                image
                    .indexed_rgba(package, variant, max_pixels, MAX_VRAM_BYTES)
                    .map_err(|e| e.to_string())
            }
        }
        psm => Err(format!("PSM {psm:#x} has no decoder")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MipLevel {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

/// Number of levels a full chain has for one image size, level 0 included.
pub(super) fn mip_level_count(dimensions: [u32; 2]) -> u32 {
    let longest = dimensions[0].max(dimensions[1]).max(1);
    32 - longest.leading_zeros()
}

/// Whether `mips` has the shape of [`box_mip_chain`]'s chain for an image of
/// these dimensions: every level below level 0, each at its own size.
pub(super) fn mip_chain_fits(dimensions: [u32; 2], mips: &[MipLevel]) -> bool {
    let [mut width, mut height] = dimensions;
    let mut levels = mips.iter();
    while width > 1 || height > 1 {
        width = (width / 2).max(1);
        height = (height / 2).max(1);
        let Some(level) = levels.next() else {
            return false;
        };
        let count = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .and_then(|(w, h)| w.checked_mul(h));
        if level.width != width || level.height != height || count != Some(level.pixels.len()) {
            return false;
        }
    }
    levels.next().is_none()
}

pub(super) fn box_mip_chain(dimensions: [u32; 2], pixels: &[[u8; 4]]) -> io::Result<Vec<MipLevel>> {
    let [width, height] = dimensions;
    let expected = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)));
    if expected != Some(pixels.len()) {
        return Err(io::Error::other(
            "mip source size disagrees with its pixels",
        ));
    }
    let mut levels: Vec<MipLevel> = Vec::new();
    let total = mip_level_count(dimensions);
    levels
        .try_reserve_exact(usize::try_from(total.saturating_sub(1)).unwrap_or_default())
        .map_err(io::Error::other)?;
    let mut source_width = width;
    let mut source_height = height;
    while source_width > 1 || source_height > 1 {
        let previous: &[[u8; 4]] = match levels.last() {
            Some(level) => &level.pixels,
            None => pixels,
        };
        let next_width = (source_width / 2).max(1);
        let next_height = (source_height / 2).max(1);
        let count = usize::try_from(next_width)
            .ok()
            .and_then(|w| {
                usize::try_from(next_height)
                    .ok()
                    .and_then(|h| w.checked_mul(h))
            })
            .ok_or_else(|| io::Error::other("mip level size overflows"))?;
        let mut next: Vec<[u8; 4]> = Vec::new();
        next.try_reserve_exact(count).map_err(io::Error::other)?;
        let last_x = usize::try_from(source_width.saturating_sub(1)).unwrap_or_default();
        let last_y = usize::try_from(source_height.saturating_sub(1)).unwrap_or_default();
        let stride = usize::try_from(source_width).unwrap_or_default();
        for y in 0..usize::try_from(next_height).unwrap_or_default() {
            let y0 = (y * 2).min(last_y);
            let y1 = (y * 2 + 1).min(last_y);
            for x in 0..usize::try_from(next_width).unwrap_or_default() {
                let x0 = (x * 2).min(last_x);
                let x1 = (x * 2 + 1).min(last_x);
                let zero = [0u8; 4];
                let at = |row: usize, column: usize| {
                    previous.get(row * stride + column).copied().unwrap_or(zero)
                };
                next.push(box_texel(&[at(y0, x0), at(y0, x1), at(y1, x0), at(y1, x1)]));
            }
        }
        levels.push(MipLevel {
            width: next_width,
            height: next_height,
            pixels: next,
        });
        source_width = next_width;
        source_height = next_height;
    }
    Ok(levels)
}

/// One 2x2 block reduced to a single texel, alpha-weighted on RGB.
fn box_texel(block: &[[u8; 4]; 4]) -> [u8; 4] {
    let alpha_sum: u32 = block.iter().map(|texel| u32::from(texel[3])).sum();
    let mut result: [u8; 4] = std::array::from_fn(|channel| {
        let weighted: u32 = block
            .iter()
            .map(|texel| u32::from(texel[channel]) * u32::from(texel[3]))
            .sum();
        // No weight to divide by means the whole block is transparent; keep the
        // plain average so an additive source's colour survives the level.
        let value = (weighted + alpha_sum / 2)
            .checked_div(alpha_sum)
            .unwrap_or_else(|| {
                let plain: u32 = block.iter().map(|texel| u32::from(texel[channel])).sum();
                (plain + 2) / 4
            });
        u8::try_from(value).unwrap_or(u8::MAX)
    });
    result[3] = u8::try_from((alpha_sum + 2) / 4).unwrap_or(u8::MAX);
    result
}

#[cfg(test)]
#[path = "../../tests/unit/materials/decode/mip_tests.rs"]
mod mip_tests;
