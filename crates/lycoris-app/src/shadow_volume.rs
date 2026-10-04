//! World-space volume counter pass. The owner supplies the same world-to-clip
//! transform and depth convention as the receiving scene, then resolves colour.
//!
//! [`ShadowVolume::upload`] mints one buffer per call and is what a one-shot
//! capture wants. A frame that redraws the same casters every tick wants
//! [`RetainedVolumes`] instead: one grow-only vertex buffer per caster volume,
//! keyed by the caster's placement identity in the uploaded scene, rewritten
//! only when that volume's own identity word changes, and **one** shared
//! world-to-clip binding for the whole set, because every volume in a frame is
//! drawn with the frame's single camera.
use egui_wgpu::wgpu::{self, util::DeviceExt};
use std::io;

pub struct ShadowVolume {
    pipeline: wgpu::RenderPipeline,
    touched: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    samples: u32,
    reuse_batch_bindings: bool,
    draw_stats: std::cell::Cell<VolumeDrawStats>,
}

/// Observed volume commands, excluding the batch's copy/prime/resolve draws.
/// A draw call need not pass depth/stencil; this is not a visible-sample count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VolumeDrawStats {
    pub draw_calls: u64,
    pub empty_scissors: u64,
    pub pipeline_sets: u64,
    pub transform_sets: u64,
    pub vertex_sets: u64,
    pub scissor_sets: u64,
}

impl VolumeDrawStats {
    fn add(&mut self, other: Self) {
        self.draw_calls += other.draw_calls;
        self.empty_scissors += other.empty_scissors;
        self.pipeline_sets += other.pipeline_sets;
        self.transform_sets += other.transform_sets;
        self.vertex_sets += other.vertex_sets;
        self.scissor_sets += other.scissor_sets;
    }
}

pub struct VolumeSubmission {
    vertices: wgpu::Buffer,
    vertex_bytes: std::ops::Range<u64>,
    /// Arena offset in Float32x3 vertices; zero for independent buffers.
    first_vertex: u32,
    transform: wgpu::BindGroup,
    count: u32,
    clip_rows: lycoris_assets::skin::MatrixRows,
    /// `[min x, min y, max x, max y]` in NDC, or `None` when any vertex has a
    /// nonpositive homogeneous `W` and the projected extent is therefore not a
    /// rectangle. The engine scissors the counter pass to the volume's own
    /// screen extent; an unrepresentable extent falls back to the whole target
    /// rather than to an invented rectangle.
    ndc_bounds: Option<[f32; 4]>,
}

impl VolumeSubmission {
    pub fn matches_transform(&self, rows: &lycoris_assets::skin::MatrixRows) -> bool {
        self.clip_rows
            .iter()
            .flatten()
            .zip(rows.iter().flatten())
            .all(|(a, b)| a.to_bits() == b.to_bits())
    }

    /// The counter pass's scissor rectangle for a target of this size, in
    /// pixels, clipped to the target. `None` keeps the whole target.
    pub fn scissor(&self, width: u32, height: u32) -> Option<[u32; 4]> {
        scissor_rect(self.ndc_bounds?, width, height)
    }
}

/// `[min x, min y, max x, max y]` in NDC to `[x, y, width, height]` in pixels.
///
/// Clip Y grows upward and framebuffer rows grow downward, so the maximum NDC
/// Y is the first row. Edges round outward, because a scissor that clips a
/// partially covered pixel would silently drop coverage the counter needs.
#[must_use]
pub fn scissor_rect(bounds: [f32; 4], width: u32, height: u32) -> Option<[u32; 4]> {
    if width == 0 || height == 0 || !bounds.iter().all(|value| value.is_finite()) {
        return None;
    }
    let pixels = |value: f32, size: u32, flip: bool| {
        let normalized = if flip {
            0.5 - 0.5 * value
        } else {
            0.5 + 0.5 * value
        };
        (normalized * size as f32).clamp(0.0, size as f32)
    };
    let left = pixels(bounds[0], width, false).floor() as u32;
    let right = pixels(bounds[2], width, false).ceil() as u32;
    let top = pixels(bounds[3], height, true).floor() as u32;
    let bottom = pixels(bounds[1], height, true).ceil() as u32;
    let left = left.min(width);
    let top = top.min(height);
    let right = right.clamp(left, width);
    let bottom = bottom.clamp(top, height);
    Some([left, top, right - left, bottom - top])
}

pub(crate) fn intersect_scissor(rect: [u32; 4], limit: [u32; 4]) -> [u32; 4] {
    let x = rect[0].max(limit[0]);
    let y = rect[1].max(limit[1]);
    let right = rect[0]
        .saturating_add(rect[2])
        .min(limit[0].saturating_add(limit[2]));
    let bottom = rect[1]
        .saturating_add(rect[3])
        .min(limit[1].saturating_add(limit[3]));
    [x, y, right.saturating_sub(x), bottom.saturating_sub(y)]
}

/// The volume's projected NDC extent, or `None` when a vertex is not in front
/// of the camera.
fn ndc_bounds(
    vertices: &[[f32; 3]],
    world_to_clip: &lycoris_assets::skin::MatrixRows,
) -> Option<[f32; 4]> {
    // A fully clipped volume covers no sample. Previously even a volume
    // entirely behind the camera returned None (the whole target), making
    // invisible map volumes block disjoint batching and force full resolves.
    if outside_clip_volume(vertices, world_to_clip) {
        return Some([0.0; 4]);
    }
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut crosses = false;
    for vertex in vertices {
        let clip = to_clip(vertex, world_to_clip);
        if !clip.iter().all(|value| value.is_finite()) {
            return None;
        }
        if clip[3] <= 0. {
            crosses = true;
            break;
        }
        let x = clip[0] / clip[3];
        let y = clip[1] / clip[3];
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        bounds[0] = bounds[0].min(x);
        bounds[1] = bounds[1].min(y);
        bounds[2] = bounds[2].max(x);
        bounds[3] = bounds[3].max(y);
    }
    if crosses && crate::shadow_pass::probe().legacy_bounds {
        return None;
    }
    if crosses {
        // A volume with a vertex on or behind the camera plane used to keep the
        // whole target, which made it overlap every other volume — so it could
        // share no batch, and its resolve and the next batch's carry copy both
        // covered the whole screen. The rasteriser does not draw the part behind
        // the near plane at all, so the extent it can reach is the extent of the
        // **near-clipped** triangles, which is what this computes.
        bounds = near_clipped_bounds(vertices, world_to_clip)?;
    }
    // A clipped volume still covers everything its unclipped part reaches, so
    // the extent is intersected with the target, never extrapolated past it.
    bounds[0] = bounds[0].max(-1.);
    bounds[1] = bounds[1].max(-1.);
    bounds[2] = bounds[2].min(1.);
    bounds[3] = bounds[3].min(1.);
    (bounds[0] <= bounds[2] && bounds[1] <= bounds[3]).then_some(bounds)
}

/// Whether this volume's counter draw would cover no sample at all.
///
/// A volume whose projected extent has no area is scissored to nothing, so the
/// counter pass skips its draw and it contributes no stencil. Asking before the
/// upload is what lets the caller leave it out of the vertex arena entirely:
/// the answer is a property of the geometry and the frame's transform, not of
/// whether it was uploaded, so retaining it could only cost bytes.
///
/// `false` is the answer whenever the extent is not a rectangle (the volume
/// keeps the whole target) — being wrong in that direction would drop coverage.
#[must_use]
pub fn draws_nothing(
    vertices: &[[f32; 3]],
    world_to_clip: &lycoris_assets::skin::MatrixRows,
    width: u32,
    height: u32,
) -> bool {
    let Some(bounds) = ndc_bounds(vertices, world_to_clip) else {
        return false;
    };
    scissor_rect(bounds, width, height).is_some_and(|rect| rect[2] == 0 || rect[3] == 0)
}

/// One world position through the world-to-clip rows.
fn to_clip(vertex: &[f32; 3], rows: &lycoris_assets::skin::MatrixRows) -> [f32; 4] {
    std::array::from_fn(|row| {
        ((rows[row][0] * vertex[0] + rows[row][1] * vertex[1]) + rows[row][2] * vertex[2])
            + rows[row][3]
    })
}

/// The projected extent of the volume **after** the near plane has cut it.
///
/// `ndc_bounds`' straight-line projection is undefined once a vertex reaches
/// `w <= 0`, so it used to give up and keep the whole target. The rasteriser
/// does not draw those parts either: it clips every triangle against the clip
/// volume, and the near plane `z >= 0` is the one that removes the geometry
/// behind the eye. Clipping each triangle against that same plane in clip space
/// and projecting what survives therefore gives a rectangle that **contains**
/// every sample the counter draw can touch, which is all a scissor has to do.
///
/// `None` — the whole target — is still the answer when the input is not a
/// triangle list, when a surviving vertex is still not in front of the camera,
/// or when the arithmetic is not finite. Being conservative is never wrong here;
/// being too small would drop coverage the counter needs.
fn near_clipped_bounds(
    vertices: &[[f32; 3]],
    world_to_clip: &lycoris_assets::skin::MatrixRows,
) -> Option<[f32; 4]> {
    if vertices.is_empty() || !vertices.len().is_multiple_of(3) {
        return None;
    }
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut polygon: Vec<[f32; 4]> = Vec::with_capacity(4);
    let mut clipped: Vec<[f32; 4]> = Vec::with_capacity(4);
    for triangle in vertices.as_chunks::<3>().0 {
        polygon.clear();
        for vertex in triangle {
            let clip = to_clip(vertex, world_to_clip);
            if !clip.iter().all(|value| value.is_finite()) {
                return None;
            }
            polygon.push(clip);
        }
        // Sutherland-Hodgman against `z >= 0`, wgpu's near plane.
        clipped.clear();
        for index in 0..polygon.len() {
            let current = polygon[index];
            let next = polygon[(index + 1) % polygon.len()];
            if current[2] >= 0. {
                clipped.push(current);
            }
            if (current[2] >= 0.) != (next[2] >= 0.) {
                let denominator = current[2] - next[2];
                if denominator == 0. || !denominator.is_finite() {
                    return None;
                }
                let t = current[2] / denominator;
                if !t.is_finite() {
                    return None;
                }
                clipped.push(std::array::from_fn(|lane| {
                    current[lane] + (next[lane] - current[lane]) * t
                }));
            }
        }
        for point in &clipped {
            if !point.iter().all(|value| value.is_finite()) || point[3] <= 0. {
                return None;
            }
            let x = point[0] / point[3];
            let y = point[1] / point[3];
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
    }
    // Every triangle was behind the near plane: nothing rasterizes at all.
    if bounds[0] > bounds[2] || bounds[1] > bounds[3] {
        return Some([0.0; 4]);
    }
    Some(bounds)
}

/// Conservatively reject a whole volume against the GPU's homogeneous clip
/// half-spaces. Every triangle lies inside its vertices' world AABB, and each
/// clip plane is affine, so a box strictly outside one plane cannot rasterize.
/// This is deliberately not triangle clipping: a straddling box is retained.
///
/// Evaluate the box in f64 and leave a margin of 32 f32 epsilons times the sum
/// of the absolute dot-product terms. This covers alternative f32 accumulation
/// orders/FMA in the vertex shader; an additional normal-f32 floor covers flush
/// to zero. Nonfinite inputs or possible f32 overflow decline the rejection.
fn outside_clip_volume(vertices: &[[f32; 3]], rows: &lycoris_assets::skin::MatrixRows) -> bool {
    if vertices.is_empty() || !rows.iter().flatten().all(|value| value.is_finite()) {
        return false;
    }
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    for vertex in vertices {
        for axis in 0..3 {
            if !vertex[axis].is_finite() {
                return false;
            }
            minimum[axis] = minimum[axis].min(vertex[axis]);
            maximum[axis] = maximum[axis].max(vertex[axis]);
        }
    }
    let magnitude = |row: usize| {
        let mut sum = f64::from(rows[row][3]).abs();
        for axis in 0..3 {
            sum += f64::from(rows[row][axis]).abs()
                * f64::from(minimum[axis].abs().max(maximum[axis].abs()));
        }
        sum
    };
    let magnitudes: [f64; 4] = std::array::from_fn(magnitude);
    if magnitudes
        .iter()
        .any(|value| *value >= f64::from(f32::MAX) / 2.0)
    {
        return false;
    }
    // (first row, first sign, optional second row). Every expression must be
    // nonnegative inside the clip volume: x+w, w-x, y+w, w-y, z, w-z, w.
    for (first, sign, second) in [
        (0, 1.0, Some(3)),
        (0, -1.0, Some(3)),
        (1, 1.0, Some(3)),
        (1, -1.0, Some(3)),
        (2, 1.0, None),
        (2, -1.0, Some(3)),
        (3, 1.0, None),
    ] {
        let coefficient = |axis: usize| {
            sign * f64::from(rows[first][axis])
                + second.map_or(0.0, |row| f64::from(rows[row][axis]))
        };
        let mut upper = coefficient(3);
        for axis in 0..3 {
            let lane = coefficient(axis);
            upper += lane
                * f64::from(if lane >= 0.0 {
                    maximum[axis]
                } else {
                    minimum[axis]
                });
        }
        let scale = magnitudes[first] + second.map_or(0.0, |row| magnitudes[row]);
        let margin = 32.0 * (f64::from(f32::EPSILON) * scale + f64::from(f32::MIN_POSITIVE));
        if upper < -margin {
            return true;
        }
    }
    false
}

impl ShadowVolume {
    /// Rgba8Unorm at `samples` with Depth24PlusStencil8, increasing depth away
    /// from the camera. No RGB, alpha or depth writes; stencil counts only.
    ///
    /// `samples` is the attachment sample count the counter pass will run
    /// against — 4 for the 1280x720 gate configuration, 1 for the console draw
    /// target, which is the GS's own rasteriser rather than a reduction. The
    /// counter's stencil state is the same either way: increment/decrement wrap
    /// happen per sample, so a one-sample target simply counts once per pixel.
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow volume transform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow volume"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world-space shadow volume"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shadow_volume.wgsl").into()),
        });
        let make_pipeline = |label, state| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::empty(),
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(state),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make_pipeline(
            "shadow volume counter",
            crate::shadow_stencil::counter_state(),
        );
        let mut touched_state = crate::shadow_stencil::counter_state();
        touched_state.stencil.front.pass_op = wgpu::StencilOperation::Replace;
        touched_state.stencil.back.pass_op = wgpu::StencilOperation::Replace;
        touched_state.stencil.write_mask = 16;
        let touched = make_pipeline("shadow counter alpha write coverage", touched_state);
        Self {
            pipeline,
            touched,
            layout,
            samples,
            reuse_batch_bindings: true,
            draw_stats: std::cell::Cell::new(VolumeDrawStats::default()),
        }
    }

    /// Sample count this counter pipeline was built for.
    #[must_use]
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Independent regression reference: same pipeline and bindings, but each
    /// volume binds its original byte slice and draws from local vertex zero.
    pub(crate) fn sliced_reference(&self) -> Self {
        Self {
            pipeline: self.pipeline.clone(),
            touched: self.touched.clone(),
            layout: self.layout.clone(),
            samples: self.samples,
            reuse_batch_bindings: false,
            draw_stats: std::cell::Cell::new(VolumeDrawStats::default()),
        }
    }

    pub fn reset_draw_stats(&self) {
        self.draw_stats.set(VolumeDrawStats::default());
    }

    pub fn draw_stats(&self) -> VolumeDrawStats {
        self.draw_stats.get()
    }

    fn record_draw_stats(&self, stats: VolumeDrawStats) {
        let mut total = self.draw_stats.get();
        total.add(stats);
        self.draw_stats.set(total);
    }

    /// Everything both upload paths refuse before they touch the device: a
    /// volume that is not a triangle list, one over the caller's budget or the
    /// device's buffer limit, and any nonfinite vertex or transform lane.
    fn validate(
        device: &wgpu::Device,
        vertices: &[[f32; 3]],
        world_to_clip: &lycoris_assets::skin::MatrixRows,
        max_vertices: usize,
    ) -> io::Result<(u32, usize)> {
        if vertices.len() > max_vertices
            || !vertices.len().is_multiple_of(3)
            || !vertices
                .iter()
                .flatten()
                .chain(world_to_clip.iter().flatten())
                .all(|v| v.is_finite())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid shadow volume upload",
            ));
        }
        let count = u32::try_from(vertices.len()).map_err(io::Error::other)?;
        let size = vertices
            .len()
            .checked_mul(12)
            .ok_or_else(|| io::Error::other("volume byte size overflow"))?;
        if size as u64 > device.limits().max_buffer_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "volume exceeds GPU buffer limit",
            ));
        }
        Ok((count, size))
    }

    pub fn upload(
        &self,
        device: &wgpu::Device,
        vertices: &[[f32; 3]],
        world_to_clip: &lycoris_assets::skin::MatrixRows,
        max_vertices: usize,
    ) -> io::Result<Option<VolumeSubmission>> {
        let (count, size) = Self::validate(device, vertices, world_to_clip, max_vertices)?;
        if vertices.is_empty() {
            return Ok(None);
        }
        let bounds = ndc_bounds(vertices, world_to_clip);
        let bytes = pack_vertices(vertices, size)?;
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow world vertices"),
            contents: &bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut transform_bytes = [0u8; 64];
        for (chunk, value) in transform_bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(world_to_clip.iter().flatten())
        {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow world-to-clip rows"),
            contents: &transform_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let transform = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow volume transform"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Ok(Some(VolumeSubmission {
            vertices,
            vertex_bytes: 0..size as u64,
            first_vertex: 0,
            transform,
            count,
            clip_rows: *world_to_clip,
            ndc_bounds: bounds,
        }))
    }

    /// Draw one volume into the counter pass. `viewport` is the attachment's
    /// size: when it is known the pass is scissored to the volume's own NDC
    /// extent, as the engine scissors its counter pass, and the caller must
    /// restore the full scissor before any fullscreen draw.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        submission: &VolumeSubmission,
        viewport: Option<[u32; 2]>,
    ) {
        self.draw_scissored(pass, submission, viewport, None);
    }

    fn draw_scissored(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        submission: &VolumeSubmission,
        viewport: Option<[u32; 2]>,
        limit: Option<[u32; 4]>,
    ) {
        let mut stats = VolumeDrawStats::default();
        // A volume with no projected rectangle keeps the **whole** target, so
        // the scissor is set either way: leaving the previous draw's rectangle
        // in place would clip it to a neighbour's extent.
        if let Some([width, height]) = viewport {
            let rect = submission
                .scissor(width, height)
                .unwrap_or([0, 0, width, height]);
            let [x, y, w, h] = limit.map_or(rect, |limit| intersect_scissor(rect, limit));
            if w == 0 || h == 0 {
                stats.empty_scissors = 1;
                self.record_draw_stats(stats);
                return;
            }
            pass.set_scissor_rect(x, y, w, h);
            stats.scissor_sets = 1;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &submission.transform, &[]);
        pass.set_vertex_buffer(
            0,
            submission.vertices.slice(submission.vertex_bytes.clone()),
        );
        pass.draw(0..submission.count, 0..1);
        stats.draw_calls = 1;
        stats.pipeline_sets = 1;
        stats.transform_sets = 1;
        stats.vertex_sets = 1;
        self.record_draw_stats(stats);
    }

    /// Encode one batch after its copy/prime phase. State never carries across
    /// batches. Bind a whole buffer and use its validated vertex offset; this
    /// shader consumes no vertex_index, so the fetched positions are identical
    /// to the sliced reference. Mixed buffers/transforms retain their order.
    pub fn draw_batch(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        submissions: &[&VolumeSubmission],
        viewport: Option<[u32; 2]>,
    ) {
        self.draw_batch_scissored(pass, submissions, viewport, None);
    }

    pub fn draw_batch_scissored(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        submissions: &[&VolumeSubmission],
        viewport: Option<[u32; 2]>,
        limit: Option<[u32; 4]>,
    ) {
        if !self.reuse_batch_bindings {
            for submission in submissions {
                self.draw_scissored(pass, submission, viewport, limit);
            }
            return;
        }
        let mut stats = VolumeDrawStats::default();
        let mut pipeline_set = false;
        let mut transform = None;
        let mut vertices = None;
        let mut scissor = None;
        for submission in submissions {
            if let Some([width, height]) = viewport {
                let rect = submission
                    .scissor(width, height)
                    .unwrap_or([0, 0, width, height]);
                let rect = limit.map_or(rect, |limit| intersect_scissor(rect, limit));
                if rect[2] == 0 || rect[3] == 0 {
                    stats.empty_scissors += 1;
                    continue;
                }
                if scissor != Some(rect) {
                    pass.set_scissor_rect(rect[0], rect[1], rect[2], rect[3]);
                    scissor = Some(rect);
                    stats.scissor_sets += 1;
                }
            }
            if !pipeline_set {
                pass.set_pipeline(&self.pipeline);
                pipeline_set = true;
                stats.pipeline_sets += 1;
            }
            if transform != Some(&submission.transform) {
                pass.set_bind_group(0, &submission.transform, &[]);
                transform = Some(&submission.transform);
                stats.transform_sets += 1;
            }
            if vertices != Some(&submission.vertices) {
                pass.set_vertex_buffer(0, submission.vertices.slice(..));
                vertices = Some(&submission.vertices);
                stats.vertex_sets += 1;
            }
            // Constructor validation bounds the full arena to 64 MiB; an
            // independent buffer starts at zero with a checked u32 count.
            pass.draw(
                submission.first_vertex..submission.first_vertex + submission.count,
                0..1,
            );
            stats.draw_calls += 1;
        }
        self.record_draw_stats(stats);
    }

    /// Internal coverage for native alpha writes. The same triangles and strict
    /// receiver depth test mark bit4, without changing the low counter nibble.
    /// This preserves untouched low alpha bits when a grouped primary omits
    /// its prime, including triangles whose increment/decrement cancel.
    pub fn mark_alpha_writes(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        submissions: &[&VolumeSubmission],
        viewport: Option<[u32; 2]>,
        limit: Option<[u32; 4]>,
    ) {
        pass.set_pipeline(&self.touched);
        pass.set_stencil_reference(16);
        for submission in submissions {
            if let Some([width, height]) = viewport {
                let rect = submission
                    .scissor(width, height)
                    .unwrap_or([0, 0, width, height]);
                let [x, y, w, h] = limit.map_or(rect, |limit| intersect_scissor(rect, limit));
                if w == 0 || h == 0 {
                    continue;
                }
                pass.set_scissor_rect(x, y, w, h);
            }
            pass.set_bind_group(0, &submission.transform, &[]);
            pass.set_vertex_buffer(
                0,
                submission.vertices.slice(submission.vertex_bytes.clone()),
            );
            pass.draw(0..submission.count, 0..1);
        }
    }

    /// A retained volume set for this counter pipeline.
    ///
    /// Every volume of one frame is drawn with the frame's single world-to-clip
    /// transform, so the set holds **one** 64-byte uniform and one bind group
    /// and rewrites them only when the camera moves. Playback packs retained
    /// per-volume ranges into a bounded shared vertex arena; the standalone
    /// retain API keeps independent grow-only buffers as a fallback.
    #[must_use]
    pub fn retained(&self, device: &wgpu::Device) -> RetainedVolumes {
        let transform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("retained shadow world-to-clip rows"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("retained shadow volume transform"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: transform.as_entire_binding(),
            }],
        });
        RetainedVolumes {
            entries: std::collections::BTreeMap::new(),
            transform,
            bind,
            clip: None,
            epoch: 0,
            stats: VolumeCacheStats::default(),
            arena: None,
            arena_bytes: Vec::new(),
            arena_layout: Vec::new(),
        }
    }
}

/// Vertices as the counter pipeline's `Float32x3` stream.
fn pack_vertices(vertices: &[[f32; 3]], size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(io::Error::other)?;
    for value in vertices.iter().flatten() {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    Ok(bytes)
}

/// One caster volume's identity inside one uploaded scene.
///
/// `caster` is the volume's **placement identity**: the index of the retained
/// caster in `ScenePass::shadows`, which is the composed scene's placement
/// order and is stable for as long as that scene is uploaded. `light` is the
/// manager light index the volume was projected for, so a caster's several
/// selected lights keep separate buffers.
///
/// `repeat` distinguishes prepared draws that a plan gave the **same** pair.
/// `crate::shadow_pass::SceneShadowDraw::caster` is stated by whoever called
/// `prepare_scene_shadows`, and a caller that prepares one caster at a time —
/// `map_view::prepare_shadows` does, because the sideways branch's
/// `SidewaysDistance` is per object — hands every call a one-element slice and
/// therefore gets caster index 0 for every draw in the plan. Without `repeat`
/// all of those volumes collapse onto one key: one buffer, rewritten once per
/// draw, and every batch drawing whichever volume was written last. `repeat` is
/// the draw's ordinal among the ones sharing its pair, in plan order, so a plan
/// whose pairs are already distinct keys exactly as before (`repeat` 0
/// throughout) and one whose pairs collide keeps a buffer per volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct VolumeKey {
    pub caster: usize,
    pub light: usize,
    pub repeat: usize,
}

/// One [`VolumeKey`] per prepared draw, in plan order.
///
/// `pairs` are the draws' `(caster, light)` pairs. `collapse_repeats` is the
/// measurement switch's reading — it keys every draw of a pair to `repeat` 0,
/// which is what the set did before `repeat` existed, so a run can reproduce
/// the earlier picture out of this same build. It is never what a real frame
/// wants: a plan whose pairs repeat then holds one buffer for all of them, and
/// every batch draws whichever volume that buffer was written with last.
pub fn volume_keys(pairs: &[(usize, usize)], collapse_repeats: bool) -> io::Result<Vec<VolumeKey>> {
    let mut seen: std::collections::BTreeMap<(usize, usize), usize> =
        std::collections::BTreeMap::new();
    let mut keys = Vec::new();
    keys.try_reserve_exact(pairs.len())
        .map_err(io::Error::other)?;
    for (caster, light) in pairs.iter().copied() {
        let count = seen.entry((caster, light)).or_default();
        keys.push(VolumeKey {
            caster,
            light,
            repeat: if collapse_repeats { 0 } else { *count },
        });
        *count = count.saturating_add(1);
    }
    Ok(keys)
}

/// What the retained set did with a frame's volumes, for the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VolumeCacheStats {
    /// Newly installed logical volume entries (shared arena or fallback buffer).
    pub allocated: u64,
    /// Logical volumes whose retained byte range grew.
    pub grown: u64,
    /// Volumes drawn from a buffer they already had.
    pub reused: u64,
    /// Reused buffers whose contents had to be written again.
    pub rewritten: u64,
    /// Reused volumes whose identity word was unchanged. An arena relayout may
    /// still upload their bytes; `frame_write_calls` measures actual uploads.
    pub unchanged: u64,
    /// Entries dropped because their caster/light is no longer drawn.
    pub evicted: u64,
    /// Counter/stencil/resolve batches the last frame encoded, after
    /// `shadow_pass::group_volumes` packed disjoint same-colour volumes.
    pub batches: u64,
    /// Vertex bytes the retained set held when the last frame ended.
    pub retained_bytes: u64,
    /// Frames in which the shared world-to-clip uniform was rewritten.
    pub transform_writes: u64,
    /// Observed nonempty volumes whose geometry changed or was newly installed
    /// in the current frame, independent of how their GPU storage is packed.
    pub frame_changed: u64,
    /// Actual vertex queue.write_buffer calls in the current frame.
    pub frame_write_calls: u64,
    /// Per-volume mapped buffer initializations in the fallback path.
    pub frame_initializations: u64,
    /// Bytes supplied by vertex writes or mapped initializations this frame.
    pub frame_uploaded_bytes: u64,

    pub retained_cpu_bytes: u64,
}

pub struct VolumeInput<'a> {
    pub key: VolumeKey,
    pub identity: u64,
    pub vertices: &'a [[f32; 3]],
    pub max_vertices: usize,
}

const ARENA_BYTES: usize = 64 * 1024 * 1024;

struct RetainedVolume {
    submission: VolumeSubmission,
    /// Independent-buffer capacity or current logical arena range length.
    capacity: usize,
    /// What the buffer currently holds, as
    /// [`crate::shadow_pass::SceneShadowDraw::identity`] states it.
    identity: u64,
    epoch: u64,
}

/// Per-caster volume ranges retained across frames.
///
/// Keys follow the current scene's placement order; geometry identity words
/// invalidate changed contents across layouts. A frame runs [`Self::begin`],
/// [`Self::retain_many`] (or standalone [`Self::retain`]) and [`Self::end`].
pub struct RetainedVolumes {
    entries: std::collections::BTreeMap<VolumeKey, RetainedVolume>,
    transform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    /// The rows `transform` currently holds, compared by bit pattern.
    clip: Option<lycoris_assets::skin::MatrixRows>,
    epoch: u64,
    pub stats: VolumeCacheStats,
    arena: Option<(wgpu::Buffer, usize)>,
    arena_bytes: Vec<u8>,
    arena_layout: Vec<(VolumeKey, usize)>,
}

impl RetainedVolumes {
    /// Install the world-to-clip rows every volume of this frame is drawn with.
    ///
    /// The uniform is written only when the rows moved, bit for bit. A queue
    /// write is ordered against the submissions around it, so a frame that
    /// rewrites the shared rows cannot disturb a command buffer already
    /// submitted with the previous ones.
    pub fn begin(
        &mut self,
        queue: &wgpu::Queue,
        world_to_clip: &lycoris_assets::skin::MatrixRows,
    ) -> io::Result<()> {
        if !world_to_clip.iter().flatten().all(|v| v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid shadow volume transform",
            ));
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.stats.frame_changed = 0;
        self.stats.frame_write_calls = 0;
        self.stats.frame_initializations = 0;
        self.stats.frame_uploaded_bytes = 0;
        let moved = self.clip.is_none_or(|rows| {
            rows.iter()
                .flatten()
                .zip(world_to_clip.iter().flatten())
                .any(|(a, b)| a.to_bits() != b.to_bits())
        });
        if moved {
            let mut bytes = [0u8; 64];
            for (chunk, value) in bytes
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(world_to_clip.iter().flatten())
            {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(&self.transform, 0, &bytes);
            self.clip = Some(*world_to_clip);
            self.stats.transform_writes = self.stats.transform_writes.saturating_add(1);
        }
        Ok(())
    }

    /// Retain one volume, reusing its buffer when the bytes fit.
    ///
    /// `identity` is the volume geometry's own identity word: equal words mean
    /// equal bytes, so the buffer is left alone. `Ok(false)` means the volume
    /// is empty and has no submission, which is what
    /// [`ShadowVolume::upload`] answers with `None`.
    pub fn retain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: VolumeKey,
        identity: u64,
        vertices: &[[f32; 3]],
        max_vertices: usize,
    ) -> io::Result<bool> {
        self.leave_arena();
        let Some(clip) = self.clip else {
            return Err(io::Error::other(
                "retained shadow volumes need begin() before retain()",
            ));
        };
        let (count, size) = ShadowVolume::validate(device, vertices, &clip, max_vertices)?;
        if vertices.is_empty() {
            self.entries.remove(&key);
            return Ok(false);
        }
        let bounds = ndc_bounds(vertices, &clip);
        match self.entries.get_mut(&key) {
            Some(entry) if entry.capacity >= size => {
                self.stats.reused = self.stats.reused.saturating_add(1);
                if entry.identity != identity {
                    queue.write_buffer(
                        &entry.submission.vertices,
                        0,
                        &pack_vertices(vertices, size)?,
                    );
                    self.stats.frame_changed += 1;
                    self.stats.frame_write_calls += 1;
                    self.stats.frame_uploaded_bytes += size as u64;
                    entry.identity = identity;
                    self.stats.rewritten = self.stats.rewritten.saturating_add(1);
                } else {
                    self.stats.unchanged = self.stats.unchanged.saturating_add(1);
                }
                entry.submission.count = count;
                entry.submission.clip_rows = clip;
                entry.submission.ndc_bounds = bounds;
                entry.epoch = self.epoch;
            }
            existing => {
                if existing.is_some() {
                    self.stats.grown = self.stats.grown.saturating_add(1);
                } else {
                    self.stats.allocated = self.stats.allocated.saturating_add(1);
                }
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("retained shadow world vertices"),
                    contents: &pack_vertices(vertices, size)?,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                });
                self.stats.frame_changed += 1;
                self.stats.frame_initializations += 1;
                self.stats.frame_uploaded_bytes += size as u64;
                self.entries.insert(
                    key,
                    RetainedVolume {
                        submission: VolumeSubmission {
                            vertices: buffer,
                            vertex_bytes: 0..size as u64,
                            first_vertex: 0,
                            transform: self.bind.clone(),
                            count,
                            clip_rows: clip,
                            ndc_bounds: bounds,
                        },
                        capacity: size,
                        identity,
                        epoch: self.epoch,
                    },
                );
            }
        }
        Ok(true)
    }

    fn leave_arena(&mut self) {
        if self.arena.take().is_some() {
            // Independent buffers must not write offset zero of a shared one.
            self.stats.evicted += self.entries.len() as u64;
            self.entries.clear();
            self.arena_bytes = Vec::new();
            self.arena_layout = Vec::new();
        }
    }

    /// Stage one complete frame into stable per-volume ranges and issue at
    /// most one vertex upload. Draw order is still the caller's order; this
    /// changes storage only. Duplicate keys preserve the legacy fallback.
    pub fn retain_many(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        inputs: &[VolumeInput<'_>],
    ) -> io::Result<()> {
        let clip = self.clip.ok_or_else(|| {
            io::Error::other("retained shadow volumes need begin() before retain_many()")
        })?;
        let mut layout = Vec::new();
        layout
            .try_reserve_exact(inputs.len())
            .map_err(io::Error::other)?;
        let mut keys = Vec::new();
        keys.try_reserve_exact(inputs.len())
            .map_err(io::Error::other)?;
        let mut total = 0usize;
        for input in inputs {
            let (_, size) =
                ShadowVolume::validate(device, input.vertices, &clip, input.max_vertices)?;
            total = total
                .checked_add(size)
                .ok_or_else(|| io::Error::other("shadow arena size overflow"))?;
            if size != 0 {
                layout.push((input.key, size));
            }
            keys.push(input.key);
        }
        keys.sort_unstable();
        let limit =
            ARENA_BYTES.min(usize::try_from(device.limits().max_buffer_size).unwrap_or(usize::MAX));
        if !arena_supported(total, limit, &keys) {
            self.leave_arena();
            for input in inputs {
                self.retain(
                    device,
                    queue,
                    input.key,
                    input.identity,
                    input.vertices,
                    input.max_vertices,
                )?;
            }
            return Ok(());
        }
        let relayout = self.arena_layout != layout || self.arena.is_none();
        if total > self.arena_bytes.len() {
            self.arena_bytes
                .try_reserve_exact(total - self.arena_bytes.len())
                .map_err(io::Error::other)?;
        }
        self.arena_bytes.resize(total, 0);
        let grown = self
            .arena
            .as_ref()
            .is_none_or(|(_, capacity)| *capacity < total.max(4));
        if grown {
            let capacity = total.max(4);
            self.arena = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shared retained shadow vertex arena"),
                    size: capacity as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                capacity,
            ));
        }
        let (buffer, _) = self
            .arena
            .as_ref()
            .ok_or_else(|| io::Error::other("shadow arena allocation missing"))?;
        let mut dirty = None::<std::ops::Range<usize>>;
        let mut offset = 0usize;
        for input in inputs {
            let size = input.vertices.len() * 12;
            if size == 0 {
                self.entries.remove(&input.key);
                continue;
            }
            let end = offset + size;
            let existing = self.entries.get(&input.key);
            let changed = existing.is_none_or(|entry| {
                entry.identity != input.identity
                    || entry.submission.count as usize != input.vertices.len()
            });
            if changed {
                self.stats.frame_changed += 1;
            }
            if relayout || changed {
                for (chunk, value) in self.arena_bytes[offset..end]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(input.vertices.iter().flatten())
                {
                    chunk.copy_from_slice(&value.to_le_bytes());
                }
            }
            if relayout || changed || grown {
                match &mut dirty {
                    Some(range) => range.end = end,
                    None => dirty = Some(offset..end),
                }
            }
            let bounds = ndc_bounds(input.vertices, &clip);
            let count = u32::try_from(input.vertices.len()).map_err(io::Error::other)?;
            let first_vertex = u32::try_from(offset / 12).map_err(io::Error::other)?;
            if let Some(entry) = self.entries.get_mut(&input.key) {
                self.stats.reused += 1;
                if changed {
                    self.stats.rewritten += 1;
                } else {
                    self.stats.unchanged += 1;
                }
                if entry.capacity < size {
                    self.stats.grown += 1;
                }
                if grown {
                    entry.submission.vertices = buffer.clone();
                }
                entry.submission.vertex_bytes = offset as u64..end as u64;
                entry.submission.first_vertex = first_vertex;
                entry.submission.count = count;
                entry.submission.clip_rows = clip;
                entry.submission.ndc_bounds = bounds;
                entry.capacity = size;
                entry.identity = input.identity;
                entry.epoch = self.epoch;
            } else {
                self.stats.allocated += 1;
                let submission = VolumeSubmission {
                    vertices: buffer.clone(),
                    vertex_bytes: offset as u64..end as u64,
                    first_vertex,
                    transform: self.bind.clone(),
                    count,
                    clip_rows: clip,
                    ndc_bounds: bounds,
                };
                self.entries.insert(
                    input.key,
                    RetainedVolume {
                        submission,
                        capacity: size,
                        identity: input.identity,
                        epoch: self.epoch,
                    },
                );
            }
            offset = end;
        }
        if let Some(range) = dirty {
            queue.write_buffer(buffer, range.start as u64, &self.arena_bytes[range.clone()]);
            self.stats.frame_write_calls += 1;
            self.stats.frame_uploaded_bytes += range.len() as u64;
        }
        self.arena_layout = layout;
        Ok(())
    }

    /// The submission a key retained, for the frame that retained it.
    #[must_use]
    pub fn get(&self, key: VolumeKey) -> Option<&VolumeSubmission> {
        self.entries
            .get(&key)
            .filter(|entry| entry.epoch == self.epoch)
            .map(|entry| &entry.submission)
    }

    /// Drop every entry this frame did not retain, and report how many.
    pub fn end(&mut self) -> usize {
        let before = self.entries.len();
        let epoch = self.epoch;
        self.entries.retain(|_, entry| entry.epoch == epoch);
        let evicted = before - self.entries.len();
        self.stats.evicted = self.stats.evicted.saturating_add(evicted as u64);
        self.stats.retained_bytes = self.retained_bytes() as u64;
        self.stats.retained_cpu_bytes = self.retained_cpu_bytes() as u64;
        evicted
    }

    /// Vertex bytes the set holds, the figure a report states rather than an
    /// allocation count.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.arena.as_ref().map_or_else(
            || {
                self.entries
                    .values()
                    .map(|entry| entry.capacity)
                    .sum::<usize>()
            },
            |(_, capacity)| *capacity,
        ) + 64
    }

    pub fn retained_cpu_bytes(&self) -> usize {
        self.arena_bytes.capacity()
            + self.arena_layout.capacity() * std::mem::size_of::<(VolumeKey, usize)>()
    }
}

fn arena_supported(total: usize, limit: usize, sorted_keys: &[VolumeKey]) -> bool {
    total <= limit && !sorted_keys.windows(2).any(|pair| pair[0] == pair[1])
}

#[cfg(test)]
#[path = "../tests/unit/shadow_volume/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/shadow_volume/helpers.rs");
