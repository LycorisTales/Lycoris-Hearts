//! The battle-entry cross-fade. The outgoing capture, previous completed
//! picture, and working blit targets are distinct. A built-in mask supplies
//! the fan's texels, drawn through a black-alpha CLUT.
//!
//! Under Fit to window the target is the canvas around the composed 576x416
//! frame: the zoom, per-frame shift and 64-pixel strips continue past both
//! edges by the same rules, the fan is sized by the canvas's diagonal with the
//! mask at its native density, and the stored images keep their 640x224
//! density over the composed frame. Without a canvas every bit is the native one.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use lycoris_engine::combat::presentation::BattleInFrame;
use lycoris_render::view::CanvasExtent;
use std::io;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 224;
/// The stored image's own size, and the size lycostate media keep in every mode.
const MEDIA_SIZE: [u32; 2] = [WIDTH, HEIGHT];
pub(crate) const IMAGE_BYTES: usize = WIDTH as usize * HEIGHT as usize * 4;
pub(crate) const FRAME_WORDS: usize = 15;
/// The 640x224 store scales 640 by the AA magnitude (draw width / 640, never
/// above one) and rounds up to 64-pixel strips.
const MAX_STRIPS: u64 = 10;

/// The frame blit's strip count: the draw width rounded up to 64 pixels.
/// 576 gives nine.
fn strip_count(width: u16) -> Option<u64> {
    let strips = u64::from(width).div_ceil(64);
    (1..=MAX_STRIPS).contains(&strips).then_some(strips)
}

/// The canvas in the composed frame's draw-buffer pixels `[x0, y0, x1, y1]`;
/// exactly `[0, 0, width, height]` without a canvas.
fn canvas_window(display: [f32; 2], canvas: CanvasExtent) -> [f32; 4] {
    canvas.extend_window([0.0, 0.0, display[0], display[1]])
}

/// The frame blit's strips over the canvas `window`: strip i spans
/// i/n..(i+1)/n of the draw `width`, continued past both edges at the same
/// spacing, the outermost cut at the canvas's edges. A window of exactly the
/// draw width gives the native `strips`, bit for bit.
fn canvas_strips(width: f32, strips: u64, window: [f32; 4]) -> Vec<[f32; 2]> {
    let count = strips as f32;
    let at = |strip: i64| width * (strip as f32 / count);
    let (first, last) = if window[0] == 0.0 && window[2] == width {
        (0, strips as i64)
    } else {
        (
            (window[0] / width * count).floor() as i64,
            (window[2] / width * count).ceil() as i64,
        )
    };
    (first..last)
        .map(|strip| [at(strip).max(window[0]), at(strip + 1).min(window[2])])
        .collect()
}

/// The stored images' size: 640x224 over the composed frame,
/// so a canvas stores proportionally more texels and the per-frame shift and
/// filtering stay native. Exactly 640x224 without a canvas.
fn image_size(canvas: CanvasExtent) -> [u32; 2] {
    if canvas.is_none() {
        return MEDIA_SIZE;
    }
    let scale = |base: u32, factor: f32| ((base as f32 * factor).round() as u32).clamp(base, 16384);
    [scale(WIDTH, canvas.x), scale(HEIGHT, canvas.y)]
}

fn uniform_buffer(device: &wgpu::Device, slots: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("battle-entry GS state, one slot per 64px strip"),
        size: slots * 256,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The resident mask is prepared with the overlay sources, never during Draw.
pub(crate) struct BattleInArtwork {
    dimensions: [u32; 2],
    /// Source palette alpha for each decoded texel, before the CLUT is built.
    alpha: Vec<u8>,
}
impl BattleInArtwork {
    /// The mask is a 128x128 PSMT8 page; the built-in copy holds its texels'
    /// palette alpha. USA and Japan carry the same mask.
    pub(crate) fn load(build: lycoris_core::GameBuild) -> io::Result<Self> {
        if !matches!(
            build,
            lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Japan
        ) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "battle-entry mask needs USA or Japan release",
            ));
        }
        Ok(Self {
            dimensions: [128, 128],
            alpha: crate::embedded::BATTLE_IN_MASK_ALPHA.to_vec(),
        })
    }
}

pub(crate) fn frame_words(frame: BattleInFrame) -> Vec<u32> {
    vec![
        u32::from(frame.state) | (u32::from(frame.capture_pending) << 8),
        u32::from(frame.capture_size[0]) | (u32::from(frame.capture_size[1]) << 16),
        u32::from(frame.display_size[0]) | (u32::from(frame.display_size[1]) << 16),
        frame.center[0].to_bits(),
        frame.center[1].to_bits(),
        frame.uv_center[0].to_bits(),
        frame.uv_center[1].to_bits(),
        frame.rotation.to_bits(),
        frame.zoom.to_bits(),
        frame.fan_scale.to_bits(),
        frame.capture_scale.to_bits(),
        u32::from(frame.center_alpha)
            | (u32::from(frame.edge_alpha) << 8)
            | (u32::from(frame.clut_low) << 16)
            | (u32::from(frame.clut_high) << 24),
        frame.previous_color,
        frame.plane_color,
        u32::from(frame.restore_scene),
    ]
}

struct Image {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
}
impl Image {
    fn new(device: &wgpu::Device, label: &'static str, size: [u32; 2]) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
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
        let view = texture.create_view(&Default::default());
        Self {
            texture,
            view,
            size,
        }
    }
    fn import(&self, queue: &wgpu::Queue, rgba: &[u8]) -> Result<(), String> {
        if self.size != MEDIA_SIZE {
            return Err("battle image import needs a 640x224 image".into());
        }
        if rgba.len() != IMAGE_BYTES {
            return Err(format!(
                "battle image has {} bytes; expected {IMAGE_BYTES}",
                rgba.len()
            ));
        }
        queue.write_texture(
            self.texture.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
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
    fn export(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Vec<u8>, String> {
        if self.size != MEDIA_SIZE {
            return Err("battle image export needs a 640x224 image".into());
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battle-entry state readback"),
            size: IMAGE_BYTES as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("battle-entry state copy"),
        });
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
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
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| format!("wait for battle image: {error}"))?;
        receiver
            .recv()
            .map_err(|error| format!("receive battle image: {error}"))?
            .map_err(|error| format!("map battle image: {error}"))?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| format!("read battle image: {error}"))?;
        let bytes = mapped.to_vec();
        drop(mapped);
        buffer.unmap();
        Ok(bytes)
    }
}

pub(crate) struct BattleInPass {
    capture: Image,
    feedback: Image,
    work: [Image; 2],
    _mask: wgpu::Texture,
    mask_view: wgpu::TextureView,
    copy: wgpu::RenderPipeline,
    capture_scene: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
    previous: wgpu::RenderPipeline,
    current: wgpu::RenderPipeline,
    fan: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    /// 256-byte strip slots in `uniforms`: the native ten, more for a canvas.
    uniform_slots: u64,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    pub(crate) frozen: Option<u64>,
    pub(crate) sequence: Option<u64>,
    pub(crate) words: Vec<u32>,
    /// Copies of `capture` and `feedback` for [`Self::checkpoint`], made on
    /// first use.
    backup: Option<[Image; 2]>,
}

/// The pass as it stood before a picture rendered ahead drew it, put back
/// when that picture is handed back instead of shown. The
/// images are copied only for a battle-entry Draw, the only one that writes
/// them; any other Draw only clears the identity.
pub(crate) struct BattleInCheckpoint {
    frozen: Option<u64>,
    sequence: Option<u64>,
    words: Vec<u32>,
    images: bool,
}

/// `from` and `to` share a size: the four working images always do, and
/// checkpoint copies are made (or the images resized) to match.
fn strip_bounds(strip: [f32; 4], extent: [f32; 2], size: [u32; 2]) -> [u32; 4] {
    if !strip.iter().all(|v| v.is_finite()) || !extent.iter().all(|v| v.is_finite() && *v > 0.0) {
        return [0, 0, size[0], size[1]];
    }
    let axis = |axis: usize| {
        let scale = size[axis] as f32 / extent[axis];
        let first = ((strip[axis * 2] * scale).floor() - 1.0).clamp(0.0, size[axis] as f32) as u32;
        let last =
            ((strip[axis * 2 + 1] * scale).ceil() + 1.0).clamp(0.0, size[axis] as f32) as u32;
        (first, last.saturating_sub(first))
    };
    let (x, w) = axis(0);
    let (y, h) = axis(1);
    [x, y, w, h]
}

fn copy_image(encoder: &mut wgpu::CommandEncoder, from: &Image, to: &Image) {
    encoder.copy_texture_to_texture(
        from.texture.as_image_copy(),
        to.texture.as_image_copy(),
        wgpu::Extent3d {
            width: from.size[0],
            height: from.size[1],
            depth_or_array_layers: 1,
        },
    );
}

impl BattleInPass {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        artwork: &BattleInArtwork,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battle-entry blur"),
            source: wgpu::ShaderSource::Wgsl(include_str!("battle_in_pass.wgsl").into()),
        });
        let make = |entry: &'static str, fan: bool, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(if fan { "fan_vertex" } else { "fullscreen" }),
                    compilation_options: Default::default(),
                    buffers: if fan {
                        &[Some(wgpu::VertexBufferLayout {
                            array_stride: 20,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &[
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 0,
                                    shader_location: 0,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 8,
                                    shader_location: 1,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32,
                                    offset: 16,
                                    shader_location: 2,
                                },
                            ],
                        })]
                    } else {
                        &[]
                    },
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::scene_pass::COLOUR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let copy = make("copy_image", false, None);
        let capture_scene = make("capture_scene", false, None);
        let present = make("present_image", false, None);
        let previous = make("previous_frame", false, None);
        let current = make("current_frame", false, None);
        // ALPHA=0x148: black Cs*As/128+Cd preserves RGB; the fan writes
        // the textured alpha that the capture and restore blits use as Ad.
        let fan = make(
            "fan_mask",
            true,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            }),
        );
        let composite = make("composite_scene", false, None);
        let [capture, feedback, work_a, work_b] = Self::images(device, MEDIA_SIZE);
        let work = [work_a, work_b];
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("battle-entry mask palette alpha"),
            size: wgpu::Extent3d {
                width: artwork.dimensions[0],
                height: artwork.dimensions[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            mask.as_image_copy(),
            &artwork.alpha,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(artwork.dimensions[0]),
                rows_per_image: Some(artwork.dimensions[1]),
            },
            wgpu::Extent3d {
                width: artwork.dimensions[0],
                height: artwork.dimensions[1],
                depth_or_array_layers: 1,
            },
        );
        let mask_view = mask.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniforms = uniform_buffer(device, MAX_STRIPS);
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battle-entry twelve fan vertices"),
            size: 12 * 20,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battle-entry ten fan triangles"),
            size: 60,
            usage: wgpu::BufferUsages::INDEX,
            mapped_at_creation: true,
        });
        {
            let mut mapped = indices
                .slice(..)
                .get_mapped_range_mut()
                .expect("new battle fan index mapping");
            let words: Vec<u8> = (0..10u16)
                .flat_map(|triangle| [0u16, triangle + 1, triangle + 2])
                .flat_map(u16::to_le_bytes)
                .collect();
            mapped.copy_from_slice(&words);
        }
        indices.unmap();
        Self {
            capture,
            feedback,
            work,
            _mask: mask,
            mask_view,
            copy,
            capture_scene,
            present,
            previous,
            current,
            fan,
            composite,
            sampler,
            uniforms,
            uniform_slots: MAX_STRIPS,
            vertices,
            indices,
            frozen: None,
            sequence: None,
            words: Vec::new(),
            backup: None,
        }
    }

    /// The capture, previous completed picture and two blit working images.
    fn images(device: &wgpu::Device, size: [u32; 2]) -> [Image; 4] {
        [
            Image::new(device, "battle-entry frozen picture", size),
            Image::new(device, "battle-entry previous completed picture", size),
            Image::new(device, "battle-entry blit working A", size),
            Image::new(device, "battle-entry blit working B", size),
        ]
    }

    /// Reallocates the working images when the stored size changes; their
    /// contents are rewritten by whoever asked (capture, import, rewind).
    fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.capture.size == size {
            return;
        }
        let [capture, feedback, work_a, work_b] = Self::images(device, size);
        self.capture = capture;
        self.feedback = feedback;
        self.work = [work_a, work_b];
    }

    fn reserve_strips(&mut self, device: &wgpu::Device, strips: u64) {
        if strips > self.uniform_slots {
            self.uniforms = uniform_buffer(device, strips);
            self.uniform_slots = strips;
        }
    }

    pub(crate) fn checkpoint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        images: bool,
    ) -> BattleInCheckpoint {
        if images {
            let size = self.capture.size;
            let backup = match self.backup.take() {
                Some(backup) if backup[0].size == size => backup,
                _ => [
                    Image::new(device, "battle-entry capture checkpoint", size),
                    Image::new(device, "battle-entry feedback checkpoint", size),
                ],
            };
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("battle-entry checkpoint"),
            });
            copy_image(&mut encoder, &self.capture, &backup[0]);
            copy_image(&mut encoder, &self.feedback, &backup[1]);
            queue.submit([encoder.finish()]);
            self.backup = Some(backup);
        }
        BattleInCheckpoint {
            frozen: self.frozen,
            sequence: self.sequence,
            words: self.words.clone(),
            images,
        }
    }

    pub(crate) fn rewind(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        checkpoint: BattleInCheckpoint,
    ) {
        if checkpoint.images
            && let Some(backup) = self.backup.take()
        {
            // A capture rendered ahead may have resized the images.
            self.resize(device, backup[0].size);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("battle-entry rewind"),
            });
            copy_image(&mut encoder, &backup[0], &self.capture);
            copy_image(&mut encoder, &backup[1], &self.feedback);
            queue.submit([encoder.finish()]);
            self.backup = Some(backup);
        }
        self.frozen = checkpoint.frozen;
        self.sequence = checkpoint.sequence;
        self.words = checkpoint.words;
    }

    fn uniform_resource(&self, index: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.uniforms,
            offset: index * 256,
            size: std::num::NonZeroU64::new(80),
        })
    }
    fn image_bind(
        &self,
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        image: &wgpu::TextureView,
        index: u64,
    ) -> wgpu::BindGroup {
        let entries = if std::ptr::eq(pipeline, &self.copy)
            || std::ptr::eq(pipeline, &self.capture_scene)
            || std::ptr::eq(pipeline, &self.present)
        {
            vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(image),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ]
        } else {
            vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(image),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_resource(index),
                },
            ]
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battle-entry image bindings"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }
    fn render(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        bind: &wgpu::BindGroup,
    ) {
        Self::render_region(encoder, target, pipeline, bind, None);
    }
    fn render_region(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        bind: &wgpu::BindGroup,
        region: Option<[u32; 4]>,
    ) {
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("battle-entry native image blit"),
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
        if let Some([x, y, w, h]) = region {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
    /// Freezes the whole `source` (the canvas under Fit to window).
    pub(crate) fn capture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &wgpu::TextureView,
        id: u64,
        canvas: CanvasExtent,
    ) {
        self.resize(device, image_size(canvas));
        let bind = self.image_bind(device, &self.capture_scene, source, 0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("battle-entry source capture"),
        });
        Self::render(&mut encoder, &self.capture.view, &self.capture_scene, &bind);
        Self::render(
            &mut encoder,
            &self.feedback.view,
            &self.capture_scene,
            &bind,
        );
        queue.submit([encoder.finish()]);
        self.frozen = Some(id);
        self.sequence = None;
        self.words.clear();
    }
    pub(crate) fn clear(&mut self) {
        self.frozen = None;
        self.sequence = None;
        self.words.clear();
    }
    /// Media are always 640x224 over the whole picture; under Fit to window
    /// they then cover the canvas at that size until the next capture.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn import(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        sequence: Option<u64>,
        words: &[u32],
        capture: &[u8],
        feedback: &[u8],
    ) -> Result<(), String> {
        self.resize(device, MEDIA_SIZE);
        self.capture.import(queue, capture)?;
        self.feedback.import(queue, feedback)?;
        self.frozen = Some(id);
        self.sequence = sequence;
        self.words = words.to_vec();
        Ok(())
    }
    pub(crate) fn export(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        if self.capture.size == MEDIA_SIZE {
            return Ok((
                self.capture.export(device, queue)?,
                self.feedback.export(device, queue)?,
            ));
        }
        // Fit to window: the media keep 640x224 over the whole canvas.
        let resample = |image: &Image| {
            let copy = Image::new(device, "battle-entry 640x224 media", MEDIA_SIZE);
            let bind = self.image_bind(device, &self.copy, &image.view, 0);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("battle-entry media resample"),
            });
            Self::render(&mut encoder, &copy.view, &self.copy, &bind);
            queue.submit([encoder.finish()]);
            copy.export(device, queue)
        };
        Ok((resample(&self.capture)?, resample(&self.feedback)?))
    }

    /// `target` is the whole picture: the canvas under Fit to window, whose
    /// composed frame is centred in it (`CanvasExtent::NONE` otherwise).
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        frame: BattleInFrame,
        canvas: CanvasExtent,
    ) -> Result<(), String> {
        if self.frozen != Some(frame.id) {
            return Err("battle fade has no corresponding outgoing capture".into());
        }
        if frame.capture_size != [WIDTH as u16, HEIGHT as u16]
            || frame.display_size.contains(&0)
            || !frame
                .center
                .into_iter()
                .chain(frame.uv_center)
                .chain([
                    frame.rotation,
                    frame.zoom,
                    frame.fan_scale,
                    frame.capture_scale,
                ])
                .all(f32::is_finite)
            || frame.zoom <= 0.0
            || frame.capture_scale <= 0.0
        {
            return Err("invalid native battle fade geometry".into());
        }
        let strips = strip_count(frame.display_size[0])
            .ok_or("battle fade draw width exceeds the fade's strip count")?;
        let words = frame_words(frame);
        if let Some(sequence) = self.sequence {
            if frame.sequence < sequence {
                return Err("battle fade feedback sequence regressed".into());
            }
            if frame.sequence == sequence {
                if words != self.words {
                    return Err("battle fade changed an already drawn sequence".into());
                }
                return self.copy_feedback(device, queue, target);
            }
        }
        let [width, height] = frame.display_size.map(f32::from);
        let previous = frame.previous_color.to_le_bytes().map(f32::from);
        let plane = frame.plane_color.to_le_bytes().map(f32::from);
        let origin = [
            2048.0 - f32::from(frame.display_size[0] / 2),
            2048.0 - f32::from(frame.display_size[1] / 2),
        ];
        let edge = |axis: usize, position: f32| {
            (((origin[axis] + frame.center[axis]) + frame.zoom * (position - frame.center[axis]))
                + 0.5)
                .trunc()
                - origin[axis]
                - 0.5
        };
        // The shaders work in canvas-local draw-buffer pixels: the canvas
        // spans `extent`, the composed frame sits at `-window[0..2]`.
        let window = canvas_window([width, height], canvas);
        let extent = [window[2] - window[0], window[3] - window[1]];
        let columns = canvas_strips(width, strips, window);
        self.reserve_strips(device, columns.len() as u64);
        // Strip i spans i/n..(i+1)/n of the zoomed draw extent.
        for (slot, &[left, right]) in columns.iter().enumerate() {
            let values = [
                extent[0],
                extent[1],
                frame.center[0] - window[0],
                frame.center[1] - window[1],
                frame.zoom,
                frame.capture_scale,
                f32::from(frame.clut_low),
                f32::from(frame.clut_high),
                previous[0],
                previous[1],
                previous[2],
                previous[3],
                plane[0],
                plane[1],
                plane[2],
                plane[3],
                edge(0, left) - window[0],
                edge(0, right) - window[0],
                edge(1, window[1]) - window[1],
                edge(1, window[3]) - window[1],
            ];
            let bytes = values
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            queue.write_buffer(&self.uniforms, slot as u64 * 256, &bytes);
        }
        // The fan is sized by the draw buffer's diagonal; a canvas uses
        // its own, so fan scale 0.5 still reaches the corners it shows. The
        // UV radius still divides by the composed height: native mask density.
        let fan = if canvas.is_none() {
            frame
        } else {
            let diagonal = |[x, y]: [f32; 2]| (x * x + y * y).sqrt();
            BattleInFrame {
                fan_scale: frame.fan_scale * (diagonal(extent) / diagonal([width, height])),
                ..frame
            }
        };
        let vertex_bytes = fan
            .fan_vertices()
            .into_iter()
            .flat_map(|vertex| {
                [
                    (vertex.position[0] - window[0]) / extent[0] * 2.0 - 1.0,
                    1.0 - (vertex.position[1] - window[1]) / extent[1] * 2.0,
                    vertex.uv[0],
                    vertex.uv[1],
                    f32::from(vertex.alpha),
                ]
            })
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        queue.write_buffer(&self.vertices, 0, &vertex_bytes);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("battle-entry blur chain"),
        });
        let previous_bind = self.image_bind(device, &self.previous, &self.feedback.view, 0);
        Self::render(
            &mut encoder,
            &self.work[0].view,
            &self.previous,
            &previous_bind,
        );
        // Strips are emitted in source order, rather than one zoomed quad.
        // Preserve the already written strips as the next source image; the
        // two bounded working targets make that read/write ownership explicit.
        // After the first full copy the alternating images differ only
        // inside the preceding draw. Round outwards by an extra pixel for
        // interpolated UVs and keep the fragment test as the final arbiter.
        let [w, h] = self.work[0].size;
        let mut dirty = [0, 0, w, h];
        for (slot, &[left, right]) in columns.iter().enumerate() {
            let source = slot % 2;
            let destination = 1 - source;
            let [x, y, width, height] = dirty;
            if width != 0 && height != 0 {
                let origin = wgpu::Origin3d { x, y, z: 0 };
                let mut from = self.work[source].texture.as_image_copy();
                let mut to = self.work[destination].texture.as_image_copy();
                from.origin = origin;
                to.origin = origin;
                encoder.copy_texture_to_texture(
                    from,
                    to,
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
            }
            dirty = strip_bounds(
                [
                    edge(0, left) - window[0],
                    edge(0, right) - window[0],
                    edge(1, window[1]) - window[1],
                    edge(1, window[3]) - window[1],
                ],
                extent,
                [w, h],
            );
            if dirty[2] == 0 || dirty[3] == 0 {
                continue;
            }
            let bind = self.image_bind(device, &self.current, &self.work[source].view, slot as u64);
            Self::render_region(
                &mut encoder,
                &self.work[destination].view,
                &self.current,
                &bind,
                Some(dirty),
            );
        }
        // The last strip's destination holds the finished blit.
        let blurred = &self.work[columns.len() % 2].view;
        let fan_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battle-entry authored mask"),
            layout: &self.fan.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_resource(0),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.mask_view),
                },
            ],
        });
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battle-entry black-alpha additive fan"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: blurred,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.fan);
            pass.set_bind_group(0, &fan_bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..30, 0, 0..1);
        }
        let scene = if frame.restore_scene {
            target
        } else {
            &self.capture.view
        };
        let composite_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battle-entry destination-alpha restore"),
            layout: &self.composite.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(blurred),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_resource(0),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
            ],
        });
        Self::render(
            &mut encoder,
            &self.feedback.view,
            &self.composite,
            &composite_bind,
        );
        let copy_bind = self.image_bind(device, &self.present, &self.feedback.view, 0);
        Self::render(&mut encoder, target, &self.present, &copy_bind);
        queue.submit([encoder.finish()]);
        self.sequence = Some(frame.sequence);
        self.words = words;
        Ok(())
    }
    pub(crate) fn copy_feedback(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
    ) -> Result<(), String> {
        let bind = self.image_bind(device, &self.present, &self.feedback.view, 0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("battle-entry retained redraw"),
        });
        Self::render(&mut encoder, target, &self.present, &bind);
        queue.submit([encoder.finish()]);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/battle_in_pass/tests.rs"]
mod tests;
