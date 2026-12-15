//! One ordered shadow colour batch. Source and output must be distinct,
//! equally sized Rgba8Unorm 4xMSAA textures; receiver depth is kept.
//!
//! This module also holds [`prepare_scene_shadows`], the caller side of
//! `shadow::prepare_shadow_submissions`: for each caster the scene kept it
//! runs the manager walk, the selection-with-cap, the per-survivor colour rate
//! and the closed-volume extrusion, in the engine's order (the cap applies
//! before rejection).
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
#[path = "shadow_projected.rs"]
mod projected;
use projected::prepare_projected_shadow;

/// `CounterSetup` as a scene shadow pass declares it: no destination alpha
/// test, and `LYCORIS_SHADOW_PRIME = draw` primes seven. The offscreen
/// `--map-scene` path states the same pair, so the game's draw target and the
/// 1280x720 capture prime the
/// counter identically and only the sample count differs.
pub const SCENE_COUNTER_SETUP: lycoris_assets::shadow::CounterSetup =
    lycoris_assets::shadow::CounterSetup {
        destination_alpha_test: false,
        prime_seven: true,
    };

pub struct SceneBatch<'a> {
    pub volumes: &'a [&'a crate::shadow_volume::VolumeSubmission],
    pub rgb: [u8; 3],
    pub alpha: u8,
    pub setup: lycoris_assets::shadow::CounterSetup,
    pub phase: ShadowPhase,
}

/// What a shadow phase emits: a child phase writes only the alpha counter,
/// while its primary also emits the colour resolve and restores its own FBA_1
/// bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowPhase {
    pub resolve_colour: bool,
    pub framebuffer_alpha_msb: bool,
}
impl ShadowPhase {
    /// Explicit non-FBA colour phase for independent counter research inputs.
    pub const COLOUR: Self = Self {
        resolve_colour: true,
        framebuffer_alpha_msb: false,
    };
}

// ---------------------------------------------------------------------------
// The pass's measurement switch
// ---------------------------------------------------------------------------

/// Which of a batch's three components `LYCORIS_SHADOW_ABLATE` leaves out.
///
/// The default `egui_wgpu` configuration requests no device features, so `TIMESTAMP_QUERY` is
/// unavailable and a batch's GPU cost cannot be read off a query set. It is
/// taken by difference instead: run the same workload with one component
/// removed and subtract. Partial modes do not draw the finished picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ablation {
    /// Every component: the pass as it is.
    #[default]
    Full,

    Nothing,
    /// The clears and the copy only: no counter draw and no resolve.
    CopyOnly,
    /// The clears, the copy and the counter draws; no resolve.
    Counter,
    /// The counter draws and the resolve, with no copy.
    NoCopy,
}

impl Ablation {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            v if v.eq_ignore_ascii_case("full") => Self::Full,
            v if v.eq_ignore_ascii_case("none") => Self::Nothing,
            v if v.eq_ignore_ascii_case("copy") => Self::CopyOnly,
            v if v.eq_ignore_ascii_case("counter") => Self::Counter,
            v if v.eq_ignore_ascii_case("no-copy") => Self::NoCopy,
            _ => return None,
        })
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Nothing => "none",
            Self::CopyOnly => "copy",
            Self::Counter => "counter",
            Self::NoCopy => "no-copy",
        }
    }
}

/// The shadow pass's measurement switches, read once.
///
/// Like [`shadows_suppressed`], these let a before/after pair come out of one
/// build. `LYCORIS_SHADOW_PROBE` selects two independent alternatives:
/// `legacy-copy`, a whole-target clear and copy per batch instead of the carry
/// rectangle (a cost change only, the picture is the same), and `legacy-keys`,
/// one kept volume buffer per `(caster, light)` pair instead of one per
/// prepared draw (which changes the picture wherever a plan repeats a pair).
/// `legacy` selects both, `full` neither, and the tokens combine with commas.
/// `LYCORIS_SHADOW_ABLATE` then removes one component of whatever is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// Copy the whole target in every batch.
    pub legacy_copy: bool,
    /// Key kept volumes by `(caster, light)` alone.
    pub legacy_keys: bool,
    /// Give a volume that crosses the camera plane the whole target as its
    /// counter scissor instead of bounding the
    /// near-clipped triangles. A cost switch only: the near-clipped rectangle
    /// still contains every sample the counter draw can touch, so the picture
    /// is the same and `shadow_stencil::check_near_clipped_bounds` says so on
    /// the device.
    pub legacy_bounds: bool,

    pub legacy_depth: bool,
    /// Keep a volume whose projected extent has no area: keep and upload its
    /// vertices, leave it in its batch, and encode a batch that holds nothing
    /// else. A cost switch only — such a volume covers no sample, so
    /// `ShadowVolume::draw_batch` refused its draw either way.
    pub legacy_empty: bool,
    pub ablation: Ablation,
}

impl Probe {
    /// Whether this configuration draws a finished picture. Only an unablated
    /// one does; a `legacy` selection draws the alternative's finished picture,
    /// which makes it a comparison rather than a reduction.
    #[must_use]
    pub fn draws_the_picture(self) -> bool {
        self.ablation == Ablation::Full
    }

    /// Whether this configuration draws the current picture. `legacy-depth`
    /// draws the `LessEqual` one instead, which makes it a comparison.
    #[must_use]
    pub fn draws_the_current_picture(self) -> bool {
        self.draws_the_picture() && !self.legacy_depth
    }

    #[must_use]
    pub fn name(self) -> String {
        format!(
            "{}+{}+{}+{}+{}+{}",
            if self.legacy_copy {
                "legacy-copy"
            } else {
                "carried-copy"
            },
            if self.legacy_keys {
                "legacy-keys"
            } else {
                "per-draw-keys"
            },
            if self.legacy_bounds {
                "legacy-bounds"
            } else {
                "near-clipped-bounds"
            },
            if self.legacy_depth {
                "legacy-depth"
            } else {
                "strict-depth"
            },
            if self.legacy_empty {
                "legacy-empty"
            } else {
                "dropped-empty"
            },
            self.ablation.name()
        )
    }

    /// One `LYCORIS_SHADOW_PROBE` token. `None` names a token this does not
    /// accept, which the caller reports rather than treating as a selection.
    fn with_token(mut self, token: &str) -> Option<Self> {
        match token.trim() {
            // An empty or whitespace token is an unset variable, not a typo.
            "" => {}
            value if value.eq_ignore_ascii_case("full") => {}
            value if value.eq_ignore_ascii_case("legacy") => {
                self.legacy_copy = true;
                self.legacy_keys = true;
                self.legacy_bounds = true;
                self.legacy_depth = true;
                self.legacy_empty = true;
            }
            value if value.eq_ignore_ascii_case("legacy-copy") => self.legacy_copy = true,
            value if value.eq_ignore_ascii_case("legacy-keys") => self.legacy_keys = true,
            value if value.eq_ignore_ascii_case("legacy-bounds") => self.legacy_bounds = true,
            value if value.eq_ignore_ascii_case("legacy-depth") => self.legacy_depth = true,
            value if value.eq_ignore_ascii_case("legacy-empty") => self.legacy_empty = true,
            _ => return None,
        }
        Some(self)
    }
}

/// `LYCORIS_SHADOW_PROBE` and `LYCORIS_SHADOW_ABLATE`, read once.
///
/// An unset or unrecognised value keeps the pass: a typo must not silently
/// select a reduction, so it is named on stderr instead.
#[must_use]
pub fn probe() -> Probe {
    static PROBE: std::sync::OnceLock<Probe> = std::sync::OnceLock::new();
    *PROBE.get_or_init(|| {
        let read = |name: &str| -> Option<String> {
            std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
        };
        let mut probe = Probe::default();
        if let Some(value) = read("LYCORIS_SHADOW_PROBE") {
            for token in value.split(',') {
                match probe.with_token(token) {
                    Some(next) => probe = next,
                    None => eprintln!(
                        "LYCORIS_SHADOW_PROBE token {token:?} is not one of                          full/legacy/legacy-copy/legacy-keys/legacy-bounds/legacy-depth/legacy-empty; it is                          ignored"
                    ),
                }
            }
        }
        if let Some(value) = read("LYCORIS_SHADOW_ABLATE").filter(|v| !v.trim().is_empty()) {
            match Ablation::parse(value.trim()) {
                Some(ablation) => probe.ablation = ablation,
                None => eprintln!(
                    "LYCORIS_SHADOW_ABLATE={value} is not one of                      full/none/copy/counter/no-copy; every component runs"
                ),
            }
        }
        if probe != Probe::default() {
            eprintln!(
                "LYCORIS_SHADOW_PROBE/ABLATE = {}: the shadow pass's measurement switch is set;                  this run does {}draw a finished picture and does {}draw the current one",
                probe.name(),
                if probe.draws_the_picture() { "" } else { "NOT " },
                if probe.draws_the_current_picture() {
                    ""
                } else {
                    "NOT "
                }
            );
        }
        probe
    })
}

/// Scene colour starts in slot zero. Each batch reads the previous slot and
/// writes the other; only the last batch resolves to the display texture.
///
/// At **one** sample there is nothing to resolve — a single-sample attachment
/// cannot carry a resolve target — so the last batch writes straight into
/// [`Self::resolved`] instead of into a slot. The two slots are still the
/// ping-pong pair every earlier batch alternates between, because a batch reads
/// the previous colour as a texture and must not also write it.
pub struct SceneTargets<'a> {
    /// Native camera rectangle. Volume clip rows may already include its
    /// letterbox transform; alpha sprites still need this actual GS scissor.
    pub scissor: Option<[u32; 4]>,
    /// Slots zero and one. The single fetched pass ([`draws_in_one_pass`])
    /// never touches slot one.
    pub colour: [&'a wgpu::TextureView; 2],
    pub resolved: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    /// Attachment size, so each volume's counter draw can be scissored to its
    /// own NDC extent. `None` draws every volume across the whole target.
    pub viewport: Option<[u32; 2]>,
    /// Sample count of `colour` and `depth`. It must be the count the colour
    /// and volume passes were built for; a disagreement is refused by name
    /// rather than left to a wgpu validation message.
    pub samples: u32,
    /// Source-colour bindings kept across frames, when the caller owns a stable
    /// pair of colour views. `None` mints one binding per batch, which is what
    /// a one-shot fixture with its own textures wants.
    pub bindings: Option<&'a mut SceneBindCache>,
    /// Copy the whole target in every batch instead of the carry rectangle,
    /// and publish every batch's counter alpha over the whole target instead
    /// of over the rectangle a settled earlier batch leaves out of date
    /// ([`Settled`]).
    ///
    /// The two must draw the same picture, which is why this is a caller's
    /// choice and not something [`encode`] reads out of the environment:
    /// `shadow_stencil::check_carried_copy` runs one scene both ways on the
    /// device and compares the readbacks, and `LYCORIS_SHADOW_PROBE=legacy-copy`
    /// is the same switch reaching a whole run.
    pub whole_target_copy: bool,
}

pub fn encode_scene(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    colour: &crate::shadow_resolve::ShadowResolve,
    volume: &crate::shadow_volume::ShadowVolume,
    targets: SceneTargets<'_>,
    batches: &[SceneBatch<'_>],
    max_batches: usize,
) -> std::io::Result<()> {
    encode_scene_slots(
        device,
        encoder,
        colour,
        volume,
        targets,
        batches,
        max_batches,
    )
    .map(|_| ())
}

/// Immutable source-colour bindings kept across frames.
///
/// [`crate::shadow_resolve::ShadowResolve::bind`] mints a uniform buffer and a
/// bind group per batch that differ only in the colour slot they read and the
/// batch's RGB and alpha, so one entry per (slot, colour) pair is kept instead.
/// The cache is only valid while `slot` still names the same texture view:
/// [`Self::for_views`] holds the two views it was filled for and clears the
/// cache when either changes.
#[derive(Default)]
pub struct SceneBindCache {
    views: Option<[wgpu::TextureView; 2]>,
    entries: Vec<(usize, [u8; 3], u8, bool, wgpu::BindGroup)>,
    /// The single pass's (RGB, alpha, FBA) bindings (`encode_scene_fetched`).
    fetched: Vec<([u8; 3], u8, bool, wgpu::BindGroup)>,
}

/// A kept render target may outlive many layouts and colour animations.
/// Bound the immutable (source slot, RGB, alpha) bindings independently of the
/// event length; in-flight passes keep their own wgpu handle references.
const MAX_SOURCE_BINDINGS: usize = 128;

impl SceneBindCache {
    /// Drop every entry unless `views` are the ones already cached.
    fn for_views(&mut self, views: [&wgpu::TextureView; 2]) {
        let same = self
            .views
            .as_ref()
            .is_some_and(|held| held[0] == *views[0] && held[1] == *views[1]);
        if !same {
            self.entries.clear();
            self.views = Some([views[0].clone(), views[1].clone()]);
        }
    }
}

/// One batch's source binding, from `cache` when it holds one.
fn source_binding(
    device: &wgpu::Device,
    colour: &crate::shadow_resolve::ShadowResolve,
    cache: Option<&mut SceneBindCache>,
    slot: usize,
    view: &wgpu::TextureView,
    rgb: [u8; 3],
    alpha: u8,
    framebuffer_alpha_msb: bool,
) -> std::io::Result<wgpu::BindGroup> {
    let Some(cache) = cache else {
        return colour.bind_fba(device, view, rgb, alpha, framebuffer_alpha_msb);
    };
    if let Some((_, _, _, _, binding)) =
        cache
            .entries
            .iter()
            .find(|(cached, colours, value, fba, _)| {
                *cached == slot
                    && *colours == rgb
                    && *value == alpha
                    && *fba == framebuffer_alpha_msb
            })
    {
        return Ok(binding.clone());
    }
    let binding = colour.bind_fba(device, view, rgb, alpha, framebuffer_alpha_msb)?;
    if cache.entries.len() >= MAX_SOURCE_BINDINGS {
        // FIFO eviction only drops the cache's handle. Bindings already
        // collected for this frame, or held by a submitted command buffer,
        // remain alive until their GPU use ends.
        cache.entries.remove(0);
    }
    cache
        .entries
        .try_reserve(1)
        .map_err(std::io::Error::other)?;
    cache
        .entries
        .push((slot, rgb, alpha, framebuffer_alpha_msb, binding.clone()));
    Ok(binding)
}

/// Whether [`encode_scene_slots`] draws every batch in the single fetched
/// pass, which never reads or writes colour slot one. A caller that gets
/// `true` may pass slot zero twice; the ping-pong pass refuses that.
#[must_use]
pub fn draws_in_one_pass(
    colour: &crate::shadow_resolve::ShadowResolve,
    viewport: Option<[u32; 2]>,
    whole_target_copy: bool,
) -> bool {
    // The measurement switches keep the ping-pong path they measure.
    colour.fetches() && viewport.is_some() && !whole_target_copy && probe() == Probe::default()
}

/// As [`encode_scene`], returning the colour slot the last batch wrote into so
/// the caller can keep drawing into it. With no batches the scene colour has
/// not moved and slot zero is still current.
pub fn encode_scene_slots(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    colour: &crate::shadow_resolve::ShadowResolve,
    volume: &crate::shadow_volume::ShadowVolume,
    targets: SceneTargets<'_>,
    batches: &[SceneBatch<'_>],
    max_batches: usize,
) -> std::io::Result<usize> {
    volume.reset_draw_stats();
    let SceneTargets {
        colour: slots,
        resolved,
        depth,
        viewport,
        samples,
        bindings: mut cache,
        whole_target_copy,
        scissor,
    } = targets;
    if batches.len() > max_batches {
        return Err(std::io::Error::other("scene shadow batch budget exceeded"));
    }
    if colour.samples() != samples || volume.samples() != samples {
        return Err(std::io::Error::other(format!(
            "shadow_pass_sample_count_mismatch: colour pass {}x, volume counter {}x, attachments {}x",
            colour.samples(),
            volume.samples(),
            samples
        )));
    }
    if let Some(cache) = cache.as_deref_mut() {
        cache.for_views(slots);
    }
    // On Metal one pass draws every batch (`shadow_fetch`).
    if draws_in_one_pass(colour, viewport, whole_target_copy) {
        return encode_scene_fetched(
            device,
            encoder,
            colour,
            volume,
            SceneTargets {
                scissor,
                colour: slots,
                resolved,
                depth,
                viewport,
                samples,
                bindings: cache,
                whole_target_copy,
            },
            batches,
        );
    }
    if !batches.is_empty() && slots[0] == slots[1] {
        return Err(std::io::Error::other(
            "the ping-pong shadow pass needs two distinct colour slots",
        ));
    }
    // Validate and retain every immutable colour binding before recording any
    // passes, so invalid later input cannot leave a partial encoded sequence.
    let mut bindings = Vec::new();
    bindings
        .try_reserve_exact(batches.len())
        .map_err(std::io::Error::other)?;
    for (index, batch) in batches.iter().enumerate() {
        let slot = index % 2;
        bindings.push(source_binding(
            device,
            colour,
            cache.as_deref_mut(),
            slot,
            slots[slot],
            batch.rgb,
            batch.alpha,
            batch.phase.framebuffer_alpha_msb,
        )?);
    }
    // A constant seven prime never reads scene alpha, and only the
    // counter bounds can pass the resolve. Preserve slot zero in place,
    // keeping just that rectangle in slot one for the resolve shader.
    if let ([batch], Some([width, height])) = (batches, viewport)
        && samples > 1
        && !whole_target_copy
        && probe() == Probe::default()
        && crate::shadow_resolve::constant_prime(batch.setup) == Some(7)
        && batch.phase.resolve_colour
    {
        let bounds = resolve_scissor(batch.volumes, width, height);
        let rect = scissor.map_or(bounds, |limit| {
            crate::shadow_volume::intersect_scissor(bounds, limit)
        });
        let [x, y, w, h] = rect;
        if !empty_rect(rect)
            && u64::from(w) * u64::from(h) < u64::from(width) * u64::from(height) / 2
        {
            let saved = source_binding(
                device,
                colour,
                cache,
                1,
                slots[1],
                batch.rgb,
                batch.alpha,
                batch.phase.framebuffer_alpha_msb,
            )?;
            {
                let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow receiver region"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: slots[1],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_scissor_rect(x, y, w, h);
                colour.copy(&mut pass, &bindings[0]);
            }
            encode(
                encoder,
                colour,
                volume,
                Attachments {
                    output: slots[0],
                    resolve: Some(resolved),
                    receiver_depth: depth,
                    viewport,
                    carry: Some([0; 4]),
                    settled: None,
                    scissor,
                },
                Batch {
                    source: &saved,
                    volumes: batch.volumes,
                    setup: batch.setup,
                    resolve_colour: true,
                },
            );
            return Ok(0);
        }
    }
    // The rectangle the previous batch's resolve may have written, which is the
    // only part of this batch's output slot that is out of date. `None` means
    // "not known", and the batch copies the whole target.
    let mut written: Option<[u32; 4]> = None;
    let mut settled: Option<Settled> = None;
    for (index, (batch, binding)) in batches.iter().zip(&bindings).enumerate() {
        let last = index + 1 == batches.len();
        let slot = batch_output(index, batches.len(), samples);
        let (output, resolve) = match slot {
            Some(slot) => (slots[slot], last.then_some(resolved)),
            None => (resolved, None),
        };
        (written, settled) = encode(
            encoder,
            colour,
            volume,
            Attachments {
                output,
                resolve,
                receiver_depth: depth,
                viewport,
                carry: if whole_target_copy {
                    None
                } else {
                    carry_rect(index, slot, written)
                },
                settled: settled.filter(|_| !whole_target_copy),
                scissor,
            },
            Batch {
                source: binding,
                volumes: batch.volumes,
                setup: batch.setup,
                resolve_colour: batch.phase.resolve_colour,
            },
        );
    }
    Ok(batches.len() % 2)
}

/// The part of batch `index`'s output slot whose colour is out of date.
///
/// A batch copies the previous colour into the slot it writes, because it reads
/// that colour as a texture and cannot also write it. Batch `k` writes the slot
/// batch `k-1` read, which holds the colour as of batch `k-2`; the copy is an
/// exact `Rgba8Unorm` round trip, so only the pixels batch `k-1`'s resolve wrote
/// have moved, and copying that resolve's scissor (`written`) is bit-for-bit a
/// whole-target copy. The first batch copies the whole target (its slot holds
/// nothing from this frame), and so does a batch writing the resolved
/// single-sample target (`slot == None`), which is outside the ping-pong pair.
#[must_use]
pub fn carry_rect(
    index: usize,
    slot: Option<usize>,
    written: Option<[u32; 4]>,
) -> Option<[u32; 4]> {
    if index == 0 || slot.is_none() {
        return None;
    }
    written
}

/// Which attachment batch `index` of `count` writes into.
///
/// `Some(slot)` is one of the two ping-pong colour slots; a batch reads the
/// previous slot as a texture, so it must never write the one it reads. `None`
/// is the resolved single-sample target, which only the **last** batch of a
/// one-sample pass takes: there is no MSAA attachment to resolve out of, so the
/// finished colour has to be written where the caller will read it. At several
/// samples every batch takes a slot and the last one also resolves.
#[must_use]
pub fn batch_output(index: usize, count: usize, samples: u32) -> Option<usize> {
    if samples <= 1 && index + 1 == count {
        None
    } else {
        Some((index + 1) % 2)
    }
}

pub struct Attachments<'a> {
    pub scissor: Option<[u32; 4]>,
    pub output: &'a wgpu::TextureView,
    pub resolve: Option<&'a wgpu::TextureView>,
    pub receiver_depth: &'a wgpu::TextureView,
    /// Attachment size for the per-volume counter scissor.
    pub viewport: Option<[u32; 2]>,
    /// The part of `output` whose colour is out of date, as
    /// [`carry_rect`] derives it. `None` copies the whole target, which is what
    /// a caller with no size and the first batch of a pass both need.
    pub carry: Option<[u32; 4]>,
    /// What the previous batch of this pass left settled, or `None` when it
    /// left nothing (or this is the first batch), so the counter alpha is
    /// published over the whole target.
    pub settled: Option<Settled>,
}

/// The alpha a batch leaves outside its own volumes, when it is one value.
///
/// A batch whose prime is a constant clears the stencil to `16 | prime`
/// everywhere, its counter draws change it only inside their scissors, and the
/// publishing draws then write `prime << 4` as alpha wherever it is still the
/// clear; with a prime below eight its resolve stays inside the same scissors.
/// So within `limit` and outside `counted` its output alpha is `prime << 4`,
/// and the next batch's prime is known there: the stencil clear writes it and
/// only `counted` needs per-alpha prime draws. When the publish leaves that
/// value as `alpha` and the resolve rejects, the next batch stays inside its
/// own volumes and `counted` too, and leaves `alpha` settled in turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    /// The alpha byte outside `counted`.
    pub alpha: u8,
    /// The scissor the batch drew under; a batch under another proves nothing.
    pub limit: [u32; 4],
    /// Where the batch's alpha may be something else, clipped to `limit`.
    pub counted: [u32; 4],
}

pub struct Batch<'a> {
    /// Immutable source-colour/alpha binding for this batch. Subsequent batches
    /// bind the previous output as source and alternate output textures.
    pub source: &'a wgpu::BindGroup,
    /// Preserve manager/submission order; do not regroup by geometry resource.
    pub volumes: &'a [&'a crate::shadow_volume::VolumeSubmission],
    pub setup: lycoris_assets::shadow::CounterSetup,
    pub resolve_colour: bool,
}

/// Encode one batch, and report the rectangle of its output that may differ
/// from its source, with what it left [`Settled`].
///
/// `Some(rect)` is that rectangle in pixels — possibly empty, when the batch
/// changed nothing. `None` means the caller gave no attachment size, so nothing
/// was scissored and the whole target has to be treated as written.
pub fn encode(
    encoder: &mut wgpu::CommandEncoder,
    colour: &crate::shadow_resolve::ShadowResolve,
    volume: &crate::shadow_volume::ShadowVolume,
    attachments: Attachments<'_>,
    batch: Batch<'_>,
) -> (Option<[u32; 4]>, Option<Settled>) {
    let probe = probe();
    if probe.ablation == Ablation::Nothing {
        return (None, None);
    }
    let plan = Plan::new(
        attachments.viewport,
        attachments.scissor,
        attachments.settled,
        batch.setup,
    );
    // What this batch has to copy out of its source colour. `legacy-copy` copies
    // the whole target instead of the carry rectangle.
    let copy = match (plan.full, attachments.carry) {
        (Some(target), Some(carry)) => Some(clip_rect(carry, target)),
        (target, _) => target,
    };
    let copies_everything = copy.is_none_or(|rect| Some(rect) == plan.full);
    let copy_empty = copy.is_some_and(empty_rect);
    let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ordered shadow volume and colour batch"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: attachments.output,
            depth_slice: None,
            resolve_target: attachments.resolve,
            ops: wgpu::Operations {
                // A whole-target copy overwrites every pixel, so the clear costs
                // nothing and is kept exactly as it was. A scissored copy does
                // not, and clearing would throw away the very pixels the carry
                // rectangle proves are already right.
                load: if copies_everything {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: attachments.receiver_depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations {
                // Every shadow batch clears the stencil, and nothing else
                // tests it, so a value outside `draw_rect` is never read.
                load: wgpu::LoadOp::Clear(plan.stencil()),
                store: wgpu::StoreOp::Store,
            }),
        }),
        ..Default::default()
    });
    if probe.ablation != Ablation::NoCopy && !copy_empty {
        if let Some([x, y, w, h]) = copy.filter(|_| !copies_everything) {
            pass.set_scissor_rect(x, y, w, h);
        }
        colour.copy(&mut pass, batch.source);
    }
    let drawn = draw_batch(
        &mut pass,
        colour,
        volume,
        &plan,
        attachments.viewport,
        Draw {
            source: crate::shadow_resolve::Source::Texture(batch.source),
            volumes: batch.volumes,
            setup: batch.setup,
            resolve_colour: batch.resolve_colour,
        },
    );
    (drawn.written, drawn.left)
}

/// What a batch draws over, decided before its pass begins.
#[derive(Clone, Copy)]
struct Plan {
    /// A setup whose priming cannot depend on the destination alpha writes
    /// one nibble everywhere, which is exactly what the stencil clear this
    /// pass already performs can write. `constant_prime` derives that from
    /// `CounterSetup::prime` over all 256 alphas; any other setup keeps the
    /// sixteen fullscreen draws.
    clear: Option<u32>,
    full: Option<[u32; 4]>,
    draw_rect: Option<[u32; 4]>,
    /// The previous batch's, when it drew under the same scissor.
    settled: Option<Settled>,
    /// The stencil outside the batch's volumes and the settled ones, when
    /// one value: a constant prime's, or what the settled alpha primes to.
    outside: Option<u32>,
}

impl Plan {
    fn new(
        viewport: Option<[u32; 2]>,
        scissor: Option<[u32; 4]>,
        settled: Option<Settled>,
        setup: lycoris_assets::shadow::CounterSetup,
    ) -> Self {
        let clear = crate::shadow_resolve::constant_prime(setup);
        let full = viewport.map(|[width, height]| [0, 0, width, height]);
        let draw_rect = match (full, scissor) {
            (Some(target), Some(rect)) => Some(clip_rect(rect, target)),
            (target, _) => target,
        };
        // Behind a settled batch under the same scissor, every pixel outside
        // its volumes primes the same (see `Settled`).
        let settled = settled.filter(|settled| draw_rect == Some(settled.limit));
        let outside = match (clear, settled) {
            (Some(nibble), _) => Some(nibble | 16),
            (None, Some(settled)) => {
                Some(crate::shadow_resolve::primed_stencil(setup, settled.alpha))
            }
            (None, None) => None,
        };
        Self {
            clear,
            full,
            draw_rect,
            settled,
            outside,
        }
    }

    /// The stencil the batch starts from: what its clear writes.
    fn stencil(&self) -> u32 {
        self.outside.unwrap_or(0)
    }
}

/// One batch's draws, wherever its colour comes from.
struct Draw<'a> {
    source: crate::shadow_resolve::Source<'a>,
    volumes: &'a [&'a crate::shadow_volume::VolumeSubmission],
    setup: lycoris_assets::shadow::CounterSetup,
    resolve_colour: bool,
}

/// What a batch's draws left.
struct Drawn {
    /// The rectangle of the output that may differ from the source (see
    /// [`encode`]).
    written: Option<[u32; 4]>,
    left: Option<Settled>,
    /// Where the stencil may now differ from [`Plan::stencil`]; `None` is
    /// anywhere.
    stencil: Option<[u32; 4]>,
}

/// A batch's prime, counter, publish and resolve in `pass`, which starts with
/// the stencil at [`Plan::stencil`] and holds the previous colour (copied in,
/// or the attachment itself when the source is fetched).
fn draw_batch(
    pass: &mut wgpu::RenderPass<'_>,
    colour: &crate::shadow_resolve::ShadowResolve,
    volume: &crate::shadow_volume::ShadowVolume,
    plan: &Plan,
    viewport: Option<[u32; 2]>,
    batch: Draw<'_>,
) -> Drawn {
    let probe = probe();
    let Plan {
        clear,
        full,
        draw_rect,
        settled,
        outside,
    } = *plan;
    // Every draw below is either scissored to its own rectangle or meant to
    // cover the target, so the copy's rectangle must not survive it.
    if let Some([x, y, w, h]) = draw_rect {
        if w == 0 || h == 0 {
            return Drawn {
                written: full,
                left: None,
                stencil: Some([0, 0, 0, 0]),
            };
        }
        pass.set_scissor_rect(x, y, w, h);
    }
    if clear.is_none() {
        match settled {
            // The clear already holds the prime outside these volumes.
            Some(settled) if empty_rect(settled.counted) => {}
            Some(settled) => {
                let [x, y, w, h] = settled.counted;
                pass.set_scissor_rect(x, y, w, h);
                colour.prime_from(pass, batch.source, batch.setup);
            }
            None => colour.prime_from(pass, batch.source, batch.setup),
        }
    }
    if probe.ablation != Ablation::CopyOnly {
        if clear.is_none() {
            volume.mark_alpha_writes(pass, batch.volumes, viewport, draw_rect);
        }
        volume.draw_batch_scissored(pass, batch.volumes, viewport, draw_rect);
    }
    // The counter draws changed the stencil only inside their own scissors.
    let counted = viewport.zip(draw_rect).map(|([width, height], limit)| {
        crate::shadow_volume::intersect_scissor(
            resolve_scissor(batch.volumes, width, height),
            limit,
        )
    });
    // Where the stencil can be anything but `outside`: this batch's volumes,
    // and the settled ones a per-alpha prime covered.
    let varied = match (clear, settled, counted, viewport) {
        (Some(_), _, Some(counted), _) => Some(counted),
        (None, Some(settled), Some(counted), Some([width, height])) => Some(union_rect(
            [Some(counted), Some(settled.counted)],
            width,
            height,
        )),
        _ => None,
    };
    let known = outside.zip(varied);
    // Outside `varied` only the outside nibble's publish can pass, and it
    // changes nothing there when that alpha is already the settled one —
    // except inside the settled volumes, whose alpha can be anything.
    let outside_nibble = outside.filter(|stencil| stencil & 16 != 0).map(|s| s & 15);
    let keeps_outside = outside_nibble.is_none_or(|nibble| {
        settled.is_some_and(|settled| u32::from(settled.alpha) == nibble << 4)
    });
    let refreshed = known.map(|(_, region)| match (settled, viewport) {
        (Some(settled), Some([width, height])) => {
            union_rect([Some(region), Some(settled.counted)], width, height)
        }
        _ => region,
    });
    let published = probe.ablation != Ablation::CopyOnly;
    if published {
        match (known.zip(refreshed), draw_rect) {
            (Some(((_, region), refreshed)), Some(limit)) => {
                if !empty_rect(region) {
                    let [x, y, w, h] = region;
                    pass.set_scissor_rect(x, y, w, h);
                    colour.publish_counter_alpha_from(pass, batch.source, |nibble| {
                        Some(nibble) != outside_nibble
                    });
                }
                if let Some(nibble) = outside_nibble {
                    let [x, y, w, h] = if keeps_outside { refreshed } else { limit };
                    if w != 0 && h != 0 {
                        pass.set_scissor_rect(x, y, w, h);
                        colour.publish_counter_alpha_from(pass, batch.source, |wanted| {
                            wanted == nibble
                        });
                    }
                }
            }
            (_, Some([x, y, w, h])) => {
                pass.set_scissor_rect(x, y, w, h);
                colour.publish_counter_alpha_from(pass, batch.source, |_| true);
            }
            (_, None) => colour.publish_counter_alpha_from(pass, batch.source, |_| true),
        }
    }
    // The resolve's test fails on the outside nibble below eight, so it can
    // only pass inside `varied`.
    let resolve_region = known
        .filter(|(stencil, _)| stencil & 15 < 8)
        .map(|(_, region)| region);
    // What the batch leaves outside `varied`: the outside nibble's alpha
    // when the publish wrote it, else whatever was settled there.
    let left = match (known, draw_rect) {
        (Some((stencil, region)), Some(limit)) if published && resolve_region.is_some() => {
            let alpha = if stencil & 16 != 0 {
                u8::try_from((stencil & 15) << 4).ok()
            } else {
                settled.map(|settled| settled.alpha)
            };
            alpha.map(|alpha| Settled {
                alpha,
                limit,
                counted: region,
            })
        }
        _ => None,
    };
    // The resolve is a fullscreen draw: restore the whole target before it, so
    // a scissored counter draw cannot also shrink the resolve. When the stencil
    // outside `varied` is a known nibble below the resolve reference — a
    // constant prime's, or what a settled batch's alpha primes to — the test
    // can only pass inside it, so that is the same set of written pixels and
    // a smaller draw. Any other priming keeps the whole target, because a
    // primed nibble at or above eight resolves where no volume was drawn.
    let resolves =
        batch.resolve_colour && matches!(probe.ablation, Ablation::Full | Ablation::NoCopy);
    let Some([width, height]) = viewport else {
        if resolves {
            colour.resolve_from(pass, batch.source);
        }
        return Drawn {
            written: None,
            left: None,
            stencil: None,
        };
    };
    // Alpha priming touches the viewport; every subsequent phase must carry
    // those bytes, including child-only phases and a clipped volume. A batch
    // that kept the alpha outside `varied` and the settled volumes only has
    // those to carry.
    let written = refreshed
        .filter(|_| published && keeps_outside && resolve_region.is_some())
        .unwrap_or([0, 0, width, height]);
    let drawn = Drawn {
        written: Some(written),
        left,
        stencil: known.map(|(_, region)| region),
    };
    let rect = resolve_region.unwrap_or([0, 0, width, height]);
    let rect = draw_rect.map_or(rect, |limit| {
        crate::shadow_volume::intersect_scissor(rect, limit)
    });
    if empty_rect(rect) {
        // A prime/counter can write alpha even when its RGB resolve is empty.
        return drawn;
    }
    if resolves {
        pass.set_scissor_rect(rect[0], rect[1], rect[2], rect[3]);
        colour.resolve_from(pass, batch.source);
    }
    drawn
}

/// [`encode_scene_slots`] with every batch in one render pass, each reading
/// the colour the previous one left through framebuffer fetch instead of from
/// the other slot (`shadow_fetch`). At one sample the pass draws into
/// `resolved`, starting from a copy of slot zero; at several it draws over
/// slot zero and resolves into `resolved`, so slot zero is where colour ends.
///
/// Between batches only the stencil needs what a pass break gave it: the next
/// batch's clear value, drawn back over the rectangle the batch before could
/// have changed (the whole scissor when the value differs).
fn encode_scene_fetched(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    colour: &crate::shadow_resolve::ShadowResolve,
    volume: &crate::shadow_volume::ShadowVolume,
    targets: SceneTargets<'_>,
    batches: &[SceneBatch<'_>],
) -> std::io::Result<usize> {
    let SceneTargets {
        colour: slots,
        resolved,
        depth,
        viewport,
        samples,
        bindings: mut cache,
        scissor,
        ..
    } = targets;
    let Some(viewport) = viewport else {
        return Err(std::io::Error::other(
            "the fetched shadow pass needs the attachment size",
        ));
    };
    let Some(first) = batches.first() else {
        return Ok(0);
    };
    // Every immutable binding before the pass, as the ping-pong path does.
    let copy = (samples <= 1)
        .then(|| {
            source_binding(
                device,
                colour,
                cache.as_deref_mut(),
                0,
                slots[0],
                first.rgb,
                first.alpha,
                first.phase.framebuffer_alpha_msb,
            )
        })
        .transpose()?;
    let mut bindings = Vec::new();
    bindings
        .try_reserve_exact(batches.len())
        .map_err(std::io::Error::other)?;
    for batch in batches {
        bindings.push(fetched_binding(
            device,
            colour,
            cache.as_deref_mut(),
            batch.rgb,
            batch.alpha,
            batch.phase.framebuffer_alpha_msb,
        )?);
    }
    let (output, resolve) = if copy.is_some() {
        (resolved, None)
    } else {
        (slots[0], Some(resolved))
    };
    let opening = Plan::new(Some(viewport), scissor, None, first.setup);
    let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("fetched shadow volume and colour batches"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            depth_slice: None,
            resolve_target: resolve,
            ops: wgpu::Operations {
                // The copy overwrites every pixel of `resolved`.
                load: if copy.is_some() {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(opening.stencil()),
                store: wgpu::StoreOp::Store,
            }),
        }),
        ..Default::default()
    });
    if let Some(binding) = &copy {
        colour.copy(&mut pass, binding);
    }
    let mut settled = None;
    // The stencil's value and where the last batch could have changed it.
    let mut stencil: Option<(u32, Option<[u32; 4]>)> = None;
    for (batch, binding) in batches.iter().zip(&bindings) {
        let plan = Plan::new(Some(viewport), scissor, settled, batch.setup);
        let wanted = plan.stencil();
        if let (Some((value, changed)), Some(limit)) = (stencil, plan.draw_rect) {
            let region = match changed {
                Some(changed) if value == wanted => changed,
                _ => limit,
            };
            let [x, y, w, h] = crate::shadow_volume::intersect_scissor(region, limit);
            if w != 0 && h != 0 {
                pass.set_scissor_rect(x, y, w, h);
                colour.fill_stencil(&mut pass, wanted);
            }
        }
        let drawn = draw_batch(
            &mut pass,
            colour,
            volume,
            &plan,
            Some(viewport),
            Draw {
                source: crate::shadow_resolve::Source::Fetched(binding),
                volumes: batch.volumes,
                setup: batch.setup,
                resolve_colour: batch.phase.resolve_colour,
            },
        );
        settled = drawn.left;
        stencil = Some((wanted, drawn.stencil));
    }
    Ok(0)
}

/// One batch's single-pass binding, from `cache` when it holds one. It binds
/// no colour view, so it outlives a change of views.
fn fetched_binding(
    device: &wgpu::Device,
    colour: &crate::shadow_resolve::ShadowResolve,
    cache: Option<&mut SceneBindCache>,
    rgb: [u8; 3],
    alpha: u8,
    framebuffer_alpha_msb: bool,
) -> std::io::Result<wgpu::BindGroup> {
    let Some(cache) = cache else {
        return colour.bind_fetched(device, rgb, alpha, framebuffer_alpha_msb);
    };
    if let Some((_, _, _, binding)) = cache.fetched.iter().find(|(colours, value, fba, _)| {
        *colours == rgb && *value == alpha && *fba == framebuffer_alpha_msb
    }) {
        return Ok(binding.clone());
    }
    let binding = colour.bind_fetched(device, rgb, alpha, framebuffer_alpha_msb)?;
    if cache.fetched.len() >= MAX_SOURCE_BINDINGS {
        cache.fetched.remove(0);
    }
    cache
        .fetched
        .try_reserve(1)
        .map_err(std::io::Error::other)?;
    cache
        .fetched
        .push((rgb, alpha, framebuffer_alpha_msb, binding.clone()));
    Ok(binding)
}

/// `rect` clipped to `target`, which is always `[0, 0, width, height]` here.
#[must_use]
pub fn clip_rect(rect: [u32; 4], target: [u32; 4]) -> [u32; 4] {
    let left = rect[0].min(target[2]);
    let top = rect[1].min(target[3]);
    let right = rect[0].saturating_add(rect[2]).min(target[2]);
    let bottom = rect[1].saturating_add(rect[3]).min(target[3]);
    [
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    ]
}

/// The union of a batch's counter scissors, clipped to the target.
///
/// A volume with no projected rectangle covers the whole target, so the union
/// does too. A batch that counted nothing has an empty union, and the caller —
/// which only asks when the primed nibble is below the resolve reference, so a
/// resolve outside every volume writes nothing — skips the draw.
#[must_use]
pub fn resolve_scissor(
    volumes: &[&crate::shadow_volume::VolumeSubmission],
    width: u32,
    height: u32,
) -> [u32; 4] {
    union_rect(
        volumes.iter().map(|s| s.scissor(width, height)),
        width,
        height,
    )
}

/// The union of a batch's counter scissors, as [`resolve_scissor`] states it,
/// over the rectangles themselves so the rule is testable without a device.
#[must_use]
pub fn union_rect(
    rects: impl IntoIterator<Item = Option<[u32; 4]>>,
    width: u32,
    height: u32,
) -> [u32; 4] {
    let mut union: Option<[u32; 4]> = None;
    for rect in rects {
        let Some([x, y, w, h]) = rect else {
            return [0, 0, width, height];
        };
        if w == 0 || h == 0 {
            // A counter draw this narrow is skipped entirely, so it counts no
            // sample and contributes nothing to resolve.
            continue;
        }
        union = Some(match union {
            None => [x, y, w, h],
            Some([ux, uy, uw, uh]) => {
                let left = ux.min(x);
                let top = uy.min(y);
                let right = (ux + uw).max(x + w);
                let bottom = (uy + uh).max(y + h);
                [left, top, right - left, bottom - top]
            }
        });
    }
    union.unwrap_or([0, 0, 0, 0])
}

// ---------------------------------------------------------------------------
// Batch composition
// ---------------------------------------------------------------------------

/// One prepared volume as [`group_volumes`] sees it.
#[derive(Clone, Copy, Debug)]
pub struct BatchCandidate {
    /// The volume's own counter scissor in pixels
    /// (`crate::shadow_volume::VolumeSubmission::scissor`), or `None` for a
    /// volume with no projected rectangle, which covers the whole target.
    pub rect: Option<[u32; 4]>,
    pub rgb: [u8; 3],
    pub alpha: u8,
}

/// A rectangle with no area. A counter draw scissored to one covers no sample,
/// so it is never encoded and never joins a batch.
#[must_use]
pub fn empty_rect(rect: [u32; 4]) -> bool {
    rect[2] == 0 || rect[3] == 0
}

/// Whether two counter geometry rectangles have disjoint sample coverage.
///
/// This tests geometry alone. It does not prove that production phases can share
/// a batch: their full-camera primes and raw framebuffer alpha writes remain
/// observable even when their triangles are disjoint.
#[must_use]
pub fn volumes_are_disjoint(first: Option<[u32; 4]>, second: Option<[u32; 4]>) -> bool {
    match (first, second) {
        // A rectangle with no area is never drawn, so it meets nothing.
        (Some(rect), _) | (_, Some(rect)) if empty_rect(rect) => true,
        (Some(a), Some(b)) => {
            a[0].saturating_add(a[2]) <= b[0]
                || b[0].saturating_add(b[2]) <= a[0]
                || a[1].saturating_add(a[3]) <= b[1]
                || b[1].saturating_add(b[3]) <= a[1]
        }
        // A volume with no rectangle keeps the whole target and meets everything.
        _ => false,
    }
}

/// Pack research counter geometry using RGB-only commutation assumptions.
///
/// Returns one index list per batch, in the order the batches must be encoded.
/// Production shadow phases do not use this helper: they prime and write
/// framebuffer alpha per phase, which this grouping cannot preserve. Assuming
/// only RGB resolves matter, two rules constrain grouping:
/// * Within a batch, every pair is disjoint: overlapping volumes would share
///   one stencil and resolve once instead of twice.
/// * Across batches, order is kept wherever it matters. Volumes commute when
///   disjoint or when they carry the same colour and alpha, so a volume is
///   placed no earlier than one batch after any preceding volume it does not
///   commute with.
pub fn group_volumes(candidates: &[BatchCandidate]) -> std::io::Result<Vec<Vec<usize>>> {
    let same_colour = |a: &BatchCandidate, b: &BatchCandidate| a.rgb == b.rgb && a.alpha == b.alpha;
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut placed: Vec<usize> = Vec::new();
    placed
        .try_reserve_exact(candidates.len())
        .map_err(std::io::Error::other)?;
    for (index, candidate) in candidates.iter().enumerate() {
        let mut floor = 0usize;
        for (earlier, group) in placed.iter().enumerate() {
            let Some(other) = candidates.get(earlier) else {
                return Err(std::io::Error::other("volume batching lost a candidate"));
            };
            if !volumes_are_disjoint(candidate.rect, other.rect) && !same_colour(candidate, other) {
                floor = floor.max(group.saturating_add(1));
            }
        }
        let chosen = groups
            .iter()
            .enumerate()
            .skip(floor)
            .find(|(_, group)| {
                group.iter().all(|member| {
                    candidates.get(*member).is_some_and(|other| {
                        same_colour(candidate, other)
                            && volumes_are_disjoint(candidate.rect, other.rect)
                    })
                })
            })
            .map(|(slot, _)| slot);
        let slot = match chosen {
            Some(slot) => slot,
            None => {
                groups.try_reserve(1).map_err(std::io::Error::other)?;
                groups.push(Vec::new());
                groups.len() - 1
            }
        };
        let Some(group) = groups.get_mut(slot) else {
            return Err(std::io::Error::other("volume batching lost a batch"));
        };
        group.try_reserve(1).map_err(std::io::Error::other)?;
        group.push(index);
        placed.push(slot);
    }
    Ok(groups)
}

/// Drop empty geometry from research batches.
///
/// A volume scissored to a rectangle with no area covers no sample:
/// [`crate::shadow_volume::ShadowVolume::draw_batch`] already refuses its draw.
/// Production shadow phases remain scheduled even when every triangle is
/// clipped, because their primes still write framebuffer alpha. This helper
/// is only for research batches where those writes are not part of the result.
///
/// Volumes with **no** rectangle are never dropped: those cover the whole
/// target.
pub fn drop_empty_volumes(
    groups: Vec<Vec<usize>>,
    candidates: &[BatchCandidate],
) -> Vec<Vec<usize>> {
    if probe().legacy_empty {
        return groups;
    }
    let empty = |index: &usize| {
        candidates
            .get(*index)
            .is_some_and(|candidate| candidate.rect.is_some_and(empty_rect))
    };
    let mut kept: Vec<Vec<usize>> = groups
        .into_iter()
        .map(|group| group.into_iter().filter(|index| !empty(index)).collect())
        .filter(|group: &Vec<usize>| !group.is_empty())
        .collect();
    kept.shrink_to_fit();
    kept
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fold(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn fold_floats<'a>(hash: &mut u64, values: impl IntoIterator<Item = &'a f32>) {
    for value in values {
        fold(hash, &value.to_bits().to_le_bytes());
    }
}

/// One kept caster folded into one word: everything a prepared volume of
/// that caster is a function of.
///
/// FNV-1a-64 over bit patterns, `TickSnapshot::digest`'s rule, so a lane that
/// sampled to `-0.0` is not folded into one that sampled to `0.0`. It covers
/// the posed world vertices the extrusion flattens, the two positions the
/// manager walk and the plane branches read, the light mask that decides which
/// rows are candidates, the probe offsets the flat branch subtracts and every
/// authored volume parameter. So an unchanged word means an unchanged pose,
/// an unchanged placement and unchanged authored state — the caster does not
/// need preparing again, and its volume bytes on the GPU are already right.
#[must_use]
pub fn caster_identity(caster: &crate::scene_pass::RetainedShadow) -> u64 {
    let mut hash = FNV_OFFSET;
    for word in [
        caster.native.class as u64,
        caster.native.tree_offset as u64,
        caster.native.node as u64,
        caster.native.primary as u64,
        caster.registration,
        u64::from(caster.sorted_at_map_attach),
        u64::from(caster.model_index),
    ] {
        fold(&mut hash, &word.to_le_bytes());
    }
    if let Some(parameters) = caster.projected_parameters {
        fold_floats(
            &mut hash,
            [
                &parameters.plane_height_bias,
                &parameters.sample_spacing,
                &parameters.sample_vertical_offset,
            ],
        );
    }
    fold(&mut hash, &(caster.vertices.len() as u64).to_le_bytes());
    fold_floats(&mut hash, caster.vertices.iter().flatten());
    fold_floats(&mut hash, caster.shadow_position.iter());
    fold_floats(&mut hash, caster.caster_position.iter());
    fold_floats(
        &mut hash,
        [caster.probe_y_offset, caster.root_local_y].iter(),
    );
    fold(&mut hash, &caster.caster_light_mask.to_le_bytes());
    fold(&mut hash, &(caster.mesh_segment as u64).to_le_bytes());
    fold(&mut hash, &caster.flags.to_le_bytes());
    match &caster.parameters {
        None => fold(&mut hash, &[0]),
        Some(parameters) => {
            fold(&mut hash, &[1]);
            fold(&mut hash, &parameters.caster_node.to_le_bytes());
            fold(
                &mut hash,
                &[
                    u8::from(parameters.flag_91),
                    u8::from(parameters.height_fade_enabled),
                    parameters.max_shadows,
                    parameters.projection_mode,
                ],
            );
            fold(&mut hash, &parameters.colour_rgb);
            fold_floats(&mut hash, parameters.plane.iter());
            fold_floats(
                &mut hash,
                [
                    parameters.parameter_98,
                    parameters.colour_scale,
                    parameters.height_fade_scale,
                ]
                .iter(),
            );
        }
    }
    hash
}

/// One prepared volume folded into one word: the caster's identity and the
/// flatten matrix, which together are everything `volume_vertices` reads.
fn volume_identity(caster: u64, flatten: &lycoris_assets::skin::MatrixRows) -> u64 {
    let mut hash = caster;
    fold_floats(&mut hash, flatten.iter().flatten());
    hash
}

/// One prepared caster volume, ready for [`crate::shadow_volume::ShadowVolume::upload`].
pub struct SceneShadowDraw {
    pub setup: lycoris_assets::shadow::CounterSetup,
    pub phase: ShadowPhase,
    /// Rank in the caster's descending-weight light selection. Secondary slots
    /// 2, 1 and 0 paint before the primary's rank 0.
    pub light_rank: usize,
    /// Closed prism triangle-list vertices in world space.
    pub vertices: Vec<[f32; 3]>,
    /// Authored FSS `+0x95..0x97`, the shadow's own RGB.
    pub rgb: [u8; 3],

    pub alpha: u8,
    /// Index into the manager light list this row selected.
    pub light_index: usize,
    /// The plane the projection flattened onto.
    pub plane: [f32; 4],
    /// The caster's FSS node, for the report.
    pub caster_node: i32,
    /// The caster's placement identity in the scene that kept it: its
    /// index in `ScenePass::shadows`, which is the composed scene's placement
    /// order. [`prepare_scene_shadows`] states the index inside the slice it
    /// was handed; a caller that prepares one caster at a time rewrites it with
    /// that caster's own index, which is what keys the kept buffers.
    pub caster: usize,
    /// [`caster_identity`] folded with this volume's flatten matrix: everything
    /// its vertices are a function of. Equal words mean equal bytes, so a
    /// kept buffer holding this word needs no rewrite.
    pub identity: u64,
}

/// What a scene's shadow preparation produced, including everything it did not.
#[derive(Default)]
pub struct SceneShadowPlan {
    pub draws: Vec<SceneShadowDraw>,
    pub projected: Vec<ProjectedShadowDraw>,
    /// Selected slots before per-row colour suppression. The primary gates
    /// child secondary painting on slot existence, not its own visible draw.
    pub selected_slots: Vec<(usize, usize)>,
    pub diagnostics: Vec<String>,
    /// Casters whose light selection produced at least one surviving row.
    pub selected: usize,
    /// Rows whose colour rate returned `Suppress`: the engine returns before
    /// substance preparation, so the slot is consumed and nothing is drawn.
    pub suppressed: usize,
    /// Rows whose colour rate returned `Preserve` and therefore kept the
    /// volume's kept rate rather than writing a new one.
    pub preserved: usize,
}

/// A projected class-110 shadow loads its terrain sample parameters from SSF
/// `+0xAC`, `+0xB0` and `+0xB4`, which are not volume parameters.
#[derive(Debug, Clone, Copy)]
pub struct ProjectedShadowParameters {
    pub force_alpha: bool,
    pub loaded: lycoris_formats::ssf::VolumeShadowParameters,
    pub plane_height_bias: f32,
    pub sample_spacing: f32,
    pub sample_vertical_offset: f32,
}
impl ProjectedShadowParameters {
    pub fn from_node(node: &lycoris_formats::ssf::Node<'_>) -> std::io::Result<Self> {
        Ok(Self {
            force_alpha: node.data[0x90] != 0,
            loaded: node.volume_shadow_parameters()?.ok_or_else(|| {
                std::io::Error::other("projected shadow has no source parameters")
            })?,
            plane_height_bias: node.floats::<1>(0xac)?[0],
            sample_spacing: node.floats::<1>(0xb0)?[0],
            sample_vertical_offset: node.floats::<1>(0xb4)?[0],
        })
    }
}

#[derive(Debug, Clone)]
pub struct ProjectedShadowDraw {
    pub force_alpha: bool,
    pub caster: usize,
    pub light_index: usize,
    pub light_rank: usize,
    pub records: Vec<usize>,
    pub flatten: lycoris_assets::skin::MatrixRows,
    pub colour_rate: f32,
}

pub struct MapTerrain<'a, 'data> {
    terrain: lycoris_assets::landscape::TerrainInstance<
        'a,
        'data,
        lycoris_assets::terrain_scene::ObjectId,
    >,
    scene: lycoris_assets::terrain_scene::StaticTerrainScene,
    cache: Option<lycoris_assets::landscape::BackgroundSelection>,

    query_root_y: f32,
    max_triangles_per_group: usize,
    /// Groups `TerrainInstance::bind` attached to a scene object.
    pub attached: usize,
    pub groups: usize,
}

impl<'a, 'data> MapTerrain<'a, 'data> {
    pub fn bind_with_policy(
        segments: &[lycoris_formats::chain::Segment<'_>],
        landscape: &'a lycoris_formats::rlf::Landscape<'data>,
        max_nodes: usize,
        max_triangles_per_group: usize,
        policy: lycoris_render::map_scene::ScaleFlagPolicy,
    ) -> std::io::Result<Self> {
        use lycoris_assets::landscape::{AttachmentUpdate, SceneObjectName, attachment_update};
        let trees: Vec<usize> = segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| segment.magic == *b"FSS\0")
            .map(|(index, _)| index)
            .collect();
        let [tree_segment] = trees[..] else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "scene terrain height interface requires exactly one map handler tree",
            ));
        };
        let segment = segments
            .get(tree_segment)
            .ok_or_else(|| std::io::Error::other("map handler tree segment missing"))?;
        let tree = lycoris_formats::ssf::parse(segment, max_nodes, max_nodes)?;
        let mut terrain = lycoris_assets::landscape::TerrainInstance::new(landscape)?;

        let mut names = Vec::new();
        names
            .try_reserve_exact(tree.nodes.len())
            .map_err(std::io::Error::other)?;
        names.extend(tree.nodes.iter().map(|node| SceneObjectName {
            present: true,
            name: node.name,
        }));
        // The same required set the static preview instantiates for the map
        // side: every group's attach target plus every ordinary renderer, so a
        // group's object inherits the visibility its ancestors give it.
        let mut required = Vec::new();
        for group in &landscape.groups {
            if let AttachmentUpdate::Attach { object_index, .. } =
                attachment_update(group.flags, group.id, Some(&names), max_nodes)?
            {
                required.try_reserve(1).map_err(std::io::Error::other)?;
                required.push(object_index);
            }
        }
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if matches!(node.category(), 0 | 2)
                && node.node_type() == 1
                && node.shadow_flags()? == 0
                && !node.suppresses_spf_attach()?
            {
                required.try_reserve(1).map_err(std::io::Error::other)?;
                required.push(node_index);
            }
        }
        let identity = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        let mut scene = lycoris_assets::terrain_scene::StaticTerrainScene::from_tree(
            &tree,
            segments,
            lycoris_assets::terrain_scene::RuntimeRoot {
                visibility: lycoris_assets::visibility::VisibilityNode::plain_hierarchy(),
                local_position: [0.; 3],
                matrices: lycoris_assets::transform::NodeMatrices {
                    base: identity,
                    world: identity,
                },
            },
            crate::materials::package_scale_flag_mode(segments, policy)?,
            2,
            max_nodes,
            &required,
        )?;
        terrain.bind(Some(&names), max_nodes, &mut scene)?;
        let attached = terrain
            .group_states()
            .iter()
            .zip(&landscape.groups)
            .filter(|(_, group)| {
                matches!(
                    attachment_update(group.flags, group.id, Some(&names), max_nodes),
                    Ok(AttachmentUpdate::Attach { .. })
                )
            })
            .count();
        Ok(Self {
            terrain,
            scene,
            cache: None,
            query_root_y: 0.0,
            max_triangles_per_group,
            attached,
            groups: landscape.groups.len(),
        })
    }

    pub fn cache(&self) -> Option<&lycoris_assets::landscape::BackgroundSelection> {
        self.cache.as_ref()
    }
}

pub trait SceneHeightInterface: lycoris_assets::shadow::HeightProvider {
    /// Install the queried object's top-parent local Y before a caster's
    /// queries, the way `prepare_selected_shadow` installs `query_object`.
    fn set_query_root_y(&mut self, y: f32);
}

impl lycoris_assets::shadow::HeightProvider for MapTerrain<'_, '_> {
    fn height(&mut self, point: [f32; 3]) -> std::io::Result<f32> {
        let result = self.terrain.query(
            lycoris_assets::landscape::BackgroundQuery {
                point,
                top_parent_y: Some(self.query_root_y),

                enabled: true,
                max_triangles_per_group: self.max_triangles_per_group,
            },
            &mut self.scene,
        )?;
        if let Some(update) = result.cache_update {
            self.cache = Some(update);
        }
        Ok(result.height)
    }
}

impl SceneHeightInterface for MapTerrain<'_, '_> {
    fn set_query_root_y(&mut self, y: f32) {
        self.query_root_y = y;
    }
}

pub enum ScenePlaneSource<'a> {
    /// Planes the static volume preview already produced, keyed by manager
    /// light index. Wave 3's borrowed path.
    VolumePreview(&'a [(usize, [f32; 4])]),

    MapTerrain {
        provider: &'a mut dyn SceneHeightInterface,

        sideways: Option<lycoris_assets::shadow::SidewaysDistance>,
    },
}

impl ScenePlaneSource<'_> {
    pub fn name(&self) -> &'static str {
        match self {
            Self::VolumePreview(_) => "volume-preview",
            Self::MapTerrain { .. } => "map-terrain",
        }
    }

    /// The runtime plane for one selected manager light of one caster.
    fn plane(
        &mut self,
        light_index: usize,
        light: lycoris_assets::shadow::Light,
        caster: &crate::scene_pass::RetainedShadow,
        parameters: &lycoris_formats::ssf::VolumeShadowParameters,
    ) -> std::io::Result<Option<[f32; 4]>> {
        match self {
            Self::VolumePreview(planes) => Ok(planes
                .iter()
                .find(|(index, _)| *index == light_index)
                .map(|(_, plane)| *plane)),
            Self::MapTerrain { provider, sideways } => {
                let state = lycoris_assets::shadow::VolumeShadowState::from_loaded(*parameters);
                let distance = sideways.unwrap_or(lycoris_assets::shadow::SidewaysDistance {
                    object_850: state.sideways_object_850,
                    // No engine camera: `camera_278 == 0` makes `sideways_plane`
                    // report an unsupported plane instead of fabricating one.
                    object_78: 0.0,
                    camera_278: 0.0,
                });
                provider.set_query_root_y(caster.root_local_y);
                let runtime = lycoris_assets::shadow::PlaneRuntime {
                    caster_position: caster.caster_position,
                    flat_direction_threshold: state.flat_direction_threshold,
                    probe_y_offset: caster.probe_y_offset,
                    flat_bias: state.flat_bias,
                    sideways_distance: distance,
                };
                lycoris_assets::shadow::prepare_plane(
                    parameters.projection_mode,
                    state.plane,
                    light,
                    runtime,
                    |point| provider.height(point),
                )
                .map(Some)
            }
        }
    }
}

/// The one measurement switch this pass has: `LYCORIS_SCENE_SHADOWS=off`.
///
/// A before/after pair has to come out of **one** build, or the difference it
/// reports is the workspace and not the change. `ScaleFlagPolicy::ForceInherit`
/// is the same idea for the scale-flag reading. Nothing else is accepted — an
/// unset variable, or any other value, runs the pass — and a suppressed run
/// says so in its own diagnostics, so no report can present the before half as
/// a finished picture.
#[must_use]
pub fn shadows_suppressed() -> bool {
    std::env::var_os("LYCORIS_SCENE_SHADOWS").is_some_and(|value| value.eq_ignore_ascii_case("off"))
}

pub fn prepare_scene_shadows(
    casters: &[crate::scene_pass::RetainedShadow],
    lights: &crate::materials::LightBindings,
    global_shadow_limit: u8,
    base_rate: f32,
    max_triangles: usize,
    programmable: lycoris_assets::shadow::ProgrammableColourRate,
    planes: &mut ScenePlaneSource<'_>,
) -> std::io::Result<SceneShadowPlan> {
    prepare_scene_shadows_with_shared(
        casters,
        lights,
        global_shadow_limit,
        base_rate,
        max_triangles,
        programmable,
        planes,
        None,
    )
}

/// Group children keep their own sorted rows/planes, but take the primary's
/// colour rate after its negative-weight accumulation.
pub(crate) fn prepare_scene_shadows_with_shared(
    casters: &[crate::scene_pass::RetainedShadow],
    lights: &crate::materials::LightBindings,
    global_shadow_limit: u8,
    base_rate: f32,
    max_triangles: usize,
    programmable: lycoris_assets::shadow::ProgrammableColourRate,
    planes: &mut ScenePlaneSource<'_>,
    shared_rate: Option<f32>,
) -> std::io::Result<SceneShadowPlan> {
    use lycoris_assets::shadow::{self, ColourRateUpdate};
    let mut plan = SceneShadowPlan::default();
    if shadows_suppressed() {
        plan.diagnostics
            .try_reserve(1)
            .map_err(std::io::Error::other)?;
        plan.diagnostics.push(format!(
            "LYCORIS_SCENE_SHADOWS=off: the measurement switch is set, so no volume is prepared \
             for the {} caster(s) in this call. The picture is the before half of a shadow \
             comparison and is not a complete render; its reduced-effects report says \
             shadows.pending.",
            casters.len()
        ));
        return Ok(plan);
    }
    if !programmable.is_identity() {
        plan.diagnostics
            .try_reserve(1)
            .map_err(std::io::Error::other)?;
        plan.diagnostics.push(format!(
            "calc color rate: every caster in this call additionally uses the supplied scene-wide programmable colour rate {:?}",
            programmable.slots
        ));
    }
    for (caster_index, caster) in casters.iter().enumerate() {
        if caster
            .parameters
            .is_some_and(|parameters| parameters.caster_node < 0)
        {
            continue; // No owner when the FSS parent is negative.
        }
        if caster.native.class == lycoris_engine::animation_shadow::ShadowClass::Projected {
            prepare_projected_shadow(
                caster,
                caster_index,
                lights,
                global_shadow_limit,
                base_rate,
                planes,
                &mut plan,
            )?;
            continue;
        }
        let caster_programmable =
            caster_programmable_rate(programmable, caster.programmable_colour_rate);
        let caster_word = caster_identity(caster);
        let Some(parameters) = caster.parameters else {
            plan.diagnostics.push(format!(
                "shadow node {:?}: no authored volume parameters, so no volume is prepared",
                caster.attachment
            ));
            continue;
        };
        if caster.vertices.is_empty() {
            continue;
        }

        let object = lights.object_state(caster.caster_light_mask, caster.caster_position)?;
        let candidates = lights.shadow_candidates(&object.rows)?;
        let mut prepared: Vec<Option<[f32; 4]>> = vec![None; object.rows.len()];
        let submissions = shadow::prepare_shadow_submissions(
            &candidates,
            caster.shadow_position[1],
            parameters.max_shadows,
            global_shadow_limit,
            base_rate,
            &parameters,
            |row| {
                let selected = object
                    .rows
                    .get(row)
                    .ok_or_else(|| std::io::Error::other("selected row outside the object list"))?;
                let light = lights.shadow_light(selected)?;
                let plane = planes
                    .plane(selected.index, light, caster, &parameters)?
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::NotConnected,
                            "no runtime plane is available for this shadow light",
                        )
                    })?;
                prepared[row] = Some(plane);
                Ok((plane, caster.shadow_position))
            },
        );
        let submissions = match submissions {
            Ok(submissions) => submissions,
            Err(error) => {
                plan.diagnostics.push(format!(
                    "shadow node {:?} (caster {}): selection prepared no submission: {error}",
                    caster.attachment, parameters.caster_node
                ));
                continue;
            }
        };
        if submissions.is_empty() {
            plan.diagnostics.push(format!(
                "shadow node {:?} (caster {}): {} manager rows, none selected — no light casts, \
                 is above the shadow, or carries a positive weight",
                caster.attachment,
                parameters.caster_node,
                object.rows.len()
            ));
            continue;
        }
        plan.selected += 1;
        plan.selected_slots.push((caster_index, submissions.len()));
        let mut triangles = Vec::new();
        let count = caster.vertices.len() / 3;
        triangles
            .try_reserve_exact(count)
            .map_err(std::io::Error::other)?;
        for index in 0..count {
            let base = u32::try_from(index * 3).map_err(std::io::Error::other)?;
            triangles.push([base, base + 1, base + 2]);
        }
        for (light_rank, submission) in submissions.into_iter().enumerate() {
            let update = match shared_rate {
                Some(shared) => shadow::prepare_colour_rate(
                    &parameters,
                    candidates[submission.light_index].weight,
                    shared,
                    prepared[submission.light_index].ok_or_else(|| {
                        std::io::Error::other("group child has no prepared native plane")
                    })?,
                    caster.shadow_position,
                )?,
                None => submission.update,
            };
            let rate = match update {
                ColourRateUpdate::Suppress => {
                    plan.suppressed += 1;
                    continue;
                }
                // Both authored flags clear: the object keeps the rate it
                // already holds, which for a freshly loaded volume is one.
                ColourRateUpdate::Preserve => {
                    plan.preserved += 1;
                    base_rate
                }
                ColourRateUpdate::Set(rate) => rate,
            };

            let rate = shadow::final_colour_rate(rate, &caster_programmable)?;
            let Some(plane) = prepared.get(submission.light_index).copied().flatten() else {
                plan.diagnostics.push(format!(
                    "shadow node {:?}: row {} was selected without a prepared plane",
                    caster.attachment, submission.light_index
                ));
                continue;
            };
            let selected = object
                .rows
                .get(submission.light_index)
                .ok_or_else(|| std::io::Error::other("submission row outside the object list"))?;
            let flatten = shadow::flatten_matrix(lights.shadow_light(selected)?, plane)?;
            let vertices =
                shadow::volume_vertices(&caster.vertices, &triangles, &flatten, max_triangles)?;
            plan.draws.try_reserve(1).map_err(std::io::Error::other)?;
            plan.draws.push(SceneShadowDraw {
                setup: SCENE_COUNTER_SETUP,
                phase: ShadowPhase {
                    resolve_colour: true,
                    framebuffer_alpha_msb: caster.framebuffer_alpha_msb,
                },
                light_rank,
                vertices,
                rgb: parameters.colour_rgb,
                alpha: shadow::resolve_alpha(rate)?,
                light_index: selected.index,
                plane,
                caster_node: parameters.caster_node,
                caster: caster_index,
                identity: volume_identity(caster_word, &flatten),
            });
        }
    }
    Ok(plan)
}

fn caster_programmable_rate(
    mut scene: lycoris_assets::shadow::ProgrammableColourRate,
    caster: [f32; 4],
) -> lycoris_assets::shadow::ProgrammableColourRate {
    for (lane, value) in scene.slots[0].iter_mut().zip(caster) {
        *lane *= value;
    }
    scene
}

#[cfg(test)]
#[path = "../tests/unit/shadow_pass/tests.rs"]
mod tests;
