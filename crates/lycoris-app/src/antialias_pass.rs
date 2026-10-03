//! Ordinary native-sized S/H executor. The admission owner supplies every Copy.
//! GUI opacity is applied only to a separate display derivative, never S or H.
use egui_wgpu::{RenderState, wgpu};
use lycoris_engine::world::global_visual::{CopyConfig, CopyOperation};
use std::{sync::mpsc, time::Duration};

pub(crate) struct AntialiasPass {
    pub source: wgpu::Texture,
    history: [wgpu::Texture; 2],
    display: wgpu::Texture,
    pub texture_id: egui::TextureId,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    seal: crate::display_alpha::DisplayAlpha,
    config: CopyConfig,
    active: usize,
    initialized: bool,
}

impl AntialiasPass {
    pub fn new(render: &RenderState, config: CopyConfig) -> Result<Self, String> {
        config
            .validate_ordinary()
            .map_err(|error| error.to_string())?;
        let make = |label, width, height, usage| {
            render.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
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
        let source = make(
            "native completed S",
            576,
            416,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        );
        let history_usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let history = [
            make(
                "native H A",
                640,
                config.display_height as u32,
                history_usage,
            ),
            make(
                "native H B",
                640,
                config.display_height as u32,
                history_usage,
            ),
        ];
        let display = make(
            "native H GUI derivative",
            640,
            config.display_height as u32,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let texture_id = render.renderer.write().register_native_texture(
            &render.device,
            &display.create_view(&Default::default()),
            wgpu::FilterMode::Linear,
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
                label: Some("ordinary CDB copy bindings"),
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
                    label: Some("ordinary CDB copy layout"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });
        let shader = render
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ordinary GS strip copy"),
                source: wgpu::ShaderSource::Wgsl(include_str!("antialias_pass.wgsl").into()),
            });
        let pipeline = render
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("ordinary CDB retained H copy"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("copy"),
                compilation_options: Default::default(),
                cache: None,
            });
        Ok(Self {
            source,
            history,
            display,
            texture_id,
            pipeline,
            layout,
            seal: crate::display_alpha::DisplayAlpha::new(&render.device),
            config,
            active: 0,
            initialized: false,
        })
    }

    /// Queue the named Draw's resolved image into persistent S. Queue ordering
    /// protects it from the next work-target rewrite; FinishPainting is separate.
    pub fn capture_source(
        &self,
        render: &RenderState,
        source: &wgpu::Texture,
    ) -> Result<(), String> {
        if source.width() != 576 || source.height() != 416 || source.sample_count() != 1 {
            return Err("native S requires exactly 576x416 at one sample".into());
        }
        let mut encoder = render.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            self.source.as_image_copy(),
            self.source.size(),
        );
        render.queue.submit([encoder.finish()]);
        Ok(())
    }

    pub fn copy(&mut self, render: &RenderState, operation: CopyOperation) -> Result<(), String> {
        operation
            .plan
            .validate()
            .map_err(|error| error.to_string())?;
        if operation.plan.config != self.config
            || operation.field > 1
            || (self.config.progressive && operation.field != 0)
        {
            return Err("native Copy configuration/FIELD does not match its executor".into());
        }
        if !self.initialized && operation.plan.enabled && operation.plan.coefficient != 128 {
            return Err("native accumulating Copy has no retained preceding H".into());
        }
        let mut parameters = Vec::with_capacity(304);
        for word in [
            self.config.display_height as u32,
            u32::from(operation.field),
            u32::from(operation.plan.enabled),
            u32::from(operation.plan.coefficient),
        ] {
            parameters.extend_from_slice(&word.to_le_bytes());
        }
        for strip in operation.plan.strips {
            for word in [strip.x0, strip.x1, strip.u0, strip.u1] {
                parameters.extend_from_slice(&word.to_le_bytes());
            }
        }
        let buffer = render.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native strip Copy descriptor"),
            size: parameters.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: true,
        });
        buffer
            .slice(..)
            .get_mapped_range_mut()
            .map_err(|error| error.to_string())?
            .copy_from_slice(&parameters);
        buffer.unmap();
        let next = self.active ^ 1;
        let source = self.source.create_view(&Default::default());
        let preceding = self.history[self.active].create_view(&Default::default());
        let destination = self.history[next].create_view(&Default::default());
        let bindings = render.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("admitted native Copy"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&preceding),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&destination),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let mut encoder = render.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("native GS Copy"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.dispatch_workgroups(80, (self.config.display_height as u32).div_ceil(8), 1);
        }
        encoder.copy_texture_to_texture(
            self.history[next].as_image_copy(),
            self.display.as_image_copy(),
            self.display.size(),
        );
        self.seal
            .encode(&mut encoder, &self.display.create_view(&Default::default()));
        render.queue.submit([encoder.finish()]);
        self.active = next;
        self.initialized = true;
        Ok(())
    }

    pub fn import(
        &mut self,
        render: &RenderState,
        source: &[u8],
        history: &[u8],
    ) -> Result<(), String> {
        if source.len() != 576 * 416 * 4
            || history.len() != 640 * self.config.display_height as usize * 4
        {
            return Err("native media import has incomplete S/H images".into());
        }
        write_texture(&render.queue, &self.source, source);
        write_texture(&render.queue, &self.history[self.active], history);
        let mut encoder = render.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.history[self.active].as_image_copy(),
            self.display.as_image_copy(),
            self.display.size(),
        );
        self.seal
            .encode(&mut encoder, &self.display.create_view(&Default::default()));
        render.queue.submit([encoder.finish()]);
        self.initialized = true;
        Ok(())
    }

    pub fn read_images(&self, render: &RenderState) -> Result<(Vec<u8>, Vec<u8>), String> {
        if !self.initialized {
            return Err("native display history is not initialized".into());
        }
        Ok((
            read_texture(render, &self.source)?,
            read_texture(render, &self.history[self.active])?,
        ))
    }

    pub fn export_png(&self, render: &RenderState, path: &std::path::Path) -> Result<(), String> {
        let pixels = read_texture(render, &self.display)?;
        let file = std::fs::File::create_new(path).map_err(|error| error.to_string())?;
        let mut encoder = png::Encoder::new(
            std::io::BufWriter::new(file),
            640,
            self.config.display_height as u32,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .map_err(|error| error.to_string())?
            .write_image_data(&pixels)
            .map_err(|error| error.to_string())
    }

    pub fn retire(self, render: &RenderState) {
        render.renderer.write().free_texture(&self.texture_id);
    }
}

fn write_texture(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &[u8]) {
    queue.write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 4),
            rows_per_image: None,
        },
        texture.size(),
    );
}

pub(crate) fn drain(render: &RenderState) -> Result<(), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    render.queue.on_submitted_work_done(move || {
        let _ = sender.try_send(());
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        render
            .device
            .poll(wgpu::PollType::Poll)
            .map_err(|error| error.to_string())?;
        match receiver.try_recv() {
            Ok(()) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err("native GPU completion receipt disconnected".into());
            }
            Err(mpsc::TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                std::thread::yield_now()
            }
            Err(_) => return Err("native GPU completion exceeded ten seconds".into()),
        }
    }
}

pub(crate) fn read_texture(
    render: &RenderState,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, String> {
    let buffer = render.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("drained native S/H readback"),
        size: u64::from(texture.width()) * u64::from(texture.height()) * 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = render.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(texture.width() * 4),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    render.queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.try_send(result);
        });
    drain(render)?;
    receiver
        .recv_timeout(Duration::from_secs(1))
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let view = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|error| error.to_string())?;
    let output = view.to_vec();
    drop(view);
    buffer.unmap();
    Ok(output)
}

#[cfg(test)]
#[path = "../tests/unit/antialias_pass/tests.rs"]
mod tests;
