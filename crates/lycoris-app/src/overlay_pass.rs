use crate::geometry_view::CaptureTarget;
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use lycoris_render::{
    blend::{self, BlendMode},
    overlay::{OverlayImage, OverlayItem, Placement, TextureKey},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

/// The colour target this pass composites onto: the scene pass's resolved
/// attachment, `Rgba8Unorm`, never an `…Srgb` form.
pub const COLOUR_FORMAT: wgpu::TextureFormat = crate::scene_pass::COLOUR_FORMAT;

const VERTEX_STRIDE: u64 = 52;

const VERTICES_PER_ITEM: usize = 6;

/// `overlay_pass.wgsl`'s `FLAG_TEXTURED`.
const FLAG_TEXTURED: u32 = 1;
/// `overlay_pass.wgsl`'s `FLAG_PREMULTIPLY`.
const FLAG_PREMULTIPLY: u32 = 2;
/// `overlay_pass.wgsl`'s `FLAG_SDF`: this item's atlas cell holds a signed
/// distance field, and the fragment shader reconstructs the fill, the ring and
/// their antialiasing from it. Set only for the optional outline message
/// font's own glyph cells; every other item is untouched.
const FLAG_SDF: u32 = 4;

/// Default ceiling on live overlay texture bytes. Reached, an upload fails by
/// name instead of the device deciding for us.
pub const DEFAULT_TEXTURE_BUDGET: usize = 64 * 1024 * 1024;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

// ------------------------------------------------------- texture lifetime --

/// One live overlay texture and the bind group that names it.
struct CachedTexture {
    key: TextureKey,
    size: [u32; 2],
    bytes: usize,
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    /// The published image's field description, when it had one. Carried on
    /// the texture rather than looked up per item, because the items are
    /// walked after the images have been consumed.
    sdf: Option<lycoris_render::overlay::SdfAtlas>,
}

/// What one [`OverlayTextures::sync`] did, so a test can assert the four cases
/// rather than infer them from a picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextureStats {
    /// Textures created because nothing of the right size could be reused.
    pub allocations: u64,
    /// Pixel writes performed, whether into a new, a reused or a recycled
    /// texture. A retained image performs none.
    pub uploads: u64,
    /// Textures released because no image published them this frame, or because
    /// an image of the same id changed size.
    pub drops: u64,
    /// Textures taken from a released slot of the same size instead of being
    /// allocated.
    pub recycles: u64,
    /// Live texture bytes after the sync.
    pub live_bytes: usize,
    /// Live textures after the sync.
    pub live: usize,
}

pub struct OverlayTextures {
    entries: BTreeMap<u64, CachedTexture>,
    budget: usize,
    live_bytes: usize,
    stats: TextureStats,
    /// The upscaled texture cache the loaded game draws from, as it was at
    /// the last sync.
    upscaled_dir: Option<std::sync::Arc<std::path::Path>>,
    /// What the cache held for each image published last frame, by key:
    /// the upscaled image, or `None` when it holds none. An image is looked
    /// up once, when its key first appears.
    upscaled: BTreeMap<(u64, u64), Option<OverlayImage>>,
    /// The thread that reads the cache, so reading and decoding an upscaled
    /// image never hold a frame; `None` until the first image is asked for.
    lookups: Option<UpscaledLookups>,
}

/// The most images waiting on the cache reader at once.
const PENDING_LOOKUPS: usize = 64;

/// One image to look for in the cache, and the answer.
type LookupKey = (u64, u64);
type LookupRequest = (std::sync::Arc<std::path::Path>, OverlayImage);
type LookupReply = (LookupKey, Option<OverlayImage>);

/// The cache reader: images asked for and not yet answered, and the answers
/// that have come back. Dropping it ends the thread.
struct UpscaledLookups {
    ask: std::sync::mpsc::Sender<LookupRequest>,
    answers: std::sync::mpsc::Receiver<LookupReply>,
    asked: BTreeSet<LookupKey>,
    ready: BTreeMap<LookupKey, Option<OverlayImage>>,
}

impl UpscaledLookups {
    fn start() -> Option<Self> {
        let (ask, requests) = std::sync::mpsc::channel::<LookupRequest>();
        let (reply, answers) = std::sync::mpsc::channel::<LookupReply>();
        std::thread::Builder::new()
            .name("upscaled-overlay".to_owned())
            .spawn(move || {
                for (cache, image) in requests {
                    // A read that fails outright answers as an image the
                    // cache does not hold, so the reader outlives it.
                    let found = std::panic::catch_unwind(|| {
                        crate::materials::cached_upscale_pixels(
                            &cache,
                            image.dimensions,
                            &image.pixels,
                        )
                    })
                    .ok()
                    .flatten()
                    .map(|(dimensions, pixels)| OverlayImage {
                        key: image.key,
                        dimensions,
                        pixels: pixels.into(),
                        sdf: None,
                    });
                    if reply
                        .send(((image.key.id, image.key.revision), found))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            ask,
            answers,
            asked: BTreeSet::new(),
            ready: BTreeMap::new(),
        })
    }
}

impl OverlayTextures {
    fn new(budget: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            budget,
            live_bytes: 0,
            stats: TextureStats::default(),
            upscaled_dir: None,
            upscaled: BTreeMap::new(),
            lookups: None,
        }
    }

    /// The live-texture ceiling this sync holds to: the images' own, and
    /// beside it what upscaled ones may add on this machine.
    fn budget(&self) -> usize {
        if self.upscaled_dir.is_some() {
            self.budget
                .saturating_add(crate::upscaled::budgets().overlay_bytes)
        } else {
            self.budget
        }
    }

    /// `images` with the pictures the upscaled cache holds put in their
    /// place, while what they add fits the machine's allowance and no side
    /// passes `limit`. The items' texture coordinates are fractions of the
    /// picture, so a larger one needs nothing else changed. A distance-field
    /// atlas is left alone: its texels are not colour.
    ///
    /// The cache is read on another thread. An image seen for the first time
    /// is drawn as published until its upscaled image has been read, a frame
    /// or a few later, so opening a menu never waits on the disk.
    fn with_upscaled(
        &mut self,
        images: &[OverlayImage],
        used: Option<&BTreeSet<u64>>,
        limit: u32,
    ) -> Option<Vec<OverlayImage>> {
        // Another game, or the setting changed: what was looked up in the
        // old cache says nothing about the new one.
        let active = crate::upscaled::active();
        if self.upscaled_dir != active {
            self.upscaled.clear();
            // Answers still on their way are about the old cache.
            self.lookups = None;
            self.upscaled_dir = active;
        }
        let cache = self.upscaled_dir.clone()?;
        if self.lookups.is_none() {
            self.lookups = UpscaledLookups::start();
        }
        // Without a reader thread the images are drawn as published.
        let lookups = self.lookups.as_mut()?;
        for (key, found) in lookups.answers.try_iter() {
            lookups.asked.remove(&key);
            lookups.ready.insert(key, found);
        }
        let mut held = std::mem::take(&mut self.upscaled);
        let mut out = Vec::with_capacity(images.len());
        let mut published = BTreeSet::new();
        // The upscaled image when it fits, or the image as published. Field
        // atlases are drawn whatever else is, so the seven eighths of each
        // that its tiles would not take come out of the allowance first.
        let allowance = crate::upscaled::budgets().overlay_bytes;
        let mut fields = BTreeSet::new();
        let mut added: usize = images
            .iter()
            .filter(|image| image.sdf.is_some() && fields.insert(image.key.id))
            .map(|image| image.pixels.len() / 2 * 7)
            .sum();
        let mut choose = |swapped: &Option<OverlayImage>, image: &OverlayImage| {
            if let Some(big) = swapped {
                let more = big.pixels.len().saturating_sub(image.pixels.len()) * 4;
                if big.dimensions.iter().all(|side| *side <= limit)
                    && added.saturating_add(more) <= allowance
                {
                    added += more;
                    return big.clone();
                }
            }
            image.clone()
        };
        for image in images {
            let key = (image.key.id, image.key.revision);
            if image.sdf.is_none() {
                published.insert(key);
            }
            if image.sdf.is_some() || used.is_some_and(|used| !used.contains(&image.key.id)) {
                out.push(image.clone());
                continue;
            }
            // An image published twice in one frame is swapped the same way
            // both times.
            if let Some(swapped) = self.upscaled.get(&key) {
                out.push(choose(swapped, image));
                continue;
            }
            let swapped = match held.remove(&key).or_else(|| lookups.ready.remove(&key)) {
                Some(swapped) => swapped,
                None => {
                    // A full queue leaves the image to be asked for on a
                    // later frame: an image that changes every frame cannot
                    // pile requests up behind the reader.
                    if lookups.asked.len() < PENDING_LOOKUPS
                        && lookups.asked.insert(key)
                        && lookups.ask.send((cache.clone(), image.clone())).is_err()
                    {
                        lookups.asked.remove(&key);
                    }
                    out.push(image.clone());
                    continue;
                }
            };
            out.push(choose(&swapped, image));
            self.upscaled.insert(key, swapped);
        }
        // An upscaled image, or a reader's answer, is dropped once the image
        // it belongs to is no longer published. While that image is still
        // published but has no item drawing it this frame, both are kept, so
        // an image whose items come and go is read from the cache once.
        for (key, swapped) in held {
            if published.contains(&key) {
                self.upscaled.entry(key).or_insert(swapped);
            }
        }
        lookups.ready.retain(|key, _| published.contains(key));
        Some(out)
    }

    /// Cumulative counters plus the current live totals.
    #[must_use]
    pub fn stats(&self) -> TextureStats {
        TextureStats {
            live_bytes: self.live_bytes,
            live: self.entries.len(),
            ..self.stats
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "borrowed GPU resources and optional frame references"
    )]
    fn sync_used(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        samplers: &Samplers<'_>,
        images: &[OverlayImage],
        used: Option<&BTreeSet<u64>>,
    ) -> io::Result<()> {
        let limit = device.limits().max_texture_dimension_2d;
        let upscaled = self.with_upscaled(images, used, limit);
        let images = upscaled.as_deref().unwrap_or(images);
        let live = std::mem::take(&mut self.entries);
        let mut fresh = BTreeMap::new();
        let result = self.fill(
            device, queue, layout, samplers, images, used, live, &mut fresh,
        );
        // Whatever is not in `fresh` is released here, success or failure,
        // and the live byte total follows it.
        self.entries = fresh;
        self.live_bytes = self.entries.values().map(|entry| entry.bytes).sum();
        result
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue and the two pipeline resources are all borrowed, not owned"
    )]
    fn fill(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        samplers: &Samplers<'_>,
        images: &[OverlayImage],
        used: Option<&BTreeSet<u64>>,
        mut live: BTreeMap<u64, CachedTexture>,
        fresh: &mut BTreeMap<u64, CachedTexture>,
    ) -> io::Result<()> {
        let wanted: BTreeSet<u64> = images
            .iter()
            .map(|image| image.key.id)
            .filter(|id| used.is_none_or(|used| used.contains(id)))
            .collect();
        // Only a texture whose former image is absent from ALL of this frame's
        // items may be recycled: a retained image may be drawn later in order.
        let mut available: Vec<CachedTexture> = Vec::new();
        let recyclable: Vec<u64> = live
            .keys()
            .copied()
            .filter(|id| !wanted.contains(id))
            .collect();
        for id in recyclable {
            if let Some(entry) = live.remove(&id) {
                available.push(entry);
            }
        }
        for image in images {
            if !wanted.contains(&image.key.id) {
                continue;
            }
            if let Some(entry) = fresh.get(&image.key.id) {
                if entry.key != image.key || entry.size != image.dimensions {
                    // The first image keeps the id; items naming this one find
                    // no texture and are left out alone, not the whole overlay.
                    crate::fault_log::report(
                        "overlay.image-conflict",
                        &format!(
                            "overlay.image-conflict: key {:#x} revision {} {}x{} against                              revision {} {}x{}; the later image's items are left out",
                            image.key.id,
                            entry.key.revision,
                            entry.size[0],
                            entry.size[1],
                            image.key.revision,
                            image.dimensions[0],
                            image.dimensions[1],
                        ),
                    );
                    continue;
                }
                // Shared PAF texture pages may be published by several windows.
                // They own one texture and must be billed only once.
                continue;
            }
            let [width, height] = image.dimensions;
            let expected = usize::try_from(u64::from(width) * u64::from(height))
                .map_err(|_| other("overlay image dimensions overflow"))?;
            if width == 0 || height == 0 || image.pixels.len() != expected {
                return Err(other(format!(
                    "overlay_image_malformed: {width}x{height} carries {} pixels",
                    image.pixels.len()
                )));
            }
            // Already published and unchanged: retained, no upload.
            if let Some(entry) = live.get(&image.key.id)
                && entry.key == image.key
                && entry.size == image.dimensions
            {
                if let Some(mut entry) = live.remove(&image.key.id) {
                    // The pixels are retained; the field description is
                    // refreshed, so a same-key republication can never leave a
                    // stale cell map behind it.
                    entry.sdf = image.sdf.clone();
                    fresh.insert(image.key.id, entry);
                }
                continue;
            }
            let previous = live.remove(&image.key.id);
            let reuse = match previous {
                // Same size: write in place.
                Some(entry) if entry.size == image.dimensions => Some(entry),
                // Resize: the old texture cannot hold the new image.
                Some(_) => {
                    self.stats.drops += 1;
                    None
                }
                None => match available
                    .iter()
                    .position(|entry| entry.size == image.dimensions)
                {
                    Some(index) => {
                        self.stats.recycles += 1;
                        Some(available.swap_remove(index))
                    }
                    None => None,
                },
            };
            let bytes = expected
                .checked_mul(4)
                .ok_or_else(|| other("overlay image byte size overflows"))?;
            // The texture is claimed BEFORE the write can fail, so the failure
            // case really does have an old texture to release; ownership
            // transfers only after a successful write.
            let entry = match reuse {
                Some(mut entry) => {
                    entry.key = image.key;
                    entry.sdf = image.sdf.clone();
                    entry
                }
                None => {
                    self.stats.allocations += 1;
                    allocate(device, layout, samplers, image, bytes)?
                }
            };
            let live_after = fresh
                .values()
                .map(|held| held.bytes)
                .sum::<usize>()
                .saturating_add(bytes);
            if live_after > self.budget() {
                // `entry` and everything still in `live`/`available` drop here.
                return Err(unsupported(format!(
                    "overlay_texture_budget_exceeded: {live_after} bytes over a {} byte budget; the failed upload released the texture it had claimed",
                    self.budget()
                )));
            }
            let limit = device.limits().max_texture_dimension_2d;
            if width > limit || height > limit {
                return Err(unsupported(format!(
                    "overlay_texture_too_large: {width}x{height} exceeds the adapter's {limit}"
                )));
            }
            let mut bytes_out = Vec::new();
            bytes_out.try_reserve_exact(bytes).map_err(other)?;
            for pixel in image.pixels.iter() {
                bytes_out.extend_from_slice(pixel);
            }
            queue.write_texture(
                entry.texture.as_image_copy(),
                &bytes_out,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.stats.uploads += 1;
            fresh.insert(image.key.id, entry);
        }
        // Whatever is left in `available` was published by no item this frame
        // and was not recycled either, so it is released when this scope ends:
        // those are the frame's genuine drops. A recycled slot is counted by
        // `recycles` instead, because its texture survived.
        self.stats.drops += available.len() as u64;
        Ok(())
    }

    fn bind(&self, key: TextureKey) -> Option<&wgpu::BindGroup> {
        let entry = self.entries.get(&key.id)?;
        (entry.key == key).then_some(&entry.bind)
    }

    /// The field description the image under `key` published, if any.
    fn sdf(&self, key: TextureKey) -> Option<&lycoris_render::overlay::SdfAtlas> {
        let entry = self.entries.get(&key.id)?;
        (entry.key == key).then_some(entry.sdf.as_ref())?
    }
}

/// The two samplers every image bind group names.
///
/// **Both are always bound**, and the shader picks per read rather than the
/// bind group picking per texture: an outline atlas carries field cells beside
/// the shipped tiles of every character the font cannot draw, so the same
/// texture has to be point-sampled for colour and linearly sampled for the
/// field in the same draw.
struct Samplers<'a> {
    /// The GS's own point sampling, and the only sampler any colour texel of
    /// any 2-D sprite is ever read through.
    nearest: &'a wgpu::Sampler,
    /// Reconstruction of the signed distance field, and nothing else.
    linear: &'a wgpu::Sampler,
}

fn allocate(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    samplers: &Samplers<'_>,
    image: &OverlayImage,
    bytes: usize,
) -> io::Result<CachedTexture> {
    let [width, height] = image.dimensions;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay image"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // Never an sRGB form, and no mip chain: the 2-D plane is sampled at the
        // frozen `nearest` filter with the atlas laid out texel for texel.
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("overlay image"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(samplers.nearest),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(samplers.linear),
            },
        ],
    });
    Ok(CachedTexture {
        key: image.key,
        size: image.dimensions,
        bytes,
        texture,
        bind,
        sdf: image.sdf.clone(),
    })
}

// ------------------------------------------------------------- the pass --

/// What one [`OverlayPass::composite`] submitted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverlayFrame {
    /// Items handed in.
    pub items: usize,
    /// Items whose rectangle met the raster and were drawn.
    pub drawn: usize,
    pub draw_calls: usize,
    /// Items whose rectangle missed the raster entirely.
    pub clipped: usize,
    /// Items carrying a `note` — an unresolved placement or a gouraud quad.
    pub noted: usize,
    /// Items sharing their submission key with the item before: drawn in
    /// emission order (the sort is stable) and reported, never refused.
    pub tied: usize,
    /// The list arrived out of the primitive order and was sorted here.
    pub reordered: bool,
    /// Items naming a texture that no image published this frame: left out
    /// of the picture and logged, never refused.
    pub unpublished: usize,
    pub textures: TextureStats,
}

/// One composite: where it lands, and what it draws.
///
/// Bundled rather than passed loose so a caller cannot hand the pass a target
/// of one size and a placement computed for another — [`OverlayPass::composite`]
/// still checks, but the shape makes the pairing obvious.
pub struct OverlayDraw<'a> {
    /// The resolved colour target. Loaded, never cleared: the scene is under it.
    pub target: &'a wgpu::TextureView,
    pub canvas: [u32; 2],
    pub placement: &'a Placement,
    /// In `lycoris_render::overlay::submission_order`'s order.
    pub items: &'a [OverlayItem],
    pub images: &'a [OverlayImage],
}

/// Which part of the sorted list one composite draws. Texture residency
/// always follows the whole list, so drawing it in two parts keeps every
/// image resident.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayLayer {
    All,
    /// The items up to and including the last event obi band
    /// ([`lycoris_render::overlay::Reach::Band`]); none without a band.
    ThroughBand,
    /// The items after the last event obi band; all of them without one.
    AfterBand,
}

impl OverlayLayer {
    /// The index range of `items` (in submission order) this layer draws.
    #[must_use]
    pub fn range(self, items: &[OverlayItem]) -> std::ops::Range<usize> {
        let split = items
            .iter()
            .rposition(|item| matches!(item.reach, lycoris_render::overlay::Reach::Band { .. }))
            .map_or(0, |last| last + 1);
        match self {
            Self::All => 0..items.len(),
            Self::ThroughBand => 0..split,
            Self::AfterBand => split..items.len(),
        }
    }
}

/// The 2-D compositing pass. One pipeline per named GS equation.
pub struct OverlayPass {
    canvas_buffer: wgpu::Buffer,
    canvas_bind: wgpu::BindGroup,
    image_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The field sampler; see [`Samplers`].
    field_sampler: wgpu::Sampler,
    pipelines: BTreeMap<BlendMode, wgpu::RenderPipeline>,
    /// 128 on every lane: MODULATE through it returns `Cf` unchanged, so an
    /// untextured item can share the textured pipeline's bind group layout
    /// without its colour being altered.
    neutral: wgpu::BindGroup,
    textures: OverlayTextures,
    vertices: Option<wgpu::Buffer>,
    vertex_capacity: usize,
    #[cfg(test)]
    reference_draws: bool,
}

impl OverlayPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> io::Result<Self> {
        Self::with_texture_budget(device, queue, DEFAULT_TEXTURE_BUDGET)
    }

    /// Construction with an explicit live-texture ceiling. An upload that would
    /// cross it fails by name; nothing is evicted behind the caller's back,
    /// because a silently dropped overlay is a silently reduced effect.
    pub fn with_texture_budget(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        budget: usize,
    ) -> io::Result<Self> {
        let canvas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay canvas"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let canvas_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlay canvas"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let canvas_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay canvas"),
            layout: &canvas_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: canvas_buffer.as_entire_binding(),
            }],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("overlay sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        // The second sampler, bound beside the first in every image bind group
        // and read by nothing but the signed-distance branch. Linear, no mip
        // chain: the field is a continuous function stored on a grid, and the
        // shader's own UV clamp keeps the filter inside one cell.
        let field_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("overlay field sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[Some(&canvas_layout), Some(&image_layout)],
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay pass"),
            source: wgpu::ShaderSource::Wgsl(include_str!("overlay_pass.wgsl").into()),
        });
        let mut pipelines = BTreeMap::new();
        for mode in BlendMode::ALL {
            pipelines.insert(mode, build_pipeline(device, &layout, &shader, mode));
        }
        let neutral_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("overlay neutral"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOUR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            neutral_texture.as_image_copy(),
            &[128u8, 128, 128, 128],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let neutral_view = neutral_texture.create_view(&Default::default());
        let neutral = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay neutral"),
            layout: &image_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&neutral_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&field_sampler),
                },
            ],
        });
        Ok(Self {
            canvas_buffer,
            canvas_bind,
            image_layout,
            sampler,
            field_sampler,
            pipelines,
            neutral,
            textures: OverlayTextures::new(budget),
            vertices: None,
            vertex_capacity: 0,
            #[cfg(test)]
            reference_draws: std::env::var_os("LYCORIS_RESEARCH_OVERLAY_REFERENCE")
                .is_some_and(|value| value == "1"),
        })
    }

    pub fn composite(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draw: OverlayDraw<'_>,
    ) -> io::Result<OverlayFrame> {
        self.composite_layer(device, queue, draw, OverlayLayer::All)
    }

    /// [`Self::composite`] drawing only `layer` of the sorted list.
    pub fn composite_layer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draw: OverlayDraw<'_>,
        layer: OverlayLayer,
    ) -> io::Result<OverlayFrame> {
        let OverlayDraw {
            target,
            canvas,
            placement,
            items,
            images,
        } = draw;
        if canvas != placement.canvas {
            return Err(other(format!(
                "overlay_canvas_mismatch: target is {canvas:?} and the placement was computed for {:?}",
                placement.canvas
            )));
        }
        // A list out of the primitive order is a composer bug, but it must
        // not stop the picture: draw it sorted (stably, so ties keep the
        // order they were emitted in) and let the presenter report it.
        let sorted: Vec<OverlayItem>;
        let (items, tied, reordered) = match verify_order(items) {
            Ok(tied) => (items, tied, false),
            Err(_) => {
                let mut copy = items.to_vec();
                lycoris_render::overlay::submission_order(&mut copy);
                sorted = copy;
                (sorted.as_slice(), verify_order(&sorted).unwrap_or(0), true)
            }
        };
        let samplers = Samplers {
            nearest: &self.sampler,
            linear: &self.field_sampler,
        };
        // Departing or hidden windows can publish an image and later discard
        // their quads. Only the final draw list owns GPU texture residency.
        let used = items
            .iter()
            .filter_map(|item| item.texture.map(|texture| texture.key.id))
            .collect();
        self.textures.sync_used(
            device,
            queue,
            &self.image_layout,
            &samplers,
            images,
            Some(&used),
        )?;
        let mut vertices = Vec::new();
        vertices
            .try_reserve(items.len() * VERTICES_PER_ITEM * VERTEX_STRIDE as usize)
            .map_err(other)?;
        let mut frame = OverlayFrame {
            items: items.len(),
            tied,
            reordered,
            textures: self.textures.stats(),
            ..Default::default()
        };
        // `(pipeline blend, bind group)` per drawn item, in submission order.
        // Nothing is scissored: under Fit to window whatever a layout places
        // past the composed frame shows in the side areas.
        let mut draws: Vec<(BlendMode, Option<TextureKey>)> = Vec::new();
        draws.try_reserve(items.len()).map_err(other)?;
        let items = &items[layer.range(items)];
        frame.items = items.len();
        for item in items {
            if item.note.is_some() {
                frame.noted += 1;
            }
            let rect = item.pixels(placement);
            if !placement.shows(item.reach) || rect.span(canvas[0], canvas[1]).is_none() {
                frame.clipped += 1;
                continue;
            }
            if let Some(reference) = &item.texture
                && self.textures.bind(reference.key).is_none()
            {
                // A composer bug, but one item's: it is left out and logged,
                // and the rest of the list is drawn.
                crate::fault_log::report(
                    "overlay.item-left-out",
                    &format!(
                        "overlay.item-left-out: {} item {} names texture id {} revision {}, \
                         which no image published this frame; the rest of the overlay is drawn",
                        item.kind.name(),
                        item.sequence,
                        reference.key.id,
                        reference.key.revision
                    ),
                );
                frame.unpublished += 1;
                continue;
            }
            let uv = item
                .texture
                .as_ref()
                .map_or([0.0f32; 4], |reference| reference.uv);
            // A field cell is a property of the *cell* the item's UV window
            // names, not of the atlas: an outline atlas holds the shipped tile
            // for every character the font cannot draw, and those cells stay
            // colour and stay point-sampled.
            let palette = item
                .texture
                .as_ref()
                .and_then(|reference| self.textures.sdf(reference.key))
                .filter(|atlas| atlas.cell_is_field(uv))
                .map(|atlas| atlas.palette);
            let mut flags = 0;
            if let lycoris_render::overlay::OverlayKind::ScriptSprite {
                tfx,
                tcc,
                filter,
                alpha_fix,
                ..
            } = item.kind
            {
                flags |=
                    8 | (u32::from(tfx) << 4) | (u32::from(tcc) << 6) | (u32::from(filter) << 8);
                if let Some(fix) = alpha_fix {
                    flags |= 1024 | (u32::from(fix) << 16);
                }
            }
            if item.textured() {
                flags |= FLAG_TEXTURED;
            }
            if palette.is_some() {
                flags |= FLAG_SDF;
            }
            let palette_words = palette.map_or([0u32; 3], |palette| {
                [
                    u32::from_le_bytes(palette.outline),
                    u32::from_le_bytes(palette.fill_low),
                    u32::from_le_bytes(palette.fill_high),
                ]
            });
            // Opaque is (ONE, ZERO): the source term is written as it stands.
            // Every other equation pairs a shader-side Cs*As with a ONE.
            if item.blend != BlendMode::Opaque {
                flags |= FLAG_PREMULTIPLY;
            }

            // The shader keeps samples inside this window; a sliced sprite
            // names its source's, so its cuts sample straight through.
            let window = match item.kind {
                lycoris_render::overlay::OverlayKind::ScriptSprite {
                    window: Some(bits), ..
                } => bits.map(f32::from_bits),
                _ => uv,
            };
            let points = item.pixel_corners(placement);
            let corner = |index: usize| -> ([f32; 2], [f32; 2], u32) {
                let [x, y] = points[index];
                let (u, v) = match index {
                    0 => (uv[0], uv[1]),
                    1 => (uv[2], uv[1]),
                    2 => (uv[0], uv[3]),
                    _ => (uv[2], uv[3]),
                };
                (
                    [x as f32, y as f32],
                    [u, v],
                    item.corners.get(index).copied().unwrap_or(0),
                )
            };
            for index in [0usize, 1, 2, 1, 3, 2] {
                let (position, texcoord, colour) = corner(index);
                for value in position {
                    vertices.extend_from_slice(&value.to_le_bytes());
                }
                for value in texcoord {
                    vertices.extend_from_slice(&value.to_le_bytes());
                }
                vertices.extend_from_slice(&lycoris_render::overlay::corner_channels(colour));
                vertices.extend_from_slice(&flags.to_le_bytes());
                for value in window {
                    vertices.extend_from_slice(&value.to_le_bytes());
                }
                for word in palette_words {
                    vertices.extend_from_slice(&word.to_le_bytes());
                }
            }
            draws.push((item.blend, item.texture.as_ref().map(|r| r.key)));
            frame.drawn += 1;
        }
        if draws.is_empty() {
            return Ok(frame);
        }
        let mut canvas_bytes = [0u8; 16];
        for (index, value) in [canvas[0] as f32, canvas[1] as f32].into_iter().enumerate() {
            let at = index * 4;
            canvas_bytes
                .get_mut(at..at + 4)
                .ok_or_else(|| other("overlay canvas uniform overflow"))?
                .copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.canvas_buffer, 0, &canvas_bytes);
        if vertices.len() > self.vertex_capacity {
            let capacity = vertices
                .len()
                .checked_next_power_of_two()
                .ok_or_else(|| other("overlay vertex capacity overflow"))?;
            self.vertices = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("retained overlay vertices"),
                size: capacity as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.vertex_capacity = capacity;
        }
        let buffer = self
            .vertices
            .as_ref()
            .ok_or_else(|| other("overlay vertex buffer absent"))?;
        queue.write_buffer(buffer, 0, &vertices);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overlay pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // The scene is under this; the 2-D group never clears.
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_bind_group(0, &self.canvas_bind, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            let mut index = 0;
            while index < draws.len() {
                let (mode, key) = &draws[index];
                let mut end = index + 1;
                // Only consecutive equal state can share a draw. The vertex
                // stream, triangle order, and each quad's UV/colour/flags stay
                // intact, including overlapping glyphs and translucent art.
                let batch = {
                    #[cfg(test)]
                    {
                        !self.reference_draws
                    }
                    #[cfg(not(test))]
                    {
                        true
                    }
                };
                if batch {
                    while end < draws.len() && draws[end] == draws[index] {
                        end += 1;
                    }
                }
                let pipeline = self
                    .pipelines
                    .get(mode)
                    .ok_or_else(|| other("overlay pipeline missing"))?;
                pass.set_pipeline(pipeline);
                let bind = match key {
                    Some(key) => self
                        .textures
                        .bind(*key)
                        .ok_or_else(|| other("overlay texture vanished between passes"))?,
                    None => &self.neutral,
                };
                pass.set_bind_group(1, bind, &[]);
                let first = u32::try_from(index * VERTICES_PER_ITEM).map_err(other)?;
                let last = u32::try_from(end * VERTICES_PER_ITEM).map_err(other)?;
                pass.draw(first..last, 0..1);
                frame.draw_calls += 1;
                index = end;
            }
        }
        queue.submit([encoder.finish()]);
        frame.textures = self.textures.stats();
        Ok(frame)
    }
}

/// The submission order must already hold: helper priority, local depth, then
/// creation sequence. Refused rather than re-sorted, because a caller that built the
/// list in the wrong order has a bug this pass must not paper over.
/// The number of items that tie with the one before (same submission key), or
/// the first pair out of the primitive order. Neither stops a picture: ties
/// draw in emission order and an unsorted list is sorted by the caller.
fn verify_order(items: &[OverlayItem]) -> io::Result<usize> {
    let mut tied = 0;
    for pair in items.windows(2) {
        let (a, b) = match (pair.first(), pair.get(1)) {
            (Some(a), Some(b)) => (a, b),
            _ => continue,
        };
        if a.submission_key() == b.submission_key() {
            tied += 1;
            continue;
        }
        let ordered = a.submission_key() < b.submission_key();
        if !ordered {
            return Err(other(format!(
                "overlay_order_violation: {} (helper {:?}, priority {}, sequence {}) precedes {} (helper {:?}, priority {}, sequence {}); primitive group run emits descending helper priority and local depth, ties by creation",
                a.kind.name(),
                a.helper_priority,
                a.priority,
                a.sequence,
                b.kind.name(),
                b.helper_priority,
                b.priority,
                b.sequence
            )));
        }
    }
    Ok(tied)
}

fn build_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    mode: BlendMode,
) -> wgpu::RenderPipeline {
    let equation = mode.equation();
    let factor = |factor: blend::BlendFactor| match factor {
        blend::BlendFactor::Zero => wgpu::BlendFactor::Zero,
        blend::BlendFactor::One => wgpu::BlendFactor::One,
        blend::BlendFactor::OneMinusSourceAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
    };
    let blend = (mode != BlendMode::Opaque).then(|| wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: factor(equation.source),
            dst_factor: factor(equation.destination),
            operation: match equation.operation {
                blend::BlendOperation::Add => wgpu::BlendOperation::Add,
                blend::BlendOperation::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
            },
        },

        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        },
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("overlay item"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                    4 => Float32x4, 5 => Uint32x3
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOUR_FORMAT,
                blend,
                // RGB only. The GS ALPHA register blends RGB, and no FBMSK
                // evidence for the 2-D primitive group was decoded, so the
                // frame's alpha byte stays as the scene resolve wrote it.
                write_mask: wgpu::ColorWrites::COLOR,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            // A 2-D quad has no backface test; VU1's is a 3-D record's.
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        // Not multisampled; see the module header for why that is a reading.
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

// --------------------------------------------------------- the GPU checks --

/// One measured overlay colour case: what the integer GS rule gives and what
/// the pass wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayCase {
    pub name: &'static str,
    /// The GS result, computed by `lycoris_render::overlay::composite`.
    pub expected: [u8; 3],
    /// What the pass wrote, read back from the colour attachment.
    pub observed: [u8; 3],
    /// True when the float pipeline is expected to reproduce the integer rule
    /// exactly. A non-zero deviation on one of these is a failure, not a note.
    pub exact: bool,
}

impl OverlayCase {
    #[must_use]
    pub fn deviation(&self) -> u8 {
        self.expected
            .iter()
            .zip(self.observed)
            .map(|(expected, observed)| expected.abs_diff(observed))
            .max()
            .unwrap_or(0)
    }
}

/// One case [`check_overlay_arithmetic`] measures: the name, the destination
/// bytes drawn first, the source bytes under test, its equation, and whether
/// the float pipeline is expected to reproduce the integer rule exactly.
type ColourProbe = (&'static str, [u8; 4], [u8; 4], BlendMode, bool);

/// Measure the overlay shader's colour arithmetic against the integer GS rule.
///
/// Every case clears the target to a known destination — the same trick
/// `scene_pass::check_colour_arithmetic` uses, here through a full-coverage
/// `Opaque` item, which the first case proves exact — then composites one item
/// with the state under test and reads the centre texel back. The expectation
/// comes from `lycoris_render::overlay::composite` in integer arithmetic, never
/// from the shader.
pub fn check_overlay_arithmetic(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> io::Result<Vec<OverlayCase>> {
    use lycoris_render::overlay::{self, Aspect, ColourScale, OverlayItem, OverlayKind, Space};
    const SIZE: u32 = 64;
    let mut pass = OverlayPass::new(device, queue)?;
    let placement = Placement::new([SIZE, SIZE], Aspect::NARROW)?;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay check target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    // A full-canvas screen-space quad, so no placement question enters a colour
    // measurement.
    let full = |corners: [u32; 4], blend: BlendMode, sequence: u32| OverlayItem {
        reach: lycoris_render::overlay::Reach::Layout,
        helper_priority: None,
        kind: OverlayKind::Quad,
        priority: 100,
        sequence,
        space: Space::Screen,
        rect: [0.0, 0.0, f64::from(SIZE), f64::from(SIZE)],
        corners,
        texture: None,
        alpha: overlay::fade_alpha(),
        blend,
        scale: ColourScale::Direct255,
        note: None,
    };
    let cases: [ColourProbe; 6] = [
        // The untextured 0..255 scale, which every other case rests on.
        (
            "untextured.0..255",
            [0, 0, 0, 128],
            [10, 128, 255, 128],
            BlendMode::Opaque,
            true,
        ),
        // The shipped fade shape: a flat wash at half alpha.
        (
            "fade.half-alpha",
            [200, 100, 50, 128],
            [255, 255, 255, 64],
            BlendMode::Alpha,
            true,
        ),
        // Alpha 128 is the GS 1.0, so the source replaces the destination.
        (
            "fade.opaque",
            [200, 100, 50, 128],
            [17, 34, 51, 128],
            BlendMode::Alpha,
            true,
        ),
        // Alpha 0 must leave the frame untouched.
        (
            "fade.transparent",
            [200, 100, 50, 128],
            [255, 255, 255, 0],
            BlendMode::Alpha,
            true,
        ),
        // The GS truncates (255*1)>>7 to 1; a float pipeline rounds 1.992.
        (
            "fade.rounding",
            [0, 0, 0, 128],
            [255, 255, 255, 1],
            BlendMode::Alpha,
            false,
        ),
        // As above 128 is real GS over-bright; a UNORM factor clamps at 1.0.
        (
            "fade.overbright",
            [200, 200, 200, 128],
            [100, 100, 100, 255],
            BlendMode::Alpha,
            false,
        ),
    ];
    let mut results = Vec::new();
    results.try_reserve_exact(cases.len()).map_err(other)?;
    for (name, destination, source, blend, exact) in cases {
        let mut items = vec![
            full([overlay::corner_word(destination); 4], BlendMode::Opaque, 0),
            OverlayItem {
                reach: lycoris_render::overlay::Reach::Layout,
                priority: 50,
                sequence: 1,
                corners: [overlay::corner_word(source); 4],
                blend,
                ..full([overlay::corner_word(source); 4], blend, 1)
            },
        ];
        overlay::submission_order(&mut items);
        pass.composite(
            device,
            queue,
            OverlayDraw {
                target: &view,
                canvas: [SIZE, SIZE],
                placement: &placement,
                items: &items,
                images: &[],
            },
        )?;
        let observed = read_centre(device, queue, &target, SIZE)?;
        let expected = overlay::composite(
            source,
            [destination[0], destination[1], destination[2]],
            blend,
        );
        results.push(OverlayCase {
            name,
            expected,
            observed,
            exact,
        });
    }
    Ok(results)
}

/// One texture-lifetime case, measured on the real device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureCase {
    pub name: &'static str,
    pub stats: TextureStats,
    /// What this case is supposed to have changed since the previous one.
    pub statement: &'static str,
}

/// Exercise four texture-lifetime cases of [`OverlayTextures`] on a real
/// device and report the counters after each.
///
/// The caller checks the returned upload counts and cache size, so a change
/// of policy shows up as a diff rather than as a quietly different picture.
pub fn check_overlay_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> io::Result<Vec<TextureCase>> {
    use lycoris_render::overlay::{Aspect, ColourScale, OverlayKind, Space, TextureRef};
    let mut pass = OverlayPass::new(device, queue)?;
    let placement = Placement::new([64, 64], Aspect::NARROW)?;
    let image = |id: u64, revision: u64, size: u32, fill: [u8; 4]| OverlayImage {
        key: TextureKey { id, revision },
        dimensions: [size, size],
        pixels: vec![fill; (size * size) as usize].into(),
        sdf: None,
    };
    // A drawable item per published image, so the sync happens through the same
    // `composite` path the capture uses rather than a private back door.
    let item = |key: TextureKey, sequence: u32| OverlayItem {
        reach: lycoris_render::overlay::Reach::Layout,
        helper_priority: None,
        kind: OverlayKind::Quad,
        priority: 50,
        sequence,
        space: Space::Screen,
        rect: [0.0, 0.0, 8.0, 8.0],
        corners: [0x8080_8080; 4],
        texture: Some(TextureRef {
            key,
            uv: [0.0, 0.0, 1.0, 1.0],
        }),
        alpha: lycoris_render::overlay::fade_alpha(),
        blend: BlendMode::Alpha,
        scale: ColourScale::Modulate128,
        note: None,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay lifetime target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut cases = Vec::new();
    cases.try_reserve_exact(6).map_err(other)?;
    let run = |pass: &mut OverlayPass, images: Vec<OverlayImage>| -> io::Result<TextureStats> {
        let mut items: Vec<OverlayItem> = images
            .iter()
            .enumerate()
            .map(|(index, image)| item(image.key, index as u32))
            .collect();
        lycoris_render::overlay::submission_order(&mut items);
        let frame = pass.composite(
            device,
            queue,
            OverlayDraw {
                target: &view,
                canvas: [64, 64],
                placement: &placement,
                items: &items,
                images: &images,
            },
        )?;
        Ok(frame.textures)
    };
    let a = || image(1, 0, 2, [255, 0, 0, 128]);
    let b = || image(2, 0, 2, [0, 255, 0, 128]);
    cases.push(TextureCase {
        name: "first-publication",
        stats: run(&mut pass, vec![a(), b()])?,
        statement: "two images, two allocations, two uploads, two live",
    });
    cases.push(TextureCase {
        name: "retain",
        stats: run(&mut pass, vec![a(), b()])?,
        statement: "the same two keys upload nothing further",
    });
    cases.push(TextureCase {
        name: "recycle-without-overwriting-a-retained-layer",
        stats: run(&mut pass, vec![a(), image(3, 0, 2, [0, 0, 255, 128])])?,
        statement: "id 2 leaves the set and its 2x2 texture is recycled for id 3; id 1 is retained untouched",
    });
    cases.push(TextureCase {
        name: "drop",
        stats: run(&mut pass, vec![a()])?,
        statement: "an image absent from this frame is released",
    });
    cases.push(TextureCase {
        name: "resize",
        stats: run(&mut pass, vec![image(1, 1, 4, [255, 255, 0, 128])])?,
        statement: "the same id at a new size drops its texture and allocates",
    });
    // The failed upload gets its own pass, because the case is defined by a
    // resource limit and the shared one must not be left in the failure state.
    let mut tight = OverlayPass::with_texture_budget(device, queue, 32)?;
    let first = run(&mut tight, vec![image(1, 0, 2, [1, 2, 3, 4])])?;
    if first.live != 1 {
        return Err(other("overlay lifetime setup did not publish one texture"));
    }
    let failure = run(&mut tight, vec![image(9, 0, 4, [1, 2, 3, 4])]);
    let message = match failure {
        Ok(_) => return Err(other("an over-budget overlay upload was accepted")),
        Err(error) => error.to_string(),
    };
    if !message.contains("overlay_texture_budget_exceeded") {
        return Err(other(format!(
            "unexpected overlay upload failure: {message}"
        )));
    }
    cases.push(TextureCase {
        name: "failed-upload",
        stats: tight.textures.stats(),
        statement: "the failed upload released the texture it had claimed and the live map holds nothing",
    });
    Ok(cases)
}

// --------------------------------------------- the signed-distance measurement --

fn read_centre(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::Texture,
    size: u32,
) -> io::Result<[u8; 3]> {
    let pixels = read_texture(device, queue, target, size, size)?;
    let centre = (size as usize / 2) * (size as usize) * 4 + (size as usize / 2) * 4;
    pixels
        .get(centre..centre + 3)
        .and_then(|slice| <[u8; 3]>::try_from(slice).ok())
        .ok_or_else(|| other("overlay readback is short"))
}

/// Read a `width x height` `Rgba8Unorm` texture back. `width * 4` must already
/// satisfy the copy alignment, which [`CaptureTarget::validate`] enforces for
/// every capture size this path accepts.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::Texture,
    width: u32,
    height: u32,
) -> io::Result<Vec<u8>> {
    if !(width * 4).is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) {
        return Err(other(format!(
            "overlay_readback_unaligned: {width} pixels is {} bytes a row",
            width * 4
        )));
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("overlay readback"),
        size: u64::from(width) * u64::from(height) * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(other)?;
    receiver.recv().map_err(other)?.map_err(other)?;
    let mapped = buffer.slice(..).get_mapped_range().map_err(other)?;
    let mut output = Vec::new();
    output.try_reserve_exact(mapped.len()).map_err(other)?;
    output.extend_from_slice(&mapped);
    drop(mapped);
    buffer.unmap();
    Ok(output)
}

/// The capture target this pass composites at, restated so a caller cannot
/// build a placement for one size and a target for another.
pub fn capture_placement(
    target: CaptureTarget,
    aspect: lycoris_render::overlay::Aspect,
) -> io::Result<Placement> {
    Placement::new([target.width, target.height], aspect)
}

// ------------------------------------------ the composition under test --

/// One glyph cell to composite, and the atlas it is cut from.
pub struct GlyphProbe {
    pub atlas: OverlayImage,
    pub columns: u32,
    pub rows: u32,
    /// Cell index inside the atlas.
    pub tile: u32,
    /// Where it lands, in primitive-plane units relative to the plane centre.
    pub rect: lycoris_render::overlay::PlaneRect,

    pub colour: u32,
}

pub struct OverlayComposition {
    pub placement: Placement,
    pub items: Vec<OverlayItem>,
    pub images: Vec<OverlayImage>,
}

impl OverlayComposition {
    /// The overlay probe: presentation bars, an optional glyph cell and an
    /// optional full-plane colour fade, in engine submission order.
    pub fn probe(
        placement: Placement,
        bar_colour: Option<u32>,
        glyph: Option<GlyphProbe>,
        fade_corners: Option<[u32; 4]>,
    ) -> io::Result<Self> {
        use lycoris_render::overlay as ov;
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut sequence = 0u32;
        if let Some(colour) = bar_colour {
            let bars = ov::presentation_bars(&placement, colour, sequence);
            sequence += bars.len() as u32;
            items.extend(bars);
        }
        if let Some(glyph) = glyph {
            let uv = ov::atlas_uv(glyph.tile, glyph.columns, glyph.rows)?;
            items.push(ov::glyph_quad(
                glyph.rect,
                glyph.colour,
                ov::TextureRef {
                    key: glyph.atlas.key,
                    uv,
                },
                sequence,
            ));
            sequence += 1;
            images.push(glyph.atlas);
        }
        if let Some(corners) = fade_corners {
            items.push(ov::fade_quad(corners, sequence));
        }
        ov::submission_order(&mut items);
        Ok(Self {
            placement,
            items,
            images,
        })
    }

    fn image(&self, key: TextureKey) -> Option<&OverlayImage> {
        self.images.iter().find(|image| image.key == key)
    }
}

/// One pixel where the pass and the integer rule disagreed most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayProbe {
    pub pixel: [u32; 2],
    pub before: [u8; 3],
    pub expected: [u8; 3],
    pub observed: [u8; 3],
}

/// What [`verify_composition`] measured over a whole frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlayVerification {
    /// Pixels compared — every pixel of the frame.
    pub compared: usize,
    /// Pixels where the pass reproduced the integer GS result exactly.
    pub exact: usize,
    /// Pixels the overlay left untouched, and which therefore must equal the
    /// scene readback byte for byte.
    pub untouched: usize,
    pub max_deviation: u8,
    pub worst: Option<OverlayProbe>,
    /// Pixels off by exactly one LSB. That is the documented float-blend
    /// rounding: the GS truncates `(A-B)*C >> 7` before adding `D`, where
    /// fixed-function blending keeps full precision and rounds once at
    /// framebuffer write.
    pub deviating_by_one: usize,
    /// Pixels off by more than one LSB — never expected, and a failure.
    pub deviating_above_one: usize,
    /// Pixels no textured item covers. Every one of these must be exact: with
    /// no MODULATE in front of it, the whole chain is integer.
    pub untextured_pixels: usize,
    pub max_deviation_untextured: u8,
    pub worst_untextured: Option<OverlayProbe>,

    pub covered_by_bars: usize,
    pub covered_by_glyph: usize,
    pub covered_by_fade: usize,
}

/// Compare a composited frame against the integer GS rule, pixel by pixel.
///
/// `before` is the resolved scene readback and `after` the same target once the
/// overlay has been composited over it; both are RGBA8 rows, top row first, as
/// `GeometryView::read_pixels` produces them. The expectation is
/// `lycoris_render::overlay::composite_pixel` in integer arithmetic — never the
/// shader — so this measures a disagreement rather than restating one side.
pub fn verify_composition(
    before: &[u8],
    after: &[u8],
    canvas: [u32; 2],
    composition: &OverlayComposition,
) -> io::Result<OverlayVerification> {
    use lycoris_render::overlay as ov;
    let [width, height] = canvas;
    let pixels = usize::try_from(u64::from(width) * u64::from(height)).map_err(other)?;
    if before.len() < pixels * 4 || after.len() < pixels * 4 {
        return Err(other("overlay verification readback is short"));
    }
    // The oracle below reads an atlas texel as a colour. A signed-distance
    // atlas is not one, and its arithmetic is the fragment shader's own — so
    // this refuses to verify one rather than reporting a disagreement it
    // manufactured. Nothing that runs this path publishes one: the
    // console-comparison and `--overlay-check` compositions are built with the
    // shipped tiles.
    if let Some(image) = composition.images.iter().find(|image| image.sdf.is_some()) {
        return Err(other(format!(
            "overlay_verification_sdf_atlas: texture id {} carries a signed distance field, which the integer colour oracle cannot evaluate",
            image.key.id
        )));
    }
    let mut report = OverlayVerification::default();

    let coverage: Vec<(lycoris_render::overlay::OverlayKind, bool, ov::PixelRect)> = composition
        .items
        .iter()
        .map(|item| {
            (
                item.kind,
                item.textured(),
                item.pixels(&composition.placement),
            )
        })
        .collect();
    for y in 0..height {
        for x in 0..width {
            let at = (y as usize * width as usize + x as usize) * 4;
            let scene = <[u8; 3]>::try_from(
                before
                    .get(at..at + 3)
                    .ok_or_else(|| other("scene readback is short"))?,
            )
            .map_err(other)?;
            let observed = <[u8; 3]>::try_from(
                after
                    .get(at..at + 3)
                    .ok_or_else(|| other("overlay readback is short"))?,
            )
            .map_err(other)?;
            let expected = ov::composite_pixel(
                &composition.items,
                &composition.placement,
                [x, y],
                scene,
                |item, reference| {
                    let image = composition.image(reference.key)?;
                    let [u, v] =
                        ov::nearest_texel(item, &composition.placement, [x, y], image.dimensions)?;
                    image
                        .pixels
                        .get(v as usize * image.dimensions[0] as usize + u as usize)
                        .copied()
                },
            )?;
            report.compared += 1;
            if expected == scene {
                report.untouched += 1;
            }
            let deviation = expected
                .iter()
                .zip(observed)
                .map(|(e, o)| e.abs_diff(o))
                .max()
                .unwrap_or(0);
            if deviation == 0 {
                report.exact += 1;
            } else if deviation == 1 {
                report.deviating_by_one += 1;
            } else {
                report.deviating_above_one += 1;
            }
            if deviation > report.max_deviation {
                report.max_deviation = deviation;
                report.worst = Some(OverlayProbe {
                    pixel: [x, y],
                    before: scene,
                    expected,
                    observed,
                });
            }
            let mut textured_here = false;
            for (kind, textured, rect) in &coverage {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                if px < rect.x0 || px >= rect.x1 || py < rect.y0 || py >= rect.y1 {
                    continue;
                }
                textured_here |= *textured;
                match kind {
                    lycoris_render::overlay::OverlayKind::LetterboxBar => {
                        report.covered_by_bars += 1;
                    }
                    lycoris_render::overlay::OverlayKind::Glyph => report.covered_by_glyph += 1,
                    lycoris_render::overlay::OverlayKind::FadeQuad => report.covered_by_fade += 1,
                    _ => {}
                }
            }
            if !textured_here {
                report.untextured_pixels += 1;
                if deviation > report.max_deviation_untextured {
                    report.max_deviation_untextured = deviation;
                    report.worst_untextured = Some(OverlayProbe {
                        pixel: [x, y],
                        before: scene,
                        expected,
                        observed,
                    });
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
#[path = "../tests/unit/overlay_pass/tests.rs"]
mod tests;
