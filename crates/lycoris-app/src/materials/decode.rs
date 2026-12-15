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
/// ~35 M pixels). A 16 M pixel budget is used up by the neighbours at field
/// entry, leaving the field's own textures, and maps entered later, to decode
/// on the presentation thread, which stalls it. Kept bytes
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

/// An upscaled texture cache file: this tag, the level count, then each
/// level's QOI stream behind its byte length. Level 0 is the picture and the
/// rest its box mip chain, with alpha on the scale the GS stores (0x80
/// opaque), so a load decodes and uploads and computes nothing.
const CACHE_MAGIC: [u8; 8] = *b"LTUPTEX1";
/// The extension of a cache file.
const CACHE_EXTENSION: &str = "ltx";
/// The largest level a cache file may hold: 4096 by 4096.
const CACHE_LEVEL_PIXELS: usize = 4096 * 4096;

/// Write `pixels` (alpha on the stored scale) and its mip chain to `path`.
fn write_cache_file(
    path: &std::path::Path,
    dimensions: [u32; 2],
    pixels: &[[u8; 4]],
) -> io::Result<usize> {
    let mips = box_mip_chain(dimensions, pixels)?;
    let mut out = Vec::new();
    out.extend_from_slice(&CACHE_MAGIC);
    let levels = u32::try_from(mips.len() + 1).map_err(io::Error::other)?;
    out.extend_from_slice(&levels.to_le_bytes());
    let mut push = |dimensions: [u32; 2], pixels: &[[u8; 4]]| -> io::Result<()> {
        let stream = crate::qoi::encode(dimensions, pixels)?;
        let length = u32::try_from(stream.len()).map_err(io::Error::other)?;
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&stream);
        Ok(())
    };
    push(dimensions, pixels)?;
    for level in &mips {
        push([level.width, level.height], &level.pixels)?;
    }
    std::fs::write(path, &out)?;
    Ok(out.len())
}

/// Level 0 and the mip chain of one cache file; `None` for a missing file or
/// one that is not a whole, consistent chain.
fn read_cache_file(path: &std::path::Path) -> Option<([u32; 2], Vec<[u8; 4]>, Vec<MipLevel>)> {
    let bytes = std::fs::read(path).ok()?;
    let mut rest = bytes.strip_prefix(&CACHE_MAGIC)?;
    let word = |rest: &mut &[u8]| -> Option<usize> {
        let (word, tail) = rest.split_first_chunk::<4>()?;
        *rest = tail;
        usize::try_from(u32::from_le_bytes(*word)).ok()
    };
    let levels = word(&mut rest)?;
    let mut decoded = Vec::new();
    for _ in 0..levels {
        let length = word(&mut rest)?;
        let (stream, tail) = rest.split_at_checked(length)?;
        rest = tail;
        decoded.push(crate::qoi::decode(stream, CACHE_LEVEL_PIXELS).ok()?);
    }
    let mut decoded = decoded.into_iter();
    let (dimensions, pixels) = decoded.next()?;
    let mips = decoded
        .map(|([width, height], pixels)| MipLevel {
            width,
            height,
            pixels,
        })
        .collect::<Vec<_>>();
    (rest.is_empty() && mip_chain_fits(dimensions, &mips)).then_some((dimensions, pixels, mips))
}

/// Every frame picture a texture animation in `bytes` can select: the
/// pictures of each texture's frame table, decoded as the draw path decodes
/// one, under each palette selector a material of that segment uses. They
/// are no material's own image, so preparation never decodes them. Each is
/// named by its payload's offset and its selector.
pub(super) fn animation_frames(bytes: &[u8]) -> Vec<((usize, u32), fis::RgbaImage)> {
    let Ok(segments) = chain::segments(bytes, 65536) else {
        return Vec::new();
    };
    let mut frames = Vec::new();
    let mut seen = BTreeSet::new();
    for segment in segments.iter().filter(|s| s.magic == *b"FPS\0") {
        let (Ok(references), Ok(entries)) =
            (references(segment), texture::entries(bytes, segment, 65536))
        else {
            continue;
        };
        let selectors: BTreeSet<u32> = references.iter().map(|material| material[1]).collect();
        for entry in &entries {
            let linked = match entry.image {
                texture::ImageReference::ClutHeader { package_offset } if entry.kind != 0 => {
                    Some(package_offset)
                }
                _ => None,
            };
            let Ok(Some(order)) = lycoris_formats::texture_order::find_attachment(
                bytes,
                entry.package_offset,
                linked,
                false,
                65536,
                65536,
            ) else {
                continue;
            };
            for payload in order.textures {
                for &selector in &selectors {
                    if !seen.insert((payload, selector)) {
                        continue;
                    }
                    let frame = texture::Entry {
                        package_offset: 0,
                        id: 0,
                        kind: 4,
                        raw: &[],
                        image: texture::ImageReference::ClutHeader {
                            package_offset: payload,
                        },
                    };
                    let decoded = frame.decode_with_options(
                        bytes,
                        selector,
                        texture::DecodeOptions {
                            max_image_bytes: MAX_IMAGE_BYTES,
                            max_pixels: usize::MAX,
                            max_vram_bytes: MAX_VRAM_BYTES,
                            texa: Some(gs::Texa::initial_camera_profile()),
                        },
                    );
                    if let Ok(image) = decoded {
                        frames.push(((payload, selector), image));
                    }
                }
            }
        }
    }
    frames
}

/// Every picture a particle emitter in `bytes` can draw: the image its
/// texture reference leads to, decoded as the particle path decodes it, under
/// the palette of each sprite element of its pack. An emitter whose texture
/// belongs to another owner has no picture here.
pub(super) fn particle_images(bytes: &[u8]) -> Vec<fis::RgbaImage> {
    use lycoris_formats::fisp;
    let Ok(segments) = chain::segments(bytes, 65536) else {
        return Vec::new();
    };
    let limits = fisp::Limits::default();
    let mut images = Vec::new();
    let mut seen = BTreeSet::new();
    for segment in &segments {
        let Ok(Some(texture)) = fisp::emitter_texture(bytes, segment) else {
            continue;
        };
        let Ok(Some(chain)) = fisp::emitter_chain(bytes, &texture, limits) else {
            continue;
        };
        let (Some(image), Some(pack)) = (chain.fis, chain.fisp) else {
            continue;
        };
        let Ok(pack) = fisp::parse(bytes, pack, limits) else {
            continue;
        };
        for element in &pack.elements {
            if seen.insert((image, element.csa))
                && let Ok(decoded) = decode_particle_image(bytes, image, element.csa, usize::MAX)
            {
                images.push(decoded);
            }
        }
    }
    images
}

/// The cache file name of an image with these pixels.
pub(super) fn cache_name(dimensions: [u32; 2], pixels: &[[u8; 4]]) -> String {
    format!(
        "{:016x}_{}x{}.{CACHE_EXTENSION}",
        super::content_digest(pixels.as_flattened()),
        dimensions[0],
        dimensions[1]
    )
}

/// Upscale one image, alpha on the stored scale, into `cache` unless its file
/// is already there: `Some(true)` written, `Some(false)` kept, `None` for an
/// empty image. The file is written under another name and renamed, so a
/// bake cut short leaves no half-written cache file.
pub(crate) fn bake_image(
    baker: &crate::texture_bake::Baker,
    cache: &std::path::Path,
    dimensions: [u32; 2],
    pixels: &[[u8; 4]],
) -> io::Result<Option<bool>> {
    bake_image_in(baker, cache, dimensions, pixels, || None)
}

/// The UV islands each texture of `bytes` is drawn with, by cache name: the
/// triangles of every mesh drawing it, grouped by shared vertex. A texture
/// some mesh draws with UVs past its edges tiles, and has no islands; so has
/// one no mesh draws. A package the model reader refuses gives none.
fn texture_islands(bytes: &[u8]) -> BTreeMap<String, crate::texture_bake::Islands> {
    let mut found: BTreeMap<String, Option<crate::texture_bake::Islands>> = BTreeMap::new();
    let Ok(segments) = chain::segments(bytes, 65536) else {
        return BTreeMap::new();
    };
    for segment in segments.iter().filter(|segment| segment.magic == *b"FPS\0") {
        let Ok(model) = lycoris_formats::model::prepare(
            segment,
            fps::POSITION_DIVISOR,
            fps::Record::polygon_vif_profile(),
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 4 << 20,
                triangles: 4 << 20,
            },
        ) else {
            continue;
        };
        let Ok(entries) = texture::entries(bytes, segment, 65536) else {
            continue;
        };
        let limits = lycoris_formats::model::TextureLimits {
            image_bytes: MAX_IMAGE_BYTES,
            total_pixels: 16 << 20,
            vram_bytes: MAX_VRAM_BYTES,
        };
        let Ok(textures) = model.decode_textures(bytes, &entries, limits) else {
            continue;
        };
        let names: Vec<Option<String>> = textures
            .assets
            .iter()
            .map(|asset| {
                asset
                    .decoded
                    .as_ref()
                    .ok()
                    .map(|image| cache_name(image.dimensions, &image.pixels))
            })
            .collect();
        for mesh in &model.meshes {
            let (Some(material), Some(uvs)) = (mesh.material, mesh.geometry.uvs.as_ref()) else {
                continue;
            };
            let Some(name) = textures
                .materials
                .get(material)
                .and_then(|slots| slots[0])
                .and_then(|slot| names.get(slot).cloned().flatten())
            else {
                continue;
            };
            let entry = found.entry(name).or_insert_with(|| Some(Vec::new()));
            let Some(islands) = entry else {
                continue;
            };
            let tiles = uvs
                .iter()
                .any(|uv| uv.iter().any(|v| !(-0.001..=1.001).contains(v)));
            if tiles {
                *entry = None;
                continue;
            }
            // Triangles sharing a vertex are one island.
            let mut parent: Vec<usize> = (0..uvs.len()).collect();
            fn root(parent: &mut [usize], mut at: usize) -> usize {
                while parent[at] != at {
                    parent[at] = parent[parent[at]];
                    at = parent[at];
                }
                at
            }
            let triangles: Vec<[usize; 3]> = mesh
                .geometry
                .triangles
                .iter()
                .map(|t| t.map(|v| v as usize))
                .filter(|t| t.iter().all(|v| *v < uvs.len()))
                .collect();
            for t in &triangles {
                let first = root(&mut parent, t[0]);
                for &v in &t[1..] {
                    let other = root(&mut parent, v);
                    parent[other] = first;
                }
            }
            let mut groups: BTreeMap<usize, Vec<[[f32; 2]; 3]>> = BTreeMap::new();
            for t in &triangles {
                let key = root(&mut parent, t[0]);
                groups.entry(key).or_default().push(t.map(|v| uvs[v]));
            }
            islands.extend(groups.into_values());
        }
    }
    found
        .into_iter()
        .filter_map(|(name, islands)| Some((name, islands?)))
        .collect()
}

/// [`bake_image`], each of `regions` upscaled on its own
/// ([`crate::texture_bake::Baker::bake_regions`]).
fn bake_image_in(
    baker: &crate::texture_bake::Baker,
    cache: &std::path::Path,
    dimensions: [u32; 2],
    pixels: &[[u8; 4]],
    regions: impl FnOnce() -> Option<crate::texture_bake::Regions>,
) -> io::Result<Option<bool>> {
    let [width, height] = dimensions;
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let name = cache_name(dimensions, pixels);
    let target = cache.join(&name);
    if target.exists() {
        return Ok(Some(false));
    }
    // Worked out only for an image about to be upscaled.
    let regions = regions();
    let big = match baker.bake_regions(dimensions, pixels, regions.as_ref()) {
        Ok(big) => big,
        // Too large for this device's buffers: it stays as the disc has it.
        Err(error) if error.kind() == io::ErrorKind::Unsupported => return Ok(None),
        Err(error) => return Err(error),
    };
    let scale = crate::upscale::SCALE;
    let partial = cache.join(format!("{name}.part"));
    write_cache_file(&partial, [width * scale, height * scale], &big)?;
    std::fs::rename(&partial, &target)?;
    Ok(Some(true))
}

/// The upscaled picture `cache` holds for these pixels (alpha on the stored
/// scale), for a caller outside the materials: the overlay's pages.
pub(crate) fn cached_upscale_pixels(
    cache: &std::path::Path,
    dimensions: [u32; 2],
    pixels: &[[u8; 4]],
) -> Option<([u32; 2], Vec<[u8; 4]>)> {
    if pixels.is_empty() {
        return None;
    }
    let (big, upscaled, _) = read_cache_file(&cache.join(cache_name(dimensions, pixels)))?;
    let scale = big[0] / dimensions[0].max(1);
    (scale >= 2 && big == dimensions.map(|side| side * scale)).then_some((big, upscaled))
}

/// An upscaled picture and the chain below it, as its cache file holds them.
#[derive(Debug)]
pub(super) struct Picture {
    pub(super) dimensions: [u32; 2],
    pub(super) pixels: Vec<[u8; 4]>,
    pub(super) mips: Vec<MipLevel>,
}

impl Picture {
    fn bytes(&self) -> usize {
        (self.pixels.len() + self.mips.iter().map(|mip| mip.pixels.len()).sum::<usize>())
            * size_of::<[u8; 4]>()
    }

    /// Whether this is a whole multiple, at least twice, of an image of
    /// `dimensions`.
    pub(super) fn enlarges(&self, dimensions: [u32; 2]) -> bool {
        let scale = self.dimensions[0] / dimensions[0].max(1);
        scale >= 2 && self.dimensions == dimensions.map(|side| side * scale)
    }
}

/// An animation frame's upscaled picture, shared with the binds that show
/// it, and what it holds ready for the GPU (as [`PreparedTexture::staged`]):
/// a frame shown again binds the texture its first upload made.
#[derive(Debug)]
pub(super) struct FramePicture {
    pub(super) dimensions: [u32; 2],
    pub(super) pixels: Arc<Vec<[u8; 4]>>,
    pub(super) mips: Vec<MipLevel>,
    pub(super) staged: std::sync::Mutex<Option<super::ReadyPicture>>,
}

impl FramePicture {
    fn new(picture: Picture) -> Self {
        Self {
            dimensions: picture.dimensions,
            pixels: Arc::new(picture.pixels),
            mips: picture.mips,
            staged: std::sync::Mutex::new(None),
        }
    }

    fn bytes(&self) -> usize {
        (self.pixels.len() + self.mips.iter().map(|mip| mip.pixels.len()).sum::<usize>())
            * size_of::<[u8; 4]>()
    }

    /// Whether this is a whole multiple, at least twice, of an image of
    /// `dimensions`.
    pub(super) fn enlarges(&self, dimensions: [u32; 2]) -> bool {
        let scale = self.dimensions[0] / dimensions[0].max(1);
        scale >= 2 && self.dimensions == dimensions.map(|side| side * scale)
    }
}

/// How a picture no source prepares stands.
pub(super) enum Loose {
    /// Read: the picture, or `None` when the cache holds none.
    Ready(Option<Arc<Picture>>),
    /// Asked for; the reader has not answered yet.
    Pending,
}

/// The most bytes of loose pictures kept in memory.
const LOOSE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct LoosePictures {
    cache: Option<std::path::PathBuf>,
    held: BTreeMap<String, Option<Arc<Picture>>>,
    asked: BTreeSet<String>,
    bytes: usize,
    ask: Option<std::sync::mpsc::Sender<(std::path::PathBuf, String)>>,
}

static LOOSE: std::sync::LazyLock<std::sync::Mutex<LoosePictures>> =
    std::sync::LazyLock::new(Default::default);

fn loose_reader(requests: std::sync::mpsc::Receiver<(std::path::PathBuf, String)>) {
    for (cache, name) in requests {
        let found = read_cache_file(&cache.join(&name))
            .map(|(dimensions, pixels, mips)| Picture {
                dimensions,
                pixels,
                mips,
            })
            .filter(|picture| picture.bytes() <= LOOSE_BYTES)
            .map(Arc::new);
        let Ok(mut loose) = LOOSE.lock() else {
            return;
        };
        // An answer about a cache no longer in use is dropped.
        if loose.cache.as_deref() != Some(&*cache) {
            continue;
        }
        loose.asked.remove(&name);
        let bytes = found.as_ref().map_or(0, |picture| picture.bytes());
        if loose.bytes.saturating_add(bytes) > LOOSE_BYTES {
            loose.held.clear();
            loose.bytes = 0;
        }
        loose.bytes += bytes;
        loose.held.insert(name, found);
    }
}

/// The upscaled picture `cache` holds under `name`, for an image no source
/// prepares (a particle's, a trail's). The file is read on a thread of its
/// own and never by the caller: the first call asks, and a later one finds
/// the answer.
pub(super) fn loose_picture(cache: &std::path::Path, name: &str) -> Loose {
    let Ok(mut loose) = LOOSE.lock() else {
        return Loose::Ready(None);
    };
    if loose.cache.as_deref() != Some(cache) {
        *loose = LoosePictures {
            cache: Some(cache.to_path_buf()),
            ask: loose.ask.take(),
            ..LoosePictures::default()
        };
    }
    if let Some(found) = loose.held.get(name) {
        return Loose::Ready(found.clone());
    }
    if loose.asked.contains(name) {
        return Loose::Pending;
    }
    if loose.ask.is_none() {
        let (ask, requests) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new()
            .name("upscaled-loose".to_owned())
            .spawn(move || loose_reader(requests));
        if started.is_err() {
            return Loose::Ready(None);
        }
        loose.ask = Some(ask);
    }
    let sent = loose
        .ask
        .as_ref()
        .is_some_and(|ask| ask.send((cache.to_path_buf(), name.to_owned())).is_ok());
    if !sent {
        return Loose::Ready(None);
    }
    loose.asked.insert(name.to_owned());
    Loose::Pending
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
    /// The pixels as decoded, kept when an upscaled picture took their place:
    /// a palette change is measured against them ([`carry_palette`]).
    pub(super) original: Option<Arc<Vec<[u8; 4]>>>,
    /// Which original texel each texel of the picture follows under a
    /// palette change ([`palette_follows`]), worked out at the first change
    /// and dropped when the picture or the original is replaced.
    pub(super) follows: Follows,
    /// What an upscaled picture holds ready for the GPU: its texels staged
    /// for the first upload ([`PreparedMaterials::stage_uploads`]), then the
    /// texture that upload made, shared by every later one.
    pub(super) staged: std::sync::Mutex<Option<super::ReadyPicture>>,
}

/// The texel shares of one picture, once a palette change has needed them;
/// `None` inside when the picture is not a whole multiple of its image.
pub(super) type Follows = std::sync::OnceLock<Option<Vec<[u8; 4]>>>;

/// The Arc counts and the vector header a shared pixel buffer adds.
const SHARED_PIXELS_HEADER: usize = 2 * size_of::<usize>() + size_of::<Vec<[u8; 4]>>();

/// The most threads the cache's pictures are read on, or a palette change is
/// carried on.
const PICTURE_WORKERS: usize = 8;

/// Carry a palette change onto `big`, the upscaled picture of `default`
/// (the image under its authored palette); `live` is the image under the
/// palette an actor carries now. Each upscaled texel takes the colour changes
/// of the four original texels around it, weighted as the GS's bilinear tap
/// weighs them and by how near each one's authored colour is to its own.
/// Where the authored picture has an outline, the change follows it; where
/// it has none (a blush on even skin), the change fades across one original
/// texel, as the disc's image does when drawn large. The shares do not
/// depend on `live` and are kept in `follows`.
pub(super) fn carry_palette(
    big_dimensions: [u32; 2],
    big: &[[u8; 4]],
    dimensions: [u32; 2],
    default: &[[u8; 4]],
    live: &[[u8; 4]],
    follows: &Follows,
) -> Vec<[u8; 4]> {
    if default == live || live.len() != default.len() {
        return big.to_vec();
    }
    match follows.get_or_init(|| palette_follows(big_dimensions, big, dimensions, default)) {
        Some(follows) => carry_along(big_dimensions, big, dimensions, follows, default, live),
        None => big.to_vec(),
    }
}

/// The two original texels each upscaled one lies between on one axis, and
/// the second's bilinear weight.
fn between(length: usize, scale: usize) -> Vec<(usize, usize, f32)> {
    (0..length * scale)
        .map(|at| {
            let twice = 2 * at as isize + 1 - scale as isize;
            let first = twice.div_euclid(2 * scale as isize);
            let second = twice.rem_euclid(2 * scale as isize) as f32 / (2 * scale) as f32;
            let clamp = |value: isize| value.clamp(0, length as isize - 1) as usize;
            (clamp(first), clamp(first + 1), second)
        })
        .collect()
}

/// How sharply a texel's share falls off with the distance between its
/// colour and an original texel's (the sum over the four lanes): equal
/// colours share by position alone, an outline's two sides barely mix.
const FOLLOW_FALLOFF: f32 = 16.0;

/// Run `fill` over `out` a band of whole rows at a time, on several threads
/// when the image is large enough to repay starting them. `fill` takes the
/// band's first row and its texels.
fn fill_rows<T: Send>(out: &mut [T], row: usize, fill: impl Fn(usize, &mut [T]) + Sync) {
    const PARALLEL_FROM: usize = 1 << 18;
    let rows = out.len() / row.max(1);
    let workers = if out.len() < PARALLEL_FROM {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .min(PICTURE_WORKERS)
    };
    let band = rows.div_ceil(workers).max(1);
    if workers == 1 {
        fill(0, out);
        return;
    }
    std::thread::scope(|scope| {
        for (index, part) in out.chunks_mut(band * row.max(1)).enumerate() {
            let fill = &fill;
            scope.spawn(move || fill(index * band, part));
        }
    });
}

/// Each upscaled texel's share, out of 255, of the four original texels
/// around it (upper left, upper right, lower left, lower right) when the
/// palette changes. It depends only on the picture and the image as
/// authored, so it is worked out once and serves every palette after.
/// `None` when the picture is not a whole multiple of the image.
pub(super) fn palette_follows(
    big_dimensions: [u32; 2],
    big: &[[u8; 4]],
    dimensions: [u32; 2],
    default: &[[u8; 4]],
) -> Option<Vec<[u8; 4]>> {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let scale = (big_dimensions[0] / dimensions[0].max(1)) as usize;
    if scale == 0 || default.len() != width * height || big.len() != default.len() * scale * scale {
        return None;
    }
    let (across, down) = (between(width, scale), between(height, scale));
    let mut follows = vec![[0u8; 4]; big.len()];
    fill_rows(&mut follows, width * scale, |first, part| {
        for (line, row) in part.chunks_mut(width * scale).enumerate() {
            let y = first + line;
            let (y0, y1, lower) = down[y];
            for (x, shares) in row.iter_mut().enumerate() {
                let (x0, x1, right) = across[x];
                let texel = big[y * width * scale + x];
                let candidates = [
                    (y0 * width + x0, (1.0 - right) * (1.0 - lower)),
                    (y0 * width + x1, right * (1.0 - lower)),
                    (y1 * width + x0, (1.0 - right) * lower),
                    (y1 * width + x1, right * lower),
                ];
                let weights = candidates.map(|(source, place)| {
                    let apart: u32 = texel
                        .iter()
                        .zip(default[source])
                        .map(|(a, b)| u32::from(a.abs_diff(b)))
                        .sum();
                    place * (-(apart as f32) / FOLLOW_FALLOFF).exp()
                });
                *shares = shares_of(weights);
            }
        }
    });
    Some(follows)
}

/// Four weights as shares out of 255 that add up to exactly 255; when every
/// weight is negligible, the largest takes it all.
fn shares_of(weights: [f32; 4]) -> [u8; 4] {
    let total: f32 = weights.iter().sum();
    let largest = (0..4)
        .max_by(|a, b| weights[*a].total_cmp(&weights[*b]))
        .unwrap_or(0);
    if !(total > f32::MIN_POSITIVE) {
        let mut shares = [0u8; 4];
        shares[largest] = 255;
        return shares;
    }
    let mut shares = weights.map(|weight| (weight / total * 255.0).round() as u8);
    let sum: i32 = shares.iter().map(|share| i32::from(*share)).sum();
    shares[largest] = (i32::from(shares[largest]) + 255 - sum).clamp(0, 255) as u8;
    shares
}

/// [`carry_palette`] with each upscaled texel's shares already known
/// ([`palette_follows`]): what a palette change costs each frame it moves.
pub(super) fn carry_along(
    big_dimensions: [u32; 2],
    big: &[[u8; 4]],
    dimensions: [u32; 2],
    follows: &[[u8; 4]],
    default: &[[u8; 4]],
    live: &[[u8; 4]],
) -> Vec<[u8; 4]> {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let scale = (big_dimensions[0] / dimensions[0].max(1)) as usize;
    if scale == 0
        || default.len() != width * height
        || live.len() != default.len()
        || big.len() != default.len() * scale * scale
        || follows.len() != big.len()
    {
        return big.to_vec();
    }
    let (across, down) = (between(width, scale), between(height, scale));
    let mut out = big.to_vec();
    fill_rows(&mut out, width * scale, |first, part| {
        for (line, row) in part.chunks_mut(width * scale).enumerate() {
            let y = first + line;
            let (y0, y1, _) = down[y];
            for (x, texel) in row.iter_mut().enumerate() {
                let (x0, x1, _) = across[x];
                let shares = follows[y * width * scale + x];
                let sources = [
                    y0 * width + x0,
                    y0 * width + x1,
                    y1 * width + x0,
                    y1 * width + x1,
                ];
                if sources
                    .iter()
                    .all(|source| default[*source] == live[*source])
                {
                    continue;
                }
                for lane in 0..4 {
                    // The shares' changes, added and rounded to the nearest.
                    let change: i32 = sources
                        .iter()
                        .zip(shares)
                        .map(|(source, share)| {
                            i32::from(share)
                                * (i32::from(live[*source][lane])
                                    - i32::from(default[*source][lane]))
                        })
                        .sum();
                    let change = (2 * change + change.signum() * 255) / 510;
                    texel[lane] = (i32::from(texel[lane]) + change).clamp(0, 255) as u8;
                }
            }
        }
    });
    out
}

impl PreparedTexture {
    fn new(image: fis::RgbaImage) -> Self {
        Self {
            dimensions: image.dimensions,
            pixels: Arc::new(image.pixels),
            alpha: image.alpha,
            mips: None,
            original: None,
            follows: Follows::new(),
            staged: std::sync::Mutex::new(None),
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
            + self.original.as_ref().map_or(0, |original| {
                SHARED_PIXELS_HEADER + original.capacity() * size_of::<[u8; 4]>()
            })
    }

    /// The image as the disc has it, when an upscaled picture took its
    /// place: its size and pixels.
    pub(super) fn native(&self) -> Option<([u32; 2], &Arc<Vec<[u8; 4]>>)> {
        let original = self.original.as_ref()?;
        let scale = (self.pixels.len() / original.len().max(1)).isqrt().max(1) as u32;
        Some((self.dimensions.map(|side| side / scale), original))
    }

    /// The bytes an upscaled picture is held a second time, for the GPU:
    /// staged for its first upload, then as the texture that upload made.
    /// Counted by what the picture is, so the figure is the same when the
    /// loader files the picture and when it evicts it.
    fn gpu_copy_bytes(&self) -> usize {
        self.original.as_ref().map_or(0, |_| {
            self.pixels.len() * size_of::<[u8; 4]>()
                + self.mips.as_ref().map_or(0, |mips| {
                    mips.iter()
                        .map(|level| level.pixels.len() * size_of::<[u8; 4]>())
                        .sum::<usize>()
                })
        })
    }
}

/// `work` for each of `items` on up to [`PICTURE_WORKERS`] threads: each
/// answer beside its item's index, in no order. An item whose thread died
/// has no answer.
fn on_workers<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<(usize, R)> {
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(PICTURE_WORKERS)
        .min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(index) else {
                break;
            };
            done.push((index, work(item)));
        }
        done
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..workers).map(|_| scope.spawn(run)).collect();
        let mut done = run();
        for other in others {
            done.extend(other.join().unwrap_or_default());
        }
        done
    })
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
    // Successful topology scans belong to these immutable source bytes, not
    // to a particular scene, package order or live camera.
    pub(crate) multipass: std::sync::OnceLock<Vec<(usize, lycoris_formats::ssf::MultipassContext)>>,
    source: PreparedMaterialSource,
    digest: u64,
    entries: Vec<(Reference, PreparedImage)>,
    /// Unswizzled indices of the textures a palette morph can change, so a
    /// live palette costs a lookup on the presentation thread.
    planes: Vec<(Reference, Vec<u8>)>,
    /// The upscaled pictures of the animation frames in this source, by
    /// payload offset and selector ([`animation_frames`]).
    frames: Vec<((usize, u32), FramePicture)>,
    /// The pixels decoded from the disc, whatever took their place since.
    pixels: usize,
    /// The bytes upscaled pictures add to what the disc's own images retain.
    added_bytes: usize,
    /// Whether the cache has been asked for this source's pictures
    /// ([`Self::replace_from`]). A map prepared ahead is not, until shown.
    sought_upscaled: bool,
    stats: PredecodeStats,
}

impl PreparedMaterials {
    /// Whether the upscaled cache has been asked for this source's pictures.
    pub fn sought_upscaled(&self) -> bool {
        self.sought_upscaled
    }

    pub fn empty(source: PreparedMaterialSource) -> Self {
        let digest = super::content_digest(source.bytes());
        Self {
            multipass: Default::default(),
            source,
            digest,
            entries: Vec::new(),
            planes: Vec::new(),
            frames: Vec::new(),
            pixels: 0,
            added_bytes: 0,
            sought_upscaled: false,
            stats: PredecodeStats::default(),
        }
    }

    /// An empty source all of whose kept bytes count as upscaled
    /// pictures', for the loader's tests.
    #[cfg(test)]
    pub(crate) fn empty_upscaled(source: PreparedMaterialSource) -> Self {
        Self {
            added_bytes: Self::empty_retained_bytes(),
            ..Self::empty(source)
        }
    }

    /// Includes the cache's Arc header and source-owner handle, not source data.
    pub fn empty_retained_bytes() -> usize {
        size_of::<Self>() + 2 * size_of::<usize>()
    }
    /// What this source holds against the loader's cache: its kept
    /// bytes, and the second holding of each upscaled picture for the GPU.
    /// The same figure for as long as the source is prepared. (`follows`
    /// appears later and is in neither figure.)
    pub fn cache_bytes(&self) -> usize {
        self.retained_bytes()
            + self
                .entries
                .iter()
                .map(|(_, image)| match image {
                    PreparedImage::Decoded(texture) => texture.gpu_copy_bytes(),
                    PreparedImage::Unresolved(_) => 0,
                })
                .sum::<usize>()
            + self
                .frames
                .iter()
                .map(|(_, frame)| frame.bytes())
                .sum::<usize>()
    }
    /// What the disc's own images retain: [`Self::retained_bytes`] less
    /// what upscaled pictures add.
    pub fn native_bytes(&self) -> usize {
        self.retained_bytes().saturating_sub(self.added_bytes)
    }
    /// What upscaled pictures hold of [`Self::cache_bytes`].
    pub fn upscaled_bytes(&self) -> usize {
        self.cache_bytes().saturating_sub(self.native_bytes())
    }
    pub fn retained_bytes(&self) -> usize {
        self.frames
            .iter()
            .map(|(_, frame)| frame.bytes())
            .sum::<usize>()
            + Self::empty_retained_bytes()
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
                texture.follows = Follows::new();
                texture.staged = std::sync::Mutex::new(None);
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
    /// The upscaled picture that took an image's place, when one did.
    pub(super) fn upscaled(&self, segment: usize, material: [u32; 2]) -> Option<&PreparedTexture> {
        match self.get(segment, material) {
            Some(PreparedImage::Decoded(texture)) if texture.original.is_some() => Some(texture),
            _ => None,
        }
    }

    /// `image`, decoded now at its own size, as its upscaled picture with the
    /// palette `image` was decoded under; `None` when no upscaled picture
    /// took this image's place.
    pub(super) fn carry(
        &self,
        segment: usize,
        material: [u32; 2],
        image: &fis::RgbaImage,
    ) -> Option<fis::RgbaImage> {
        let texture = self.upscaled(segment, material)?;
        let original = texture.original.as_ref()?;
        if image.alpha != texture.alpha || image.pixels.len() != original.len() {
            return None;
        }
        Some(fis::RgbaImage {
            dimensions: texture.dimensions,
            pixels: carry_palette(
                texture.dimensions,
                &texture.pixels,
                image.dimensions,
                original,
                &image.pixels,
                &texture.follows,
            ),
            alpha: image.alpha,
        })
    }

    pub(super) fn get(&self, segment: usize, material: [u32; 2]) -> Option<&PreparedImage> {
        let key = Reference { segment, material };
        self.entries
            .binary_search_by_key(&key, |(key, _)| *key)
            .ok()
            .map(|index| &self.entries[index].1)
    }

    /// A copy of a source prepared without its upscaled pictures, for
    /// [`Self::replace_from`] to fill: the decoded pixels are shared, not
    /// decoded again. `None` once the cache has been asked.
    pub fn copy_for_upscaling(&self) -> Option<Self> {
        if self.sought_upscaled {
            return None;
        }
        let entries = self
            .entries
            .iter()
            .map(|(reference, image)| {
                let image = match image {
                    PreparedImage::Decoded(texture) => PreparedImage::Decoded(PreparedTexture {
                        dimensions: texture.dimensions,
                        pixels: Arc::clone(&texture.pixels),
                        alpha: texture.alpha,
                        mips: texture.mips.clone(),
                        original: None,
                        follows: Follows::new(),
                        staged: std::sync::Mutex::new(None),
                    }),
                    PreparedImage::Unresolved(reason) => PreparedImage::Unresolved(reason.clone()),
                };
                (*reference, image)
            })
            .collect();
        Some(Self {
            multipass: self.multipass.clone(),
            source: self.source.clone(),
            digest: self.digest,
            entries,
            planes: self.planes.clone(),
            frames: Vec::new(),
            pixels: self.pixels,
            added_bytes: 0,
            sought_upscaled: false,
            stats: self.stats,
        })
    }

    /// Swap each decoded image for the upscaled picture `cache` holds for
    /// it, found by its pixels, and take in the pictures of the source's
    /// animation frames, while what they add stays within `allowance`
    /// bytes. An image past the allowance, one the cache has no picture of,
    /// or one whose alpha is on another scale is left as decoded. The
    /// decoded pixels are kept beside the picture, so a live palette is
    /// still decoded from the original image and carried onto the picture
    /// ([`carry_palette`]). Returns how many images were replaced, and how
    /// many images and frames the allowance had no room for.
    pub fn replace_from(&mut self, cache: &std::path::Path, allowance: usize) -> (usize, usize) {
        // What a 4x picture adds at most: itself and its chain, held once
        // here and once for the GPU, and the chain's own records.
        let adds = |dimensions: [u32; 2]| {
            let texels = dimensions[0] as usize * dimensions[1] as usize;
            let scale = (crate::upscale::SCALE * crate::upscale::SCALE) as usize;
            texels
                .saturating_mul(scale * size_of::<[u8; 4]>() * 8)
                .div_ceil(3)
                .saturating_add(512)
        };
        self.sought_upscaled = true;
        let (mut left, mut refused) = (allowance, 0);
        let mut fits = |dimensions: [u32; 2]| {
            let fits = adds(dimensions) <= left;
            if fits {
                left -= adds(dimensions);
            } else {
                refused += 1;
            }
            fits
        };
        // The images that fit, in order, are read on several threads and
        // put in place afterwards.
        let wanted: Vec<(usize, [u32; 2], Arc<Vec<[u8; 4]>>)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, (_, image))| {
                let PreparedImage::Decoded(texture) = image else {
                    return None;
                };
                let [width, height] = texture.dimensions;
                (width != 0
                    && height != 0
                    && texture.alpha == fis::AlphaScale::GsStored
                    && fits(texture.dimensions))
                .then(|| (index, texture.dimensions, Arc::clone(&texture.pixels)))
            })
            .collect();
        let mut found: Vec<_> = on_workers(&wanted, |(_, dimensions, pixels)| {
            read_cache_file(&cache.join(cache_name(*dimensions, pixels)))
        })
        .into_iter()
        .filter_map(|(at, picture)| Some((wanted[at].0, picture?)))
        .collect();
        found.sort_unstable_by_key(|(index, _)| *index);
        let mut replaced = 0;
        for (index, (dimensions, pixels, mips)) in found {
            let Some((_, PreparedImage::Decoded(texture))) = self.entries.get_mut(index) else {
                continue;
            };
            let width = texture.dimensions[0];
            let height = texture.dimensions[1];
            let scale = dimensions[0] / width;
            if scale < 2 || dimensions != [width * scale, height * scale] {
                continue;
            }
            let before = texture.retained_bytes();
            texture.dimensions = dimensions;
            texture.original = Some(std::mem::replace(&mut texture.pixels, Arc::new(pixels)));
            texture.follows = Follows::new();
            texture.staged = std::sync::Mutex::new(None);
            texture.mips = Some(mips);
            self.added_bytes += texture.retained_bytes().saturating_sub(before);
            replaced += 1;
        }
        let frames: Vec<_> = animation_frames(self.source.bytes())
            .into_iter()
            .filter(|(_, frame)| {
                frame.alpha == fis::AlphaScale::GsStored
                    && !frame.pixels.is_empty()
                    && fits(frame.dimensions)
            })
            .collect();
        let mut frames: Vec<_> = on_workers(&frames, |(_, frame)| {
            read_cache_file(&cache.join(cache_name(frame.dimensions, &frame.pixels)))
        })
        .into_iter()
        .filter_map(|(at, picture)| {
            let (dimensions, pixels, mips) = picture?;
            let picture = Picture {
                dimensions,
                pixels,
                mips,
            };
            picture
                .enlarges(frames[at].1.dimensions)
                .then(|| (frames[at].0, FramePicture::new(picture)))
        })
        .collect();
        frames.sort_unstable_by_key(|(key, _)| *key);
        self.added_bytes += frames.iter().map(|(_, frame)| frame.bytes()).sum::<usize>();
        self.frames = frames;
        (replaced, refused)
    }

    /// The upscaled picture of the animation frame at `payload` under
    /// `selector`, when this source took one in.
    pub(super) fn frame(&self, payload: usize, selector: u32) -> Option<&FramePicture> {
        self.frames
            .binary_search_by_key(&(payload, selector), |(key, _)| *key)
            .ok()
            .map(|index| &self.frames[index].1)
    }

    /// Copy each upscaled picture and its chain into a buffer of `device`
    /// that a texture is filled from with one GPU copy, so the thread that
    /// draws only starts the copy. A picture that already has something
    /// ready for `device` is left as it is; one that cannot be staged
    /// uploads from its pixels.
    pub fn stage_uploads(&self, device: &wgpu::Device) {
        type Wanted<'a> = (
            [u32; 2],
            &'a [[u8; 4]],
            &'a [MipLevel],
            &'a std::sync::Mutex<Option<super::ReadyPicture>>,
        );
        let images = self.entries.iter().filter_map(|(_, image)| match image {
            PreparedImage::Decoded(texture) if texture.original.is_some() => Some((
                texture.dimensions,
                texture.pixels.as_slice(),
                texture.mips.as_deref().unwrap_or(&[]),
                &texture.staged,
            )),
            _ => None,
        });
        let frames = self.frames.iter().map(|(_, frame)| {
            (
                frame.dimensions,
                frame.pixels.as_slice(),
                frame.mips.as_slice(),
                &frame.staged,
            )
        });
        let wanted: Vec<Wanted<'_>> = images.chain(frames).collect();
        on_workers(&wanted, |(dimensions, pixels, chain, staged)| {
            let Ok(mut ready) = staged.lock() else {
                return;
            };
            if ready.as_ref().is_some_and(|held| held.is_for(device)) {
                return;
            }
            *ready = super::StagedPicture::new(device, *dimensions, pixels, chain)
                .map(super::ReadyPicture::Staged);
        });
    }

    /// Upscale every decoded image that has no cache file in `cache` yet and
    /// write one. Returns the images written and the images already there.
    /// A file is written under another name and renamed, so a bake cut short
    /// leaves no half-written cache file.
    pub fn bake(
        &self,
        baker: &crate::texture_bake::Baker,
        cache: &std::path::Path,
    ) -> io::Result<(usize, usize)> {
        let (mut baked, mut kept) = (0, 0);
        let mut frames: Vec<fis::RgbaImage> = animation_frames(self.source.bytes())
            .into_iter()
            .map(|(_, frame)| frame)
            .collect();
        frames.extend(particle_images(self.source.bytes()));
        // The UV islands the source's meshes draw on each texture; an image
        // no mesh draws (a frame, a particle's) is upscaled whole.
        let islands = texture_islands(self.source.bytes());
        let images = self
            .entries
            .iter()
            .filter_map(|(_, image)| match image {
                PreparedImage::Decoded(texture) => {
                    Some((texture.dimensions, texture.alpha, texture.pixels.as_slice()))
                }
                PreparedImage::Unresolved(_) => None,
            })
            .chain(
                frames
                    .iter()
                    .map(|frame| (frame.dimensions, frame.alpha, frame.pixels.as_slice())),
            );
        for (dimensions, alpha, pixels) in images {
            if alpha != fis::AlphaScale::GsStored {
                continue;
            }
            let regions = || {
                islands
                    .get(&cache_name(dimensions, pixels))
                    .and_then(|islands| crate::texture_bake::regions(dimensions, islands))
            };
            match bake_image_in(baker, cache, dimensions, pixels, regions)? {
                Some(true) => baked += 1,
                Some(false) => kept += 1,
                None => {}
            }
        }
        Ok((baked, kept))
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
    /// kept bytes stay within `max_bytes`; an image left without one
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
