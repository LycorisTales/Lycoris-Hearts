//! Qualified structural Alpha path. Scene boundaries and legacy non-Alpha draws stay owned by ScenePass.
use super::*;
#[path = "scene_ordered_alpha_gpu.rs"]
pub(super) mod gpu;

#[derive(Clone, Copy)]
struct Triangle {
    /// The prepared submission that draws it, for a return to the layered path.
    submission: usize,
    item: usize,
    index: u32,
    footprint: gpu::Footprint,
}

/// Rough GPU memory traffic of each exact Alpha path, in bytes, to pick the
/// cheaper one per run. An ordered batch has a large fixed cost (initialise,
/// collect, blend and commit passes and dispatches) and clears, writes and
/// reads four RGBA16F mask lanes per region sample, plus its source arena
/// twice. A layered pass costs a pass break and a destination snapshot of
/// its layer's footprint. Fitted on a GTX 970 (DX12, 720p 4x): the title's
/// few screen-sized triangles cost 3.4 ms of GPU layered against 17.6 ms
/// ordered; `laggy_battle_new`'s 1,116 small chameleon triangles (~380
/// layers in 7 batches) cost about the same either way.
const ORDERED_BATCH_BYTES: u64 = 64 << 20;
const ORDERED_SAMPLE_BYTES: u64 = 128;
const LAYERED_PASS_BYTES: u64 = 1 << 20;
const LAYERED_SAMPLE_BYTES: u64 = 8;
/// Tile-based GPUs (Metal) load and store the whole colour and depth target
/// at every pass break, and an ordered batch also stores its full-size
/// masks. Estimated, not yet measured on a Mac.
const TILE_PASS_SAMPLE_BYTES: u64 = 18;
const TILE_BATCH_SAMPLE_BYTES: u64 = 60;
struct AlphaRun {
    triangles: Vec<Triangle>,
    batches: Vec<gpu::BatchPlan>,
    prepared: Option<gpu::PreparedSpan>,
}
enum Unit {
    Legacy(Vec<ScenePassRange>),
    Alpha(AlphaRun),
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TestReceipt {
    pub spans: usize,
    pub batches: usize,
    pub triangles: usize,
    pub initializations: usize,
    pub commits: usize,
    pub projected_spans: usize,
    pub projected_triangles: usize,
}

pub(super) struct OrderedAlpha {
    #[cfg(test)]
    test_receipt: TestReceipt,
    gpu: Option<gpu::Gpu>,
    owner: super::ordered_alpha_admission::Owner,
    /// The class110 collectors failed to build; projected shadows stay layered.
    projected_failed: bool,
    warned_target: bool,
    probe: bool,
    pictures: u64,
    spans: usize,
    batches: usize,
    triangles: usize,
    max_source_bytes: u64,
    /// Probe only: triangles sent back to the layered path because their
    /// flags were not certified, or because their footprint exceeded the
    /// source arena.
    fallback_flags: usize,
    fallback_footprint: usize,
    /// `LYCORIS_ORDERED_ALPHA_ROUTE=ordered` keeps every admitted run on
    /// this engine, for measuring against the cost choice.
    always_ordered: bool,
    /// Metal: pass breaks cost whole-target loads and stores.
    tile_based: bool,
    /// Probe only: runs (and their triangles) the cost choice sent back to
    /// the layered path.
    layered_runs: usize,
    layered_triangles: usize,
}

impl OrderedAlpha {
    pub(super) fn new_if_enabled(
        owner: &super::ordered_alpha_admission::Owner,
        camera: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
        feedback: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> io::Result<Option<Self>> {
        let device = owner.device();
        if !owner.supports(samples) {
            return Ok(None);
        }
        let gpu = match super::ordered_alpha_admission::scoped_attempt(device, || {
            gpu::Gpu::new(
                device,
                camera,
                material,
                feedback,
                samples,
                front_face(),
                include_str!("scene_pass.wgsl"),
                owner.targets(),
            )
            .map_err(|error| error.to_string())
        }) {
            Ok(gpu) => gpu,
            Err(error) => {
                owner.revoke();
                eprintln!("ORDEREDALPHA legacy: optional pipeline creation failed: {error}");
                return Ok(None);
            }
        };
        Ok(Some(Self {
            #[cfg(test)]
            test_receipt: TestReceipt::default(),
            gpu: Some(gpu),
            owner: owner.clone(),
            projected_failed: false,
            warned_target: false,
            probe: std::env::var_os("LYCORIS_ORDERED_ALPHA_PROBE").is_some(),
            pictures: 0,
            spans: 0,
            batches: 0,
            triangles: 0,
            max_source_bytes: 0,
            fallback_flags: 0,
            fallback_footprint: 0,
            always_ordered: std::env::var_os("LYCORIS_ORDERED_ALPHA_ROUTE")
                .is_some_and(|value| value == "ordered"),
            tile_based: device.adapter_info().backend == wgpu::Backend::Metal,
            layered_runs: 0,
            layered_triangles: 0,
        }))
    }

    /// All decisions and allocations precede the first clear/capture. Returning
    /// false therefore means the caller may safely execute its whole legacy call.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        scene: &ScenePass,
        encoder: &mut impl encoder::ColourEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        state: &ClipState,
        camera: &wgpu::BindGroup,
        allow_sub_camera: bool,
        ranges: &[ScenePassRange],
    ) -> io::Result<bool> {
        // The first slice leaves portrait and authored multipass producers on
        // their complete existing path. No partially delayed colour crosses them.
        if !allow_sub_camera {
            return Ok(false);
        }
        #[cfg(test)]
        if scene.feedback_reference_per_triangle {
            return Ok(false);
        }
        if !self.admits(scene, target)? {
            return Ok(false);
        }
        let size = target_size(target);
        let mut fallbacks = [0usize; 2];
        let mut units = plan(scene, state, target, ranges, size, &mut fallbacks)?;
        self.fallback_flags += fallbacks[0];
        self.fallback_footprint += fallbacks[1];
        if !self.always_ordered {
            units = self.route(scene, state, target, units)?;
        }
        if !units.iter().any(|unit| matches!(unit, Unit::Alpha(_))) {
            return Ok(false);
        }
        let gpu = self.gpu.as_mut().expect("admitted engine");
        // Prepare every immutable descriptor while the target still has its
        // original contents. This call has one size/resource generation; each
        // PreparedSpan also retains its own mask handle to make ownership explicit.
        let device = gpu.device().clone();
        let preparation = super::ordered_alpha_admission::scoped_attempt(&device, || {
            for unit in &mut units {
                if let Unit::Alpha(run) = unit {
                    run.prepared = Some(
                        gpu.prepare(target.colour, &run.batches)
                            .map_err(|error| error.to_string())?,
                    );
                }
            }
            Ok(())
        });
        if let Err(error) = preparation {
            // No encoder commands or attachment writes have happened. Release
            // every prepared binding and the possibly invalid target generation
            // before the caller executes its complete legacy colour call.
            drop(units);
            self.gpu = None;
            self.owner.revoke();
            eprintln!("ORDEREDALPHA legacy: optional resource preparation failed: {error}");
            return Ok(false);
        }
        if target.clear_colour.is_some() || target.clear_depth {
            let _pass = encoder
                .raw()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene colour clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target.colour,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: target
                                .clear_colour
                                .map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: if target.clear_depth {
                                wgpu::LoadOp::Clear(1.0)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
        }
        let unit_count = units.len();
        for (index, unit) in units.into_iter().enumerate() {
            let local_target = SceneColourTarget {
                colour: target.colour,
                depth: target.depth,
                resolve: if index + 1 == unit_count {
                    target.resolve
                } else {
                    None
                },
                clear_colour: None,
                clear_depth: false,
                viewport: target.viewport,
                scissor: target.scissor,
            };
            match unit {
                Unit::Legacy(ranges) => scene.encode_colour_draws_legacy(
                    encoder,
                    snapshot,
                    source,
                    &local_target,
                    state,
                    camera,
                    allow_sub_camera,
                    ranges,
                )?,
                Unit::Alpha(run) => {
                    // Never split inside a capture/compute dependency. This is
                    // compatible with serial or optional parallel encoder owners.
                    encoder.before_colour_group()?;
                    gpu.encode(
                        encoder.raw(),
                        target.colour,
                        target.depth,
                        local_target.resolve,
                        target.viewport,
                        run.prepared.as_ref().expect("all spans preflighted"),
                        |pass, batch, gpu| {
                            record(scene, state, camera, source, pass, &run, batch, gpu)
                        },
                    )?;
                    #[cfg(test)]
                    {
                        self.test_receipt.spans += 1;
                        self.test_receipt.batches += run.batches.len();
                        self.test_receipt.triangles += run.triangles.len();
                        self.test_receipt.initializations += 1;
                        self.test_receipt.commits += 1;
                    }
                    if self.probe {
                        self.spans += 1;
                        self.batches += run.batches.len();
                        self.triangles += run.triangles.len();
                        self.max_source_bytes = self.max_source_bytes.max(
                            run.batches
                                .iter()
                                .map(|b| b.source_bytes)
                                .max()
                                .unwrap_or(0),
                        );
                    }
                }
            }
        }
        Ok(true)
    }

    /// Send each Alpha run down the cheaper of the two exact paths: few
    /// dependency layers (a handful of screen-sized triangles) draw layered,
    /// many (particles, a fading model) stay ordered. Both give the same
    /// picture; only the GPU time differs.
    fn route(
        &mut self,
        scene: &ScenePass,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        units: Vec<Unit>,
    ) -> io::Result<Vec<Unit>> {
        let size = target_size(target);
        let samples = u64::from(scene.sample_count);
        let target_samples = u64::from(size[0]) * u64::from(size[1]) * samples;
        let (tile_pass, tile_batch) = if self.tile_based {
            (
                target_samples * TILE_PASS_SAMPLE_BYTES,
                target_samples * TILE_BATCH_SAMPLE_BYTES,
            )
        } else {
            (0, 0)
        };
        let mut routed = Vec::with_capacity(units.len());
        for unit in units {
            match unit {
                Unit::Legacy(ranges) => {
                    for range in ranges {
                        push_legacy(&mut routed, range);
                    }
                }
                Unit::Alpha(run) => {
                    let layers = layered_layers(scene, state, target, &run.triangles)?;
                    let layered_bytes: u64 = layers
                        .iter()
                        .map(|&pixels| {
                            LAYERED_PASS_BYTES + tile_pass + pixels * samples * LAYERED_SAMPLE_BYTES
                        })
                        .sum();
                    let ordered_bytes: u64 = run
                        .batches
                        .iter()
                        .map(|batch| {
                            let region = u64::from(batch.region[2]) * u64::from(batch.region[3]);
                            ORDERED_BATCH_BYTES
                                + tile_batch
                                + region * samples * ORDERED_SAMPLE_BYTES
                                + 2 * batch.source_bytes
                        })
                        .sum();
                    let layered = layered_bytes <= ordered_bytes;
                    if self.probe {
                        eprintln!(
                            "ORDEREDALPHA run triangles={} batches={} layers={} layered_mib={} ordered_mib={} route={}",
                            run.triangles.len(),
                            run.batches.len(),
                            layers.len(),
                            layered_bytes >> 20,
                            ordered_bytes >> 20,
                            if layered { "layered" } else { "ordered" }
                        );
                    }
                    if layered {
                        self.layered_runs += 1;
                        self.layered_triangles += run.triangles.len();
                        for triangle in &run.triangles {
                            push_legacy_triangle(&mut routed, triangle);
                        }
                    } else {
                        routed.push(Unit::Alpha(run));
                    }
                }
            }
        }
        Ok(routed)
    }

    /// Whether this engine may draw on `target`: owner, engine and
    /// attachments qualify. Validates the target region when they do.
    fn admits(&mut self, scene: &ScenePass, target: &SceneColourTarget<'_>) -> io::Result<bool> {
        if !self.owner.supports(scene.sample_count) {
            self.gpu = None;
            return Ok(false);
        }
        let Some(gpu) = self.gpu.as_ref() else {
            return Ok(false);
        };
        let texture = target.colour.texture();
        let extent = texture.size();
        let size = target_size(target);
        let depth = target.depth.texture();
        let depth_extent = depth.size();
        let compatible = gpu.supports_target(size)
            && texture.format() == COLOUR_FORMAT
            && texture.sample_count() == scene.sample_count
            && texture.dimension() == wgpu::TextureDimension::D2
            && extent.depth_or_array_layers == 1
            && texture.usage().contains(
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            && depth.format() == DEPTH_FORMAT
            && depth.sample_count() == scene.sample_count
            && depth_extent == extent
            && depth.dimension() == wgpu::TextureDimension::D2
            && depth
                .usage()
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT);
        if !compatible {
            if !self.warned_target {
                eprintln!(
                    "ORDEREDALPHA legacy target: incompatible attachments or accumulator exceeds device limits"
                );
                self.warned_target = true;
            }
            return Ok(false);
        }
        validate_target_region(target, size)?;
        Ok(true)
    }

    /// The engine for class110 projected shadows on `target`; `None` keeps
    /// them on the layered feedback path. A collector failure affects only
    /// projected shadows.
    pub(super) fn projected(
        &mut self,
        scene: &ScenePass,
        target: &SceneColourTarget<'_>,
    ) -> io::Result<Option<&gpu::Gpu>> {
        #[cfg(test)]
        if scene.feedback_reference_per_triangle {
            return Ok(None);
        }
        // On DX12 a projected batch of more than one primitive draws wrong
        // samples: the ParCame battle (laggy_battle_new, ticks 1416/1500)
        // showed dotted lines where a chameleon's SHADOW_00 meets the target
        // cursor. One primitive per batch, the layered projected path, or the
        // same GPU through Vulkan all match the layered picture exactly; scene
        // records batch correctly. Projected shadows are a few triangles, so
        // they stay layered there (the battle's GPU time is unchanged).
        if self.projected_failed
            || self
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.device().adapter_info().backend == wgpu::Backend::Dx12)
            || !self.admits(scene, target)?
            || !self.build_projected()
        {
            return Ok(None);
        }
        Ok(self.gpu.as_ref())
    }

    /// Build the class110 collectors ahead of the first projected shadow,
    /// where [`Self::projected`] would use them.
    pub(super) fn prewarm_projected(&mut self) {
        if !self
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.device().adapter_info().backend == wgpu::Backend::Dx12)
        {
            self.build_projected();
        }
    }

    /// The class110 collectors, built once from the scene collector source;
    /// false (and layered projected shadows from then on) if that fails.
    fn build_projected(&mut self) -> bool {
        if self.projected_failed {
            return false;
        }
        let Some(engine) = self.gpu.as_mut() else {
            return false;
        };
        let device = engine.device().clone();
        let built = super::ordered_alpha_admission::scoped_attempt(&device, || {
            engine
                .ensure_projected(|source| {
                    super::projected::projected_source(&source, gpu::PROJECTED_ROWS)
                })
                .map_err(|error| error.to_string())
        });
        if let Err(error) = built {
            self.projected_failed = true;
            eprintln!("ORDEREDALPHA projected shadows layered: collector creation failed: {error}");
            return false;
        }
        true
    }

    /// Prepare every projected span before any is encoded. `None` returns
    /// them all to the layered path with nothing yet written, as `encode`
    /// does for its whole call.
    pub(super) fn prepare_projected(
        &mut self,
        colour: &wgpu::TextureView,
        spans: &[(Vec<gpu::BatchPlan>, Vec<Vec<[[f32; 4]; 4]>>)],
    ) -> Option<Vec<gpu::PreparedSpan>> {
        let gpu = self.gpu.as_mut()?;
        let device = gpu.device().clone();
        let prepared = super::ordered_alpha_admission::scoped_attempt(&device, || {
            spans
                .iter()
                .map(|(plans, rows)| gpu.prepare_projected(colour, plans, rows))
                .collect::<io::Result<Vec<_>>>()
                .map_err(|error| error.to_string())
        });
        match prepared {
            Ok(prepared) => Some(prepared),
            Err(error) => {
                self.gpu = None;
                self.owner.revoke();
                eprintln!("ORDEREDALPHA legacy: optional resource preparation failed: {error}");
                None
            }
        }
    }

    pub(super) fn gpu(&self) -> Option<&gpu::Gpu> {
        self.gpu.as_ref()
    }

    /// Account one encoded projected span.
    pub(super) fn projected_span(&mut self, batches: &[gpu::BatchPlan], triangles: usize) {
        #[cfg(test)]
        {
            self.test_receipt.projected_spans += 1;
            self.test_receipt.projected_triangles += triangles;
        }
        if self.probe {
            self.spans += 1;
            self.batches += batches.len();
            self.triangles += triangles;
            self.max_source_bytes = self.max_source_bytes.max(
                batches
                    .iter()
                    .map(|batch| batch.source_bytes)
                    .max()
                    .unwrap_or(0),
            );
        }
    }

    pub(super) fn finish_picture(&mut self) {
        if !self.probe {
            return;
        }
        self.pictures += 1;
        eprintln!(
            "ORDEREDALPHA picture={} spans={} batches={} triangles={} max_source_bytes={} fallback_flags={} fallback_footprint={} layered_runs={} layered_triangles={}",
            self.pictures,
            self.spans,
            self.batches,
            self.triangles,
            self.max_source_bytes,
            self.fallback_flags,
            self.fallback_footprint,
            self.layered_runs,
            self.layered_triangles
        );
        self.layered_runs = 0;
        self.layered_triangles = 0;
        self.fallback_flags = 0;
        self.fallback_footprint = 0;
        self.spans = 0;
        self.batches = 0;
        self.triangles = 0;
        self.max_source_bytes = 0;
    }
}

fn target_size(target: &SceneColourTarget<'_>) -> [u32; 2] {
    let extent = target.colour.texture().size();
    [extent.width, extent.height]
}

fn validate_target_region(target: &SceneColourTarget<'_>, size: [u32; 2]) -> io::Result<()> {
    if let Some(viewport) = target.viewport {
        gpu::validate_rect(viewport, size)?;
    }
    // Empty scissors are left to the unchanged legacy path before planning.
    if let Some([x, y, width, height]) = target.scissor {
        if x.checked_add(width).is_none_or(|end| end > size[0])
            || y.checked_add(height).is_none_or(|end| end > size[1])
        {
            return Err(other("ordered Alpha scene scissor is outside its target"));
        }
    }
    if let Some(resolve) = target.resolve {
        let texture = resolve.texture();
        if texture.format() != COLOUR_FORMAT
            || texture.sample_count() != 1
            || texture.size() != target.colour.texture().size()
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(other(
                "ordered Alpha final resolve does not match the scene target",
            ));
        }
    }
    Ok(())
}

fn flush_alpha(
    units: &mut Vec<Unit>,
    triangles: &mut Vec<Triangle>,
    size: [u32; 2],
    samples: u32,
) -> io::Result<()> {
    if triangles.is_empty() {
        return Ok(());
    }
    let footprints: Vec<_> = triangles.iter().map(|t| t.footprint).collect();
    let batches = gpu::plan_batches(size, samples, &footprints, gpu::SOURCE_BYTES)?;
    units.push(Unit::Alpha(AlphaRun {
        triangles: std::mem::take(triangles),
        batches,
        prepared: None,
    }));
    Ok(())
}
/// One triangle back on the layered path, extending the previous range when
/// it is the next triangle of the same submission.
fn push_legacy_triangle(units: &mut Vec<Unit>, triangle: &Triangle) {
    let submission = triangle.submission..triangle.submission + 1;
    if let Some(Unit::Legacy(ranges)) = units.last_mut()
        && let Some(last) = ranges.last_mut()
        && last.submissions == submission
        && let Some(indices) = last.indices.as_mut()
        && indices.end == triangle.index
    {
        indices.end += 3;
        return;
    }
    push_legacy(
        units,
        ScenePassRange {
            submissions: submission,
            indices: Some(triangle.index..triangle.index + 3),
        },
    );
}

/// The passes the layered path would spend on `triangles`, as the pixel
/// area each one snapshots: its dependency layers for each stretch of Alpha
/// triangles, and one empty pass for each stretch of bridged Adds, which it
/// draws apart. A footprint it cannot bound covers the whole target.
fn layered_layers(
    scene: &ScenePass,
    state: &ClipState,
    target: &SceneColourTarget<'_>,
    triangles: &[Triangle],
) -> io::Result<Vec<u64>> {
    let size = target_size(target);
    let whole = PixelBounds {
        minimum: [0.0; 2],
        maximum: [f64::from(size[0]), f64::from(size[1])],
    };
    let mut passes = Vec::new();
    for stretch in triangles.chunk_by(|a, b| a.footprint.additive == b.footprint.additive) {
        if stretch[0].footprint.additive {
            passes.push(0);
            continue;
        }
        let count = u32::try_from(stretch.len())
            .ok()
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(|| other("ordered Alpha run triangle count overflow"))?;
        let mut bounds = vec![whole; stretch.len()];
        let (layers, _) = layer_spatial_feedback_footprints(0, count, |index| {
            let triangle = stretch[(index / 3) as usize];
            let coverage =
                scene.feedback_triangle_coverage(state, target, triangle.item, triangle.index);
            if let Some(coverage) = &coverage {
                bounds[(index / 3) as usize] = coverage.bounds;
            }
            coverage
        })?;
        for layer in layers {
            let mut union: Option<PixelBounds> = None;
            for index in layer.into_iter().flat_map(|range| range.step_by(3)) {
                let next = bounds[(index / 3) as usize];
                union = Some(union.map_or(next, |union| PixelBounds {
                    minimum: [
                        union.minimum[0].min(next.minimum[0]),
                        union.minimum[1].min(next.minimum[1]),
                    ],
                    maximum: [
                        union.maximum[0].max(next.maximum[0]),
                        union.maximum[1].max(next.maximum[1]),
                    ],
                }));
            }
            let area = union.map_or(0.0, |union| {
                let width = union.maximum[0].min(whole.maximum[0]) - union.minimum[0].max(0.0);
                let height = union.maximum[1].min(whole.maximum[1]) - union.minimum[1].max(0.0);
                width.max(0.0) * height.max(0.0)
            });
            passes.push(area as u64);
        }
    }
    Ok(passes)
}

fn push_legacy(units: &mut Vec<Unit>, range: ScenePassRange) {
    if let Some(Unit::Legacy(ranges)) = units.last_mut() {
        ranges.push(range);
    } else {
        units.push(Unit::Legacy(vec![range]));
    }
}

fn plan(
    scene: &ScenePass,
    state: &ClipState,
    target: &SceneColourTarget<'_>,
    ranges: &[ScenePassRange],
    size: [u32; 2],
    fallbacks: &mut [usize; 2],
) -> io::Result<Vec<Unit>> {
    let mut result = Vec::new();
    let mut pending = Vec::new();
    // Add records admitted after the pending span's last Alpha triangle, with
    // the triangles each contributed. A flush returns them to legacy.
    let mut trailing: Vec<(ScenePassRange, usize)> = Vec::new();
    for range in ranges {
        let units = if range.indices.is_some() {
            vec![range.clone()]
        } else {
            isolate_pass_ranges(
                &state.draws,
                range.submissions.clone(),
                |_, (item, _, count)| {
                    let item = scene
                        .items
                        .get(item)
                        .ok_or_else(|| other("ordered Alpha submission has no item"))?;
                    Ok(
                        if count != 0 && !item.shadow && item.key.blend == BlendMode::Alpha {
                            PassIsolation::Submission
                        } else {
                            PassIsolation::Ordinary
                        },
                    )
                },
            )?
        };
        for unit in units {
            if unit.indices.is_some() {
                // Prevalidate legacy ranges too. No late invalid range may be
                // discovered after a preceding Alpha span or clear is recorded.
                scene.range_triangle_draw(&state.draws, &unit)?;
            }
            let selected = state
                .draws
                .get(unit.submissions.clone())
                .ok_or_else(|| other("ordered Alpha span leaves the prepared order"))?;
            // Validate material/camera ownership for every selected ordinary or
            // fallback draw, not only those accepted into a new capture batch.
            for &(item, start, count) in selected {
                start
                    .checked_add(count)
                    .ok_or_else(|| other("ordered Alpha prepared index range overflow"))?;
                if count == 0 {
                    continue;
                }
                let item_ref = scene
                    .items
                    .get(item)
                    .ok_or_else(|| other("ordered Alpha draw has no item"))?;
                if item_ref.shadow {
                    continue;
                }
                if scene.materials.bind(item_ref.material).is_none()
                    || !scene.pipelines.contains_key(&item_ref.key)
                {
                    return Err(other(
                        "ordered Alpha prepared draw has no material or pipeline",
                    ));
                }
                let paint = scene
                    .list
                    .items
                    .get(item)
                    .ok_or_else(|| other("ordered Alpha draw has no camera owner"))?;
                if paint.screen_locked && scene.sub_camera.is_none() {
                    return Err(other("ordered Alpha SubCamera receipt is absent"));
                }
            }
            // A run of records with no surviving indices (wholly clipped)
            // records no colour draw on either path, so it must not end the
            // pending Alpha run. Each such boundary cost a whole span: ReMiX
            // 500/19's star field had 17 per picture, separated only by empty
            // records.
            if unit.indices.is_none() && selected.iter().all(|&(_, _, count)| count == 0) {
                continue;
            }
            let blend = match selected {
                [(item, _, count)] if *count != 0 => scene
                    .items
                    .get(*item)
                    .filter(|item| !item.shadow)
                    .map(|item| item.key.blend),
                _ => None,
            };
            // An Add record joins only a pending span. Otherwise each one
            // between two Alpha records (a fading model's glow layer) ends the
            // span, and every span repeats the capture/blend/commit passes.
            let additive = blend == Some(BlendMode::Add) && !pending.is_empty();
            if blend != Some(BlendMode::Alpha) && !additive {
                flush_run(
                    &mut result,
                    &mut pending,
                    &mut trailing,
                    size,
                    scene.sample_count,
                )?;
                push_legacy(&mut result, unit);
                continue;
            }
            let (item, start, count) = if unit.indices.is_some() {
                scene.range_triangle_draw(&state.draws, &unit)?
            } else {
                selected[0]
            };
            if count % 3 != 0 {
                return Err(other("ordered Alpha received a partial triangle"));
            }
            let end = start
                .checked_add(count)
                .ok_or_else(|| other("ordered Alpha index range overflow"))?;
            let mut staged = Vec::new();
            let mut refused = false;
            for index in (start..end).step_by(3) {
                if scene.alpha_test_discards_triangle(state, item, index) {
                    continue;
                }
                let Some(fba) = uniform_fba(scene, state, item, index) else {
                    fallbacks[0] += 1;
                    if additive {
                        refused = true;
                        break;
                    }
                    flush_run(
                        &mut result,
                        &mut pending,
                        &mut trailing,
                        size,
                        scene.sample_count,
                    )?;
                    push_legacy(
                        &mut result,
                        ScenePassRange {
                            submissions: unit.submissions.clone(),
                            indices: Some(index..index + 3),
                        },
                    );
                    continue;
                };
                let scissor = target.scissor.unwrap_or([0, 0, size[0], size[1]]);
                let bounds = if scene.list.items[item].screen_locked
                    && state.sub_camera_clip_rows.is_none()
                {
                    None // No exact SubCamera rows: admit the whole active scissor.
                } else {
                    scene.feedback_triangle_bounds(state, target, item, index)
                };
                let rect = if let Some(bounds) = bounds {
                    let x0 = (bounds.minimum[0] as u32).max(scissor[0]);
                    let y0 = (bounds.minimum[1] as u32).max(scissor[1]);
                    let x1 = (bounds.maximum[0] as u32).min(scissor[0] + scissor[2]);
                    let y1 = (bounds.maximum[1] as u32).min(scissor[1] + scissor[3]);
                    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
                } else {
                    scissor
                };
                if rect[2] == 0 || rect[3] == 0 {
                    continue;
                }
                gpu::validate_rect(rect, size)?;
                let source_bytes = u64::from(rect[2])
                    .checked_mul(u64::from(rect[3]))
                    .and_then(|n| {
                        n.checked_mul(u64::from(scene.sample_count) * gpu::SOURCE_RECORD_BYTES)
                    })
                    .ok_or_else(|| other("ordered Alpha primitive footprint size overflow"))?;
                if source_bytes > gpu::SOURCE_BYTES {
                    fallbacks[1] += 1;
                    if additive {
                        refused = true;
                        break;
                    }
                    // A large or uncertain primitive alone cannot fit. Decide
                    // the exact legacy boundary now, before any target write;
                    // other small footprints at this resolution remain eligible.
                    flush_run(
                        &mut result,
                        &mut pending,
                        &mut trailing,
                        size,
                        scene.sample_count,
                    )?;
                    push_legacy(
                        &mut result,
                        ScenePassRange {
                            submissions: unit.submissions.clone(),
                            indices: Some(index..index + 3),
                        },
                    );
                    continue;
                }
                let triangle = Triangle {
                    submission: unit.submissions.start,
                    item,
                    index,
                    footprint: gpu::Footprint {
                        rect,
                        fba,
                        additive,
                    },
                };
                if additive {
                    staged.push(triangle);
                } else {
                    pending.push(triangle);
                    // A later Alpha triangle now follows the admitted Adds.
                    trailing.clear();
                }
            }
            if additive {
                if refused {
                    // Its exact boundary stays the ordinary path's.
                    flush_run(
                        &mut result,
                        &mut pending,
                        &mut trailing,
                        size,
                        scene.sample_count,
                    )?;
                    push_legacy(&mut result, unit);
                } else if !staged.is_empty() {
                    trailing.push((unit, staged.len()));
                    pending.extend(staged);
                }
            }
        }
    }
    flush_run(
        &mut result,
        &mut pending,
        &mut trailing,
        size,
        scene.sample_count,
    )?;
    Ok(result)
}

/// Close the pending span. Add records after its last Alpha triangle were
/// admitted only to bridge to a later Alpha record; none came, so they return
/// to the ordinary path in their original order.
fn flush_run(
    units: &mut Vec<Unit>,
    pending: &mut Vec<Triangle>,
    trailing: &mut Vec<(ScenePassRange, usize)>,
    size: [u32; 2],
    samples: u32,
) -> io::Result<()> {
    let tail: usize = trailing.iter().map(|(_, count)| count).sum();
    pending.truncate(pending.len() - tail);
    flush_alpha(units, pending, size, samples)?;
    for (range, _) in trailing.drain(..) {
        push_legacy(units, range);
    }
    Ok(())
}

/// FBA is flat per primitive. Certify only identical final retained flag bytes
/// across all three actual submitted indices, using exact package ownership.
/// Late Fresnel/UV uploads clone these bytes and change only UV/alpha, not flags
/// or positions. Particles use the expanded bytes uploaded for this camera,
/// with their own package-local item and vertex ranges.
fn uniform_fba(
    scene: &ScenePass,
    state: &ClipState,
    item_index: usize,
    triangle: u32,
) -> Option<bool> {
    let item = scene.items.get(item_index)?;
    let particle_bytes =
        (item_index >= scene.particle_offset.item_base).then(|| scene.particle_scratch.borrow());
    let (vertices, vertex_base, local_item) = if let Some(bytes) = &particle_bytes {
        (
            bytes.as_slice(),
            scene.particle_offset.vertex_base,
            scene
                .particles
                .items
                .get(item_index - scene.particle_offset.item_base)?,
        )
    } else {
        let package = scene
            .offsets
            .partition_point(|o| o.item_base <= item_index)
            .checked_sub(1)?;
        let offset = scene.offsets.get(package)?;
        let build = scene.builds.get(package)?;
        (
            build.vertex_bytes.as_slice(),
            offset.vertex_base,
            build.items.get(item_index.checked_sub(offset.item_base)?)?,
        )
    };
    let begin = usize::try_from(triangle)
        .ok()?
        .checked_sub(state.index_base)?;
    let indices = state.output.get(begin..begin.checked_add(3)?)?;
    let mut same = None;
    for &index in indices {
        let local = usize::try_from(index).ok()?.checked_sub(vertex_base)?;
        if local
            .checked_sub(local_item.vertex_base)
            .is_none_or(|relative| relative >= local_item.vertex_count)
        {
            return None;
        }
        let start = local.checked_mul(VERTEX_STRIDE_BYTES)?;
        let vertex = vertices.get(start..start.checked_add(VERTEX_STRIDE_BYTES)?)?;
        let flags = u32::from_le_bytes(vertex[24..28].try_into().ok()?);
        // Unknown flags may acquire geometry semantics. Admit only today's
        // known non-point flags. FLAG_SCREEN_CAPTURE changes only the texel
        // source (the CFilterTexture capture under the fragment, a copy taken
        // before bucket 8, not the target), so its footprint is the triangle's;
        // left out, every camouflage triangle (ParCame) fell back to one
        // destination snapshot per overlap layer.
        let known = FLAG_TEXTURED
            | FLAG_PREMULTIPLY
            | FLAG_ALPHA_TEST
            | FLAG_FOGGED
            | FLAG_SPHERE_MAP
            | FLAG_GS_ADD_TRUNCATE
            | FLAG_GS_SUBTRACT_CEIL
            | FLAG_FRAMEBUFFER_ALPHA
            | FLAG_SCREEN_CAPTURE;
        if flags & !known != 0 || (flags & FLAG_TEXTURED != 0) != item.key.textured {
            return None;
        }
        if same.is_some_and(|previous| previous != flags) {
            return None;
        }
        same = Some(flags);
    }
    same.map(|flags| flags & FLAG_FRAMEBUFFER_ALPHA != 0)
}

fn record(
    scene: &ScenePass,
    _state: &ClipState,
    camera: &wgpu::BindGroup,
    source: &wgpu::BindGroup,
    pass: &mut wgpu::RenderPass<'_>,
    run: &AlphaRun,
    batch_index: usize,
    gpu: &gpu::Gpu,
) -> io::Result<()> {
    let batch = &run.batches[batch_index];
    let triangles = &run.triangles[batch.first..batch.first + batch.footprints.len()];
    pass.set_bind_group(0, camera, &[]);
    pass.set_bind_group(2, source, &[]);
    pass.set_vertex_buffer(0, scene.vertices.slice(..));
    pass.set_index_buffer(scene.indices.slice(..), wgpu::IndexFormat::Uint32);
    let mut pipeline = None;
    let mut material = None;
    let mut sub = false;
    let mut stats = scene.draw_stats.get();
    let mut ordinal = 0;
    while ordinal < triangles.len() {
        let triangle = &triangles[ordinal];
        let item = &scene.items[triangle.item];
        let use_sub = scene.list.items[triangle.item].screen_locked;
        if use_sub != sub {
            pass.set_bind_group(
                0,
                if use_sub {
                    &scene.sub_camera_bind
                } else {
                    camera
                },
                &[],
            );
            sub = use_sub;
        }
        let slot = ordinal / gpu::PRIMITIVES_PER_TARGET;
        let key = (item.key.depth_write, item.key.cull == Cull::Back, slot);
        if pipeline != Some(key) {
            pass.set_pipeline(gpu.pipeline(key.0, key.1, ordinal));
            pipeline = Some(key);
            stats.pipeline_sets += 1;
        }
        if material != Some(item.material) {
            pass.set_bind_group(
                1,
                scene
                    .materials
                    .bind(item.material)
                    .expect("preflight material"),
                &[],
            );
            material = Some(item.material);
            stats.material_sets += 1;
        }
        // Primitive IDs start at zero for each indexed draw. The instance
        // carries this group's first batch-local ordinal, including when a
        // binding change splits a batch. Keep the original prepared index
        // stream, final vertex bytes and source order; only adjacent compatible
        // triangles in this one batch may share a hardware draw.
        let mut end = ordinal + 1;
        if gpu.uses_primitive_index() {
            while end < triangles.len() {
                let next = &triangles[end];
                let next_item = &scene.items[next.item];
                if triangles[end - 1].index.checked_add(3) != Some(next.index)
                    || end / gpu::PRIMITIVES_PER_TARGET != slot
                    || next_item.key != item.key
                    || next_item.material != item.material
                    || scene.list.items[next.item].screen_locked != use_sub
                {
                    break;
                }
                end += 1;
            }
        }
        // The descriptor uses this exact conservative coverage function with
        // the same camera/viewport and final retained positions. Its two-pixel
        // padding includes every covered pixel/sample; no shader OOB discard
        // or narrowed per-triangle scissor is used to conceal a bad bound.
        pass.draw_indexed(
            triangle.index..triangles[end - 1].index + 3,
            0,
            ordinal as u32..ordinal as u32 + 1,
        );
        stats.draw_calls += 1;
        stats.logical_draws += (end - ordinal) as u64;
        ordinal = end;
    }
    scene.draw_stats.set(stats);
    Ok(())
}
