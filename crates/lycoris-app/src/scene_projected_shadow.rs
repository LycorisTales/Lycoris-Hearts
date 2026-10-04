//! Class110 uses the original SPF's geometry, texture and GS tests. It is a
//! projected polygon, never a closed volume/stencil resolve (216A8C).
use super::*;
use wgpu::util::DeviceExt;

pub(super) struct ProjectedPass {
    transform_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    pipelines: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
}

impl ProjectedPass {
    fn new(device: &wgpu::Device, scene: &ScenePass) -> Self {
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
        let mut source = scene_shader_source(scene.sample_count).into_owned();
        source.push_str("\nstruct ProjectedShadow { rows:array<vec4<f32>,4>, rate:vec4<f32>, };\n@group(3) @binding(0) var<uniform> projected_shadow:ProjectedShadow;\n");
        source = source.replacen("let v = vec4(point, 1.0);", "let original = vec4(point, 1.0);\n    let v = vec4(dot(projected_shadow.rows[0], original), dot(projected_shadow.rows[1], original), dot(projected_shadow.rows[2], original), dot(projected_shadow.rows[3], original));", 1);
        // SetPersistenceAll makes class110 FBA0. Dynamic CalcColorRate picks
        // Alpha/Opaque independently of the source material's old blend bits.
        source = source.replacen("output.flags = flags;", "output.flags = flags & ~(FLAG_FRAMEBUFFER_ALPHA | FLAG_PREMULTIPLY | FLAG_GS_ADD_TRUNCATE | FLAG_GS_SUBTRACT_CEIL);", 1);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("native projected SPF"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        Self {
            transform_layout,
            layout,
            shader,
            pipelines: BTreeMap::new(),
        }
    }
}

impl ScenePass {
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
            .ok_or_else(|| other("projected SPF has no retained manager facts"))?;
        let (mask, position, _, _, _) = build
            .shade
            .objects
            .get(instance)
            .copied()
            .flatten()
            .ok_or_else(|| other("projected SPF has no retained source object"))?;
        // USA2169F8 installs flatten*world before20C770 reads its translation.
        // PrepareLight consumes XYZ directly; no homogeneous divide occurs here.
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
            .ok_or_else(|| other("projected SPF has no retained source shading flag"))?;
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
        let mut retained = self.projected_pass.borrow_mut();
        if retained.is_none() {
            *retained = Some(ProjectedPass::new(device, self));
        }
        let retained = retained.as_mut().unwrap();
        for draw in draws {
            if !draw.colour_rate.is_finite()
                || !draw.flatten.iter().flatten().all(|value| value.is_finite())
            {
                return Err(other("projected shadow has nonfinite prepared state"));
            }
            let mut uniform = Vec::with_capacity(80);
            for lane in draw
                .flatten
                .iter()
                .flatten()
                .chain([draw.colour_rate, 0.0, 0.0, 0.0].iter())
            {
                uniform.extend_from_slice(&lane.to_le_bytes());
            }
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("projected light transform/rate"),
                contents: &uniform,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("projected light transform/rate"),
                layout: &retained.transform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            for &index in &draw.records {
                let item = self
                    .items
                    .get(index)
                    .filter(|item| item.shadow)
                    .ok_or_else(|| other("projected shadow material record vanished"))?;
                let (vertex_bytes, renderer_alpha) =
                    self.projected_vertex_bytes(index, draw.colour_rate, &draw.flatten)?;
                let mut key = item.key;
                key.blend = if renderer_alpha < 1.0 || draw.force_alpha {
                    BlendMode::Alpha
                } else {
                    BlendMode::Opaque
                };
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
                let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("projected original SPF triangles"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::INDEX,
                });
                let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("projected SPF native alpha bytes"),
                    contents: &vertex_bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let count = u32::try_from(
                    item.triangles
                        .len()
                        .checked_mul(3)
                        .ok_or_else(|| other("projected index count overflow"))?,
                )
                .map_err(other)?;
                for triangle in (0..count).step_by(3) {
                    if key.blend == BlendMode::Alpha {
                        snapshot.capture(encoder, source, target.scissor)?;
                    }
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("native projected shadow SPF"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target.colour,
                            depth_slice: None,
                            resolve_target: target.resolve,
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
                    pass.set_pipeline(retained.pipelines.get(&key).unwrap());
                    pass.set_bind_group(0, &self.camera_bind, &[]);
                    pass.set_bind_group(
                        1,
                        self.materials
                            .bind(item.material)
                            .ok_or_else(|| other("projected SPF image binding vanished"))?,
                        &[],
                    );
                    pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
                    pass.set_bind_group(3, &bind, &[]);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(triangle..triangle + 3, 0, 0..1);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/scene_projected_shadow/tests.rs"]
mod tests;
