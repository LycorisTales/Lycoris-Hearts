//! Full PC-resolution AA display history. The caller supplies the already
//! compiled CDB coefficient once per accepted prepared picture. Native S/H,
//! FIELD, strip resampling, and Draw/VSync ownership remain separate.
use crate::pass_timing::TimedPasses;
use egui_wgpu::{RenderState, wgpu};
use std::sync::atomic::{AtomicBool, Ordering};

// The history is one RGBA image, bounded independently of decoded dimensions.
// This admits ordinary 4K and 5K PC targets without accepting arbitrary images.
const MAX_DIMENSION: u32 = 16384;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Anti-Aliasing setting's FXAA choice, read whenever the shown picture is
/// finished. A host presentation option only: history keeps the native blend.
static FXAA: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_fxaa(enabled: bool) {
    FXAA.store(enabled, Ordering::Relaxed);
}

pub(crate) struct HostAaPass {
    dimensions: [u32; 2],
    /// Raw blended outputs in turn: each picture blends with the newest and
    /// writes the other. Their alpha follows CDB FIX.
    history: [wgpu::Texture; 2],
    /// The history slot holding the last applied picture.
    newest: usize,
    /// The opaque GUI derivative: FXAA's output when chosen, otherwise the
    /// blend's own copy. Every texel is stored with alpha 255.
    display: wgpu::Texture,
    /// Built the first time FXAA is chosen; it holds no image of its own.
    fxaa: Option<Fxaa>,
    pub texture_id: egui::TextureId,
    blend: Blend,
    parameters: wgpu::Buffer,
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
        let history = ["host AA raw output A", "host AA raw output B"].map(|label| {
            make(
                label,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            )
        });
        let display = make(
            "host AA opaque GUI output",
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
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
            newest: 0,
            display,
            fxaa: None,
            texture_id,
            blend: Blend::new(&render.device),
            parameters,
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
        let fxaa = FXAA.load(Ordering::Relaxed);
        let written = 1 - self.newest;
        let current = source.create_view(&Default::default());
        // A fresh pass (the first picture, after a load or a resize) has no
        // previous output: the picture blends with itself and shows as is.
        // Refusing it left the screen black until the blend switched off.
        let preceding = if self.initialized {
            self.history[self.newest].create_view(&Default::default())
        } else {
            source.create_view(&Default::default())
        };
        let raw = self.history[written].create_view(&Default::default());
        let shown = self.display.create_view(&Default::default());
        let bindings = render.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("host AA accepted picture"),
            layout: &self.blend.layout,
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
                    resource: wgpu::BindingResource::TextureView(&raw),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.parameters.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&shown),
                },
            ],
        });
        // Without FXAA the blend writes the shown copy itself.
        let pipeline = self.blend.pipeline(&render.device, !fxaa);
        let mut encoder = render.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("host AA one accepted picture"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.dispatch_workgroups(
                self.dimensions[0].div_ceil(8),
                self.dimensions[1].div_ceil(8),
                1,
            );
        }
        if fxaa {
            self.filter(render, &mut encoder, written);
        }
        render.queue.submit([encoder.finish()]);
        self.newest = written;
        self.initialized = true;
        Ok(())
    }

    /// FXAA from the raw picture in history `slot` into the shown copy.
    /// History and checkpoints never see it, so toggling the option cannot
    /// change the native blend.
    fn filter(&mut self, render: &RenderState, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        let fxaa = self
            .fxaa
            .get_or_insert_with(|| Fxaa::new(render, &self.history, &self.display));
        let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("host FXAA shown picture"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&fxaa.pipeline);
        pass.set_bind_group(0, &fxaa.bindings[slot], &[]);
        pass.dispatch_workgroups(
            self.dimensions[0].div_ceil(8),
            self.dimensions[1].div_ceil(8),
            1,
        );
    }

    /// Whether the shown copy holds the last [`Self::apply`]. Every shown
    /// texel is stored with alpha 255, so a centre texel that reads anything
    /// else means the texture kept nothing. A Vulkan render target can keep no
    /// contents on some NVIDIA drivers when its memory block has been released
    /// and allocated again, so every picture is black while the
    /// presenter reports Presenting. Read once per new pass, never per
    /// picture: it waits for the queued image.
    pub fn display_kept(&self, render: &RenderState) -> Result<bool, String> {
        const SPAN: u32 = 8;
        // One 256-byte row pitch holds eight RGBA texels.
        const PITCH: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let extent = [self.dimensions[0].min(SPAN), self.dimensions[1].min(SPAN)];
        let origin = [
            (self.dimensions[0] - extent[0]) / 2,
            (self.dimensions[1] - extent[1]) / 2,
        ];
        let buffer = render.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("host AA shown copy check"),
            size: u64::from(PITCH) * u64::from(extent[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = render.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.display,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin[0],
                    y: origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(PITCH),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
        );
        render.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        render
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| error.to_string())?;
        receiver
            .recv()
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        let rows = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| error.to_string())?;
        Ok(rows
            .chunks(PITCH as usize)
            .all(|row| sealed(&row[..extent[0] as usize * 4])))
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

/// The blend's bindings and shader, shared by its two entry points.
struct Blend {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    /// Raw history only, and raw history plus the shown copy; each is built
    /// on first use.
    pipelines: [Option<wgpu::ComputePipeline>; 2],
}

impl Blend {
    fn new(device: &wgpu::Device) -> Self {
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
        let storage_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba8Unorm,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("host AA bindings"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                storage_entry(2),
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
                storage_entry(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("host AA pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("host AA integer ALPHA"),
            source: wgpu::ShaderSource::Wgsl(include_str!("host_aa_pass.wgsl").into()),
        });
        Self {
            layout,
            pipeline_layout,
            shader,
            pipelines: [None, None],
        }
    }

    /// With `shown`, the blend also stores its opaque copy for the display.
    fn pipeline(&mut self, device: &wgpu::Device, shown: bool) -> &wgpu::ComputePipeline {
        let (label, entry_point) = if shown {
            ("host AA completed and shown picture", "composite_shown")
        } else {
            ("host AA completed picture", "composite")
        };
        let (layout, shader) = (&self.pipeline_layout, &self.shader);
        self.pipelines[usize::from(shown)].get_or_insert_with(|| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                module: shader,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        })
    }
}

/// Host-side FXAA from a raw history slot into the opaque shown copy. Its
/// objects drop with the pass; nothing is registered.
struct Fxaa {
    pipeline: wgpu::ComputePipeline,
    /// One per history slot, each writing the shown copy.
    bindings: [wgpu::BindGroup; 2],
}

impl Fxaa {
    fn new(render: &RenderState, history: &[wgpu::Texture; 2], display: &wgpu::Texture) -> Self {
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
        let output = display.create_view(&Default::default());
        let bindings = history.each_ref().map(|input| {
            render.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("host FXAA shown picture"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(
                            &input.create_view(&Default::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&output),
                    },
                ],
            })
        });
        Self { pipeline, bindings }
    }
}

/// Whether every RGBA texel is opaque, as every shown texel is stored.
fn sealed(texels: &[u8]) -> bool {
    texels.chunks_exact(4).all(|texel| texel[3] == 255)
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
