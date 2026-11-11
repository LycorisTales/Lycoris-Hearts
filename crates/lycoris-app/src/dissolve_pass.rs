//! Native captured-image dissolve. All capture and blending stays on the GPU.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;

pub(crate) struct DissolvePass {
    snapshot: wgpu::Texture,
    snapshot_view: wgpu::TextureView,
    capture: wgpu::RenderPipeline,
    draw: wgpu::RenderPipeline,
    draw_alpha: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    colour: wgpu::Buffer,
    draw_bind: wgpu::BindGroup,
    draw_alpha_bind: wgpu::BindGroup,
    pub(crate) frozen: Option<u64>,
    /// A copy of `snapshot` for [`Self::checkpoint`], made on first use.
    backup: Option<wgpu::Texture>,
}

/// The pass as it stood before a picture rendered ahead drew it, put back
/// when that picture is handed back instead of shown (fix log §139). The
/// image is copied only when that Draw captures or imports one.
pub(crate) struct DissolveCheckpoint {
    frozen: Option<u64>,
    image: bool,
}

const SNAPSHOT_SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 640,
    height: 224,
    depth_or_array_layers: 1,
};

impl DissolvePass {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dissolve transition captured image"),
            source: wgpu::ShaderSource::Wgsl(include_str!("dissolve_pass.wgsl").into()),
        });
        let pipeline = |entry, blend, write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::scene_pass::COLOUR_FORMAT,
                        blend,
                        write_mask,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let capture = pipeline("capture", None, wgpu::ColorWrites::ALL);
        let draw = pipeline(
            "draw",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            }),
            wgpu::ColorWrites::COLOR,
        );
        let draw_alpha = pipeline("draw_alpha", None, wgpu::ColorWrites::ALPHA);
        let snapshot = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native dissolve 640x224 image"),
            size: wgpu::Extent3d {
                width: 640,
                height: 224,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let snapshot_view = snapshot.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let colour = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dissolve RGBAQ"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let draw_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &draw.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&snapshot_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: colour.as_entire_binding(),
                },
            ],
        });
        let draw_alpha_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dissolve native alpha byte"),
            layout: &draw_alpha.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 2,
                resource: colour.as_entire_binding(),
            }],
        });
        Self {
            snapshot,
            snapshot_view,
            capture,
            draw,
            draw_alpha,
            sampler,
            colour,
            draw_bind,
            draw_alpha_bind,
            frozen: None,
            backup: None,
        }
    }

    pub(crate) fn checkpoint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: bool,
    ) -> DissolveCheckpoint {
        if image {
            let backup = self.backup.get_or_insert_with(|| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("native dissolve checkpoint"),
                    size: SNAPSHOT_SIZE,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: crate::scene_pass::COLOUR_FORMAT,
                    usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            });
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("native dissolve checkpoint"),
            });
            encoder.copy_texture_to_texture(
                self.snapshot.as_image_copy(),
                backup.as_image_copy(),
                SNAPSHOT_SIZE,
            );
            queue.submit([encoder.finish()]);
        }
        DissolveCheckpoint {
            frozen: self.frozen,
            image,
        }
    }

    pub(crate) fn rewind(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        checkpoint: DissolveCheckpoint,
    ) {
        if checkpoint.image
            && let Some(backup) = self.backup.as_ref()
        {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("native dissolve rewind"),
            });
            encoder.copy_texture_to_texture(
                backup.as_image_copy(),
                self.snapshot.as_image_copy(),
                SNAPSHOT_SIZE,
            );
            queue.submit([encoder.finish()]);
        }
        self.frozen = checkpoint.frozen;
    }
    pub(crate) fn capture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &wgpu::TextureView,
    ) {
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.capture.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.encode(device, queue, &self.snapshot_view, &self.capture, &bind);
    }

    pub(crate) fn export_rgba(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Vec<u8>, String> {
        const WIDTH: u32 = 640;
        const HEIGHT: u32 = 224;
        const BYTES_PER_ROW: u32 = WIDTH * 4;
        const BYTE_LEN: u64 = BYTES_PER_ROW as u64 * HEIGHT as u64;
        debug_assert!(BYTES_PER_ROW.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lycostate dissolve readback"),
            size: BYTE_LEN,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("lycostate dissolve copy"),
        });
        encoder.copy_texture_to_buffer(
            self.snapshot.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(BYTES_PER_ROW),
                    rows_per_image: Some(HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| format!("wait for dissolve readback: {error}"))?;
        receiver
            .recv()
            .map_err(|error| format!("receive dissolve readback: {error}"))?
            .map_err(|error| format!("map dissolve readback: {error}"))?;
        let mapped = readback
            .slice(..)
            .get_mapped_range()
            .map_err(|error| format!("read dissolve mapping: {error}"))?;
        let rgba = mapped.to_vec();
        drop(mapped);
        readback.unmap();
        Ok(rgba)
    }

    /// Replace the captured picture without replaying the outgoing scene.
    pub(crate) fn import_rgba(&mut self, queue: &wgpu::Queue, rgba: &[u8]) -> Result<(), String> {
        const WIDTH: u32 = 640;
        const HEIGHT: u32 = 224;
        const BYTES_PER_ROW: u32 = WIDTH * 4;
        let expected = usize::try_from(BYTES_PER_ROW)
            .ok()
            .and_then(|row| row.checked_mul(HEIGHT as usize))
            .ok_or_else(|| "dissolve image size overflow".to_owned())?;
        if rgba.len() != expected {
            return Err(format!(
                "dissolve image has {} bytes; expected {expected}",
                rgba.len()
            ));
        }
        queue.write_texture(
            self.snapshot.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BYTES_PER_ROW),
                rows_per_image: Some(HEIGHT),
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    pub(crate) fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        colour: u32,
    ) {
        let bytes: Vec<u8> = colour
            .to_le_bytes()
            .into_iter()
            .flat_map(|value| f32::from(value).to_le_bytes())
            .collect();
        queue.write_buffer(&self.colour, 0, &bytes);
        self.encode(device, queue, target, &self.draw, &self.draw_bind);
        // RGB's fixed-function coefficient uses As/128. Store the separate
        // native alpha byte without repeating RGB blending or saturation.
        self.encode(
            device,
            queue,
            target,
            &self.draw_alpha,
            &self.draw_alpha_bind,
        );
    }
    fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        bind: &wgpu::BindGroup,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("native dissolve image pass"),
        });
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("native dissolve image"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}
