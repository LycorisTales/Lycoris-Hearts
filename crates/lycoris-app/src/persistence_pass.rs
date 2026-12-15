//! The persistence (frame history) pass. It belongs to one accepted game Draw,
//! between object-manager buckets 3 and 4. GUI redraws must not advance it.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use lycoris_engine::world::global_visual::persistence::{
    HISTORY_HEIGHT, HISTORY_WIDTH, PersistencePlan, PersistenceState,
};
use std::{sync::mpsc, time::Duration};

const HISTORY_BYTES: usize = HISTORY_WIDTH as usize * HISTORY_HEIGHT as usize * 4;

/// Where one history stood before a Draw, so that Draw's advance can be
/// undone. The two history images alternate, so the image before one advance
/// is still intact; two advances, or an import, overwrite it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PersistenceCheckpoint {
    owner: u64,
    imports: u64,
    advances: u64,
    active: usize,
    initialized: bool,
    restarts: u32,
}

fn next_owner() -> u64 {
    static OWNERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    OWNERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub(crate) struct PersistencePass {
    target: [u32; 2],
    samples: u32,
    scene: wgpu::Texture,
    history: [wgpu::Texture; 2],
    // Each flag travels with its history slot, including on rewind.
    visible: [wgpu::Buffer; 2],
    copy_pipeline: wgpu::RenderPipeline,
    copy_layout: wgpu::BindGroupLayout,
    compute_pipeline: wgpu::ComputePipeline,
    compute_layout: wgpu::BindGroupLayout,
    composite_pipeline: wgpu::RenderPipeline,
    composite_layout: wgpu::BindGroupLayout,
    history_sampler: wgpu::Sampler,
    active: usize,
    initialized: bool,
    /// The persistence restart count `initialized` belongs to. A later
    /// restart clears the initialization bit again.
    restarts: u32,
    /// This history's identity, its imports and its advances, for
    /// [`PersistenceCheckpoint`].
    owner: u64,
    imports: u64,
    advances: u64,
}

impl PersistencePass {
    #[cfg(test)]
    pub fn new(device: &wgpu::Device, target: [u32; 2]) -> Result<Self, String> {
        Self::with_samples(device, target, 1)
    }

    pub fn with_samples(
        device: &wgpu::Device,
        target: [u32; 2],
        samples: u32,
    ) -> Result<Self, String> {
        if target.contains(&0) || !matches!(samples, 1 | 2 | 4 | 8 | 16) {
            return Err("persistence requires a nonempty supported presentation target".into());
        }
        let make = |label, size: [u32; 2], usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            })
        };
        let scene = scene_texture(device, target);
        let history_usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let history = [
            make("persistence historyA", [128, 256], history_usage),
            make("persistence historyB", [128, 256], history_usage),
        ];
        let texture = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: binding == 1,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let parameters = |visibility| wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let copy_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("persistence immutable scene snapshot"),
            entries: &[texture(0, wgpu::ShaderStages::FRAGMENT)],
        });
        let visible = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("persistence history visibility"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let visibility_entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let compute_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("persistence retained history update"),
            entries: &[
                texture(0, wgpu::ShaderStages::COMPUTE),
                texture(1, wgpu::ShaderStages::COMPUTE),
                parameters(wgpu::ShaderStages::COMPUTE),
                visibility_entry(
                    5,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: false },
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("persistence sequential DATE layers"),
            entries: &[
                texture(0, wgpu::ShaderStages::FRAGMENT),
                texture(1, wgpu::ShaderStages::FRAGMENT),
                parameters(wgpu::ShaderStages::FRAGMENT),
                visibility_entry(
                    6,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let snapshot_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("persistence scene snapshot shader"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var source:texture_2d<f32>;
                 @vertex fn vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4<f32>{
                 let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
                 return vec4(p[i],0.,1.);}
                 @fragment fn fs(@builtin(position)p:vec4<f32>)->@location(0)vec4<f32>{
                 return textureLoad(source,vec2<i32>(p.xy),0);}"
                    .into(),
            ),
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("persistence GS integer sprites"),
            source: wgpu::ShaderSource::Wgsl(include_str!("persistence_pass.wgsl").into()),
        });
        let layout = |label, bindings: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bindings)],
                immediate_size: 0,
            })
        };
        let render_pipeline =
            |label, bindings, shader: &wgpu::ShaderModule, fragment, sample_count| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout(label, bindings)),
                    vertex: wgpu::VertexState {
                        module: shader,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: shader,
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState {
                        count: sample_count,
                        ..Default::default()
                    },
                    multiview_mask: None,
                    cache: None,
                })
            };
        let copy_pipeline = render_pipeline(
            "persistence snapshot",
            &copy_layout,
            &snapshot_shader,
            "fs",
            1,
        );
        let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("persistence history sprites"),
            layout: Some(&layout("persistence history", &compute_layout)),
            module: &shader,
            entry_point: Some("history"),
            compilation_options: Default::default(),
            cache: None,
        });
        let composite_pipeline = render_pipeline(
            "persistence main target sprites",
            &composite_layout,
            &shader,
            "composite",
            samples,
        );
        Ok(Self {
            target,
            samples,
            scene,
            history,
            visible,
            copy_pipeline,
            copy_layout,
            compute_pipeline,
            compute_layout,
            composite_pipeline,
            composite_layout,
            history_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("linear persistence composite"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            active: 0,
            initialized: false,
            restarts: 0,
            owner: next_owner(),
            imports: 0,
            advances: 0,
        })
    }

    pub(crate) fn checkpoint(&self) -> PersistenceCheckpoint {
        PersistenceCheckpoint {
            owner: self.owner,
            imports: self.imports,
            advances: self.advances,
            active: self.active,
            initialized: self.initialized,
            restarts: self.restarts,
        }
    }

    /// Undo the Draws since `checkpoint`: only when it is this history's, no
    /// import replaced it, and at most one Draw advanced it since. Returns
    /// whether it did.
    pub(crate) fn rewind(&mut self, checkpoint: PersistenceCheckpoint) -> bool {
        if checkpoint.owner != self.owner
            || checkpoint.imports != self.imports
            || self.advances > checkpoint.advances + 1
        {
            return false;
        }
        self.active = checkpoint.active;
        self.initialized = checkpoint.initialized;
        self.restarts = checkpoint.restarts;
        self.advances = checkpoint.advances;
        true
    }

    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// Host target changes replace only presentation resources. The 128x256
    /// history image and its initialization bit belong to the running game.
    /// A new size replaces only the picture-sized scene copy; a new sample
    /// count rebuilds the pipelines too.
    pub fn configure_target(
        &mut self,
        device: &wgpu::Device,
        target: [u32; 2],
        samples: u32,
    ) -> Result<(), String> {
        if self.samples != samples {
            let mut replacement = Self::with_samples(device, target, samples)?;
            std::mem::swap(&mut replacement.history, &mut self.history);
            std::mem::swap(&mut replacement.visible, &mut self.visible);
            replacement.active = self.active;
            replacement.initialized = self.initialized;
            replacement.restarts = self.restarts;
            replacement.owner = self.owner;
            replacement.imports = self.imports;
            replacement.advances = self.advances;
            *self = replacement;
        } else if self.target != target {
            if target.contains(&0) {
                return Err("persistence requires a nonempty supported presentation target".into());
            }
            self.scene = scene_texture(device, target);
            self.target = target;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode_target_with_advance(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_view: &wgpu::TextureView,
        colour_view: &wgpu::TextureView,
        resolve_view: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
        state: PersistenceState,
        tex1: u64,
        advance: bool,
    ) -> Result<(), String> {
        if viewport[2] == 0
            || viewport[3] == 0
            || viewport[0]
                .checked_add(viewport[2])
                .is_none_or(|end| end > self.target[0])
            || viewport[1]
                .checked_add(viewport[3])
                .is_none_or(|end| end > self.target[1])
        {
            return Err("the persistence viewport lies outside its presentation target".into());
        }
        if (self.samples > 1) != resolve_view.is_some() {
            return Err("persistence resolve attachment disagrees with target sample count".into());
        }
        // A restart clears the initialization bit, so the first painted
        // frame after it initialises the history.
        let initialized = self.initialized && state.restarts == self.restarts;
        let plan = state
            .compile(initialized, tex1)
            .map_err(|error| error.to_string())?;
        if !plan.enabled {
            return Ok(());
        }
        if !advance && !initialized {
            return Err("persistence redraw requires its completed history owner".into());
        }
        let descriptor = parameter_bytes(plan, viewport);
        // A distinct mapped buffer per accepted Draw prevents a later host
        // upload from changing an earlier queued packet's operands.
        let parameters = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("persistence accepted Draw parameters"),
            size: descriptor.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: true,
        });
        parameters
            .slice(..)
            .get_mapped_range_mut()
            .map_err(|error| error.to_string())?
            .copy_from_slice(&descriptor);
        parameters.unmap();
        let snapshot = self.scene.create_view(&Default::default());
        let preceding = self.history[self.active].create_view(&Default::default());
        let next_index = self.active ^ usize::from(advance);
        let next = self.history[next_index].create_view(&Default::default());
        let copy_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("persistence snapshot source"),
            layout: &self.copy_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source_view),
            }],
        });
        render(
            encoder,
            &snapshot,
            None,
            &self.copy_pipeline,
            &copy_bindings,
            "persistence capture preceding buckets",
        );
        if advance {
            encoder.clear_buffer(&self.visible[next_index], 0, None);
            let compute_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("persistence old and next history"),
                layout: &self.compute_layout,
                entries: &[
                    texture_binding(0, &snapshot),
                    texture_binding(1, &preceding),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: parameters.as_entire_binding(),
                    },
                    texture_binding(3, &next),
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: self.visible[next_index].as_entire_binding(),
                    },
                ],
            });
            {
                let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("persistence warp and alpha-tested image capture"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.compute_pipeline);
                pass.set_bind_group(0, &compute_bindings, &[]);
                pass.dispatch_workgroups(16, 32, 1);
            }
        }
        let composite_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("persistence main destination and sampled history"),
            layout: &self.composite_layout,
            entries: &[
                texture_binding(0, &snapshot),
                texture_binding(1, &next),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.visible[next_index].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.history_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parameters.as_entire_binding(),
                },
            ],
        });
        render(
            encoder,
            colour_view,
            resolve_view,
            &self.composite_pipeline,
            &composite_bindings,
            "persistence sequential DATE sprites",
        );
        self.active = next_index;
        if advance {
            self.initialized = true;
            self.restarts = state.restarts;
            self.advances += 1;
        }
        Ok(())
    }

    pub fn import_history(
        &mut self,
        queue: &wgpu::Queue,
        pixels: Option<&[u8]>,
        restarts: u32,
    ) -> Result<(), String> {
        self.restarts = restarts;
        self.imports += 1;
        let Some(pixels) = pixels else {
            self.initialized = false;
            return Ok(());
        };
        if pixels.len() != HISTORY_BYTES {
            return Err("the persistence history must contain 128x256 RGBA pixels".into());
        }
        let visible = pixels.chunks_exact(4).any(|pixel| pixel[3] != 0);
        queue.write_buffer(
            &self.visible[self.active],
            0,
            &u32::from(visible).to_le_bytes(),
        );
        queue.write_texture(
            self.history[self.active].as_image_copy(),
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::from(HISTORY_WIDTH) * 4),
                rows_per_image: None,
            },
            self.history[self.active].size(),
        );
        self.initialized = true;
        Ok(())
    }

    pub fn read_history(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<Vec<u8>>, String> {
        if !self.initialized {
            return Ok(None);
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("persistence checkpoint history readback"),
            size: HISTORY_BYTES as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.history[self.active].as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u32::from(HISTORY_WIDTH) * 4),
                    rows_per_image: None,
                },
            },
            self.history[self.active].size(),
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.try_send(result);
            });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            device
                .poll(wgpu::PollType::Poll)
                .map_err(|error| error.to_string())?;
            match receiver.try_recv() {
                Ok(result) => {
                    result.map_err(|error| error.to_string())?;
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("persistence readback channel disconnected".into());
                }
                Err(mpsc::TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                    std::thread::yield_now();
                }
                Err(_) => return Err("the persistence readback exceeded ten seconds".into()),
            }
        }
        let view = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| error.to_string())?;
        let output = view.to_vec();
        drop(view);
        buffer.unmap();
        Ok(Some(output))
    }
}

/// The picture-sized copy of the frame before bucket 4, which the history
/// update and the composite sample.
fn scene_texture(device: &wgpu::Device, target: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("persistence preceding buckets 0..3"),
        size: wgpu::Extent3d {
            width: target[0],
            height: target[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

fn texture_binding(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

/// One full-screen triangle over the whole of `view`, with no viewport,
/// scissor, blending or discard: every texel and sample is written, so the
/// old contents are cleared rather than loaded.
fn render(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    resolve_target: Option<&wgpu::TextureView>,
    pipeline: &wgpu::RenderPipeline,
    bindings: &wgpu::BindGroup,
    label: &str,
) {
    let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bindings, &[]);
    pass.draw(0..3, 0..1);
}

fn parameter_bytes(plan: PersistencePlan, viewport: [u32; 4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(240);
    for word in [
        u32::from(plan.initialize),
        u32::from(plan.image),
        u32::from(plan.capture),
        u32::from(plan.warp),
        plan.warp_rgba,
        plan.image_rgba,
        u32::from(plan.capture_alpha),
        u32::from(plan.layer_count),
        plan.warp_xy[0] as u32,
        plan.warp_xy[1] as u32,
        plan.warp_xy[2] as u32,
        plan.warp_xy[3] as u32,
        u32::from(plan.sampling.linear),
        0,
        0,
        0,
    ] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    for word in viewport {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    for layer in plan.layers {
        for word in [
            layer.rgba,
            layer.offset_xy[0] as u32,
            layer.offset_xy[1] as u32,
            0,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes
}

#[cfg(test)]
#[path = "../tests/unit/persistence_pass/tests.rs"]
mod tests;
