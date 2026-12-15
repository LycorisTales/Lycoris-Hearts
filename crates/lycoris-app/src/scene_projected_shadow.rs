//! The projected shadow uses the source SPF's geometry, texture and GS tests. It is a
//! projected polygon, never a closed volume/stencil resolve.
use super::*;
use crate::pass_timing::TimedPasses;
use wgpu::util::DeviceExt;

/// Propagate the first shader dot product's uncertainty through the second.
/// Multiplying the two matrices on the CPU would lose the intermediate f32
/// rounding and, for point lights, treating the flattened position as XYZ
/// would also discard its homogeneous W.
fn projected_clip_interval(row: &[f32; 4], point: &[(f64, f64); 4]) -> Option<(f64, f64)> {
    let mut minimum = 0.0;
    let mut maximum = 0.0;
    let mut magnitude = 0.0;
    for (&coefficient, &(low, high)) in row.iter().zip(point) {
        if !coefficient.is_finite() || low.abs().max(high.abs()) > f64::from(f32::MAX) {
            return None;
        }
        let a = f64::from(coefficient) * low;
        let b = f64::from(coefficient) * high;
        minimum += a.min(b);
        maximum += a.max(b);
        magnitude += a.abs().max(b.abs());
    }
    let error = magnitude * f64::from(f32::EPSILON) * 8.0 + f64::from(f32::MIN_POSITIVE);
    let bounds = (minimum - error, maximum + error);
    (bounds.0.is_finite()
        && bounds.1.is_finite()
        && bounds.0.abs().max(bounds.1.abs()) <= f64::from(f32::MAX))
    .then_some(bounds)
}

fn projected_triangle_coverage(
    triangle: &[u32; 3],
    vertex_base: usize,
    vertices: &[u8],
    flatten: &[[f32; 4]; 4],
    camera: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<TriangleCoverage> {
    let mut clips = [[(0.0, 0.0); 4]; 3];
    let mut corners = [RasterCorner {
        world_bits: [0; 3],
        screen: [(0.0, 0.0); 2],
    }; 3];
    for ((clip, corner), &index) in clips.iter_mut().zip(&mut corners).zip(triangle) {
        let start = (index as usize)
            .checked_sub(vertex_base)?
            .checked_mul(VERTEX_STRIDE_BYTES)?;
        let vertex = vertices.get(start..start.checked_add(VERTEX_STRIDE_BYTES)?)?;
        if u32::from_le_bytes(vertex[24..28].try_into().ok()?) & (128 | 2048) != 0 {
            // POINT geometry and widened particle lines are expanded in clip
            // space by separate shader branches; their stored positions
            // cannot certify the raster bounds.
            return None;
        }
        let point = std::array::from_fn(|axis| {
            f32::from_le_bytes(vertex[axis * 4..axis * 4 + 4].try_into().unwrap())
        });
        corner.world_bits = point.map(f32::to_bits);
        let mut flattened = [(0.0, 0.0); 4];
        for (value, row) in flattened.iter_mut().zip(flatten) {
            *value = clip_interval(row, &point)?;
        }
        for (value, row) in clip.iter_mut().zip(camera) {
            *value = projected_clip_interval(row, &flattened)?;
        }
    }
    let corners = (|| {
        for (corner, clip) in corners.iter_mut().zip(clips) {
            let z = quotient_interval(clip[2], clip[3])?;
            if z.0 <= 0.0 || z.1 >= 1.0 {
                return None;
            }
            for axis in 0..2 {
                let ndc = quotient_interval(clip[axis], clip[3])?;
                if ndc.0 <= -1.0 || ndc.1 >= 1.0 {
                    return None;
                }
                let (low, high) = if axis == 0 { ndc } else { (-ndc.1, -ndc.0) };
                let origin = f64::from(frame.viewport[axis]);
                let extent = f64::from(frame.viewport[axis + 2]);
                corner.screen[axis] = (
                    (low * 0.5 + 0.5) * extent + origin - 1.0,
                    (high * 0.5 + 0.5) * extent + origin + 1.0,
                );
            }
        }
        Some(corners)
    })();
    Some(TriangleCoverage {
        bounds: clip_triangle_pixel_bounds(&clips, frame)?,
        // Identical source positions have identical shader inputs only under
        // the same flatten matrix and camera. `source_rows` carries the
        // flatten matrix, so the shared-edge proof never pairs triangles of
        // different lights; the separating-edge proof uses the conservative
        // screen intervals and holds for any pair. Footprints may therefore
        // be layered across SPF records and projected shadows.
        corners,
        projection_rows: camera.map(|row| row.map(f32::to_bits)),
        projection_viewport: frame.viewport,
        source_rows: flatten.map(|row| row.map(f32::to_bits)),
    })
}

fn projected_capture_scissor(
    footprints: &[Option<TriangleCoverage>],
    ranges: &[std::ops::Range<u32>],
    target: &SceneColourTarget<'_>,
) -> Option<[u32; 4]> {
    let mut minimum = [f64::INFINITY; 2];
    let mut maximum = [f64::NEG_INFINITY; 2];
    for triangle in ranges.iter().cloned().flat_map(|range| range.step_by(3)) {
        let Some(coverage) = footprints[(triangle / 3) as usize] else {
            return target.scissor;
        };
        for axis in 0..2 {
            minimum[axis] = minimum[axis].min(coverage.bounds.minimum[axis]);
            maximum[axis] = maximum[axis].max(coverage.bounds.maximum[axis]);
        }
    }
    let size = target.colour.texture().size();
    let [x, y, width, height] = target.scissor.unwrap_or([0, 0, size.width, size.height]);
    let x0 = (minimum[0] as u32).max(x);
    let y0 = (minimum[1] as u32).max(y);
    let x1 = (maximum[0] as u32).min(x.saturating_add(width));
    let y1 = (maximum[1] as u32).min(y.saturating_add(height));
    Some([x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)])
}

/// One projected-shadow SPF record, prepared before any colour is drawn.
struct ProjectedRecord {
    key: PipelineKey,
    material: usize,
    transform: wgpu::BindGroup,
    /// This record's bytes in the frame's shared vertex and index buffers.
    vertices: std::ops::Range<u64>,
    indices: std::ops::Range<u64>,
    /// Indices: three per original triangle.
    count: u32,
    /// Feedback blending: the record reads the colour beneath it.
    alpha: bool,
    /// The light's flatten rows.
    flatten: [[f32; 4]; 4],
    /// Per-triangle coverage of an alpha record outside the reference oracle.
    footprints: Vec<Option<TriangleCoverage>>,
    /// Per alpha triangle: only today's known non-point flags, so its
    /// coverage bounds every fragment the ordered collector stores, and
    /// whether it tests destination alpha.
    known_flags: Vec<Option<bool>>,
}

/// Every record's vertices and local indices for one call, uploaded once.
/// Each record draws from its own slice, so its draws are unchanged.
struct ProjectedBuffers {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
}

/// The projected shadow's vertex flattening and FBA0 flags over one scene-shader source.
/// `rows` names the light's four flatten rows in that source.
pub(super) fn projected_source(source: &str, rows: &str) -> io::Result<String> {
    let position = "let v = vec4(point, 1.0);";
    let flags = "output.flags = flags;";
    if source.matches(position).count() != 1 || source.matches(flags).count() != 1 {
        return Err(other("projected shadow shader anchor changed"));
    }
    Ok(source
        .replace(
            position,
            &format!(
                "let original = vec4(point, 1.0);\n    let v = vec4(dot({rows}[0], original), dot({rows}[1], original), dot({rows}[2], original), dot({rows}[3], original));"
            ),
        )
        // Persistence makes class110 FBA0. The dynamic colour rate picks
        // Alpha/Opaque independently of the source material's old blend bits.
        .replace(
            flags,
            "output.flags = flags & ~(FLAG_FRAMEBUFFER_ALPHA | FLAG_PREMULTIPLY | FLAG_GS_ADD_TRUNCATE | FLAG_GS_SUBTRACT_CEIL);",
        ))
}

/// The projected pass's shader: the scene shader with the light's flatten
/// rows and colour rate bound at group 3.
pub(super) fn projected_shader_source(samples: u32) -> io::Result<String> {
    let mut source = projected_source(&scene_shader_source(samples), "projected_shadow.rows")?;
    source.push_str("\nstruct ProjectedShadow { rows:array<vec4<f32>,4>, rate:vec4<f32>, };\n@group(3) @binding(0) var<uniform> projected_shadow:ProjectedShadow;\n");
    Ok(source)
}

/// The blend one projected record draws with. `+0x90` forces Alpha and gives
/// the object destination-alpha mode 2 (DATE=1, DATM=1), carried in every
/// vertex's flag word: over a closed hull only the first layer at a pixel
/// blends, and DATE triangles stay layered.
pub(super) fn projected_record_blend(
    renderer_alpha: f32,
    force_alpha: bool,
    vertices: &mut [u8],
) -> BlendMode {
    if force_alpha {
        for vertex in vertices.chunks_exact_mut(VERTEX_STRIDE_BYTES) {
            let flags = u32::from_le_bytes(vertex[24..28].try_into().unwrap());
            vertex[24..28].copy_from_slice(&(flags | FLAG_DESTINATION_ALPHA_TEST).to_le_bytes());
        }
        BlendMode::Alpha
    } else if renderer_alpha < 1.0 {
        BlendMode::Alpha
    } else {
        BlendMode::Opaque
    }
}

/// Every vertex of the triangle carries only flags with no geometry meaning:
/// `Some` with whether they test destination alpha, `None` otherwise or when
/// the vertices disagree on that test.
pub(super) fn projected_known_flags(
    triangle: &[u32; 3],
    vertex_base: usize,
    vertices: &[u8],
) -> Option<bool> {
    let known = FLAG_TEXTURED
        | FLAG_PREMULTIPLY
        | FLAG_ALPHA_TEST
        | FLAG_FOGGED
        | FLAG_SPHERE_MAP
        | FLAG_GS_ADD_TRUNCATE
        | FLAG_GS_SUBTRACT_CEIL
        | FLAG_FRAMEBUFFER_ALPHA
        | FLAG_DESTINATION_ALPHA_TEST;
    let mut date = None;
    for &index in triangle {
        let flags = (index as usize)
            .checked_sub(vertex_base)
            .and_then(|local| local.checked_mul(VERTEX_STRIDE_BYTES))
            .and_then(|start| vertices.get(start + 24..start + 28))
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))?;
        if flags & !known != 0 {
            return None;
        }
        let tests = flags & FLAG_DESTINATION_ALPHA_TEST != 0;
        if date.is_some_and(|previous| previous != tests) {
            return None;
        }
        date = Some(tests);
    }
    date
}

/// A consecutive stretch of one alpha run, as (record, first index) per
/// triangle: drawn by the ordered-alpha engine, or layered.
enum ProjectedUnit {
    Ordered {
        triangles: Vec<(usize, u32)>,
        footprints: Vec<ordered_alpha::gpu::Footprint>,
    },
    Layered(Vec<(usize, u32)>),
}

pub(super) struct ProjectedPass {
    transform_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    pipelines: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
}

impl ProjectedPass {
    fn new(device: &wgpu::Device, scene: &ScenePass) -> io::Result<Self> {
        let transform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("native projected shadow transform"),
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
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("native projected SPF material"),
            bind_group_layouts: &[
                Some(&scene.camera_layout),
                Some(scene.materials.layout()),
                Some(&scene.feedback_layout),
                Some(&transform_layout),
            ],
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("native projected SPF"),
            source: wgpu::ShaderSource::Wgsl(projected_shader_source(scene.sample_count)?.into()),
        });
        Ok(Self {
            transform_layout,
            layout,
            shader,
            pipelines: BTreeMap::new(),
        })
    }
}

impl ScenePass {
    /// Compile what a class110 projected shadow draws with: its pass, every
    /// scene key in both of its blend states, and the ordered-alpha
    /// collectors. Built on first use instead, they stalled the picture that
    /// first drew such a shadow (on Metal, a fading bust-up's).
    pub(super) fn prewarm_projected(&self, device: &wgpu::Device) -> io::Result<()> {
        let mut retained = self.projected_pass.borrow_mut();
        if retained.is_none() {
            *retained = Some(ProjectedPass::new(device, self)?);
        }
        let retained = retained.as_mut().unwrap();
        for key in pipeline_keys().filter(|key| {
            matches!(key.blend, BlendMode::Alpha | BlendMode::Opaque) && !key.hardware_alpha
        }) {
            if !retained.pipelines.contains_key(&key) {
                let pipeline = build_pipeline(
                    device,
                    &retained.layout,
                    &retained.shader,
                    key,
                    self.sample_count,
                );
                retained.pipelines.insert(key, pipeline);
            }
        }
        if let Some(ordered) = &self.ordered_alpha {
            ordered.borrow_mut().prewarm_projected();
        }
        Ok(())
    }

    fn projected_vertex_bytes(
        &self,
        index: usize,
        rate: f32,
        flatten: &lycoris_assets::skin::MatrixRows,
    ) -> io::Result<(Vec<u8>, f32)> {
        let (package, offset) = self
            .offsets
            .iter()
            .enumerate()
            .rev()
            .find(|(_, offset)| offset.item_base <= index)
            .ok_or_else(|| other("projected SPF record has no source package"))?;
        let build = self
            .builds
            .get(package)
            .ok_or_else(|| other("projected source package vanished"))?;
        let local = index - offset.item_base;
        let item = build
            .items
            .get(local)
            .ok_or_else(|| other("projected SPF source record vanished"))?;
        let source = build
            .colours
            .get(local)
            .filter(|source| source.len() == item.vertex_count)
            .ok_or_else(|| other("projected SPF source colour count disagrees"))?;
        let instance = *build
            .shade
            .instances
            .get(local)
            .ok_or_else(|| other("projected SPF has no source instance"))?;
        let alpha = build
            .shade
            .projected_alpha
            .get(instance)
            .copied()
            .flatten()
            .ok_or_else(|| other("projected SPF has no source LIGHTSTATE"))?;
        let lights = build
            .shade
            .projected_lights
            .as_ref()
            .ok_or_else(|| other("projected SPF has no light manager"))?;
        let (mask, position, _, _, _) = build
            .shade
            .objects
            .get(instance)
            .copied()
            .flatten()
            .ok_or_else(|| other("projected SPF has no source object"))?;
        // The translation is read through flatten*world, and the light uses
        // its XYZ directly; no homogeneous divide occurs here.
        let position = std::array::from_fn(|axis| {
            let row = flatten[axis];
            ((row[0] * position[0] + row[1] * position[1]) + row[2] * position[2]) + row[3]
        });
        let mut renderer = alpha.rate;
        renderer[3] *= rate;
        let state =
            lights.object_state_with_persistence(mask, position, renderer, alpha.cap, Some(1))?;
        let lit = build
            .plan
            .as_ref()
            .and_then(|plan| plan.items.get(local))
            .map(|item| item.lit)
            .ok_or_else(|| other("projected SPF has no source shading flag"))?;
        let start = item
            .vertex_base
            .checked_mul(VERTEX_STRIDE as usize)
            .ok_or_else(|| other("projected vertex offset overflow"))?;
        let count = item
            .vertex_count
            .checked_mul(VERTEX_STRIDE as usize)
            .ok_or_else(|| other("projected vertex size overflow"))?;
        let original = build
            .vertex_bytes
            .get(
                start
                    ..start
                        .checked_add(count)
                        .ok_or_else(|| other("projected vertex end overflow"))?,
            )
            .ok_or_else(|| other("projected source vertices do not fit"))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(original.len()).map_err(other)?;
        bytes.extend_from_slice(original);
        for (vertex, stored) in bytes.chunks_exact_mut(VERTEX_STRIDE as usize).zip(source) {
            let original: [f32; 3] = std::array::from_fn(|axis| {
                f32::from_le_bytes(vertex[28 + axis * 4..32 + axis * 4].try_into().unwrap())
            });
            let normal: [f32; 3] = std::array::from_fn(|axis| {
                let row = flatten[axis];
                (row[0] * original[0] + row[1] * original[1]) + row[2] * original[2]
            });
            for (axis, value) in normal.into_iter().enumerate() {
                vertex[28 + axis * 4..32 + axis * 4].copy_from_slice(&value.to_le_bytes());
            }
            let colour = if lit {
                state.state.shade_vertex(normal, *stored)?
            } else {
                state.state.shade_vertex_unlit(*stored)?
            };
            vertex[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4].copy_from_slice(&colour);
        }
        Ok((bytes, alpha.renderer * rate))
    }

    pub(crate) fn encode_projected_shadows(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        draws: &[crate::shadow_pass::ProjectedShadowDraw],
    ) -> io::Result<()> {
        if draws.is_empty() {
            return Ok(());
        }
        #[cfg(test)]
        let reference = self.feedback_reference_per_triangle;
        #[cfg(not(test))]
        let reference = false;
        let camera = self.clip.borrow().clip_rows;
        let size = target.colour.texture().size();
        let frame = PassViewport {
            target: [size.width, size.height],
            viewport: target.viewport.unwrap_or([0, 0, size.width, size.height]),
        };
        let mut retained = self.projected_pass.borrow_mut();
        if retained.is_none() {
            *retained = Some(ProjectedPass::new(device, self)?);
        }
        let retained = retained.as_mut().unwrap();
        // Every light's transform/rate, one aligned slot each in one buffer.
        let stride = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(80);
        let mut uniform = Vec::new();
        for draw in draws {
            if !draw.colour_rate.is_finite()
                || !draw.flatten.iter().flatten().all(|value| value.is_finite())
            {
                return Err(other("projected shadow has nonfinite prepared state"));
            }
            uniform.resize(uniform.len().next_multiple_of(stride as usize), 0);
            for lane in draw
                .flatten
                .iter()
                .flatten()
                .chain([draw.colour_rate, 0.0, 0.0, 0.0].iter())
            {
                uniform.extend_from_slice(&lane.to_le_bytes());
            }
        }
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("projected light transform/rate"),
            contents: &uniform,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        // Prepare every record, in draw and record order, before any colour
        // is drawn.
        let mut records = Vec::new();
        let mut vertex_bytes_all = Vec::new();
        let mut index_bytes_all = Vec::new();
        for (slot, draw) in draws.iter().enumerate() {
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("projected light transform/rate"),
                layout: &retained.transform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform,
                        offset: slot as u64 * stride,
                        size: std::num::NonZeroU64::new(80),
                    }),
                }],
            });
            for &index in &draw.records {
                let item = self
                    .items
                    .get(index)
                    .filter(|item| item.shadow)
                    .ok_or_else(|| other("projected shadow material record vanished"))?;
                let (mut vertex_bytes, renderer_alpha) =
                    self.projected_vertex_bytes(index, draw.colour_rate, &draw.flatten)?;
                let mut key = item.key;
                key.blend =
                    projected_record_blend(renderer_alpha, draw.force_alpha, &mut vertex_bytes);
                if !retained.pipelines.contains_key(&key) {
                    retained.pipelines.insert(
                        key,
                        build_pipeline(
                            device,
                            &retained.layout,
                            &retained.shader,
                            key,
                            self.sample_count,
                        ),
                    );
                }
                let mut bytes = Vec::new();
                bytes
                    .try_reserve_exact(
                        item.triangles
                            .len()
                            .checked_mul(12)
                            .ok_or_else(|| other("projected index size overflow"))?,
                    )
                    .map_err(other)?;
                let base = u32::try_from(item.vertex_base).map_err(other)?;
                for index in item.triangles.iter().flatten() {
                    let local = index
                        .checked_sub(base)
                        .filter(|local| (*local as usize) < item.vertex_count)
                        .ok_or_else(|| other("projected triangle escapes its source record"))?;
                    bytes.extend_from_slice(&local.to_le_bytes());
                }
                if bytes.is_empty() {
                    continue;
                }
                let at = index_bytes_all.len() as u64;
                index_bytes_all.extend_from_slice(&bytes);
                let indices = at..index_bytes_all.len() as u64;
                let at = vertex_bytes_all.len() as u64;
                vertex_bytes_all.extend_from_slice(&vertex_bytes);
                let vertices = at..vertex_bytes_all.len() as u64;
                let count = u32::try_from(
                    item.triangles
                        .len()
                        .checked_mul(3)
                        .ok_or_else(|| other("projected index count overflow"))?,
                )
                .map_err(other)?;
                let alpha = key.blend == BlendMode::Alpha;
                let (footprints, known_flags) = if alpha && !reference {
                    item.triangles
                        .iter()
                        .map(|triangle| {
                            (
                                camera.and_then(|camera| {
                                    projected_triangle_coverage(
                                        triangle,
                                        item.vertex_base,
                                        &vertex_bytes,
                                        &draw.flatten,
                                        &camera,
                                        frame,
                                    )
                                }),
                                projected_known_flags(triangle, item.vertex_base, &vertex_bytes),
                            )
                        })
                        .unzip()
                } else {
                    (Vec::new(), Vec::new())
                };
                records.push(ProjectedRecord {
                    key,
                    material: item.material,
                    transform: bind.clone(),
                    vertices,
                    indices,
                    count,
                    alpha,
                    flatten: draw.flatten,
                    footprints,
                    known_flags,
                });
            }
        }
        let buffers = ProjectedBuffers {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("projected SPF native alpha bytes"),
                contents: &vertex_bytes_all,
                usage: wgpu::BufferUsages::VERTEX,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("projected original SPF triangles"),
                contents: &index_bytes_all,
                usage: wgpu::BufferUsages::INDEX,
            }),
        };
        // Alpha records draw in runs of consecutive records, across SPF
        // records and projected shadows; opaque records draw in one pass of
        // their own and bound the runs, as the oracle does. Within a run, the
        // ordered-alpha engine draws the triangles it admits (its collectors
        // share this pass's flattening) and the rest keep their layering.
        let mut ordered = if reference {
            None
        } else {
            self.ordered_alpha.as_ref().map(RefCell::borrow_mut)
        };
        let engine = match ordered.as_mut() {
            Some(engine) => engine.projected(self, target)?.is_some(),
            None => false,
        };
        if !engine {
            ordered = None;
        }
        let target_size = [size.width, size.height];
        let scissor = target.scissor.unwrap_or([0, 0, size.width, size.height]);
        let mut start = 0;
        while start < records.len() {
            if reference || !records[start].alpha {
                let record = &records[start];
                let groups: Vec<Vec<std::ops::Range<u32>>> = if reference && record.alpha {
                    // Independent oracle: original full-target feedback and
                    // resolve after every triangle, without geometric proofs.
                    (0..record.count)
                        .step_by(3)
                        .map(|i| vec![i..i + 3])
                        .collect()
                } else {
                    vec![vec![0..record.count]]
                };
                for ranges in groups {
                    let capture = record.alpha.then_some(target.scissor);
                    if capture
                        .flatten()
                        .is_some_and(|rect| rect[2] == 0 || rect[3] == 0)
                    {
                        continue;
                    }
                    let layer: Vec<_> = ranges.into_iter().map(|range| (start, range)).collect();
                    self.draw_projected_layer(
                        encoder, snapshot, source, target, retained, &records, &buffers, &layer,
                        capture, reference,
                    )?;
                }
                start += 1;
                continue;
            }
            let end = records[start..]
                .iter()
                .position(|record| !record.alpha)
                .map_or(records.len(), |offset| start + offset);
            // Split each run of consecutive alpha records into stretches, in
            // order: triangles whose coverage certifies every fragment they
            // store go to the ordered engine, the rest are layered.
            let mut units: Vec<ProjectedUnit> = Vec::new();
            for (slot, record) in records.iter().enumerate().take(end).skip(start) {
                for (triangle, (footprint, &known)) in record
                    .footprints
                    .iter()
                    .zip(&record.known_flags)
                    .enumerate()
                {
                    let index = triangle as u32 * 3;
                    // The replay decides the destination-alpha test after the
                    // collector, so only a record without depth writes takes it.
                    let date = known == Some(true);
                    let admitted = known.is_some() && !(date && record.key.depth_write);
                    let rect = footprint
                        .filter(|_| admitted && engine)
                        .and_then(|coverage| {
                            let bounds = coverage.bounds;
                            let x0 = (bounds.minimum[0] as u32).max(scissor[0]);
                            let y0 = (bounds.minimum[1] as u32).max(scissor[1]);
                            let x1 = (bounds.maximum[0] as u32).min(scissor[0] + scissor[2]);
                            let y1 = (bounds.maximum[1] as u32).min(scissor[1] + scissor[3]);
                            let rect = [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)];
                            ordered_alpha::gpu::footprint_source_bytes(rect)
                                .is_some_and(|bytes| bytes <= ordered_alpha::gpu::SOURCE_BYTES)
                                .then_some(rect)
                        });
                    match (rect, units.last_mut()) {
                        // No fragment inside the scissor: it draws nothing.
                        (Some(rect), _) if rect[2] == 0 || rect[3] == 0 => {}
                        (
                            Some(rect),
                            Some(ProjectedUnit::Ordered {
                                triangles,
                                footprints,
                            }),
                        ) => {
                            triangles.push((slot, index));
                            footprints.push(ordered_alpha::gpu::Footprint {
                                rect,
                                fba: false,
                                equation: ordered_alpha::gpu::Equation::Alpha,
                                date,
                            });
                        }
                        (Some(rect), _) => units.push(ProjectedUnit::Ordered {
                            triangles: vec![(slot, index)],
                            footprints: vec![ordered_alpha::gpu::Footprint {
                                rect,
                                fba: false,
                                equation: ordered_alpha::gpu::Equation::Alpha,
                                date,
                            }],
                        }),
                        (None, Some(ProjectedUnit::Layered(triangles))) => {
                            triangles.push((slot, index))
                        }
                        (None, _) => units.push(ProjectedUnit::Layered(vec![(slot, index)])),
                    }
                }
            }
            // Plan and prepare every ordered stretch before any is drawn.
            let mut spans = Vec::new();
            for unit in &units {
                if let ProjectedUnit::Ordered {
                    triangles,
                    footprints,
                } = unit
                {
                    let plans = ordered_alpha::gpu::plan_batches(
                        target_size,
                        self.sample_count,
                        footprints,
                        ordered_alpha::gpu::SOURCE_BYTES,
                    )?;
                    let rows = plans
                        .iter()
                        .map(|plan| {
                            triangles[plan.first..plan.first + plan.footprints.len()]
                                .iter()
                                .map(|&(slot, _)| records[slot].flatten)
                                .collect()
                        })
                        .collect();
                    spans.push((plans, rows));
                }
            }
            let prepared = if spans.is_empty() {
                Some(Vec::new())
            } else {
                ordered
                    .as_mut()
                    .and_then(|engine| engine.prepare_projected(target.colour, &spans))
            };
            let Some(prepared) = prepared else {
                // Nothing of this run is drawn yet: layer all of it.
                let all: Vec<_> = (start..end)
                    .flat_map(|slot| (0..records[slot].count).step_by(3).map(move |i| (slot, i)))
                    .collect();
                self.draw_projected_triangles(
                    encoder, snapshot, source, target, retained, &records, &buffers, &all,
                )?;
                ordered = None;
                start = end;
                continue;
            };
            let mut prepared = prepared.into_iter().zip(&spans);
            for unit in &units {
                let triangles = match unit {
                    ProjectedUnit::Layered(triangles) => {
                        self.draw_projected_triangles(
                            encoder, snapshot, source, target, retained, &records, &buffers,
                            triangles,
                        )?;
                        continue;
                    }
                    ProjectedUnit::Ordered { triangles, .. } => triangles,
                };
                let (span, (plans, _)) = prepared
                    .next()
                    .ok_or_else(|| other("projected ordered stretch was not prepared"))?;
                let engine = ordered
                    .as_mut()
                    .ok_or_else(|| other("projected ordered engine vanished"))?;
                engine
                    .gpu()
                    .ok_or_else(|| other("projected ordered engine vanished"))?
                    .encode(
                        encoder,
                        target.colour,
                        target.depth,
                        None,
                        target.viewport,
                        &span,
                        |pass, batch, gpu| {
                            let plan = &plans[batch];
                            pass.set_bind_group(0, &self.camera_bind, &[]);
                            pass.set_bind_group(2, source, &[]);
                            let mut pipeline = None;
                            let mut bound = None;
                            for (ordinal, &(slot, index)) in triangles
                                [plan.first..plan.first + plan.footprints.len()]
                                .iter()
                                .enumerate()
                            {
                                let record = &records[slot];
                                let key = (
                                    record.key.depth_write,
                                    record.key.cull == Cull::Back,
                                    ordinal / ordered_alpha::gpu::PRIMITIVES_PER_TARGET,
                                );
                                if pipeline != Some(key) {
                                    pass.set_pipeline(
                                        gpu.projected_pipeline(key.0, key.1, ordinal).ok_or_else(
                                            || other("projected shadow collector vanished"),
                                        )?,
                                    );
                                    pipeline = Some(key);
                                }
                                if bound != Some(slot) {
                                    pass.set_bind_group(
                                        1,
                                        self.materials.bind(record.material).ok_or_else(|| {
                                            other("projected SPF image binding vanished")
                                        })?,
                                        &[],
                                    );
                                    pass.set_vertex_buffer(
                                        0,
                                        buffers.vertices.slice(record.vertices.clone()),
                                    );
                                    pass.set_index_buffer(
                                        buffers.indices.slice(record.indices.clone()),
                                        wgpu::IndexFormat::Uint32,
                                    );
                                    bound = Some(slot);
                                }
                                // One draw per original triangle, as layered.
                                let ordinal = ordinal as u32;
                                pass.draw_indexed(index..index + 3, 0, ordinal..ordinal + 1);
                            }
                            Ok(())
                        },
                    )?;
                engine.projected_span(plans, triangles.len());
            }
            start = end;
        }
        if !reference && target.resolve.is_some() {
            // Feedback reads stored MSAA samples. No intermediate consumer
            // needs the resolved image, so resolve once after all SPF shadows.
            let _pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("projected shadow final resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.colour,
                    depth_slice: None,
                    resolve_target: target.resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        Ok(())
    }

    /// Draw consecutive alpha triangles, as (record, first index) each. A
    /// feedback triangle needs every earlier triangle it may overlap drawn
    /// before its capture; nothing else orders the triangles. One dependency
    /// layering over them, across SPF records and projected shadows,
    /// therefore keeps every triangle's blend input while the captures and
    /// passes follow the overlap depth instead of each record's own.
    #[allow(clippy::too_many_arguments)]
    fn draw_projected_triangles(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        retained: &ProjectedPass,
        records: &[ProjectedRecord],
        buffers: &ProjectedBuffers,
        triangles: &[(usize, u32)],
    ) -> io::Result<()> {
        let footprints: Vec<_> = triangles
            .iter()
            .map(|&(slot, index)| records[slot].footprints[(index / 3) as usize])
            .collect();
        let total = u32::try_from(triangles.len())
            .ok()
            .and_then(|count| count.checked_mul(3))
            .ok_or_else(|| other("projected index count overflow"))?;
        let size = target.colour.texture().size();
        let tile = feedback_tile_pixels([size.width, size.height]);
        let (layers, _) = layer_spatial_feedback_footprints(0, total, tile, |triangle| {
            footprints[(triangle / 3) as usize]
        })?;
        for ranges in layers {
            let scissor = projected_capture_scissor(&footprints, &ranges, target);
            if scissor.is_some_and(|rect| rect[2] == 0 || rect[3] == 0) {
                continue;
            }
            // Contiguous triangles of one record share a draw range.
            let mut layer: Vec<(usize, std::ops::Range<u32>)> = Vec::new();
            for position in ranges.into_iter().flat_map(|range| range.step_by(3)) {
                let (slot, index) = triangles[(position / 3) as usize];
                match layer.last_mut() {
                    Some((last, range)) if *last == slot && range.end == index => {
                        range.end += 3;
                    }
                    _ => layer.push((slot, index..index + 3)),
                }
            }
            self.draw_projected_layer(
                encoder,
                snapshot,
                source,
                target,
                retained,
                records,
                buffers,
                &layer,
                Some(scissor),
                false,
            )?;
        }
        Ok(())
    }

    /// One feedback layer: capture the colour beneath it when `capture` asks,
    /// then draw each listed record range triangle by triangle, in order.
    #[allow(clippy::too_many_arguments)]
    fn draw_projected_layer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        retained: &ProjectedPass,
        records: &[ProjectedRecord],
        buffers: &ProjectedBuffers,
        layer: &[(usize, std::ops::Range<u32>)],
        capture: Option<Option<[u32; 4]>>,
        reference: bool,
    ) -> io::Result<()> {
        if let Some(scissor) = capture {
            snapshot.capture(encoder, source, scissor)?;
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("native projected shadow SPF"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.colour,
                depth_slice: None,
                resolve_target: if reference { target.resolve } else { None },
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if let Some([x, y, w, h]) = target.viewport {
            pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
        }
        if let Some([x, y, w, h]) = target.scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        let mut bound = None;
        for (slot, range) in layer {
            let record = records
                .get(*slot)
                .ok_or_else(|| other("projected layer names no record"))?;
            if bound != Some(*slot) {
                pass.set_pipeline(
                    retained
                        .pipelines
                        .get(&record.key)
                        .ok_or_else(|| other("projected shadow pipeline vanished"))?,
                );
                pass.set_bind_group(0, &self.camera_bind, &[]);
                pass.set_bind_group(
                    1,
                    self.materials
                        .bind(record.material)
                        .ok_or_else(|| other("projected SPF image binding vanished"))?,
                    &[],
                );
                pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
                pass.set_bind_group(3, &record.transform, &[]);
                pass.set_vertex_buffer(0, buffers.vertices.slice(record.vertices.clone()));
                pass.set_index_buffer(
                    buffers.indices.slice(record.indices.clone()),
                    wgpu::IndexFormat::Uint32,
                );
                bound = Some(*slot);
            }
            // Keep each original triangle's draw shape (and thus the
            // driver's interpolation rounding) inside the shared pass.
            for triangle in range.clone().step_by(3) {
                pass.draw_indexed(triangle..triangle + 3, 0, 0..1);
            }
        }
        Ok(())
    }
}
