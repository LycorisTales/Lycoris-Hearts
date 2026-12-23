use egui_wgpu::wgpu;
use lycoris_formats::{chain::Segment, fis, fps, palette_morph, ssf, texture};
use std::{
    collections::BTreeMap,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "../tests/unit/materials/animated_tests.rs"]
mod animated_tests;
mod decode;
pub use decode::{PredecodeLimits, PreparedMaterialSource, PreparedMaterials};
pub(crate) use decode::{bake_image, cached_upscale_pixels};

/// The GS texture filter this path uses everywhere.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TextureFilter {
    #[default]
    Bilinear,
    Nearest,
}

impl TextureFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bilinear => "Bilinear",
            Self::Nearest => "Nearest",
        }
    }

    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::Nearest => "nearest",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bilinear" | "linear" => Some(Self::Bilinear),
            "nearest" | "point" => Some(Self::Nearest),
            _ => None,
        }
    }

    const fn wgpu(self) -> wgpu::FilterMode {
        match self {
            Self::Bilinear => wgpu::FilterMode::Linear,
            Self::Nearest => wgpu::FilterMode::Nearest,
        }
    }
}

/// Anisotropic tap ratios [`TextureFiltering`] offers. Only these four exist,
/// so a ratio the sampler cannot take is unrepresentable rather than clamped
/// somewhere later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Anisotropy {
    X2,
    X4,
    X8,
    X16,
}

impl Anisotropy {
    #[must_use]
    pub const fn ratio(self) -> u16 {
        match self {
            Self::X2 => 2,
            Self::X4 => 4,
            Self::X8 => 8,
            Self::X16 => 16,
        }
    }

    #[must_use]
    pub const fn from_ratio(ratio: u16) -> Option<Self> {
        match ratio {
            2 => Some(Self::X2),
            4 => Some(Self::X4),
            8 => Some(Self::X8),
            16 => Some(Self::X16),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextureFiltering {
    /// No mip chain and no LOD: the GS's own `MXL = 0` sampling.
    #[default]
    Console,
    /// A full box-filtered mip chain built at upload, sampled trilinearly.
    Mipmapped,
    /// `Mipmapped` plus anisotropic taps at the named ratio.
    Anisotropic(Anisotropy),
}

/// The scene shader's `camera.fog.w`: 1 draws alpha-tested cut-outs (hair,
/// crowns, fences) with smooth, anti-aliased edges at the host resolution
/// instead of a per-native-pixel test (0). Always smooth. A presentation
/// matter; nothing in the engine reads it.
#[must_use]
pub fn cutout_word() -> f32 {
    1.0
}

/// The process-wide selection, so that every scene-building path — the event
/// presenter, the maps workspace, the model workspace and the command-line
/// capture paths — reads one value without each of them having to carry it.
/// It is a presentation preference, set once from the settings file or the
/// command line and again when the settings menu changes it; nothing in the
/// engine, event or simulation path reads it.
static ACTIVE_FILTERING: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

impl TextureFiltering {
    /// Every mode the settings UI offers, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Console,
        Self::Mipmapped,
        Self::Anisotropic(Anisotropy::X2),
        Self::Anisotropic(Anisotropy::X4),
        Self::Anisotropic(Anisotropy::X8),
        Self::Anisotropic(Anisotropy::X16),
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Console => "Console (no mips)",
            Self::Mipmapped => "Mipmapped",
            Self::Anisotropic(Anisotropy::X2) => "Anisotropic 2x",
            Self::Anisotropic(Anisotropy::X4) => "Anisotropic 4x",
            Self::Anisotropic(Anisotropy::X8) => "Anisotropic 8x",
            Self::Anisotropic(Anisotropy::X16) => "Anisotropic 16x",
        }
    }

    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Mipmapped => "mipmapped",
            Self::Anisotropic(Anisotropy::X2) => "anisotropic2",
            Self::Anisotropic(Anisotropy::X4) => "anisotropic4",
            Self::Anisotropic(Anisotropy::X8) => "anisotropic8",
            Self::Anisotropic(Anisotropy::X16) => "anisotropic16",
        }
    }

    /// Parse a settings-file or command-line value. `anisotropic` with no
    /// ratio means 16x, the highest the sampler interface allows; an
    /// unrecognised ratio is refused rather than rounded, so a typo falls back
    /// to the default instead of silently selecting a different cost.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "console" | "none" | "off" => return Some(Self::Console),
            "mipmapped" | "mipmap" | "trilinear" => return Some(Self::Mipmapped),
            "anisotropic" | "aniso" => return Some(Self::Anisotropic(Anisotropy::X16)),
            _ => {}
        }
        let ratio = value
            .strip_prefix("anisotropic")
            .or_else(|| value.strip_prefix("aniso"))?
            .trim()
            .trim_start_matches(['-', '_', ':', 'x', ' '])
            .trim_end_matches('x')
            .trim();
        Anisotropy::from_ratio(ratio.parse::<u16>().ok()?).map(Self::Anisotropic)
    }

    /// Whether [`MaterialLibrary::upload`] builds a chain for this mode.
    #[must_use]
    pub const fn generates_mips(self) -> bool {
        !matches!(self, Self::Console)
    }

    const fn code(self) -> u8 {
        match self {
            Self::Console => 0,
            Self::Mipmapped => 1,
            Self::Anisotropic(Anisotropy::X2) => 2,
            Self::Anisotropic(Anisotropy::X4) => 3,
            Self::Anisotropic(Anisotropy::X8) => 4,
            Self::Anisotropic(Anisotropy::X16) => 5,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Mipmapped,
            2 => Self::Anisotropic(Anisotropy::X2),
            3 => Self::Anisotropic(Anisotropy::X4),
            4 => Self::Anisotropic(Anisotropy::X8),
            5 => Self::Anisotropic(Anisotropy::X16),
            _ => Self::Console,
        }
    }

    /// The selection every scene build reads.
    #[must_use]
    pub fn active() -> Self {
        Self::from_code(ACTIVE_FILTERING.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Replace the selection. Retiring the material libraries that were built
    /// under the previous one is the caller's job; nothing here reaches a
    /// sampler that already exists.
    pub fn set_active(self) {
        ACTIVE_FILTERING.store(self.code(), std::sync::atomic::Ordering::Relaxed);
    }

    /// The `anisotropy_clamp` a sampler is asked for.
    ///
    /// Anisotropy requires all three filter modes to be `Linear`
    /// (`wgpu-core-30.0.1/src/device/resource.rs:2288-2315` rejects the sampler
    /// otherwise), so a `Nearest` base tap takes 1 and the mode degrades to a
    /// plain mip chain rather than failing to create the sampler. wgpu then
    /// applies the adapter's own ceiling: the same file's lines 2318-2329 clamp
    /// the request to 16 and to 1 when the adapter does not report
    /// `DownlevelFlags::ANISOTROPIC_FILTERING`.
    const fn anisotropy(self, filter: TextureFilter) -> u16 {
        match (self, filter) {
            (Self::Anisotropic(level), TextureFilter::Bilinear) => level.ratio(),
            _ => 1,
        }
    }

    const fn mipmap_filter(self) -> wgpu::MipmapFilterMode {
        match self {
            Self::Console => wgpu::MipmapFilterMode::Nearest,
            Self::Mipmapped | Self::Anisotropic(_) => wgpu::MipmapFilterMode::Linear,
        }
    }
}

/// Which of a library's two samplers a bind takes.
///
/// The two exist so that adding a mip chain to ordinary map and actor images
/// does not change the particle images that share this library:
/// `resolve_particle` binds the GS-exact sampler in every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SamplerKind {
    /// The GS's own sampling, whatever the selected mode is.
    Console,
    /// The selected mode's sampling.
    Filtered,
    /// An upscaled picture's: the selected tap over a mip chain in every
    /// mode, since it is drawn smaller than itself at almost any distance.
    Upscaled,
}

/// Per-image decode ceiling, matching the inspection path's previous budget.
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Per-image VRAM replay ceiling for indexed formats.
const MAX_VRAM_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AddressMode {
    Repeat,

    Clamp,
}

impl AddressMode {
    fn wgpu(self) -> wgpu::AddressMode {
        match self {
            Self::Repeat => wgpu::AddressMode::Repeat,
            Self::Clamp => wgpu::AddressMode::ClampToEdge,
        }
    }

    /// This addressing under the object's projector byte: 2 repeats and any
    /// other non-zero value clamps, on both axes; 0 keeps the node/header
    /// choice.
    #[must_use]
    pub fn with_projector(self, special_796: u8) -> Self {
        match special_796 {
            0 => self,
            2 => Self::Repeat,
            _ => Self::Clamp,
        }
    }
}

/// The addressing one FPS mesh's records draw with.
///
/// `CLAMP_1` is CLAMP when the attached SSF node's `+0x1C` bit 9
/// ([`ssf::Node::clamps_texture`]) or the mesh header's `+0x54` bit 0
/// (`fps::transparency_header`'s `flags_54`) is set, REPEAT otherwise. A
/// projector lighting the mesh can override this; see
/// [`AddressMode::with_projector`].
pub fn address_mode(segment: &Segment<'_>, node: Option<&ssf::Node<'_>>) -> AddressMode {
    if node.is_some_and(ssf::Node::clamps_texture) {
        return AddressMode::Clamp;
    }
    match fps::transparency_header(segment) {
        Ok(header) if header.flags_54 & 1 != 0 => AddressMode::Clamp,
        _ => AddressMode::Repeat,
    }
}

/// [`address_mode`] under the object's projector byte
/// ([`AddressMode::with_projector`]). It is the whole object's CLAMP_1, so a
/// projector's addressing reaches the mesh's own records too.
pub fn address_mode_with_projector(
    segment: &Segment<'_>,
    node: Option<&ssf::Node<'_>>,
    special_796: u8,
) -> AddressMode {
    address_mode(segment, node).with_projector(special_796)
}

/// Which loaded package a cached image or palette-morph list belongs to.
///
/// A chain segment index is only unique inside one package, so decode caches
/// key by this id too. It is generational rather than the VFS address, since
/// two `ScenePackage`s can name the same address with different bytes:
/// [`MaterialLibrary::register_package`] mints one id per registration, in
/// order. The address and content digest are kept beside it in
/// [`PackageIdentity`] for reports, never as the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId(u32);

impl PackageId {
    pub fn index(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageIdentity {
    pub id: PackageId,
    /// VFS address or disk file the bytes came from.
    pub address: String,
    /// FNV-1a 64 over the package bytes.
    pub content_digest: u64,
    /// Length of the registered package, in bytes.
    pub bytes: usize,
}

impl PackageIdentity {
    /// `address (package N, content 0x…)`, the phrase every report uses.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} (package {}, content {:#018x})",
            self.address,
            self.id.index(),
            self.content_digest
        )
    }
}

/// FNV-1a 64 over every byte, the digest [`PackageIdentity`] records.
fn content_digest(bytes: &[u8]) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// Log the exact level-zero bytes handed to wgpu for the two 256x256 cloud
/// materials in map 731. This is a bounded diagnostic: it is inert unless the
/// existing map-cloud probe is enabled, and cache misses make each row one
/// actual bind allocation rather than one row per draw.
#[expect(
    clippy::too_many_arguments,
    reason = "diagnostic records the complete material bind and its image"
)]
fn probe_cloud_material_upload(
    owner: PackageId,
    segment_index: usize,
    slot: usize,
    reference: [u32; 2],
    address: AddressMode,
    filter: TextureFilter,
    filtering: TextureFiltering,
    bind: usize,
    image: &UploadLevels<'_>,
    alpha: fis::AlphaScale,
) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static ROWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    if !*ENABLED.get_or_init(|| std::env::var_os("LYCORIS_MAP_CLOUD_PROBE").is_some())
        || !matches!(segment_index, 5 | 8)
        || image.dimensions != [256, 256]
    {
        return;
    }
    let row = ROWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if row >= 32 {
        return;
    }

    let mut minimum = [u8::MAX; 4];
    let mut maximum = [u8::MIN; 4];
    let mut sum = [0_u64; 4];
    let mut nonwhite_rgb = 0_usize;
    let mut nonzero_alpha = 0_usize;
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    for pixel in image.pixels {
        if pixel[..3] != [u8::MAX; 3] {
            nonwhite_rgb += 1;
        }
        if pixel[3] != 0 {
            nonzero_alpha += 1;
        }
        for channel in 0..4 {
            minimum[channel] = minimum[channel].min(pixel[channel]);
            maximum[channel] = maximum[channel].max(pixel[channel]);
            sum[channel] += u64::from(pixel[channel]);
            hash ^= u64::from(pixel[channel]);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    let count = image.pixels.len() as f64;
    let mean = sum.map(|value| value as f64 / count);
    eprintln!(
        "MAPMATERIALPROBE row={row} package={} segment={segment_index} slot={slot} \
         reference={reference:?} address={address:?} filter={} filtering={filtering:?} \
         bind={bind} dimensions={:?} alpha={:?} pixels={} rgba_min={minimum:?} \
         rgba_max={maximum:?} rgba_sum={sum:?} rgba_mean={mean:?} \
         nonwhite_rgb={nonwhite_rgb} nonzero_alpha={nonzero_alpha} rgba_fnv={hash:#018x}",
        owner.index(),
        filter.setting(),
        image.dimensions,
        alpha,
        image.pixels.len(),
    );
}

/// One texture reference the pass could not turn into pixels.
///
/// A neutral bind is used in its place, and the reference is named here so the
/// reduced-effects report can say which one. Drawing neutral without this entry
/// would hide the missing texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedReference {
    /// The package that names it. Carrying the identity — rather than an index
    /// namespaced across packages — is what lets a multi-package report say
    /// *which* package's segment 3 could not be resolved.
    pub package: PackageIdentity,
    /// Segment index of the FPS that names it, in that package's own chain.
    pub segment_index: usize,
    /// 0 for the header's slot A, 1 for slot B.
    pub slot: usize,

    pub reference: [u32; 2],
    pub reason: String,
}

impl UnresolvedReference {
    /// One line for a report list.
    pub fn summary(&self) -> String {
        format!(
            "{} FPS segment {} slot {} id {} CSA {}: {}",
            self.package.summary(),
            self.segment_index,
            self.slot,
            self.reference[0],
            self.reference[1],
            self.reason
        )
    }
}

/// One slot of one draw header, as [`MaterialLibrary::resolve`] receives it.
pub struct SlotRequest<'a, 'data> {
    /// The package the header belongs to, from
    /// [`MaterialLibrary::register_package`].
    pub package: PackageId,
    /// Segment index of the FPS the header belongs to, in that package's own
    /// chain. Package-local: two packages share the numbering and the key
    /// keeps them apart by [`Self::package`].
    pub segment_index: usize,
    pub segment: &'a Segment<'data>,
    /// That FPS's local SPFTEXTURE list.
    pub entries: &'a [texture::Entry<'data>],
    /// 0 for the header's slot A, 1 for slot B.
    pub slot: usize,

    pub reference: [u32; 2],
    pub address: AddressMode,

    pub palette_morph: palette_morph::LiveParameters,
    /// Live palette-morph parameters for exact SPF records in this object's
    /// FPS segment.
    pub palette_records: &'a [palette_morph::RecordLiveValue],
}

#[derive(Debug, Clone, Copy)]
pub struct ParticleImageRequest<'a> {
    pub source: &'a [u8],
    pub digest: &'a str,
    /// The nested `FIS` offset the emitter's own texture chain resolved.
    pub fis_offset: usize,

    pub csa: u8,
    pub address: AddressMode,
}

/// Optional host preparation timings; these do not measure GPU completion.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MaterialTiming {
    pub registration: Duration,
    pub decode: Duration,
    pub upload: Duration,
    pub misses: usize,
    pub hits: usize,
    /// Misses decoded here because the package had no loader preparation,
    /// or one without this image (its budget ran out first).
    pub cold_unprepared: usize,
    /// Misses decoded here because a live texture animation set a
    /// parameter the loader's authored decode cannot know.
    pub cold_live: usize,
}

impl MaterialTiming {
    pub fn since(self, earlier: Self) -> Self {
        Self {
            registration: self.registration.saturating_sub(earlier.registration),
            decode: self.decode.saturating_sub(earlier.decode),
            upload: self.upload.saturating_sub(earlier.upload),
            misses: self.misses.saturating_sub(earlier.misses),
            hits: self.hits.saturating_sub(earlier.hits),
            cold_unprepared: self.cold_unprepared.saturating_sub(earlier.cold_unprepared),
            cold_live: self.cold_live.saturating_sub(earlier.cold_live),
        }
    }
}

/// Decoded, uploaded materials and the bind groups that name them.
///
/// Bind index 0 is the neutral 1x1 opaque white image. It exists so a pipeline
/// always has a binding, and it is never counted as a resolved texture.
type AnimatedKey = (
    PackageId,
    usize,
    u32,
    [u32; 2],
    AddressMode,
    palette_morph::LiveParameters,
    Vec<palette_morph::RecordLiveValue>,
    TextureFiltering,
);

type SlotKey = (
    PackageId,
    usize,
    [u32; 2],
    AddressMode,
    palette_morph::LiveParameters,
    Vec<palette_morph::RecordLiveValue>,
    TextureFiltering,
);

/// The texels one upload writes: level 0, and the chain below it when one was
/// built ahead of time.
struct UploadLevels<'a> {
    dimensions: [u32; 2],
    pixels: &'a [[u8; 4]],
    mips: Option<&'a [decode::MipLevel]>,
    /// Where these same texels may wait already copied for the GPU; the
    /// upload takes what it finds there.
    staged: Option<&'a std::sync::Mutex<Option<ReadyPicture>>>,
    /// For an upscaled picture, the pixels of the image it stands for. It
    /// is charged as that image, always has its mip chain, and its pixels
    /// past that count are held against the upscaled allowance.
    native_pixels: Option<usize>,
}

impl<'a> UploadLevels<'a> {
    fn of(image: &'a fis::RgbaImage) -> Self {
        Self {
            dimensions: image.dimensions,
            pixels: &image.pixels,
            mips: None,
            staged: None,
            native_pixels: None,
        }
    }

    /// An upscaled picture standing for an image of `native` pixels.
    fn upscaled(picture: &'a decode::Picture, native: usize) -> Self {
        Self {
            dimensions: picture.dimensions,
            pixels: &picture.pixels,
            mips: Some(&picture.mips),
            staged: None,
            native_pixels: Some(native),
        }
    }
}

/// What a prepared upscaled picture holds ready for the GPU.
#[derive(Debug)]
enum ReadyPicture {
    /// Its texels copied where the GPU reads them from, before any upload.
    Staged(StagedPicture),
    /// The texture its first upload made. The picture's texels never change
    /// while it is held, so every later bind of it shares this texture, and
    /// coming back to a source that is still prepared uploads nothing.
    Uploaded {
        device: wgpu::Device,
        texture: wgpu::Texture,
    },
}

impl ReadyPicture {
    /// Whether this belongs to `device`.
    fn is_for(&self, device: &wgpu::Device) -> bool {
        match self {
            Self::Staged(staged) => staged.is_for(device),
            Self::Uploaded { device: owner, .. } => owner == device,
        }
    }
}

/// One level of a [`StagedPicture`]: where its rows start in the buffer, the
/// bytes from one row to the next, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StagedLevel {
    offset: u64,
    stride: u32,
    width: u32,
    height: u32,
}

/// An upscaled picture, and the chain below it when it was staged with one,
/// copied into a GPU buffer ahead of its upload. Filling a texture from it
/// is a copy the GPU makes; the thread that draws moves no texels.
#[derive(Debug)]
struct StagedPicture {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    levels: Vec<StagedLevel>,
}

impl StagedPicture {
    /// `None` when the levels disagree with their sizes or the device will
    /// not hold them in one buffer.
    fn new(
        device: &wgpu::Device,
        dimensions: [u32; 2],
        pixels: &[[u8; 4]],
        mips: &[decode::MipLevel],
    ) -> Option<Self> {
        let sources: Vec<(u32, u32, &[[u8; 4]])> =
            std::iter::once((dimensions[0], dimensions[1], pixels))
                .chain(
                    mips.iter()
                        .map(|mip| (mip.width, mip.height, mip.pixels.as_slice())),
                )
                .collect();
        let mut levels = Vec::with_capacity(sources.len());
        let mut size = 0u64;
        for (width, height, pixels) in &sources {
            if *width == 0
                || *height == 0
                || pixels.len() as u64 != u64::from(*width) * u64::from(*height)
            {
                return None;
            }
            // A copy into a texture reads rows a whole alignment apart.
            let stride = width
                .checked_mul(4)?
                .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)?;
            levels.push(StagedLevel {
                offset: size,
                stride,
                width: *width,
                height: *height,
            });
            size = size.checked_add(u64::from(stride) * u64::from(*height))?;
        }
        let size = size.checked_next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)?;
        if size > device.limits().max_buffer_size {
            return None;
        }
        // A buffer the device could not make is a picture not staged, never
        // a device fault. Error scopes belong to the calling thread, and on
        // a native device their answer is ready when asked for.
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("staged upscaled picture"),
            size,
            usage: wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        let refused = [
            pollster::block_on(validation.pop()),
            pollster::block_on(memory.pop()),
        ];
        if refused.iter().any(Option::is_some) {
            return None;
        }
        {
            let mut view = buffer.slice(..).get_mapped_range_mut().ok()?;
            for ((width, _, pixels), level) in sources.iter().zip(&levels) {
                let row = *width as usize * 4;
                let (offset, stride) = (usize::try_from(level.offset).ok()?, level.stride as usize);
                let bytes = pixels.as_flattened();
                if stride == row {
                    view.slice(offset..offset + bytes.len())
                        .copy_from_slice(bytes);
                } else {
                    for (line, texels) in bytes.chunks_exact(row).enumerate() {
                        let at = offset + line * stride;
                        view.slice(at..at + row).copy_from_slice(texels);
                    }
                }
            }
        }
        buffer.unmap();
        Some(Self {
            device: device.clone(),
            buffer,
            levels,
        })
    }

    /// Whether this was staged in `device`'s memory.
    fn is_for(&self, device: &wgpu::Device) -> bool {
        self.device == *device
    }

    /// Whether this holds a texture of `dimensions` with `mips` levels below
    /// level 0 (it may hold more), for `device`.
    fn fits(&self, device: &wgpu::Device, dimensions: [u32; 2], mips: &[decode::MipLevel]) -> bool {
        self.is_for(device)
            && self.levels.len() > mips.len()
            && self.levels.first().map(|level| [level.width, level.height]) == Some(dimensions)
            && self.levels[1..]
                .iter()
                .zip(mips)
                .all(|(level, mip)| [level.width, level.height] == [mip.width, mip.height])
    }

    /// Fill level 0 and the next `mips` levels of `texture` from the buffer.
    fn copy_into(&self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture, mips: usize) {
        for (index, level) in self.levels.iter().take(mips + 1).enumerate() {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &self.buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: level.offset,
                        bytes_per_row: Some(level.stride),
                        rows_per_image: Some(level.height),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: index as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: level.width,
                    height: level.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

/// [`lycoris_render::map_material::scroll_image`] for a picture `scale`
/// times the size its scroll was authored for: each authored texel's move is
/// made by its whole block of upscaled texels.
fn scroll_scaled(
    image: &mut fis::RgbaImage,
    scroll: &lycoris_assets::material_animation::ScrollAnimation,
    scale: u32,
) -> io::Result<()> {
    if scale <= 1 {
        return lycoris_render::map_material::scroll_image(image, scroll);
    }
    let [width, height] = image.dimensions.map(|side| side / scale);
    // Scroll a picture of the authored size whose every texel names itself;
    // what each texel then names is where its block comes from.
    let mut names = fis::RgbaImage {
        dimensions: [width, height],
        pixels: (0..width * height).map(u32::to_le_bytes).collect(),
        alpha: image.alpha,
    };
    lycoris_render::map_material::scroll_image(&mut names, scroll)?;
    let (scale, wide) = (scale as usize, image.dimensions[0] as usize);
    let original = image.pixels.clone();
    for (target, name) in names.pixels.iter().enumerate() {
        let source = u32::from_le_bytes(*name) as usize;
        if source == target {
            continue;
        }
        let (tx, ty) = (target % width as usize, target / width as usize);
        let (sx, sy) = (source % width as usize, source / width as usize);
        for row in 0..scale {
            let from = (sy * scale + row) * wide + sx * scale;
            let to = (ty * scale + row) * wide + tx * scale;
            image.pixels[to..to + scale].copy_from_slice(&original[from..from + scale]);
        }
    }
    Ok(())
}

/// The levels an upscaled picture `scale` times its authored size and its
/// chain `mips` become once `scrolls` have run, as `(width, height, texels)`.
/// A scroll moves whole blocks of `scale` texels ([`scroll_scaled`]), so each
/// level whose blocks are still whole texels moves its own blocks the same
/// way and is what building its chain again would give; only the levels
/// smaller than the authored image are built again, from the authored-size
/// level.
fn scroll_chain(
    pristine: &fis::RgbaImage,
    mips: &[decode::MipLevel],
    scrolls: &[lycoris_assets::material_animation::ScrollAnimation],
    scale: u32,
) -> io::Result<Vec<(u32, u32, Vec<[u8; 4]>)>> {
    let [width, height] = pristine.dimensions.map(|side| side / scale);
    // Where each authored texel's block comes from, as in `scroll_scaled`.
    let mut names = fis::RgbaImage {
        dimensions: [width, height],
        pixels: (0..width * height).map(u32::to_le_bytes).collect(),
        alpha: pristine.alpha,
    };
    for scroll in scrolls {
        lycoris_render::map_material::scroll_image(&mut names, scroll)?;
    }
    let wide = width as usize;
    let moved = |pixels: &[[u8; 4]], block: usize| {
        let mut out = pixels.to_vec();
        for (target, name) in names.pixels.iter().enumerate() {
            let source = u32::from_le_bytes(*name) as usize;
            if source == target {
                continue;
            }
            let (tx, ty) = (target % wide, target / wide);
            let (sx, sy) = (source % wide, source / wide);
            for row in 0..block {
                let from = (sy * block + row) * wide * block + sx * block;
                let to = (ty * block + row) * wide * block + tx * block;
                out[to..to + block].copy_from_slice(&pixels[from..from + block]);
            }
        }
        out
    };
    let [big_width, big_height] = pristine.dimensions;
    let mut levels = vec![(
        big_width,
        big_height,
        moved(&pristine.pixels, scale as usize),
    )];
    for (index, mip) in mips.iter().enumerate() {
        let block = (scale as usize) >> (index + 1);
        let whole = block != 0
            && [mip.width, mip.height] == [width, height].map(|side| side * block as u32);
        if !whole {
            let Some((last_width, last_height, last)) = levels.last() else {
                break;
            };
            let rest = decode::box_mip_chain([*last_width, *last_height], last)?;
            levels.extend(
                rest.into_iter()
                    .map(|mip| (mip.width, mip.height, mip.pixels)),
            );
            break;
        }
        levels.push((mip.width, mip.height, moved(&mip.pixels, block)));
    }
    Ok(levels)
}

#[derive(Clone)]
struct CameraScrollSurface {
    /// The picture's size over the size its scrolls were authored for.
    scale: u32,
    texture: wgpu::Texture,
    /// Read-only once stored; shared so [`MaterialLibrary::transaction`]'s
    /// staged copy does not duplicate the image.
    pristine: Arc<fis::RgbaImage>,
    /// The unscrolled chain of an upscaled picture with one: the levels its
    /// scroll moves whole blocks of ([`scroll_chain`]).
    pristine_mips: Arc<Vec<decode::MipLevel>>,
    scrolls: Vec<lycoris_assets::material_animation::ScrollAnimation>,
    counters: Vec<[i32; 2]>,
}

#[derive(Clone)]
pub struct MaterialLibrary {
    layout: wgpu::BindGroupLayout,
    samplers: BTreeMap<(AddressMode, SamplerKind), wgpu::Sampler>,
    /// The mag/min tap every sampler here was built with.
    filter: TextureFilter,
    /// The minification mode every sampler and every cache line here was built
    /// with. One library holds exactly one mode; changing it retires the
    /// library rather than mixing chains.
    filtering: TextureFiltering,
    /// Texels written by [`Self::upload`] over this library's life, level 0
    /// and every generated mip level, for the upload-cost report.
    uploaded_texels: usize,
    /// Of [`Self::uploaded_texels`], the generated mip levels alone.
    mip_texels: usize,
    binds: Vec<Option<wgpu::BindGroup>>,
    bind_pixels: Vec<usize>,
    // Present only for the bounded input diagnostic; exact uploaded texels,
    // not a shader alpha certificate or a production optimization predicate.
    alpha_uploads: Option<BTreeMap<usize, crate::scene_pass::alpha_probe::TextureExtent>>,
    /// Registered packages, indexed by [`PackageId::index`].
    packages: BTreeMap<PackageId, PackageIdentity>,
    next_package: u32,
    /// `(package, segment, reference, address mode)` to bind index, so one FPS
    /// decoding the same reference twice uploads it once — and so two packages
    /// whose local segment indices and stored references happen to agree do
    /// **not** share one image.
    cache: BTreeMap<SlotKey, usize>,
    animated: BTreeMap<AnimatedKey, (lycoris_render::map_material::AnimatedBinding, usize)>,

    /// Decoded texels per bind, compared against a fresh decode to reuse the
    /// bind. Entries are only ever inserted, removed or compared, never
    /// written in place, so they are shared: [`Self::transaction`] clones the
    /// whole library for every animated plan it stages, and owned images made
    /// that clone copy every decoded texture of the scene each time.
    palette_pixels: BTreeMap<usize, Arc<Vec<[u8; 4]>>>,
    /// Camera-mode texture tags write this binding's texels again for each active view.
    camera_scroll: std::cell::RefCell<BTreeMap<usize, CameraScrollSurface>>,
    /// The upscaled texture cache the loaded game draws from.
    upscaled_dir: Option<std::path::PathBuf>,
    /// The pixels each upscaled bind holds past its image's own, which are
    /// what [`Self::remaining_pixels`] was charged.
    upscaled_extra: BTreeMap<usize, usize>,
    /// Particle and trail binds drawn as the disc has them until the cache
    /// reader has their upscaled picture: its file name, the bind and its
    /// address mode.
    awaiting: Vec<(String, usize, AddressMode)>,
    /// The upload routine returns a bind index; this is its matching GPU image.
    last_uploaded_texture: Option<wgpu::Texture>,
    /// Palette-morph records per package FPS segment, parsed once. Keyed the
    /// same way for the same reason: the records are read out of that
    /// package's own segment payload.
    morph: BTreeMap<(PackageId, usize), Vec<palette_morph::Record>>,

    particle_cache: BTreeMap<(String, usize, u8, TextureFiltering), usize>,
    /// Projector pictures (a TPFC `+0x10` or a FISA frame) by owning package,
    /// pointer, CSA and addressing. Empty unless a projector lights a mesh.
    projector_cache: BTreeMap<(PackageId, usize, u8, AddressMode, TextureFiltering), usize>,

    multipass_targets: BTreeMap<(u32, AddressMode), usize>,
    /// A texture named FilterTexture resolves to the filter-texture pass's own
    /// capture. One bind slot stands for it; the frame owner points it at its pre-bucket-8 copy.
    filter_texture: Option<usize>,
    /// Whether that slot holds the frame owner's capture yet.
    filter_texture_registered: bool,
    /// The slot strips sampling the frame on display bind: the frame owner
    /// points it at its copy of the last finished picture.
    displayed_frame: Option<usize>,
    /// Whether that slot holds the frame owner's copy yet.
    displayed_frame_registered: bool,
    /// The slot strips sampling the frame being drawn bind: the frame owner
    /// points it at its copy of the picture taken before bucket 8.
    drawing_frame: Option<usize>,
    /// Whether that slot holds the frame owner's copy yet.
    drawing_frame_registered: bool,
    /// Particle images that did not decode, named once each.
    particle_unresolved: Vec<String>,
    unresolved: Vec<UnresolvedReference>,
    decoded: usize,
    remaining_pixels: usize,
    timing: Option<MaterialTiming>,
}

impl MaterialLibrary {
    /// Stage a complete plan's image replacements. If a later slot fails,
    /// every earlier bind remains owned by the currently selected picture.
    pub fn transaction<T>(
        &mut self,
        action: impl FnOnce(&mut Self) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut staged = self.clone();
        let result = action(&mut staged)?;
        *self = staged;
        Ok(result)
    }
    /// Create the layout, both samplers and the neutral bind.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pixel_budget: usize,
    ) -> io::Result<Self> {
        Self::new_with_filter(
            device,
            queue,
            pixel_budget,
            TextureFilter::default(),
            TextureFiltering::Console,
        )
    }

    pub fn new_with_filter(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pixel_budget: usize,
        filter: TextureFilter,
        filtering: TextureFiltering,
    ) -> io::Result<Self> {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene material"),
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
            ],
        });
        let mut samplers = BTreeMap::new();
        for mode in [AddressMode::Repeat, AddressMode::Clamp] {
            // The GS-exact sampler reproduces the GS state and is built the
            // same way in every mode: `TEX1` `MXL = 0`, so no mip chain and no LOD.
            samplers.insert(
                (mode, SamplerKind::Console),
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("GS CLAMP_1 sampler"),
                    address_mode_u: mode.wgpu(),
                    address_mode_v: mode.wgpu(),
                    address_mode_w: mode.wgpu(),
                    mag_filter: filter.wgpu(),
                    min_filter: filter.wgpu(),
                    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                    ..Default::default()
                }),
            );
            // Under the default `TextureFiltering::Console` this descriptor
            // matches the GS-exact one field for field.
            samplers.insert(
                (mode, SamplerKind::Filtered),
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("GS CLAMP_1 sampler"),
                    address_mode_u: mode.wgpu(),
                    address_mode_v: mode.wgpu(),
                    address_mode_w: mode.wgpu(),
                    mag_filter: filter.wgpu(),
                    min_filter: filter.wgpu(),
                    mipmap_filter: filtering.mipmap_filter(),
                    anisotropy_clamp: filtering.anisotropy(filter),
                    ..Default::default()
                }),
            );
            samplers.insert(
                (mode, SamplerKind::Upscaled),
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("upscaled picture sampler"),
                    address_mode_u: mode.wgpu(),
                    address_mode_v: mode.wgpu(),
                    address_mode_w: mode.wgpu(),
                    mag_filter: filter.wgpu(),
                    min_filter: filter.wgpu(),
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    anisotropy_clamp: filtering.anisotropy(filter),
                    ..Default::default()
                }),
            );
        }
        let mut library = Self {
            layout,
            samplers,
            filter,
            filtering,
            uploaded_texels: 0,
            mip_texels: 0,
            binds: Vec::new(),
            bind_pixels: Vec::new(),
            // The scene keeps Alpha known to pass 128 on the exact path.
            alpha_uploads: Some(BTreeMap::new()),
            packages: BTreeMap::new(),
            next_package: 0,
            cache: BTreeMap::new(),
            animated: BTreeMap::new(),
            palette_pixels: BTreeMap::new(),
            camera_scroll: std::cell::RefCell::new(BTreeMap::new()),
            upscaled_dir: crate::upscaled::active().map(|cache| cache.to_path_buf()),
            upscaled_extra: BTreeMap::new(),
            awaiting: Vec::new(),
            last_uploaded_texture: None,
            morph: BTreeMap::new(),
            particle_cache: BTreeMap::new(),
            projector_cache: BTreeMap::new(),
            multipass_targets: BTreeMap::new(),
            filter_texture: None,
            filter_texture_registered: false,
            displayed_frame: None,
            displayed_frame_registered: false,
            drawing_frame: None,
            drawing_frame_registered: false,
            particle_unresolved: Vec::new(),
            unresolved: Vec::new(),
            decoded: 0,
            remaining_pixels: pixel_budget,
            timing: std::env::var_os("LYCORIS_LAYOUT_PROBE").map(|_| MaterialTiming::default()),
        };
        // The neutral image is the GS identity for MODULATE, not white: 128 is
        // 1.0, so `(128 * Cf) >> 7 == Cf` on every lane. A record that reaches
        // it therefore draws its own vertex colour rather than a substituted
        // white wash, and the substitution is still named in `unresolved`.
        let neutral = fis::RgbaImage {
            dimensions: [1, 1],
            pixels: vec![[128; 4]],
            alpha: fis::AlphaScale::GsStored,
        };
        let index = library.upload_console(device, queue, &neutral, AddressMode::Repeat)?;
        if index != 0 {
            return Err(io::Error::other("neutral material is not bind zero"));
        }
        Ok(library)
    }

    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// The mag/min tap this library's samplers were built with.
    #[must_use]
    pub fn filter(&self) -> TextureFilter {
        self.filter
    }

    /// The minification mode this library's samplers and cache lines belong to.
    #[must_use]
    pub fn filtering(&self) -> TextureFiltering {
        self.filtering
    }

    /// Texels this library has written to the GPU, level 0 and mips together.
    #[must_use]
    pub fn uploaded_texels(&self) -> usize {
        self.uploaded_texels
    }

    /// Of [`Self::uploaded_texels`], those belonging to generated mip levels.
    #[must_use]
    pub fn mip_texels(&self) -> usize {
        self.mip_texels
    }

    pub(crate) fn timing(&self) -> MaterialTiming {
        self.timing.unwrap_or_default()
    }

    pub(crate) fn alpha_input_receipt(
        &self,
        index: usize,
    ) -> crate::scene_pass::alpha_probe::TextureReceipt {
        use crate::scene_pass::alpha_probe::TextureReceipt;
        let excluded = |kind| TextureReceipt { kind, extent: None };
        if self.bind(index).is_none() {
            return excluded("missing_bind");
        }
        if self
            .multipass_targets
            .values()
            .any(|&target| target == index)
            || self.filter_texture == Some(index)
            || self.displayed_frame == Some(index)
            || self.drawing_frame == Some(index)
        {
            return excluded("gpu_target");
        }
        if self.camera_scroll.borrow().contains_key(&index) {
            return excluded("camera_scroll");
        }
        // palette_pixels also retains every ordinary static decode, so its
        // presence does not mean an animated texture uses it. Inspect cache keys.
        let animated = self.animated.values().any(|(_, bound)| *bound == index)
            || self
                .cache
                .iter()
                .any(|(key, &bound)| bound == index && (!key.4.is_empty() || !key.5.is_empty()));
        match self
            .alpha_uploads
            .as_ref()
            .and_then(|receipts| receipts.get(&index))
            .copied()
        {
            Some(extent) => TextureReceipt {
                kind: if animated {
                    "animated_upload"
                } else {
                    "immutable_upload"
                },
                extent: Some(extent),
            },
            None => excluded("missing_upload_receipt"),
        }
    }

    fn record_alpha_upload(
        &mut self,
        index: usize,
        extent: Option<crate::scene_pass::alpha_probe::TextureExtent>,
    ) {
        if let Some(receipts) = &mut self.alpha_uploads {
            receipts.remove(&index);
            if let Some(extent) = extent {
                receipts.insert(index, extent);
            }
        }
    }

    /// The highest texel alpha (128 = 1.0) of every uploaded material whose
    /// texels do not change between content builds: not a GPU target or a
    /// camera scroll. Animated and morphed textures are re-uploaded in the
    /// build that changes them, which reads this again.
    pub(crate) fn fixed_alpha_peaks(&self) -> BTreeMap<usize, u8> {
        let changing: std::collections::BTreeSet<usize> = self
            .multipass_targets
            .values()
            .copied()
            .chain(self.filter_texture)
            .chain(self.displayed_frame)
            .chain(self.drawing_frame)
            .chain(self.camera_scroll.borrow().keys().copied())
            .collect();
        self.alpha_uploads
            .iter()
            .flatten()
            .filter(|(index, _)| !changing.contains(index) && self.bind(**index).is_some())
            .map(|(&index, extent)| (index, extent.maximum))
            .collect()
    }

    pub fn bind(&self, index: usize) -> Option<&wgpu::BindGroup> {
        self.binds.get(index).and_then(Option::as_ref)
    }

    /// Bind one live render target into the ordinary material namespace.
    /// `MlPs,n` keeps the mesh's authored UVs and sampler; only its image owner
    /// differs from a package-local FIS.
    pub fn register_multipass_target(
        &mut self,
        device: &wgpu::Device,
        one_based_index: u32,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        if one_based_index == 0 {
            return Err(io::Error::other("multipass target index is one-based"));
        }
        for address in [AddressMode::Repeat, AddressMode::Clamp] {
            let sampler = self
                .samplers
                .get(&(address, SamplerKind::Filtered))
                .ok_or_else(|| io::Error::other("multipass sampler is missing"))?;
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("multipass material target"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            });
            let key = (one_based_index, address);
            if let Some(&index) = self.multipass_targets.get(&key) {
                let slot = self
                    .binds
                    .get_mut(index)
                    .ok_or_else(|| io::Error::other("multipass bind slot is missing"))?;
                *slot = Some(bind);
                self.record_alpha_upload(index, None);
                continue;
            }
            let index = self.binds.len();
            self.binds.try_reserve(1).map_err(io::Error::other)?;
            self.bind_pixels.try_reserve(1).map_err(io::Error::other)?;
            self.binds.push(Some(bind));
            self.bind_pixels.push(0);
            self.record_alpha_upload(index, None);
            self.multipass_targets.insert(key, index);
        }
        Ok(())
    }

    /// The bind of a registered multipass target with this addressing, for a
    /// projector whose multipass index names it (no texture is uploaded then:
    /// the picture is the target itself).
    pub(crate) fn multipass_bind(
        &self,
        one_based_index: u32,
        address: AddressMode,
    ) -> Option<usize> {
        self.multipass_targets
            .get(&(one_based_index, address))
            .copied()
    }

    /// A projector's picture: a TPFC `+0x10` or a FISA frame, which is what an
    /// SPFTEXTURE `+0x28` holds, so the FIS chain starts 16 bytes before it.
    /// `csa` is the projector's CLUT offset. Decoded once per (package,
    /// pointer, CSA, addressing).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_projector(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        package: &[u8],
        owner: PackageId,
        pointer: usize,
        csa: u8,
        address: AddressMode,
    ) -> io::Result<usize> {
        let key = (owner, pointer, csa, address, self.filtering);
        if let Some(&index) = self.projector_cache.get(&key) {
            return Ok(index);
        }
        let entry = texture::Entry {
            package_offset: 0,
            id: 0,
            kind: 4,
            raw: &[],
            image: texture::ImageReference::ClutHeader {
                package_offset: pointer,
            },
        };
        let image = entry.decode_with_options(
            package,
            u32::from(csa),
            texture::DecodeOptions {
                max_image_bytes: MAX_IMAGE_BYTES,
                max_pixels: self.remaining_pixels,
                max_vram_bytes: MAX_VRAM_BYTES,
                texa: Some(lycoris_formats::gs::Texa::initial_camera_profile()),
            },
        )?;
        let remaining = self
            .remaining_pixels
            .checked_sub(image.pixels.len())
            .ok_or_else(|| io::Error::other("decoded projector texture pixel budget exceeded"))?;
        let index = self.upload(device, queue, &image, address)?;
        self.remaining_pixels = remaining;
        self.decoded += 1;
        self.projector_cache.insert(key, index);
        Ok(index)
    }

    /// Forget a multipass context the next layout no longer declares. Its
    /// slots stop being live, so the following [`Self::retain_packages`]
    /// frees them, and an `MlPs` reference to it resolves as unresolved, as
    /// in a scene built without that context.
    pub fn unregister_multipass_target(&mut self, one_based_index: u32) {
        self.multipass_targets
            .retain(|&(index, _), _| index != one_based_index);
    }

    /// The FilterTexture slot, reserved on the neutral bind until the frame
    /// owner registers its capture, so plan material indices never move.
    fn filter_texture_slot(&mut self) -> io::Result<usize> {
        if let Some(index) = self.filter_texture {
            return Ok(index);
        }
        let index = self.neutral_slot()?;
        self.filter_texture = Some(index);
        Ok(index)
    }

    /// A new bind slot holding the neutral material until a capture is
    /// registered for it.
    fn neutral_slot(&mut self) -> io::Result<usize> {
        let neutral = self
            .bind(0)
            .cloned()
            .ok_or_else(|| io::Error::other("neutral material bind is missing"))?;
        self.binds.try_reserve(1).map_err(io::Error::other)?;
        self.bind_pixels.try_reserve(1).map_err(io::Error::other)?;
        self.binds.push(Some(neutral));
        self.bind_pixels.push(0);
        let index = self.binds.len() - 1;
        self.record_alpha_upload(index, None);
        Ok(index)
    }

    /// The slot of the frame on display, reserved now if no strip has
    /// named it yet.
    pub(crate) fn displayed_frame_material(&mut self) -> io::Result<usize> {
        if let Some(index) = self.displayed_frame {
            return Ok(index);
        }
        let index = self.neutral_slot()?;
        self.displayed_frame = Some(index);
        Ok(index)
    }

    /// A strip samples the frame on display and no copy is registered for it.
    pub(crate) fn displayed_frame_pending(&self) -> bool {
        self.displayed_frame.is_some() && !self.displayed_frame_registered
    }

    /// The registered copy was replaced: the slot is pending again.
    pub(crate) fn forget_displayed_frame(&mut self) {
        self.displayed_frame_registered = false;
    }

    /// Point the displayed-frame slot at the frame owner's copy.
    pub(crate) fn register_displayed_frame(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        let index = self.displayed_frame_material()?;
        let bind = self.capture_bind(device, view, "displayed frame material")?;
        *self
            .binds
            .get_mut(index)
            .ok_or_else(|| io::Error::other("displayed frame bind slot is missing"))? = Some(bind);
        self.displayed_frame_registered = true;
        Ok(())
    }

    /// The slot of the frame being drawn, reserved now if no strip has
    /// named it yet.
    pub(crate) fn drawing_frame_material(&mut self) -> io::Result<usize> {
        if let Some(index) = self.drawing_frame {
            return Ok(index);
        }
        let index = self.neutral_slot()?;
        self.drawing_frame = Some(index);
        Ok(index)
    }

    /// The slot of the frame being drawn, once any strip names it.
    pub(crate) fn drawing_frame_index(&self) -> Option<usize> {
        self.drawing_frame
    }

    /// A strip samples the frame being drawn and no copy is registered for it.
    pub(crate) fn drawing_frame_pending(&self) -> bool {
        self.drawing_frame.is_some() && !self.drawing_frame_registered
    }

    /// The registered copy was replaced: the slot is pending again.
    pub(crate) fn forget_drawing_frame(&mut self) {
        self.drawing_frame_registered = false;
    }

    /// Point the drawing-frame slot at the frame owner's copy.
    pub(crate) fn register_drawing_frame(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        let index = self.drawing_frame_material()?;
        let bind = self.capture_bind(device, view, "drawing frame material")?;
        *self
            .binds
            .get_mut(index)
            .ok_or_else(|| io::Error::other("drawing frame bind slot is missing"))? = Some(bind);
        self.drawing_frame_registered = true;
        Ok(())
    }

    /// A material bind of a capture, filtered and clamped.
    fn capture_bind(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        label: &str,
    ) -> io::Result<wgpu::BindGroup> {
        let sampler = self
            .samplers
            .get(&(AddressMode::Clamp, SamplerKind::Filtered))
            .ok_or_else(|| io::Error::other("capture sampler is missing"))?;
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        }))
    }

    /// The FilterTexture slot, reserved now if no record has named it yet:
    /// renderer-5 particles bind the filter-texture capture without a record.
    pub(crate) fn filter_texture_material(&mut self) -> io::Result<usize> {
        self.filter_texture_slot()
    }

    /// The FilterTexture slot, once any resolved record names it.
    pub(crate) fn filter_texture_index(&self) -> Option<usize> {
        self.filter_texture
    }

    /// A record names FilterTexture and no capture is registered for it.
    pub(crate) fn filter_texture_pending(&self) -> bool {
        self.filter_texture.is_some() && !self.filter_texture_registered
    }

    /// The registered capture was replaced: a slot that exists is pending
    /// again until the frame owner registers the new capture. Its binding
    /// keeps the old capture until then.
    pub(crate) fn forget_filter_texture(&mut self) {
        self.filter_texture_registered = false;
    }

    /// Point the FilterTexture slot at the frame owner's capture.
    pub(crate) fn register_filter_texture(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        let index = self.filter_texture_slot()?;
        let bind = self.capture_bind(device, view, "filter texture material")?;
        *self
            .binds
            .get_mut(index)
            .ok_or_else(|| io::Error::other("filter texture bind slot is missing"))? = Some(bind);
        self.filter_texture_registered = true;
        Ok(())
    }

    /// Distinct images decoded and uploaded, excluding the neutral bind.
    pub fn decoded(&self) -> usize {
        self.decoded
    }

    pub fn unresolved(&self) -> &[UnresolvedReference] {
        &self.unresolved
    }

    /// What one [`PackageId`] stands for.
    pub fn identity(&self, package: PackageId) -> Option<&PackageIdentity> {
        self.packages.get(&package)
    }

    /// Mint the identity one loaded package's slots resolve under.
    ///
    /// Call it **once per `ScenePackage`**, before its first
    /// [`Self::resolve`]. Two calls are two packages even when the address and
    /// the bytes are the same: registration order is the identity, so nothing
    /// about a name or a digest can make two loads share a decoded image. The
    /// address and the digest are recorded for the report and for the length
    /// check `resolve` makes.
    pub fn register_package(&mut self, address: &str, bytes: &[u8]) -> io::Result<PackageId> {
        self.register_package_prepared(address, bytes, None)
    }

    pub fn register_package_prepared(
        &mut self,
        address: &str,
        bytes: &[u8],
        prepared: Option<&PreparedMaterials>,
    ) -> io::Result<PackageId> {
        if prepared.is_some_and(|prepared| !prepared.matches(bytes)) {
            return Err(io::Error::other(
                "prepared materials belong to another source allocation",
            ));
        }
        let started = self.timing.map(|_| Instant::now());
        let id = PackageId(self.next_package);
        self.next_package = self
            .next_package
            .checked_add(1)
            .ok_or_else(|| io::Error::other("material package generation exhausted"))?;
        self.packages.insert(
            id,
            PackageIdentity {
                id,
                address: address.to_owned(),
                content_digest: prepared
                    .map_or_else(|| content_digest(bytes), PreparedMaterials::digest),
                bytes: bytes.len(),
            },
        );
        if let (Some(timing), Some(started)) = (&mut self.timing, started) {
            timing.registration += started.elapsed();
        }
        Ok(id)
    }

    /// Retain only current-layout owners. Bind slots remain stable for the
    /// survivors; freed slots are reused and trailing holes are removed.
    /// Cloning the library first makes layout preparation transactional: old
    /// GPU handles stay alive until the replacement successfully commits.
    ///
    /// Particle slots are not freed here: [`Self::particle_cache`] is a second
    /// index into the same `binds`, keyed by source digest, and freeing its
    /// slots would let the next [`Self::upload`] hand particles another image.
    /// They retire through [`Self::retain_particle_sources`], which the same
    /// replacement calls with the sources the incoming picture draws.
    pub fn retain_packages(&mut self, owners: &std::collections::BTreeSet<PackageId>) {
        self.packages.retain(|id, _| owners.contains(id));
        self.cache.retain(|(id, ..), _| owners.contains(id));
        self.animated.retain(|(id, ..), _| owners.contains(id));
        self.morph.retain(|(id, _), _| owners.contains(id));
        self.projector_cache
            .retain(|(id, ..), _| owners.contains(id));
        self.unresolved
            .retain(|entry| owners.contains(&entry.package.id));
        let live: std::collections::BTreeSet<usize> = self
            .cache
            .values()
            .copied()
            .chain(self.particle_cache.values().copied())
            .chain(self.projector_cache.values().copied())
            .chain(self.multipass_targets.values().copied())
            .chain(self.filter_texture)
            .chain(self.displayed_frame)
            .chain(self.drawing_frame)
            .chain(self.animated.values().map(|(_, index)| *index))
            .chain(std::iter::once(0))
            .collect();
        self.camera_scroll
            .borrow_mut()
            .retain(|index, _| live.contains(index));
        self.palette_pixels.retain(|index, _| live.contains(index));
        for (index, bind) in self.binds.iter_mut().enumerate() {
            if !live.contains(&index) && bind.take().is_some() {
                if let Some(receipts) = &mut self.alpha_uploads {
                    receipts.remove(&index);
                }
                self.remaining_pixels = self
                    .remaining_pixels
                    .saturating_add(self.bind_pixels.get(index).copied().unwrap_or_default());
                if let Some(pixels) = self.bind_pixels.get_mut(index) {
                    *pixels = 0;
                }
            }
        }
        while self.binds.last().is_some_and(Option::is_none) {
            self.record_alpha_upload(self.binds.len() - 1, None);
            self.binds.pop();
            self.bind_pixels.pop();
        }
        self.decoded = self
            .binds
            .iter()
            .filter(|bind| bind.is_some())
            .count()
            .saturating_sub(1);
    }

    /// Retire particle images whose source the next picture does not draw.
    ///
    /// [`Self::retain_packages`] cannot do this: a particle image belongs to a
    /// `MapParticlePack`, which has no [`PackageId`] and is addressed by the
    /// source's own SHA-256. So the two run together — packages first, then
    /// this with the digests of the sources the replacement's particle content
    /// pinned — and between them every live slot is named exactly once. A slot
    /// freed here is refunded and reusable like any other; one still named by
    /// `particle_cache` is not.
    pub fn retain_particle_sources(&mut self, keep: &std::collections::BTreeSet<String>) {
        let dropped: Vec<usize> = self
            .particle_cache
            .iter()
            .filter(|((digest, ..), _)| !keep.contains(digest))
            .map(|(_, index)| *index)
            .collect();
        self.particle_cache
            .retain(|(digest, ..), _| keep.contains(digest));
        let live: std::collections::BTreeSet<usize> = self
            .cache
            .values()
            .copied()
            .chain(self.particle_cache.values().copied())
            .chain(self.projector_cache.values().copied())
            .chain(self.multipass_targets.values().copied())
            .chain(self.filter_texture)
            .chain(self.displayed_frame)
            .chain(self.drawing_frame)
            .chain(self.animated.values().map(|(_, index)| *index))
            .chain(std::iter::once(0))
            .collect();
        self.camera_scroll
            .borrow_mut()
            .retain(|index, _| live.contains(index));
        for index in dropped {
            if live.contains(&index) {
                continue;
            }
            if self.binds.get_mut(index).and_then(Option::take).is_some() {
                self.record_alpha_upload(index, None);
                self.remaining_pixels = self
                    .remaining_pixels
                    .saturating_add(self.bind_pixels.get(index).copied().unwrap_or_default());
                if let Some(pixels) = self.bind_pixels.get_mut(index) {
                    *pixels = 0;
                }
            }
        }
        while self.binds.last().is_some_and(Option::is_none) {
            self.record_alpha_upload(self.binds.len() - 1, None);
            self.binds.pop();
            self.bind_pixels.pop();
        }
        self.decoded = self
            .binds
            .iter()
            .filter(|bind| bind.is_some())
            .count()
            .saturating_sub(1);
    }

    /// Bind index for one slot of one draw header.
    ///
    /// Returns 0 — the neutral image — when the reference does not resolve, and
    /// records why in [`Self::unresolved`]. `Ok(0)` therefore means "drawn
    /// neutral and reported", never "drawn neutral and forgotten".
    pub fn resolve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        package: &[u8],
        request: SlotRequest<'_, '_>,
    ) -> io::Result<usize> {
        self.resolve_prepared(device, queue, package, request, None)
    }

    /// Whether an upscaled picture of `dimensions` standing for an image of
    /// `native` pixels fits the device and the upscaled allowance. One that
    /// does not is drawn as the disc has it.
    fn upscaled_fits(
        &mut self,
        device: &wgpu::Device,
        dimensions: [u32; 2],
        native: usize,
    ) -> bool {
        let limit = device.limits().max_texture_dimension_2d;
        if dimensions[0] > limit || dimensions[1] > limit {
            return false;
        }
        let binds = &self.binds;
        self.upscaled_extra
            .retain(|index, _| binds.get(*index).is_some_and(Option::is_some));
        let held: usize = self.upscaled_extra.values().sum();
        let extra = (dimensions[0] as usize * dimensions[1] as usize).saturating_sub(native);
        held.saturating_add(extra) <= crate::upscaled::budgets().scene_pixels
    }

    /// Upload a particle or trail image as the disc has it, and its upscaled
    /// picture in its place when the cache reader already has it. Otherwise
    /// the picture is asked for and takes the bind over once it has been
    /// read ([`Self::take_loose_pictures`]).
    fn upload_loose(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &fis::RgbaImage,
        address: AddressMode,
    ) -> io::Result<usize> {
        let cache = self
            .upscaled_dir
            .clone()
            .filter(|_| image.alpha == fis::AlphaScale::GsStored && !image.pixels.is_empty());
        let Some(cache) = cache else {
            return self.upload_console(device, queue, image, address);
        };
        let name = decode::cache_name(image.dimensions, &image.pixels);
        match decode::loose_picture(&cache, &name) {
            decode::Loose::Ready(Some(picture))
                if picture.enlarges(image.dimensions)
                    && self.upscaled_fits(device, picture.dimensions, image.pixels.len()) =>
            {
                // It takes the upscaled sampler ([`Self::upload_kind`]): the
                // GS's own filter over its chain, as it is drawn at about a
                // quarter of its size and would shimmer without one.
                let levels = UploadLevels::upscaled(&picture, image.pixels.len());
                self.upload_kind(device, queue, &levels, address, SamplerKind::Console)
            }
            decode::Loose::Ready(_) => self.upload_console(device, queue, image, address),
            decode::Loose::Pending => {
                let index = self.upload_console(device, queue, image, address)?;
                self.awaiting.push((name, index, address));
                Ok(index)
            }
        }
    }

    /// Give each particle or trail bind whose upscaled picture has been read
    /// since it was uploaded that picture.
    fn take_loose_pictures(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.awaiting.is_empty() {
            return;
        }
        let Some(cache) = self.upscaled_dir.clone() else {
            self.awaiting.clear();
            return;
        };
        for (name, index, address) in std::mem::take(&mut self.awaiting) {
            let native = self.bind_pixels.get(index).copied().unwrap_or(0);
            match decode::loose_picture(&cache, &name) {
                decode::Loose::Pending => self.awaiting.push((name, index, address)),
                decode::Loose::Ready(Some(picture))
                    if self.binds.get(index).is_some_and(Option::is_some)
                        && picture.pixels.len() > native
                        && self.upscaled_fits(device, picture.dimensions, native) =>
                {
                    // The picture is uploaded to a bind of its own, which
                    // then takes the waiting bind's place.
                    let levels = UploadLevels::upscaled(&picture, native);
                    let Ok(fresh) =
                        self.upload_kind(device, queue, &levels, address, SamplerKind::Console)
                    else {
                        continue;
                    };
                    self.binds.swap(index, fresh);
                    self.binds[fresh] = None;
                    self.bind_pixels[fresh] = 0;
                    if let Some(extra) = self.upscaled_extra.remove(&fresh) {
                        self.upscaled_extra.insert(index, extra);
                    }
                    let extent = self
                        .alpha_uploads
                        .as_mut()
                        .and_then(|uploads| uploads.remove(&fresh));
                    self.record_alpha_upload(index, extent);
                }
                decode::Loose::Ready(_) => {}
            }
        }
    }

    pub fn resolve_particle(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: ParticleImageRequest<'_>,
    ) -> io::Result<usize> {
        let ParticleImageRequest {
            source,
            digest,
            fis_offset,
            csa,
            address,
        } = request;
        self.take_loose_pictures(device, queue);
        let key = (digest.to_owned(), fis_offset, csa, self.filtering);
        if let Some(&index) = self.particle_cache.get(&key) {
            if let Some(timing) = &mut self.timing {
                timing.hits += 1;
            }
            return Ok(index);
        }
        let started = self.timing.map(|_| Instant::now());
        let decoded = decode::decode_particle_image(source, fis_offset, csa, self.remaining_pixels);
        if let (Some(timing), Some(started)) = (&mut self.timing, started) {
            timing.decode += started.elapsed();
            timing.misses += 1;
        }
        let index = match decoded {
            Ok(image) => {
                self.remaining_pixels = self
                    .remaining_pixels
                    .checked_sub(image.pixels.len())
                    .ok_or_else(|| io::Error::other("decoded texture pixel budget exceeded"))?;
                let started = self.timing.map(|_| Instant::now());
                // Particle images keep the GS-exact sampler in every mode.
                let index = self.upload_loose(device, queue, &image, address)?;
                if let (Some(timing), Some(started)) = (&mut self.timing, started) {
                    timing.upload += started.elapsed();
                }
                self.decoded += 1;
                index
            }
            Err(reason) => {
                let line = format!(
                    "particle image at FIS offset {fis_offset} CSA {csa} of source {}: {reason}",
                    &digest[..digest.len().min(16)]
                );
                if !self.particle_unresolved.contains(&line) {
                    self.particle_unresolved
                        .try_reserve(1)
                        .map_err(io::Error::other)?;
                    self.particle_unresolved.push(line);
                }
                0
            }
        };
        self.particle_cache.insert(key, index);
        Ok(index)
    }

    /// A Tail material is an accepted FIS. Decode faults must keep
    /// that failure instead of replacing the authored strip with a neutral
    /// texture (the inspection particle path's separate reporting policy).
    pub fn resolve_tail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: ParticleImageRequest<'_>,
    ) -> io::Result<usize> {
        self.take_loose_pictures(device, queue);
        let key = (
            request.digest.to_owned(),
            request.fis_offset,
            request.csa,
            self.filtering,
        );
        if let Some(&index) = self.particle_cache.get(&key) {
            if index == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "native tail material previously failed FIS decoding",
                ));
            }
            return Ok(index);
        }
        let image = decode::decode_particle_image(
            request.source,
            request.fis_offset,
            request.csa,
            self.remaining_pixels,
        )
        .map_err(io::Error::other)?;
        let remaining = self
            .remaining_pixels
            .checked_sub(image.pixels.len())
            .ok_or_else(|| io::Error::other("decoded tail texture pixel budget exceeded"))?;
        let index = self.upload_loose(device, queue, &image, request.address)?;
        self.remaining_pixels = remaining;
        self.decoded += 1;
        self.particle_cache.insert(key, index);
        Ok(index)
    }

    /// A trail texture given as GS-scale RGBA rows; each distinct texture is
    /// uploaded once and kept with the particle images.
    pub fn resolve_tail_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &lycoris_engine::tail_effects::TailTexture,
    ) -> io::Result<usize> {
        let key = (
            texture.content_digest.clone(),
            usize::MAX,
            u8::from(texture.clamp),
            self.filtering,
        );
        if let Some(&index) = self.particle_cache.get(&key) {
            return Ok(index);
        }
        let texels = usize::try_from(u64::from(texture.width) * u64::from(texture.height))
            .map_err(io::Error::other)?;
        if texels == 0 || texture.bytes.len() != texels * 4 {
            return Err(io::Error::other(
                "trail RGBA texture size does not match its bytes",
            ));
        }
        let remaining = self
            .remaining_pixels
            .checked_sub(texels)
            .ok_or_else(|| io::Error::other("decoded tail texture pixel budget exceeded"))?;
        let image = fis::RgbaImage {
            dimensions: [texture.width, texture.height],
            pixels: texture.bytes.as_chunks::<4>().0.to_vec(),
            alpha: fis::AlphaScale::GsStored,
        };
        let address = if texture.clamp {
            AddressMode::Clamp
        } else {
            AddressMode::Repeat
        };
        let index = self.upload_console(device, queue, &image, address)?;
        self.remaining_pixels = remaining;
        self.decoded += 1;
        self.particle_cache.insert(key, index);
        Ok(index)
    }

    /// Particle images this library could not decode, one line each.
    pub fn particle_unresolved(&self) -> &[String] {
        &self.particle_unresolved
    }

    pub(crate) fn update_camera_scroll(
        &self,
        queue: &wgpu::Queue,
        material: usize,
        world: &lycoris_assets::skin::MatrixRows,
        eye: [f32; 3],
    ) -> io::Result<bool> {
        let mut held = self.camera_scroll.borrow_mut();
        let Some(surface) = held.get_mut(&material) else {
            return Ok(false);
        };
        let axis = [world[0][1], -world[1][1], world[2][1]];
        let to_camera = [
            eye[0] - world[0][3],
            eye[1] - world[1][3],
            eye[2] - world[2][3],
        ];
        let mut scrolls = surface.scrolls.clone();
        for scroll in &mut scrolls {
            if scroll.record.mode == 2 {
                scroll.camera_counters(axis, to_camera)?;
            }
        }
        let counters: Vec<_> = scrolls.iter().map(|scroll| scroll.offset).collect();
        if counters == surface.counters {
            return Ok(false);
        }
        // The texture has a chain under a mipmapped mode, and always when
        // its picture is an upscaled one.
        let levels = if surface.scale > 1 {
            scroll_chain(
                &surface.pristine,
                &surface.pristine_mips,
                &scrolls,
                surface.scale,
            )?
        } else {
            let mut image = fis::RgbaImage::clone(&surface.pristine);
            for scroll in &scrolls {
                scroll_scaled(&mut image, scroll, surface.scale)?;
            }
            let mut levels = vec![(image.dimensions[0], image.dimensions[1], image.pixels)];
            if surface.texture.mip_level_count() > 1 {
                let mips = decode::box_mip_chain(surface.pristine.dimensions, &levels[0].2)?;
                levels.extend(
                    mips.into_iter()
                        .map(|mip| (mip.width, mip.height, mip.pixels)),
                );
            }
            levels
        };
        for (level, (width, height, pixels)) in levels.into_iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &surface.texture,
                    mip_level: u32::try_from(level).map_err(io::Error::other)?,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels.as_flattened(),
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
        }
        surface.scrolls = scrolls;
        surface.counters = counters;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_animated(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        package: &[u8],
        request: SlotRequest<'_, '_>,
        prepared: Option<&PreparedMaterials>,
        node: u32,
        animation: Option<&lycoris_render::map_material::AnimatedBinding>,
    ) -> io::Result<usize> {
        if multipass_reference(request.entries, request.reference)?.is_some()
            || filter_texture_reference(request.entries, request.reference)
        {
            return self.resolve_prepared(device, queue, package, request, prepared);
        }
        let Some(animation) = animation else {
            return match prepared {
                Some(prepared) => {
                    self.resolve_prepared(device, queue, package, request, Some(prepared))
                }
                None => self.resolve(device, queue, package, request),
            };
        };
        if prepared.is_some_and(|prepared| !prepared.matches(package)) {
            return Err(io::Error::other(
                "prepared materials belong to another source allocation",
            ));
        }
        if !self
            .identity(request.package)
            .is_some_and(|owner| owner.bytes == package.len())
        {
            return Err(io::Error::other(
                "animated material request names no matching registered package",
            ));
        }
        let live_morph = self.reference_morph(
            request.segment,
            request.entries,
            request.package,
            request.segment_index,
            request.reference,
            request.palette_morph,
        );
        let record_morph = self.reference_record_morph(
            request.segment,
            request.entries,
            request.package,
            request.segment_index,
            request.reference,
            request.palette_records,
        );
        let key = (
            request.package,
            request.segment_index,
            node,
            request.reference,
            request.address,
            live_morph,
            record_morph.clone(),
            self.filtering,
        );
        if let Some((current, index)) = self.animated.get(&key)
            && current == animation
        {
            return Ok(*index);
        }
        let replaceable: Vec<(AnimatedKey, usize)> = self
            .animated
            .iter()
            .filter(|(held, _)| {
                (held.0, held.1, held.2, held.3, held.4, held.7)
                    == (key.0, key.1, key.2, key.3, key.4, key.7)
            })
            .map(|(held, (_, index))| (held.clone(), *index))
            .collect();
        let refund = replaceable
            .iter()
            .map(|(_, index)| self.bind_pixels.get(*index).copied().unwrap_or_default())
            .sum::<usize>();
        let budget = self.remaining_pixels.saturating_add(refund);
        let mut image = if let Some(payload) = animation.texture {
            let offset = payload
                .checked_sub(16)
                .ok_or_else(|| io::Error::other("FISA payload underflow"))?;
            let entry = texture::Entry {
                package_offset: 0,
                id: 0,
                kind: 4,
                raw: &[],
                image: texture::ImageReference::ClutHeader {
                    package_offset: offset + 16,
                },
            };
            entry.decode_with_options(
                package,
                request.reference[1],
                texture::DecodeOptions {
                    max_image_bytes: MAX_IMAGE_BYTES,
                    max_pixels: budget,
                    max_vram_bytes: MAX_VRAM_BYTES,
                    texa: Some(lycoris_formats::gs::Texa::initial_camera_profile()),
                },
            )?
        } else {
            decode::decode_image(
                package,
                request.segment,
                request.entries,
                request.reference,
                budget,
                &mut self.morph,
                (request.package, request.segment_index),
                &live_morph,
                &record_morph,
                None,
            )
            .map_err(io::Error::other)?
        };
        // The upscaled picture of this image, while it fits: a frame's is
        // the one its source took in as it was prepared, and the material's
        // own image is the prepared picture with this decode's palette
        // carried onto it.
        let native_pixels = image.pixels.len();
        // A frame's picture drawn as it stands is shared, not copied, and
        // binds the texture its first upload made.
        let mut shown_frame = None;
        let upscaled = if let Some(payload) = animation.texture {
            let frame = prepared
                .and_then(|prepared| prepared.frame(payload, request.reference[1]))
                .filter(|frame| frame.enlarges(image.dimensions))
                .filter(|frame| self.upscaled_fits(device, frame.dimensions, native_pixels));
            match frame {
                Some(frame) if animation.scrolls.is_empty() => {
                    shown_frame = Some(frame);
                    None
                }
                // A scrolled frame's chain is built from what is drawn.
                Some(frame) => Some(fis::RgbaImage {
                    dimensions: frame.dimensions,
                    pixels: frame.pixels.to_vec(),
                    alpha: image.alpha,
                }),
                None => None,
            }
        } else {
            prepared
                .and_then(|prepared| {
                    prepared.carry(request.segment_index, request.reference, &image)
                })
                .filter(|big| self.upscaled_fits(device, big.dimensions, native_pixels))
        };
        let mut scale = 1;
        if let Some(big) = upscaled {
            scale = big.dimensions[0] / image.dimensions[0].max(1);
            image = big;
        }
        let has_camera_scroll = animation
            .scrolls
            .iter()
            .any(|scroll| scroll.record.mode == 2);
        let pristine = has_camera_scroll.then(|| image.clone());
        for scroll in &animation.scrolls {
            scroll_scaled(&mut image, scroll, scale)?;
        }
        // The texels drawn.
        let (dimensions, pixels) = match shown_frame {
            Some(frame) => {
                scale = frame.dimensions[0] / image.dimensions[0].max(1);
                (frame.dimensions, Arc::clone(&frame.pixels))
            }
            None => (image.dimensions, Arc::new(image.pixels)),
        };

        if !has_camera_scroll
            && let Some((_, existing)) = replaceable.iter().find(|(_, index)| {
                !self.camera_scroll.borrow().contains_key(index)
                    && self
                        .palette_pixels
                        .get(index)
                        .is_some_and(|held| Arc::ptr_eq(held, &pixels) || **held == *pixels)
            })
        {
            let existing = *existing;
            for (held, index) in &replaceable {
                self.animated.remove(held);
                if *index != existing {
                    self.binds[*index] = None;
                    self.record_alpha_upload(*index, None);
                    self.remaining_pixels = self
                        .remaining_pixels
                        .saturating_add(self.bind_pixels[*index]);
                    self.bind_pixels[*index] = 0;
                    self.palette_pixels.remove(index);
                    self.camera_scroll.borrow_mut().remove(index);
                }
            }
            self.animated.insert(key, (animation.clone(), existing));
            self.decoded = self
                .binds
                .iter()
                .filter(|bind| bind.is_some())
                .count()
                .saturating_sub(1);
            return Ok(existing);
        }
        // Allocate before retiring old bindings, so failed upload leaves the
        // selected picture valid. The refund above is charged exactly once.
        let levels = UploadLevels {
            dimensions,
            pixels: &pixels,
            mips: shown_frame.map(|frame| frame.mips.as_slice()),
            staged: shown_frame.map(|frame| &frame.staged),
            native_pixels: (scale > 1).then_some(native_pixels),
        };
        let index = self.upload_kind(
            device,
            queue,
            &levels,
            request.address,
            SamplerKind::Filtered,
        )?;
        for (held, retired) in &replaceable {
            self.animated.remove(held);
            self.binds[*retired] = None;
            self.record_alpha_upload(*retired, None);
            self.bind_pixels[*retired] = 0;
            self.palette_pixels.remove(retired);
            self.camera_scroll.borrow_mut().remove(retired);
        }
        let image_pixels = native_pixels;
        self.palette_pixels.insert(index, pixels);
        if let Some(pristine) = pristine {
            let texture = self
                .last_uploaded_texture
                .as_ref()
                .ok_or_else(|| io::Error::other("camera scroll upload has no GPU image"))?
                .clone();
            // An upscaled picture's chain is moved with it as it scrolls,
            // so it is built once, here.
            let pristine_mips = if scale > 1 && texture.mip_level_count() > 1 {
                decode::box_mip_chain(pristine.dimensions, &pristine.pixels)?
            } else {
                Vec::new()
            };
            self.camera_scroll.borrow_mut().insert(
                index,
                CameraScrollSurface {
                    scale,
                    texture,
                    pristine_mips: Arc::new(pristine_mips),
                    pristine: Arc::new(pristine),
                    scrolls: animation.scrolls.clone(),
                    counters: animation
                        .scrolls
                        .iter()
                        .map(|scroll| scroll.offset)
                        .collect(),
                },
            );
        }
        self.remaining_pixels = budget
            .checked_sub(image_pixels)
            .ok_or_else(|| io::Error::other("animated material pixel budget exceeded"))?;
        self.animated.insert(key, (animation.clone(), index));
        self.decoded = self
            .binds
            .iter()
            .filter(|bind| bind.is_some())
            .count()
            .saturating_sub(1);
        Ok(index)
    }

    pub fn resolve_prepared(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        package: &[u8],
        request: SlotRequest<'_, '_>,
        prepared: Option<&PreparedMaterials>,
    ) -> io::Result<usize> {
        if prepared.is_some_and(|prepared| !prepared.matches(package)) {
            return Err(io::Error::other(
                "prepared materials belong to another source allocation",
            ));
        }
        let SlotRequest {
            package: owner,
            segment_index,
            segment,
            entries,
            slot,
            reference,
            address,
            palette_morph: live_morph,
            palette_records,
        } = request;
        // The identity is looked up rather than trusted: an id this library did
        // not mint would key a cache line nothing can name, and bytes of a
        // different length are a different package than the one registered.
        let registered = self
            .identity(owner)
            .ok_or_else(|| io::Error::other("material request names an unregistered package"))?;
        if registered.bytes != package.len() {
            return Err(io::Error::other(format!(
                "material request for {} was handed {} bytes, not the {} registered",
                registered.summary(),
                package.len(),
                registered.bytes
            )));
        }
        if filter_texture_reference(entries, reference) {
            return self.filter_texture_slot();
        }
        if let Some(one_based_index) = multipass_reference(entries, reference)? {
            if let Some(&index) = self.multipass_targets.get(&(one_based_index, address)) {
                return Ok(index);
            }
            let identity = registered.clone();
            self.unresolved.try_reserve(1).map_err(io::Error::other)?;
            self.unresolved.push(UnresolvedReference {
                package: identity,
                segment_index,
                slot,
                reference,
                reason: format!("MlPs,{one_based_index} names no active opcode-6 context"),
            });
            return Ok(0);
        }
        let live_morph = self.reference_morph(
            segment,
            entries,
            owner,
            segment_index,
            reference,
            live_morph,
        );
        let record_morph = self.reference_record_morph(
            segment,
            entries,
            owner,
            segment_index,
            reference,
            palette_records,
        );
        let key = (
            owner,
            segment_index,
            reference,
            address,
            live_morph,
            record_morph.clone(),
            self.filtering,
        );
        if let Some(&index) = self.cache.get(&key) {
            if let Some(timing) = &mut self.timing {
                timing.hits += 1;
            }
            return Ok(index);
        }
        let prior_palette = self
            .cache
            .iter()
            .find(|(held, _)| {
                (held.0, held.1, held.2, held.3, held.6) == (key.0, key.1, key.2, key.3, key.6)
            })
            .map(|(held, index)| (held.clone(), *index));
        let before_remaining = self.remaining_pixels;
        if let Some((_, index)) = &prior_palette {
            // The resident bind may be replaced after decode. Count its
            // pixels as a refundable allowance until that decision is made.
            self.remaining_pixels = self
                .remaining_pixels
                .saturating_add(self.bind_pixels.get(*index).copied().unwrap_or_default());
        }
        let started = self.timing.map(|_| Instant::now());
        // Share immutable prepared pixels; every live owner still receives its
        // own bind and is charged its own original GPU pixel allowance. Its
        // texture is its own too, but for an upscaled picture, whose owners
        // share the one texture its first upload makes: nothing writes to a
        // prepared picture's texture after that upload.
        // Loader preparation decodes at the authored morph parameter, which is
        // the right image only while nothing has changed the live one; a live
        // set decodes here instead. `PreparedMaterials` is never re-prepared, so the
        // test is on the request and not on the cache.
        // Only an indexed image whose slot opens a morph record decodes
        // differently under a live set; any other texture of the same actor
        // keeps its prepared pixels.
        let live = !(live_morph.is_empty() && record_morph.is_empty())
            && decode::morph_affects(
                package,
                segment,
                entries,
                reference,
                &mut self.morph,
                (owner, segment_index),
            );
        let planes = prepared.and_then(|prepared| prepared.indices(segment_index, reference));
        // Under a live palette the image is decoded afresh at its own size;
        // where an upscaled picture took its place, the palette change is
        // carried onto that picture.
        let upscaled = prepared.filter(|_| live);
        let prepared = prepared.filter(|_| !live);
        let decoded = match prepared.and_then(|prepared| prepared.get(segment_index, reference)) {
            Some(decode::PreparedImage::Decoded(texture))
                if texture
                    .native()
                    .map_or(texture.pixels.len(), |(_, original)| original.len())
                    <= self.remaining_pixels =>
            {
                match texture.native() {
                    // An upscaled picture that fits. It alone is staged and
                    // shares the texture its first upload makes.
                    Some((_, original))
                        if self.upscaled_fits(device, texture.dimensions, original.len()) =>
                    {
                        self.remaining_pixels -= original.len();
                        Ok((
                            texture.dimensions,
                            texture.alpha,
                            Arc::clone(&texture.pixels),
                            texture.mips.as_deref(),
                            Some(&texture.staged),
                            Some(original.len()),
                        ))
                    }
                    // One that does not: the image as the disc has it.
                    Some((dimensions, original)) => {
                        self.remaining_pixels -= original.len();
                        Ok((
                            dimensions,
                            texture.alpha,
                            Arc::clone(original),
                            None,
                            None,
                            None,
                        ))
                    }
                    None => {
                        self.remaining_pixels -= texture.pixels.len();
                        Ok((
                            texture.dimensions,
                            texture.alpha,
                            Arc::clone(&texture.pixels),
                            texture.mips.as_deref(),
                            None,
                            None,
                        ))
                    }
                }
            }
            found => {
                if let Some(timing) = &mut self.timing {
                    if live {
                        timing.cold_live += 1;
                    } else if found.is_none() {
                        timing.cold_unprepared += 1;
                    }
                }
                // Live pixel-budget refusal uses the ordinary decoder's exact
                // diagnostic, including its ordering before malformed transfer
                // validation. Cached failures are rechecked under this budget.
                // A preparation-budget deferral is never a material fault.
                self.decode(
                    package,
                    owner,
                    segment_index,
                    segment,
                    entries,
                    reference,
                    &live_morph,
                    &record_morph,
                    planes,
                )
                .map(|image| {
                    let native = image.pixels.len();
                    let big = upscaled
                        .and_then(|prepared| prepared.carry(segment_index, reference, &image))
                        .filter(|big| self.upscaled_fits(device, big.dimensions, native));
                    let charged = big.as_ref().map(|_| native);
                    let image = big.unwrap_or(image);
                    (
                        image.dimensions,
                        image.alpha,
                        Arc::new(image.pixels),
                        None,
                        None,
                        charged,
                    )
                })
            }
        };
        if let (Some(timing), Some(started)) = (&mut self.timing, started) {
            timing.decode += started.elapsed();
            timing.misses += 1;
        }
        let index = match decoded {
            Ok((dimensions, alpha, pixels, mips, staged, native_pixels)) => {
                if let Some((old_key, old_index)) = &prior_palette
                    && self
                        .palette_pixels
                        .get(old_index)
                        .is_some_and(|held| Arc::ptr_eq(held, &pixels) || **held == *pixels)
                {
                    self.remaining_pixels = before_remaining;
                    self.cache.remove(old_key);
                    self.cache.insert(key, *old_index);
                    return Ok(*old_index);
                }
                let started = self.timing.map(|_| Instant::now());
                let levels = UploadLevels {
                    dimensions,
                    pixels: &pixels,
                    mips,
                    staged,
                    native_pixels,
                };
                let index =
                    self.upload_kind(device, queue, &levels, address, SamplerKind::Filtered)?;
                self.palette_pixels.insert(index, Arc::clone(&pixels));
                probe_cloud_material_upload(
                    owner,
                    segment_index,
                    slot,
                    reference,
                    address,
                    self.filter,
                    self.filtering,
                    index,
                    &levels,
                    alpha,
                );
                if let (Some(timing), Some(started)) = (&mut self.timing, started) {
                    timing.upload += started.elapsed();
                }
                self.decoded += 1;
                index
            }
            Err(reason) => {
                self.remaining_pixels = before_remaining;
                let identity = self
                    .identity(owner)
                    .ok_or_else(|| {
                        io::Error::other("material request names an unregistered package")
                    })?
                    .clone();
                self.unresolved.try_reserve(1).map_err(io::Error::other)?;
                self.unresolved.push(UnresolvedReference {
                    package: identity,
                    segment_index,
                    slot,
                    reference,
                    reason,
                });
                0
            }
        };

        if index != 0 {
            let stale: Vec<SlotKey> = self
                .cache
                .keys()
                .filter(|held| {
                    (held.0, held.1, held.2, held.3) == (owner, segment_index, reference, address)
                        && (held.4 != live_morph || held.5 != record_morph)
                })
                .cloned()
                .collect();
            for held in stale {
                if let Some(retired) = self.cache.remove(&held)
                    && retired != 0
                    && retired != index
                {
                    if let Some(slot) = self.binds.get_mut(retired) {
                        *slot = None;
                    }
                    self.record_alpha_upload(retired, None);
                    if let Some(pixels) = self.bind_pixels.get_mut(retired) {
                        if prior_palette
                            .as_ref()
                            .is_none_or(|(_, old)| *old != retired)
                        {
                            self.remaining_pixels = self.remaining_pixels.saturating_add(*pixels);
                        }
                        *pixels = 0;
                    }
                    self.palette_pixels.remove(&retired);
                    self.camera_scroll.borrow_mut().remove(&retired);
                    self.decoded = self.decoded.saturating_sub(1);
                }
            }
        }
        self.cache.insert(key, index);
        Ok(index)
    }

    /// This package's palette-morph records for one FPS segment, parsed once.
    fn morph_records(
        &mut self,
        segment: &Segment<'_>,
        owner: PackageId,
        segment_index: usize,
    ) -> io::Result<&[palette_morph::Record]> {
        let slot = match self.morph.entry((owner, segment_index)) {
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert(
                palette_morph::records(segment, palette_morph::Limits::default().records)?,
            ),
        };
        Ok(slot.as_slice())
    }

    fn reference_morph(
        &mut self,
        segment: &Segment<'_>,
        entries: &[texture::Entry<'_>],
        owner: PackageId,
        segment_index: usize,
        reference: [u32; 2],
        live: palette_morph::LiveParameters,
    ) -> palette_morph::LiveParameters {
        if live.is_empty() {
            return live;
        }
        let Ok(entry) = texture::by_id(entries, reference[0]) else {
            return palette_morph::LiveParameters::default();
        };
        let id = i32::from(entry.id);
        let Ok(records) = self.morph_records(segment, owner, segment_index) else {
            return palette_morph::LiveParameters::default();
        };
        let mut narrowed = palette_morph::LiveParameters::default();
        for (index, step) in live.entries() {
            if records
                .iter()
                .any(|record| i32::from(record.slot) == id && record.morph_index() == *index)
            {
                narrowed.set(*index, palette_morph::LiveParameters::dequantise(*step));
            }
        }
        narrowed
    }

    fn reference_record_morph(
        &mut self,
        segment: &Segment<'_>,
        entries: &[texture::Entry<'_>],
        owner: PackageId,
        segment_index: usize,
        reference: [u32; 2],
        live: &[palette_morph::RecordLiveValue],
    ) -> Vec<palette_morph::RecordLiveValue> {
        if live.is_empty() {
            return Vec::new();
        }
        let Ok(entry) = texture::by_id(entries, reference[0]) else {
            return Vec::new();
        };
        let slot = i32::from(entry.id);
        let Ok(records) = self.morph_records(segment, owner, segment_index) else {
            return Vec::new();
        };
        records
            .iter()
            .filter(|record| i32::from(record.slot) == slot)
            .filter_map(|record| {
                live.iter()
                    .find(|value| value.offset == record.offset)
                    .copied()
            })
            .collect()
    }

    /// Decode one reference to RGBA in the GS alpha scale, applying the
    /// palette-morph write-back the engine performs at attach.
    #[allow(clippy::too_many_arguments)]
    fn decode(
        &mut self,
        package: &[u8],
        owner: PackageId,
        segment_index: usize,
        segment: &Segment<'_>,
        entries: &[texture::Entry<'_>],
        reference: [u32; 2],
        live_morph: &palette_morph::LiveParameters,
        record_morph: &[palette_morph::RecordLiveValue],
        planes: Option<&[u8]>,
    ) -> Result<fis::RgbaImage, String> {
        let image = decode::decode_image(
            package,
            segment,
            entries,
            reference,
            self.remaining_pixels,
            &mut self.morph,
            (owner, segment_index),
            live_morph,
            record_morph,
            planes,
        )?;
        self.remaining_pixels = self
            .remaining_pixels
            .checked_sub(image.pixels.len())
            .ok_or_else(|| "decoded texture pixel budget exceeded".to_owned())?;
        Ok(image)
    }
    /// Upload one decoded image as `Rgba8Unorm`. Never an `…Srgb` format: the
    /// framebuffer arithmetic is integer GS space and a transfer function
    /// would silently move every measured ratio.
    ///
    /// Crate-visible because `scene_pass`'s colour-arithmetic check uploads a
    /// synthetic texel through exactly this path, so what it measures is the
    /// path the scene uses and not a second one.
    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &fis::RgbaImage,
        address: AddressMode,
    ) -> io::Result<usize> {
        self.upload_kind(
            device,
            queue,
            &UploadLevels::of(image),
            address,
            SamplerKind::Filtered,
        )
    }

    /// Upload one image that keeps the GS-exact sampling whatever the selected
    /// mode is: the neutral bind, and every particle element's image.
    pub(crate) fn upload_console(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &fis::RgbaImage,
        address: AddressMode,
    ) -> io::Result<usize> {
        self.upload_kind(
            device,
            queue,
            &UploadLevels::of(image),
            address,
            SamplerKind::Console,
        )
    }

    fn upload_kind(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &UploadLevels<'_>,
        address: AddressMode,
        kind: SamplerKind,
    ) -> io::Result<usize> {
        let [width, height] = image.dimensions;
        let limit = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(io::Error::other(format!(
                "material image {width}x{height} exceeds the GPU dimension limit {limit}"
            )));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)));
        if expected != Some(image.pixels.len()) {
            return Err(io::Error::other(
                "material image size disagrees with its pixels",
            ));
        }

        // A chain built ahead of time is written as it stands; anything else
        // is built here from level 0.
        let upscaled = image.native_pixels.is_some();
        let kind = if upscaled {
            SamplerKind::Upscaled
        } else {
            kind
        };
        let built;
        let mips: &[decode::MipLevel] =
            if upscaled || (kind == SamplerKind::Filtered && self.filtering.generates_mips()) {
                match image
                    .mips
                    .filter(|mips| decode::mip_chain_fits(image.dimensions, mips))
                {
                    Some(prepared) => prepared,
                    None => {
                        built = decode::box_mip_chain(image.dimensions, image.pixels)?;
                        &built
                    }
                }
            } else {
                &[]
            };
        let alpha_extent = self.alpha_uploads.as_ref().and_then(|_| {
            crate::scene_pass::alpha_probe::TextureExtent::from_levels(
                std::iter::once(image.pixels).chain(mips.iter().map(|mip| mip.pixels.as_slice())),
            )
        });
        let mip_level_count = u32::try_from(mips.len())
            .ok()
            .and_then(|levels| levels.checked_add(1))
            .ok_or_else(|| io::Error::other("mip chain is longer than a texture can hold"))?;
        // What the picture already has for the GPU: the texture an earlier
        // upload of these same texels made, which is bound again as it is, or
        // its texels staged ahead of time, which the GPU copies. Anything
        // else found there is of no further use.
        let mut slot = image.staged.and_then(|slot| slot.lock().ok());
        let create = || {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("decoded FIS image"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let (gpu, sent) = match slot.as_mut().and_then(|slot| slot.take()) {
            Some(ReadyPicture::Uploaded {
                device: owner,
                texture,
            }) if owner == *device
                && [texture.width(), texture.height()] == image.dimensions
                && texture.mip_level_count() == mip_level_count =>
            {
                // Its texels are already there.
                (texture, false)
            }
            Some(ReadyPicture::Staged(staged)) if staged.fits(device, image.dimensions, mips) => {
                let gpu = create();
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("staged upscaled picture"),
                });
                staged.copy_into(&mut encoder, &gpu, mips.len());
                // Submitted here, so the copy precedes every draw of the
                // texture whichever pass comes to it first.
                queue.submit([encoder.finish()]);
                (gpu, true)
            }
            _ => {
                let gpu = create();
                queue.write_texture(
                    gpu.as_image_copy(),
                    image.pixels.as_flattened(),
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
                for (level, mip) in mips.iter().enumerate() {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &gpu,
                            mip_level: u32::try_from(level)
                                .ok()
                                .and_then(|level| level.checked_add(1))
                                .ok_or_else(|| io::Error::other("mip level index overflows"))?,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        mip.pixels.as_flattened(),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(mip.width * 4),
                            rows_per_image: Some(mip.height),
                        },
                        wgpu::Extent3d {
                            width: mip.width,
                            height: mip.height,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                (gpu, true)
            }
        };
        if sent {
            let mip_texels: usize = mips.iter().map(|mip| mip.pixels.len()).sum();
            self.uploaded_texels = self
                .uploaded_texels
                .saturating_add(image.pixels.len())
                .saturating_add(mip_texels);
            self.mip_texels = self.mip_texels.saturating_add(mip_texels);
        }
        // Kept for the picture's later uploads only now, with every level of
        // the texture written.
        if let Some(slot) = slot.as_mut() {
            **slot = Some(ReadyPicture::Uploaded {
                device: device.clone(),
                texture: gpu.clone(),
            });
        }
        drop(slot);
        self.last_uploaded_texture = Some(gpu.clone());
        let sampler = self
            .samplers
            .get(&(address, kind))
            .ok_or_else(|| io::Error::other("sampler for this address mode is missing"))?;
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene material"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &gpu.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        // A bind is charged as the image it stands for; an upscaled
        // picture's further pixels are held against their own allowance.
        let charged = image.native_pixels.unwrap_or(image.pixels.len());
        let extra = image.pixels.len().saturating_sub(charged);
        if let Some(index) = self.binds.iter().position(Option::is_none) {
            if let (Some(slot), Some(pixels)) =
                (self.binds.get_mut(index), self.bind_pixels.get_mut(index))
            {
                *slot = Some(bind);
                *pixels = charged;
                self.upscaled_extra.remove(&index);
                if upscaled {
                    self.upscaled_extra.insert(index, extra);
                }
                self.camera_scroll.borrow_mut().remove(&index);
                self.record_alpha_upload(index, alpha_extent);
                return Ok(index);
            }
            return Err(io::Error::other(
                "material bind accounting differs from bind slots",
            ));
        }
        self.binds.try_reserve(1).map_err(io::Error::other)?;
        self.bind_pixels.try_reserve(1).map_err(io::Error::other)?;
        self.binds.push(Some(bind));
        self.bind_pixels.push(charged);
        let index = self.binds.len() - 1;
        if upscaled {
            self.upscaled_extra.insert(index, extra);
        }
        self.record_alpha_upload(index, alpha_extent);
        Ok(index)
    }
}

pub(crate) fn multipass_reference(
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
) -> io::Result<Option<u32>> {
    let Ok(entry) = texture::by_id(entries, reference[0]) else {
        return Ok(None);
    };
    Ok(match entry.image {
        texture::ImageReference::Named(name) => match texture::NamedTarget::from_name(name) {
            texture::NamedTarget::Multipass { one_based_index } => Some(one_based_index),
            _ => None,
        },
        _ => None,
    })
}

pub(crate) fn filter_texture_reference(
    entries: &[texture::Entry<'_>],
    reference: [u32; 2],
) -> bool {
    texture::by_id(entries, reference[0]).is_ok_and(|entry| {
        matches!(entry.image, texture::ImageReference::Named(name)
            if texture::NamedTarget::from_name(name) == texture::NamedTarget::FilterTexture)
    })
}

#[derive(Debug, Clone)]
pub struct RgbaTint {
    /// Package segment index of the mesh the modifier is attached to.
    pub mesh_segment: usize,
    /// Package offset of the `FSS\0` tree holding the modifier, and the mesh
    /// node that owns it (its parent). Only that object's RGBA tracks reach the
    /// modifier; see `modifier_owner_pose`.
    pub owner_tree_offset: usize,
    pub owner_node: usize,
    pub initial: [f32; 4],
    pub selection: lycoris_formats::physique::RecordSelection,
}

pub fn rgba_tints(
    segments: &[Segment<'_>],
    diagnostics: &mut Vec<String>,
) -> io::Result<Vec<RgbaTint>> {
    use lycoris_formats::{model, physique, ssf};
    let mut output = Vec::new();
    for tree_segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        for node in model::modifier_nodes(&tree)? {
            if node.node_type != physique::NODE_RGBA {
                continue;
            }
            let (Some(mesh_offset), Some(owner_node)) = (node.mesh_segment_offset, node.mesh_node)
            else {
                continue;
            };
            let position = |offset: u32| {
                segments
                    .iter()
                    .position(|s| u32::try_from(s.offset).is_ok_and(|o| o == offset))
            };
            let (Some(segment), Some(mesh)) =
                (position(node.segment_offset), position(mesh_offset))
            else {
                diagnostics.push(format!(
                    "node {}: RGBA modifier segment not found",
                    node.node
                ));
                continue;
            };
            let Some(source) = segments.get(segment) else {
                continue;
            };
            match physique::parse_rgba(source, physique::ModifierLimits::default()) {
                Ok(modifier) => {
                    output.try_reserve(1).map_err(io::Error::other)?;
                    output.push(RgbaTint {
                        mesh_segment: mesh,
                        owner_tree_offset: tree_segment.offset,
                        owner_node,
                        initial: modifier.initial,
                        selection: modifier.selection,
                    });
                }
                Err(error) => diagnostics.push(format!(
                    "node {}: RGBA modifier not decoded: {error}",
                    node.node
                )),
            }
        }
    }
    Ok(output)
}

pub fn record_colours_posed(
    geometry: &lycoris_formats::fps::Geometry,
    record_index: usize,
    tint: Option<&RgbaTint>,
    pose: Option<lycoris_render::pose::NodePose>,
) -> io::Result<Vec<[u8; 4]>> {
    let mut output = Vec::new();
    record_colours_posed_into(geometry, record_index, tint, pose, &mut output)?;
    Ok(output)
}

/// The stored byte a record with no colour packet is read as: GS 1.0.
pub const STORED_COLOUR_ONE: u8 = 128;

pub fn record_colours_posed_into(
    geometry: &lycoris_formats::fps::Geometry,
    record_index: usize,
    tint: Option<&RgbaTint>,
    pose: Option<lycoris_render::pose::NodePose>,
    output: &mut Vec<[u8; 4]>,
) -> io::Result<()> {
    let vertices = geometry.positions.len();
    let scale = modifier_scale(record_index, tint, pose)?;
    let stored = geometry
        .colours
        .as_ref()
        .filter(|values| values.len() == vertices);
    output.clear();
    output
        .try_reserve_exact(vertices)
        .map_err(io::Error::other)?;
    match (
        scale,
        stored,
        pose.is_some_and(|pose| pose.colour_rate_written),
    ) {
        (None, Some(values), false) => output.extend_from_slice(values),
        (None, None, false) => output.resize(vertices, [STORED_COLOUR_ONE; 4]),
        _ => {
            for vertex in 0..vertices {
                let bytes = stored
                    .and_then(|values| values.get(vertex))
                    .copied()
                    .unwrap_or([STORED_COLOUR_ONE; 4]);
                output.push(quantise_posed_colour(bytes, scale, pose));
            }
        }
    }
    Ok(())
}

/// Rates precede the RGBA modifier, with the byte quantization of the posed
/// unpack between them. Both full and kept shading start with raw bytes.
pub fn quantise_posed_colour(
    stored: [u8; 4],
    scale: Option<[f32; 4]>,
    pose: Option<lycoris_render::pose::NodePose>,
) -> [u8; 4] {
    let rated = match pose.filter(|pose| pose.colour_rate_written) {
        Some(pose) => quantise_stored_colour(stored, Some(pose.effective_colour_rate())),
        None => stored,
    };
    quantise_stored_colour(rated, scale)
}

pub fn modifier_scale(
    record_index: usize,
    tint: Option<&RgbaTint>,
    pose: Option<lycoris_render::pose::NodePose>,
) -> io::Result<Option<[f32; 4]>> {
    let Some(tint) = tint else {
        return Ok(None);
    };
    if record_index >= tint.selection.count || !tint.selection.covers(record_index)? {
        return Ok(None);
    }
    Ok(Some(pose.map_or(tint.initial, |pose| {
        pose.rgba_scale(tint.initial)
    })))
}

#[must_use]
pub fn quantise_stored_colour(stored: [u8; 4], scale: Option<[f32; 4]>) -> [u8; 4] {
    let mut bytes = stored.map(f32::from);
    if let Some(scale) = scale {
        for (channel, value) in bytes.iter_mut().enumerate() {
            *value = modifier_quantise(*value, scale[channel]);
        }
    }
    // The per-vertex clamp, in GS byte space: 255/128 on the 1.0 = 128
    // scale is byte 255.
    bytes.map(|value| value.clamp(0.0, VERTEX_COLOUR_CLAMP) as u8)
}

#[must_use]
pub fn modifier_quantise(byte: f32, scale: f32) -> f32 {
    (byte * scale).clamp(0.0, 255.0).trunc()
}

/// Identity matrix rows, the root every inspection scene is assembled under.
const IDENTITY: lycoris_assets::skin::MatrixRows = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

#[derive(Debug, Clone)]
pub struct SceneLight {
    pub name: Option<String>,
    /// The FSS node the TGIL record binds to, for diagnostics.
    pub node_index: usize,
    pub record: lycoris_formats::tgil::LightRecord,
    pub base: lycoris_assets::lights::BaseParameters,
}

/// One lens-flare node (FSS 0x16) of a tree this manager list was built from.
#[derive(Debug, Clone)]
pub struct SceneLensFlare {
    /// The tree's owner, as the light notes name it; with the tree offset
    /// and node it keys the flare's coverage state.
    pub owner: String,
    pub tree_offset: usize,
    pub node_index: usize,
    /// The flare's world translation.
    pub position: [f32; 3],
    /// Index into [`LightBindings::lights`] when the FSS parent is a light.
    pub parent_light: Option<usize>,
    /// That light's colour and intensity as this tick holds them; both are
    /// copied every frame.
    pub parent: Option<([f32; 3], f32)>,
    pub definition: std::sync::Arc<lycoris_formats::lens_flare::LensFlare>,
    /// The flare's streak layouts, from the engine's tree-building state.
    pub streaks: Option<std::sync::Arc<[Option<lycoris_engine::lens_flare::FlareLayout>]>>,
    /// The coverage state a loaded state restored for this flare
    /// (`LensFlarePresentation::coverage`); only a restored boundary has one.
    pub coverage: Option<lycoris_engine::lens_flare::FlareCoverage>,
    /// The character slot whose model this tree is, `None` for the map.
    pub actor_slot: Option<u16>,
}

/// What one frame's lens flare pass draws for one flare.
#[derive(Debug, Clone)]
pub struct LensFlareSource {
    pub key: (String, usize, usize),
    pub light: lycoris_render::lens_flare::FlareLight,
    pub flare: lycoris_engine::lens_flare::LensFlarePresentation,
    /// [`SceneLensFlare::actor_slot`].
    pub actor_slot: Option<u16>,
    /// [`LightBindings::lens_flare_picture`].
    pub picture: Option<std::sync::Arc<LensFlarePicture>>,
}

/// Every lens flare node of one tree, its parent resolved against the
/// light rows `bound` was pushed as (starting at `first_light`).
#[allow(clippy::too_many_arguments)]
fn tree_lens_flares(
    owner: &str,
    tree: &lycoris_formats::ssf::Tree<'_>,
    segments: &[Segment<'_>],
    tree_offset: usize,
    worlds: &[Option<lycoris_assets::transform::NodeMatrices>],
    bound: &[lycoris_assets::lights::BoundLight<'_>],
    first_light: usize,
    lights: &[SceneLight],
) -> io::Result<Vec<SceneLensFlare>> {
    let mut flares = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        if node.node_type() != lycoris_formats::lens_flare::NODE_LENS_FLARE {
            continue;
        }
        let Some(target) = node.referenced_segment(segments)? else {
            continue;
        };
        let payload = segments
            .get(target)
            .and_then(|segment| segment.data.get(16..))
            .ok_or_else(|| io::Error::other("lens flare segment outside its package"))?;
        let definition = lycoris_formats::lens_flare::parse(payload)?;
        let world = worlds
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(|| io::Error::other("lens flare pose unresolved"))?
            .world;
        let parent_light = usize::try_from(node.parent()?)
            .ok()
            .and_then(|parent| bound.iter().position(|light| light.node_index == parent))
            .map(|position| first_light + position);
        let parent = parent_light
            .and_then(|light| lights.get(light))
            .map(|light| (light.record.colour, light.record.intensity));
        flares.try_reserve(1).map_err(io::Error::other)?;
        flares.push(SceneLensFlare {
            owner: owner.to_owned(),
            tree_offset,
            node_index: index,
            position: [world[0][3], world[1][3], world[2][3]],
            parent_light,
            parent,
            definition: std::sync::Arc::new(definition),
            streaks: None,
            coverage: None,
            actor_slot: None,
        });
    }
    Ok(flares)
}

fn has_lens_flare(tree: &lycoris_formats::ssf::Tree<'_>) -> bool {
    tree.nodes
        .iter()
        .any(|node| node.node_type() == lycoris_formats::lens_flare::NODE_LENS_FLARE)
}

/// The FSS node type of a hemisphere light.
pub const NODE_HEMISPHERE: u8 = 0x21;

fn has_hemisphere(tree: &lycoris_formats::ssf::Tree<'_>) -> bool {
    tree.nodes
        .iter()
        .any(|node| node.node_type() == NODE_HEMISPHERE)
}

/// What a tree's hemisphere node leaves in the light manager.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HemisphereNode {
    /// The node's world +y column, which is the light's direction.
    pub direction: [f32; 3],
    /// Set by a node whose payload's first byte is nonzero; a later node never
    /// clears it.
    pub enabled: bool,
    /// Sky colour from payload +0x04..+0x0C, ground colour from +0x10..+0x18.
    pub colours: lycoris_render::lighting::HemisphereColours,
}

/// The tree's hemisphere nodes in node order, each overwriting the direction
/// and colours the one before left.
fn tree_hemisphere(
    tree: &lycoris_formats::ssf::Tree<'_>,
    segments: &[Segment<'_>],
    worlds: &[Option<lycoris_assets::transform::NodeMatrices>],
    mut installed: Option<HemisphereNode>,
) -> io::Result<Option<HemisphereNode>> {
    for (index, node) in tree.nodes.iter().enumerate() {
        if node.node_type() != NODE_HEMISPHERE {
            continue;
        }
        // A node without its data block makes nothing; the payload is the
        // segment's.
        let Some(target) = node.referenced_segment(segments)? else {
            continue;
        };
        let payload = segments
            .get(target)
            .and_then(|segment| segment.data.get(16..0x2C))
            .ok_or_else(|| io::Error::other("hemisphere segment outside its package"))?;
        let float = |offset: usize| {
            f32::from_le_bytes([
                payload[offset],
                payload[offset + 1],
                payload[offset + 2],
                payload[offset + 3],
            ])
        };
        let world = worlds
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(|| io::Error::other("hemisphere node pose unresolved"))?
            .world;
        installed = Some(HemisphereNode {
            direction: [world[0][1], world[1][1], world[2][1]],
            enabled: installed.is_some_and(|node| node.enabled) || payload[0] != 0,
            colours: lycoris_render::lighting::HemisphereColours {
                sky_370: [float(4), float(8), float(0xC)],
                ground_380: [float(0x10), float(0x14), float(0x18)],
            },
        });
    }
    Ok(installed)
}

#[derive(Debug, Clone)]
pub struct LightBindings {
    /// VFS addresses the bindings were read from, for the capture report.
    pub source: String,
    pub lights: Vec<SceneLight>,
    /// `lights::prepare_object`'s manager list, parallel to [`Self::lights`].
    pub prepared: Vec<lycoris_assets::lights::PreparedLight>,
    /// `lighting::assemble`'s manager list, parallel to the same.
    pub shading: Vec<lycoris_render::lighting::ShadingLight>,

    pub ambient: [f32; 4],
    /// Where [`Self::ambient`] came from. `Constructed` is the untouched
    /// binding; the capture report reads this rather than guessing from the
    /// value, because a decoded seed of RGB zero and the constructor's own zero
    /// are different facts.
    pub ambient_source: lycoris_render::ambient::AmbientSource,
    /// The hemisphere row: the trees' enabled hemisphere node, its coefficient
    /// from [`Self::hemisphere_node`].
    pub hemisphere: Option<lycoris_render::lighting::Hemisphere>,
    /// The last hemisphere node installed from these trees.
    pub hemisphere_node: Option<HemisphereNode>,

    pub renderer_580: [f32; 4],
    /// The light manager's global colour rate. One likewise.
    pub manager_340: [f32; 4],

    pub limit_alpha: bool,
    pub max_manager_lights: usize,

    pub camera_colour_rate: [f32; 3],

    pub live: Option<lycoris_render::lighting::LiveLightRates>,
    /// The trees' lens-flare nodes, in tree and node order.
    pub lens_flares: Vec<SceneLensFlare>,
    /// The picture these bindings were prepared for, set by the picture
    /// worker; the lens flare pass seeds and reports coverage through it.
    pub lens_flare_picture: Option<std::sync::Arc<LensFlarePicture>>,
}

/// The picture a lens flare pass is preparing: its host epoch and tick, the
/// map tree's owner name, and where the pass reports its flare coverage rows
/// for a `.lycostate` capture.
#[derive(Debug, Clone)]
pub struct LensFlarePicture {
    pub epoch: u64,
    pub tick: u64,
    /// [`LightBindings::source`] of the map, the owner of its tree's flares.
    pub map_owner: String,
    pub report: Option<crate::simulation_worker::LensFlareCoverageSender>,
}

/// What one object's shading resolved to.
pub struct ObjectLightState {
    pub state: lycoris_render::lighting::LightState,
    /// Rows `lights::prepare_object` accepted for this object.
    pub rows: Vec<lycoris_assets::lights::SelectedLight>,
}

pub(crate) fn package_scale_flag_mode(
    segments: &[lycoris_formats::chain::Segment<'_>],
    policy: lycoris_render::map_scene::ScaleFlagPolicy,
) -> io::Result<lycoris_assets::transform::ScaleFlagMode> {
    match policy {
        lycoris_render::map_scene::ScaleFlagPolicy::ForceInherit => {
            Ok(lycoris_assets::transform::ScaleFlagMode::ForceInherit)
        }
        lycoris_render::map_scene::ScaleFlagPolicy::Archive => {
            lycoris_render::map_scene::package_scale_flag_mode(
                segments,
                &lycoris_render::map_scene::MapSceneLimits::default(),
            )
        }
    }
}

impl LightBindings {
    /// Bind every authored TGIL light in the given packages, in FSS order.
    ///
    /// `label` names the addresses for the report. Returns `None` when the
    /// packages carry no light node at all, which is the honest answer for a
    /// character package: it has no light state of its own.
    pub fn from_packages(label: &str, packages: &[&[u8]]) -> io::Result<Option<Self>> {
        Self::from_packages_with_policy(
            label,
            packages,
            lycoris_render::map_scene::ScaleFlagPolicy::Archive,
        )
    }

    pub fn from_packages_with_policy(
        label: &str,
        packages: &[&[u8]],
        policy: lycoris_render::map_scene::ScaleFlagPolicy,
    ) -> io::Result<Option<Self>> {
        let mut lights: Vec<SceneLight> = Vec::new();
        let mut lens_flares: Vec<SceneLensFlare> = Vec::new();
        let mut hemisphere = None;
        for package in packages {
            let segments = lycoris_formats::chain::segments(package, 65536)?;
            let scale_flags = package_scale_flag_mode(&segments, policy)?;
            for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
                let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
                let bound = lycoris_assets::lights::bind(&tree, &segments, 65536)?;
                if bound.is_empty() && !has_lens_flare(&tree) && !has_hemisphere(&tree) {
                    continue;
                }
                let first_light = lights.len();
                let worlds = lycoris_assets::lights::evaluate_tree(
                    &tree,
                    &segments,
                    lycoris_assets::transform::NodeMatrices {
                        base: IDENTITY,
                        world: IDENTITY,
                    },
                    scale_flags,
                    65536,
                )?;
                for light in &bound {
                    let world = worlds
                        .get(light.node_index)
                        .copied()
                        .flatten()
                        .ok_or_else(|| io::Error::other("authored light pose unresolved"))?
                        .world;
                    lights.try_reserve(1).map_err(io::Error::other)?;
                    lights.push(SceneLight {
                        name: light.name.map(|raw| {
                            String::from_utf8_lossy(raw)
                                .trim_end_matches('\0')
                                .to_owned()
                        }),
                        node_index: light.node_index,
                        record: light.record,
                        base: lycoris_assets::lights::BaseParameters::from_world(&world)?,
                    });
                }
                lens_flares.extend(tree_lens_flares(
                    label,
                    &tree,
                    &segments,
                    segment.offset,
                    &worlds,
                    &bound,
                    first_light,
                    &lights,
                )?);
                hemisphere = tree_hemisphere(&tree, &segments, &worlds, hemisphere)?;
            }
        }
        if lights.is_empty() && lens_flares.is_empty() && hemisphere.is_none() {
            return Ok(None);
        }
        let mut bindings = Self::new(label.to_owned(), lights)?;
        bindings.lens_flares = lens_flares;
        bindings.install_hemisphere(hemisphere);
        Ok(Some(bindings))
    }

    pub fn light_node_count(package: &[u8]) -> io::Result<usize> {
        let segments = lycoris_formats::chain::segments(package, 65536)?;
        let mut count = 0;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            count += lycoris_assets::lights::bind(&tree, &segments, 65536)?.len();
            count += tree
                .nodes
                .iter()
                .filter(|node| node.node_type() == lycoris_formats::lens_flare::NODE_LENS_FLARE)
                .count();
        }
        Ok(count)
    }

    #[must_use]
    pub fn empty(source: String) -> Self {
        Self {
            source,
            lights: Vec::new(),
            prepared: Vec::new(),
            shading: Vec::new(),
            ambient: lycoris_render::ambient::CONSTRUCTED,
            ambient_source: lycoris_render::ambient::AmbientSource::Constructed,
            hemisphere: None,
            hemisphere_node: None,
            renderer_580: [1.0; 4],
            manager_340: [1.0; 4],
            limit_alpha: false,
            max_manager_lights: 65536,
            camera_colour_rate: [1.0; 3],
            live: None,
            lens_flares: Vec::new(),
            lens_flare_picture: None,
        }
    }

    /// Install a hemisphere node: an enabled node selects its row, whose colour
    /// is the node's hemisphere coefficient.
    pub fn install_hemisphere(&mut self, node: Option<HemisphereNode>) {
        self.hemisphere_node = node;
        self.hemisphere =
            node.filter(|node| node.enabled)
                .map(|node| lycoris_render::lighting::Hemisphere {
                    direction: node.direction,
                    colour: node.colours.coefficients().1,
                });
    }

    /// Stored value types 332/333 and 334/335 replace the sky and ground
    /// colours, each recomputing the coefficients. Only an enabled node reads
    /// them, so a tree without a hemisphere node shows nothing of the store.
    pub fn store_hemisphere(&mut self, stored: [Option<[f32; 3]>; 2]) {
        let Some(mut node) = self.hemisphere_node else {
            return;
        };
        if let Some(sky) = stored[0] {
            node.colours.sky_370 = sky;
        }
        if let Some(ground) = stored[1] {
            node.colours.ground_380 = ground;
        }
        self.install_hemisphere(Some(node));
    }

    /// The ambient the shading takes while a hemisphere node is enabled: the
    /// hemisphere ambient in place of the manager's. Only x..z are replaced and
    /// no shading lane reads w, so `manager_310`'s w stands.
    #[must_use]
    pub fn hemisphere_390(&self, manager_310: [f32; 4]) -> Option<[f32; 4]> {
        self.hemisphere?;
        let (ambient, _) = self.hemisphere_node?.colours.coefficients();
        Some([ambient[0], ambient[1], ambient[2], manager_310[3]])
    }

    pub fn extend_from_tree(
        &mut self,
        owner: &str,
        package: &[u8],
        root: lycoris_assets::transform::NodeMatrices,
        drives: &[lycoris_render::lighting::TreeLightDrive],
    ) -> io::Result<Vec<(String, String)>> {
        self.extend_from_tree_posed(owner, package, root, drives, None)
    }

    /// Append actor light rows using their current posed hierarchy.
    pub fn extend_from_tree_posed(
        &mut self,
        owner: &str,
        package: &[u8],
        root: lycoris_assets::transform::NodeMatrices,
        drives: &[lycoris_render::lighting::TreeLightDrive],
        pose: Option<&lycoris_render::pose::ScenePose>,
    ) -> io::Result<Vec<(String, String)>> {
        let mut notes = Vec::new();
        let segments = lycoris_formats::chain::segments(package, 65536)?;
        let scale_flags = package_scale_flag_mode(
            &segments,
            lycoris_render::map_scene::ScaleFlagPolicy::Archive,
        )?;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            let bound = lycoris_assets::lights::bind(&tree, &segments, 65536)?;
            if bound.is_empty() && !has_lens_flare(&tree) {
                continue;
            }
            let first_light = self.lights.len();
            let pose = pose.filter(|pose| pose.applies_to(segment.offset));
            let worlds = lycoris_assets::lights::evaluate_tree_with(
                &tree,
                &segments,
                root,
                scale_flags,
                65536,
                |index, local| {
                    pose.map_or((local, None), |pose| {
                        let node = pose.node(index);
                        (node.local_transform(local), node.target_roll)
                    })
                },
            )?;
            for light in &bound {
                let world = worlds
                    .get(light.node_index)
                    .copied()
                    .flatten()
                    .ok_or_else(|| io::Error::other("tree light pose unresolved"))?
                    .world;
                let base = lycoris_assets::lights::BaseParameters::from_world(&world)?;
                let name = light.name.map(|raw| {
                    String::from_utf8_lossy(raw)
                        .trim_end_matches('\0')
                        .to_owned()
                });
                let drive = name
                    .as_deref()
                    .and_then(|name| drives.iter().find(|drive| drive.name == name));
                let mut record = light.record;
                if let Some(drive) = drive {
                    if let Some(intensity) = drive.intensity {
                        record.intensity = intensity;
                    }
                    for (lane, value) in record.colour.iter_mut().zip(drive.colour) {
                        if let Some(value) = value {
                            *lane = value;
                        }
                    }
                }
                let prepared =
                    lycoris_assets::lights::PreparedLight::from_loaded_record(&record, base)?;
                let mut shading =
                    lycoris_render::lighting::ShadingLight::from_record(&record, base);

                shading.colour =
                    std::array::from_fn(|lane| record.colour[lane] * self.camera_colour_rate[lane]);
                if !shading.colour.iter().all(|value| value.is_finite()) {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "nonfinite tree light colour",
                    ));
                }
                notes.try_reserve(1).map_err(io::Error::other)?;
                notes.push((
                    format!(
                        "{owner}|{}|{}|{}|{:#x}",
                        light.node_index,
                        name.as_deref().unwrap_or("<unnamed>"),
                        record.kind,
                        record.group_mask,
                    ),
                    format!(
                        "lighting: {owner} light node {} ({}) joins the manager list \u{2014} kind \
                         {}, group mask {:#x}, intensity {} (authored {}), colour {:?}, position \
                         {:?}, direction {:?}, active {}",
                        light.node_index,
                        name.as_deref().unwrap_or("<unnamed>"),
                        record.kind,
                        record.group_mask,
                        record.intensity,
                        light.record.intensity,
                        record.colour,
                        [base.position[0], base.position[1], base.position[2]],
                        [base.direction[0], base.direction[1], base.direction[2]],
                        prepared.eligibility.active,
                    ),
                ));
                self.lights.try_reserve(1).map_err(io::Error::other)?;
                self.prepared.try_reserve(1).map_err(io::Error::other)?;
                self.shading.try_reserve(1).map_err(io::Error::other)?;
                self.lights.push(SceneLight {
                    name,
                    node_index: light.node_index,
                    record,
                    base,
                });
                self.prepared.push(prepared);
                self.shading.push(shading);
            }
            let flares = tree_lens_flares(
                owner,
                &tree,
                &segments,
                segment.offset,
                &worlds,
                &bound,
                first_light,
                &self.lights,
            )?;
            for flare in &flares {
                notes.try_reserve(1).map_err(io::Error::other)?;
                notes.push((
                    format!("{owner}|lens flare|{}", flare.node_index),
                    format!(
                        "lighting: {owner} lens flare node {} at {:?}, parent light {:?}, {} \
                         elements",
                        flare.node_index,
                        flare.position,
                        flare.parent_light,
                        flare.definition.elements.len(),
                    ),
                ));
            }
            self.lens_flares
                .try_reserve(flares.len())
                .map_err(io::Error::other)?;
            self.lens_flares.extend(flares);
        }
        Ok(notes)
    }

    /// Build the manager lists once, so a per-object `prepare_object` walk
    /// never re-parses a record.
    pub fn new(source: String, lights: Vec<SceneLight>) -> io::Result<Self> {
        let mut prepared = Vec::new();
        let mut shading = Vec::new();
        prepared
            .try_reserve_exact(lights.len())
            .map_err(io::Error::other)?;
        shading
            .try_reserve_exact(lights.len())
            .map_err(io::Error::other)?;
        for light in &lights {
            prepared.push(lycoris_assets::lights::PreparedLight::from_loaded_record(
                &light.record,
                light.base,
            )?);
            shading.push(lycoris_render::lighting::ShadingLight::from_record(
                &light.record,
                light.base,
            ));
        }
        Ok(Self {
            source,
            lights,
            prepared,
            shading,

            ambient: lycoris_render::ambient::CONSTRUCTED,
            ambient_source: lycoris_render::ambient::AmbientSource::Constructed,
            hemisphere: None,
            hemisphere_node: None,
            renderer_580: [1.0; 4],
            manager_340: [1.0; 4],
            limit_alpha: false,
            max_manager_lights: 65536,
            camera_colour_rate: [1.0; 3],
            live: None,
            lens_flares: Vec::new(),
            lens_flare_picture: None,
        })
    }

    /// Hand each of `owner`'s lens flares the streak layouts the engine's
    /// tree-building state drew for the same tree node, and any coverage
    /// state a loaded state restored for it.
    pub fn attach_lens_flare_streaks(
        &mut self,
        owner: &str,
        rows: &[lycoris_engine::lens_flare::LensFlarePresentation],
    ) {
        for flare in self
            .lens_flares
            .iter_mut()
            .filter(|flare| flare.owner == owner)
        {
            let row = rows.iter().find(|row| {
                row.id.tree_offset == flare.tree_offset && row.id.node == flare.node_index
            });
            flare.streaks = row.map(|row| std::sync::Arc::clone(&row.streaks));
            flare.coverage = row.and_then(|row| row.coverage);
        }
    }

    /// [`Self::attach_lens_flare_streaks`] for a character's model tree,
    /// which also names the slot its coverage rows are keyed by.
    pub fn attach_actor_lens_flares(
        &mut self,
        owner: &str,
        slot: u16,
        rows: &[lycoris_engine::lens_flare::LensFlarePresentation],
    ) {
        self.attach_lens_flare_streaks(owner, rows);
        for flare in self
            .lens_flares
            .iter_mut()
            .filter(|flare| flare.owner == owner)
        {
            flare.actor_slot = Some(slot);
        }
    }

    /// This tick's lens flares as the pass draws them: a flare takes the
    /// parent light's colour and intensity when the parent is a light.
    /// A flare with an element whose layout never arrived is left out.
    #[must_use]
    pub fn lens_flare_sources(&self) -> Vec<LensFlareSource> {
        self.lens_flares
            .iter()
            .filter_map(|flare| {
                let elements = flare.definition.elements.len();
                let streaks = match &flare.streaks {
                    Some(streaks) if streaks.len() == elements => std::sync::Arc::clone(streaks),
                    _ if flare.definition.elements.iter().any(|element| {
                        matches!(element.shape, lycoris_formats::lens_flare::Shape::Flare(_))
                    }) =>
                    {
                        return None;
                    }
                    _ => vec![None; elements].into(),
                };
                let (colour, intensity) = match flare.parent {
                    Some((colour, intensity)) => {
                        (lycoris_render::lens_flare::light_colour(colour), intensity)
                    }
                    None => (flare.definition.colour, flare.definition.intensity),
                };
                Some(LensFlareSource {
                    key: (flare.owner.clone(), flare.tree_offset, flare.node_index),
                    light: lycoris_render::lens_flare::FlareLight {
                        position: flare.position,
                        colour,
                        intensity,
                    },
                    flare: lycoris_engine::lens_flare::LensFlarePresentation {
                        id: lycoris_engine::animation_colour::ColourObjectId {
                            tree_offset: flare.tree_offset,
                            node: flare.node_index,
                        },
                        definition: std::sync::Arc::clone(&flare.definition),
                        streaks,
                        coverage: flare.coverage,
                    },
                    actor_slot: flare.actor_slot,
                    picture: self.lens_flare_picture.clone(),
                })
            })
            .collect()
    }

    #[must_use]
    pub fn shading_digest(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut hash = OFFSET;
        let mut fold = |value: u64| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(PRIME);
            }
        };
        for lane in self.ambient {
            fold(u64::from(lane.to_bits()));
        }
        for lane in self.renderer_580.iter().chain(&self.manager_340) {
            fold(u64::from(lane.to_bits()));
        }
        for lane in self.camera_colour_rate {
            fold(u64::from(lane.to_bits()));
        }
        fold(u64::from(self.limit_alpha));
        fold(self.max_manager_lights as u64);
        for (prepared, shading) in self.prepared.iter().zip(&self.shading) {
            for lane in prepared
                .base
                .position
                .iter()
                .chain(&prepared.base.direction)
            {
                fold(u64::from(lane.to_bits()));
            }
            fold(u64::from(prepared.intensity.to_bits()));
            fold(u64::from(prepared.eligibility.active));
            for lane in shading.colour {
                fold(u64::from(lane.to_bits()));
            }
        }
        hash
    }

    /// Reseed every light's shadow flag from its TGIL record, then replay the
    /// event's light-shadow enable writes in order (`background.rs`).
    pub fn apply_light_shadows(
        &mut self,
        requests: &[lycoris_engine::background::LightShadowRequest],
    ) {
        for (light, prepared) in self.lights.iter().zip(&mut self.prepared) {
            prepared.casts_shadow = light.record.casts_shadow != 0;
        }
        for request in requests {
            request.apply(
                self.lights
                    .iter()
                    .zip(&mut self.prepared)
                    .map(|(light, prepared)| {
                        (
                            light.name.as_deref().unwrap_or("").as_bytes(),
                            &mut prepared.casts_shadow,
                        )
                    }),
            );
        }
    }

    pub fn apply_map_pose(&mut self, pose: &lycoris_render::map_pose::MapPose) -> io::Result<()> {
        for (index, light) in self.lights.iter_mut().enumerate() {
            if !pose
                .light_nodes
                .iter()
                .any(|(node, name)| *node == light.node_index && *name == light.name)
            {
                continue;
            }
            let matrix = pose
                .matrices
                .get(light.node_index)
                .and_then(Option::as_ref)
                .ok_or_else(|| io::Error::other("animated light matrix unresolved"))?;
            let base = lycoris_assets::lights::BaseParameters::from_world(&matrix.world)?;
            light.base = base;
            self.prepared
                .get_mut(index)
                .ok_or_else(|| io::Error::other("light manager row"))?
                .base = base;
            let shading = self
                .shading
                .get_mut(index)
                .ok_or_else(|| io::Error::other("light shading row"))?;
            shading.world_position = std::array::from_fn(|lane| base.position[lane]);
            shading.cached_direction = std::array::from_fn(|lane| base.direction[lane]);
        }
        for flare in &mut self.lens_flares {
            if let Some(matrix) = pose.matrices.get(flare.node_index).and_then(Option::as_ref) {
                let world = matrix.world;
                flare.position = [world[0][3], world[1][3], world[2][3]];
            }
        }
        Ok(())
    }

    pub fn apply_live_light_rates(
        &mut self,
        rates: lycoris_render::lighting::LiveLightRates,
    ) -> io::Result<Vec<String>> {
        let mut notes = Vec::new();
        for (index, light) in self.lights.iter().enumerate() {
            let Some(name) = light.name.as_deref() else {
                continue;
            };
            let Some(row) = rates.find(name) else {
                continue;
            };
            let prepared = self
                .prepared
                .get_mut(index)
                .ok_or_else(|| io::Error::other("live light row outside the manager list"))?;
            if let Some(intensity) = row.intensity {
                if !intensity.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!("nonfinite live intensity for light {name}"),
                    ));
                }
                if intensity.to_bits() != prepared.intensity.to_bits() {
                    notes.try_reserve(1).map_err(io::Error::other)?;
                    notes.push(format!(
                        "lighting: {name} intensity {} -> {intensity} from its {} channel at frame {} (authored seed {})",
                        prepared.intensity,
                        row.clock.name(),
                        row.frame,
                        light.record.intensity,
                    ));
                }
                prepared.intensity = intensity;

                prepared.eligibility.active = intensity.abs() >= f32::from_bits(0x38d1_b717);
                for flare in &mut self.lens_flares {
                    if flare.parent_light == Some(index)
                        && let Some(parent) = flare.parent.as_mut()
                    {
                        parent.1 = intensity;
                    }
                }
            }
            let shading = self
                .shading
                .get_mut(index)
                .ok_or_else(|| io::Error::other("live light row outside the shading list"))?;
            let mut authored = row.colour.unwrap_or(light.record.colour);

            for (lane, value) in authored.iter_mut().zip(row.colour_lanes) {
                if let Some(value) = value {
                    *lane = value;
                }
            }
            for flare in &mut self.lens_flares {
                if flare.parent_light == Some(index)
                    && let Some(parent) = flare.parent.as_mut()
                {
                    parent.0 = authored;
                }
            }
            let modulated: [f32; 3] =
                std::array::from_fn(|lane| authored[lane] * self.camera_colour_rate[lane]);
            if !modulated.iter().all(|value| value.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("nonfinite live colour for light {name}"),
                ));
            }
            if modulated.map(f32::to_bits) != shading.colour.map(f32::to_bits) {
                notes.try_reserve(1).map_err(io::Error::other)?;
                notes.push(format!(
                    "lighting: {name} colour {:?} -> {modulated:?} at frame {}",
                    shading.colour, row.frame,
                ));
            }
            shading.colour = modulated;
        }
        for refusal in rates.refusals() {
            notes.try_reserve(1).map_err(io::Error::other)?;
            notes.push(format!(
                "lighting: live light channel refused 窶・{refusal}"
            ));
        }
        self.live = Some(rates);
        Ok(notes)
    }

    pub fn object_state(&self, mask: u32, position: [f32; 3]) -> io::Result<ObjectLightState> {
        self.object_state_with_rate(mask, position, self.renderer_580)
    }

    pub fn object_state_with_rate(
        &self,
        mask: u32,
        position: [f32; 3],
        renderer_580: [f32; 4],
    ) -> io::Result<ObjectLightState> {
        self.object_state_with_persistence(mask, position, renderer_580, false, None)
    }

    /// The product's alpha is capped before the LIGHTSTATE is published. The
    /// node flag is independent of mesh colour.
    pub fn object_state_with_persistence(
        &self,
        mask: u32,
        position: [f32; 3],
        renderer_580: [f32; 4],
        alpha_cap_enabled: bool,
        flags_59d: Option<u8>,
    ) -> io::Result<ObjectLightState> {
        let rows = lycoris_assets::lights::prepare_object(
            &self.prepared,
            mask,
            position,
            self.hemisphere.is_some(),
            self.max_manager_lights,
        )?;
        let mut base_colour =
            lycoris_render::lighting::base_colour(renderer_580, self.manager_340)?;
        base_colour[3] = lycoris_engine::world::global_visual::persistence::prepare_alpha(
            alpha_cap_enabled,
            flags_59d,
            base_colour[3],
        );
        let state = lycoris_render::lighting::assemble(&lycoris_render::lighting::ObjectShading {
            lights: &self.shading,
            rows: &rows,
            manager: lycoris_render::lighting::ManagerShading {
                ambient: self.ambient,
                hemisphere: self.hemisphere,
            },
            position,
            base_colour,
            limit_alpha: self.limit_alpha,
        })?;
        Ok(ObjectLightState { state, rows })
    }

    /// The shadow-selection candidates one object's accepted rows produce.
    /// `shadow_world_y` is the shadow object's own height, which the above-light
    /// gate compares against.
    pub fn shadow_candidates(
        &self,
        rows: &[lycoris_assets::lights::SelectedLight],
    ) -> io::Result<Vec<lycoris_assets::shadow::CandidateLight>> {
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(rows.len())
            .map_err(io::Error::other)?;
        for row in rows {
            let light = self
                .prepared
                .get(row.index)
                .ok_or_else(|| io::Error::other("shadow row outside the manager light list"))?;
            candidates.push(lycoris_assets::shadow::CandidateLight {
                casts_shadow: light.casts_shadow,
                require_above: light.require_above,
                world_y: light.base.position[1],
                weight: row.shadow_weight,
            });
        }
        Ok(candidates)
    }

    /// The projection light one accepted row supplies: cached `+Y` for a
    /// directional light, cached position for a point or spot.
    pub fn shadow_light(
        &self,
        row: &lycoris_assets::lights::SelectedLight,
    ) -> io::Result<lycoris_assets::shadow::Light> {
        let light = self
            .prepared
            .get(row.index)
            .ok_or_else(|| io::Error::other("shadow row outside the manager light list"))?;
        light.base.shadow_light(light.kind)
    }

    /// One line naming what shades this scene, for the capture report.
    pub fn summary(&self) -> String {
        let names: Vec<String> = self
            .lights
            .iter()
            .map(|light| {
                format!(
                    "{}@{}",
                    light.name.as_deref().unwrap_or("unnamed"),
                    light.node_index
                )
            })
            .collect();
        format!(
            "{} authored lights from {} [{}] (ambient {:?} {}, hemisphere {}, base colour {:?}, \
             live rate {})",
            self.lights.len(),
            self.source,
            names.join(", "),
            self.ambient,
            self.ambient_source.name(),
            self.hemisphere.is_some(),
            self.renderer_580,
            self.live.as_ref().map_or_else(
                || "not sampled: every light keeps CreateTree's authored +0x22C".to_owned(),
                lycoris_render::lighting::LiveLightRates::summary
            ),
        )
    }
}

/// The GS byte that is 1.0 for a MODULATE multiply and for the ALPHA `C` term.
pub const COLOUR_ONE: f32 = 128.0;
/// The per-vertex clamp `255/128`, written in GS bytes so the scale it is
/// expressed against is visible: `1.9921875 * 128 = 255`.
pub const VERTEX_COLOUR_CLAMP: f32 = COLOUR_ONE * (255.0 / 128.0);

#[cfg(test)]
#[path = "../tests/unit/materials/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/materials/helpers.rs");
