//! Full PC-resolution AA display history. The caller supplies the already
//! compiled CDB coefficient once per accepted prepared picture. Native S/H,
//! FIELD, strip resampling, and Draw/VSync ownership remain separate.
use egui_wgpu::{RenderState, wgpu};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

// A checkpoint is one RGBA image, bounded independently of decoded dimensions.
// This admits ordinary 4K and 5K PC targets without accepting arbitrary images.
const MAX_DIMENSION: u32 = 16384;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Anti-Aliasing setting's FXAA choice, read whenever the shown picture is
/// finished. A host presentation option only: history keeps the native blend.
static FXAA: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_fxaa(enabled: bool) {
    FXAA.store(enabled, Ordering::Relaxed);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostAaMediaState {
    schema: u32,
    pub dimensions: [u32; 2],
    pub pixels: Vec<u8>,
    hash: [u8; 32],
}

impl HostAaMediaState {
    pub fn new(dimensions: [u32; 2], pixels: Vec<u8>) -> Result<Self, String> {
        let length = image_bytes(dimensions)?;
        if pixels.len() != length {
            return Err("host AA media has incomplete RGBA pixels".into());
        }
        Ok(Self {
            schema: 1,
            dimensions,
            hash: image_hash(dimensions, &pixels),
            pixels,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        let length = image_bytes(self.dimensions)?;
        if self.schema != 1
            || self.pixels.len() != length
            || self.hash != image_hash(self.dimensions, &self.pixels)
        {
            return Err("host AA media schema, extent, or content hash is invalid".into());
        }
        Ok(())
    }
}

pub(crate) struct HostAaPass {
    dimensions: [u32; 2],
    /// Only this raw output crosses a checkpoint. Its alpha follows CDB FIX.
    history: wgpu::Texture,
    /// Compute scratch becomes the opaque GUI derivative after raw history copy.
    display: wgpu::Texture,
    /// Built on first use while FXAA is chosen and dropped once it is not.
    fxaa: Option<Fxaa>,
    pub texture_id: egui::TextureId,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    parameters: wgpu::Buffer,
    seal: crate::display_alpha::DisplayAlpha,
    initialized: bool,
}

impl HostAaPass {
    pub fn new(render: &RenderState, dimensions: [u32; 2]) -> Result<Self, String> {
        image_bytes(dimensions)?;
        let limit = render.device.limits().max_texture_dimension_2d;
        if dimensions.iter().any(|dimension| *dimension > limit) {
            return Err("host AA target exceeds the device texture limit".into());
        }
        let make = |label, usage| {
            render.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: dimensions[0],
                    height: dimensions[1],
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
        let history = make(
            "host AA raw previous output",
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        );
        let display = make(
            "host AA opaque GUI output",
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = render
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("host AA bindings"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let pipeline_layout =
            render
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("host AA pipeline layout"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });
        let shader = render
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("host AA integer ALPHA"),
                source: wgpu::ShaderSource::Wgsl(include_str!("host_aa_pass.wgsl").into()),
            });
        let pipeline = render
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("host AA completed picture"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("composite"),
                compilation_options: Default::default(),
                cache: None,
            });
        let parameters = render.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("host AA current coefficient"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture_id = render.renderer.write().register_native_texture(
            &render.device,
            &display.create_view(&Default::default()),
            wgpu::FilterMode::Linear,
        );
        Ok(Self {
            dimensions,
            history,
            display,
            fxaa: None,
            texture_id,
            pipeline,
            layout,
            parameters,
            seal: crate::display_alpha::DisplayAlpha::new(&render.device),
            initialized: false,
        })
    }

    pub fn dimensions(&self) -> [u32; 2] {
        self.dimensions
    }

    pub fn initialized(&self) -> bool {
        self.initialized
    }

    /// Queue one effect for the complete, resolved host image, including its
    /// existing viewport/letterbox pixels. No scaling or per-picture CPU wait.
    pub fn apply(
        &mut self,
        render: &RenderState,
        source: &wgpu::Texture,
        enabled: bool,
        coefficient: u8,
    ) -> Result<(), String> {
        if source.width() != self.dimensions[0]
            || source.height() != self.dimensions[1]
            || source.depth_or_array_layers() != 1
            || source.dimension() != wgpu::TextureDimension::D2
            || source.sample_count() != 1
            || source.format() != wgpu::TextureFormat::Rgba8Unorm
            || !source
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err("host AA requires a resolved RGBA target at its full dimensions".into());
        }
        if coefficient > 128 {
            return Err("host AA coefficient is outside the compiled native 0..128 domain".into());
        }
        if !self.initialized && enabled && coefficient != 128 {
            return Err("host AA accumulation has no previous accepted output".into());
        }
        let mut words = [0u8; 16];
        for (chunk, value) in words.as_chunks_mut::<4>().0.iter_mut().zip([
            self.dimensions[0],
            self.dimensions[1],
            u32::from(enabled),
            u32::from(coefficient),
        ]) {
            *chunk = value.to_le_bytes();
        }
        render.queue.write_buffer(&self.parameters, 0, &words);
        let current = source.create_view(&Default::default());
        let preceding = self.history.create_view(&Default::default());
        let output = self.display.create_view(&Default::default());
        let bindings = render.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("host AA accepted picture"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&current),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&preceding),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&output),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.parameters.as_entire_binding(),
                },
            ],
        });
        let mut encoder = render.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("host AA one accepted picture"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.dispatch_workgroups(
                self.dimensions[0].div_ceil(8),
                self.dimensions[1].div_ceil(8),
                1,
            );
        }
        encoder.copy_texture_to_texture(
            self.display.as_image_copy(),
            self.history.as_image_copy(),
            self.history.size(),
        );
        self.finish_display(render, &mut encoder);
        render.queue.submit([encoder.finish()]);
        self.initialized = true;
        Ok(())
    }

    /// Checkpoint readback alone waits for the queued image. GUI redraws and
    /// ordinary apply do not poll a native Draw fence or advance history.
    pub fn export(&self, render: &RenderState) -> Result<HostAaMediaState, String> {
        if !self.initialized {
            return Err("host AA output is not initialized".into());
        }
        HostAaMediaState::new(self.dimensions, read_pixels(render, &self.history)?)
    }

    /// Display saved output directly. Restoring is not another AA operation;
    /// only the optional FXAA presentation is drawn over the shown copy.
    pub fn import(&mut self, render: &RenderState, media: &HostAaMediaState) -> Result<(), String> {
        media.validate()?;
        if media.dimensions != self.dimensions {
            return Err("host AA media dimensions differ from the current target".into());
        }
        render.queue.write_texture(
            self.history.as_image_copy(),
            &media.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.dimensions[0] * 4),
                rows_per_image: None,
            },
            self.history.size(),
        );
        let mut encoder = render.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.history.as_image_copy(),
            self.display.as_image_copy(),
            self.display.size(),
        );
        self.finish_display(render, &mut encoder);
        render.queue.submit([encoder.finish()]);
        self.initialized = true;
        Ok(())
    }

    /// `display` equals raw history here. FXAA, when chosen, replaces only
    /// this GUI copy before the alpha seal; history and checkpoints never
    /// see it, so toggling the option cannot change the native blend.
    fn finish_display(&mut self, render: &RenderState, encoder: &mut wgpu::CommandEncoder) {
        if FXAA.load(Ordering::Relaxed) {
            let fxaa = self
                .fxaa
                .get_or_insert_with(|| Fxaa::new(render, &self.display));
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("host FXAA shown picture"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&fxaa.pipeline);
                pass.set_bind_group(0, &fxaa.bindings, &[]);
                pass.dispatch_workgroups(
                    self.dimensions[0].div_ceil(8),
                    self.dimensions[1].div_ceil(8),
                    1,
                );
            }
            encoder.copy_texture_to_texture(
                fxaa.filtered.as_image_copy(),
                self.display.as_image_copy(),
                self.display.size(),
            );
        } else {
            self.fxaa = None;
        }
        self.seal
            .encode(encoder, &self.display.create_view(&Default::default()));
    }

    pub fn retire(self, render: &RenderState) {
        render.renderer.write().free_texture(&self.texture_id);
    }

    pub fn export_png(&self, render: &RenderState, path: &std::path::Path) -> Result<(), String> {
        if !self.initialized {
            return Err("host AA output is not initialized".into());
        }
        let pixels = read_pixels(render, &self.display)?;
        let file = std::fs::File::create_new(path).map_err(|error| error.to_string())?;
        let mut encoder = png::Encoder::new(
            std::io::BufWriter::new(file),
            self.dimensions[0],
            self.dimensions[1],
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .map_err(|error| error.to_string())?
            .write_image_data(&pixels)
            .map_err(|error| error.to_string())
    }
}

/// Host-side FXAA from the unsealed GUI copy into `filtered`, which is then
/// copied back. Its objects drop with the pass; nothing is registered.
struct Fxaa {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    filtered: wgpu::Texture,
}

impl Fxaa {
    fn new(render: &RenderState, display: &wgpu::Texture) -> Self {
        let filtered = render.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("host FXAA filtered GUI output"),
            size: display.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let sampler = render.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("host FXAA linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = render
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("host FXAA bindings"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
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
        let pipeline_layout =
            render
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("host FXAA pipeline layout"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });
        let shader = render
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("host FXAA quality"),
                source: wgpu::ShaderSource::Wgsl(include_str!("fxaa.wgsl").into()),
            });
        let pipeline = render
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("host FXAA shown picture"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("fxaa"),
                compilation_options: Default::default(),
                cache: None,
            });
        let bindings = render.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("host FXAA shown picture"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &display.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &filtered.create_view(&Default::default()),
                    ),
                },
            ],
        });
        Self {
            pipeline,
            bindings,
            filtered,
        }
    }
}

fn image_bytes(dimensions: [u32; 2]) -> Result<usize, String> {
    if dimensions.contains(&0)
        || dimensions
            .iter()
            .any(|dimension| *dimension > MAX_DIMENSION)
    {
        return Err("host AA media dimensions are outside the bounded PC target".into());
    }
    let length = u64::from(dimensions[0]) * u64::from(dimensions[1]) * 4;
    if length > MAX_IMAGE_BYTES {
        return Err("host AA media exceeds the RGBA byte budget".into());
    }
    usize::try_from(length).map_err(|error| error.to_string())
}

fn image_hash(dimensions: [u32; 2], pixels: &[u8]) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(b"Host AA raw output v1\0");
    for dimension in dimensions {
        hash.update(&dimension.to_le_bytes());
    }
    hash.update(pixels);
    hash.finish()
}

fn read_pixels(render: &RenderState, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
    let width = texture.width();
    let height = texture.height();
    let padded_width = width.div_ceil(64) * 64;
    if width == padded_width {
        return crate::overlay_pass::read_texture(
            &render.device,
            &render.queue,
            texture,
            width,
            height,
        )
        .map_err(|error| error.to_string());
    }
    if padded_width > render.device.limits().max_texture_dimension_2d {
        return Err("host AA checkpoint row padding exceeds the device texture limit".into());
    }
    // Reuse the existing aligned readback; padding is temporary checkpoint
    // storage and never participates in history or presentation dimensions.
    let padded = render.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("host AA checkpoint row padding"),
        size: wgpu::Extent3d {
            width: padded_width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut encoder = render.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_texture(
        texture.as_image_copy(),
        padded.as_image_copy(),
        texture.size(),
    );
    render.queue.submit([encoder.finish()]);
    let padded_pixels = crate::overlay_pass::read_texture(
        &render.device,
        &render.queue,
        &padded,
        padded_width,
        height,
    )
    .map_err(|error| error.to_string())?;
    let row_bytes = width as usize * 4;
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(image_bytes([width, height])?)
        .map_err(|error| error.to_string())?;
    for row in padded_pixels.chunks_exact(padded_width as usize * 4) {
        pixels.extend_from_slice(&row[..row_bytes]);
    }
    Ok(pixels)
}

#[cfg(test)]
#[path = "../tests/unit/host_aa_pass/tests.rs"]
mod tests;
