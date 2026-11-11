use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu::{self, util::DeviceExt};
use lycoris_render::wave_filter::{Instance, Mesh};
use std::{io, ops::Range};

#[derive(Clone, Copy)]
pub(crate) struct Filter<'a> {
    pub model: u32,
    pub instance: &'a Instance,
    pub mesh: &'a Mesh,
}

#[derive(Clone, Copy)]
pub(crate) struct FrameFilter<'a> {
    pub model: u32,
    pub node: usize,
    pub world: &'a lycoris_assets::skin::MatrixRows,
    pub blend_index: u8,
    pub depth_always: bool,
    pub texture_scale: [f32; 2],
    pub mesh: &'a Mesh,
}
#[derive(Clone)]
pub(crate) struct PreparedFilter {
    pub instance: Instance,
    pub mesh: Mesh,
}

#[derive(Clone)]
pub(crate) struct PreparedBlockFilter {
    pub instance: lycoris_render::block_filter::Instance,
    pub mesh: Mesh,
}

pub(crate) struct Frame<'a> {
    pub clip: &'a [[f32; 4]; 4],
    pub camera: Option<&'a lycoris_render::view::GameCamera>,
    pub viewport: [u32; 4],
    pub target: [u32; 2],
}

/// Initialize0x0028BE34 defaults1. Character loads restore the map's cached
/// mode (AttachData0x00298324), so absent actor carriers never overwrite it.
pub(crate) fn capture_mode(modes: impl IntoIterator<Item = Option<u8>>) -> io::Result<u8> {
    let mut selected = None;
    for mode in modes.into_iter().flatten() {
        if selected.is_some_and(|prior| prior != mode) {
            return Err(io::Error::other(
                "multiple maps supply conflicting framebuffer capture modes",
            ));
        }
        selected = Some(mode);
    }
    Ok(selected.unwrap_or(1))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Scene(Range<usize>),
    Filter(usize),
    Myopia(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Order {
    pub capture_at: usize,
    pub after: Vec<Command>,
}

pub(crate) fn registered_order(
    objects: &[(u8, u64, u32)],
    filters: &[(u64, u32)],
    mosaics: &[u64],
) -> Order {
    let mut keys = filters.to_vec();
    keys.extend(mosaics.iter().map(|serial| (*serial, u32::MAX)));
    let mut order = order_keys(objects, &keys);
    for command in &mut order.after {
        if let Command::Filter(index) = *command {
            if index >= filters.len() {
                *command = Command::Myopia(index - filters.len());
            }
        }
    }
    order
}

fn order_keys(objects: &[(u8, u64, u32)], filters: &[(u64, u32)]) -> Order {
    let capture_at = objects
        .iter()
        .position(|object| object.0 >= 8)
        .unwrap_or(objects.len());
    let mut filters: Vec<_> = filters.iter().copied().enumerate().collect();
    filters.sort_by_key(|(_, key)| *key);
    let mut cursor = capture_at;
    let mut after = Vec::new();
    for (index, key) in filters {
        let end = objects[cursor..]
            .iter()
            .position(|object| object.0 > 8 || (object.1, object.2) > key)
            .map_or(objects.len(), |offset| cursor + offset);
        if end > cursor {
            after.push(Command::Scene(cursor..end));
        }
        after.push(Command::Filter(index));
        cursor = end;
    }
    if cursor < objects.len() {
        after.push(Command::Scene(cursor..objects.len()));
    }
    Order { capture_at, after }
}

struct Draw {
    indices: Range<u32>,
    always: bool,
}

/// One view owns one snapshot and one bounded geometry allocation. Replacing
/// the view retires these handles; no frame-number-indexed resource cache.
pub(crate) struct WaveFilterPass {
    snapshot: wgpu::TextureView,
    /// Unique per snapshot allocation, so the Myopia binding can follow a
    /// Fit to window reallocation ([`crate::myopia_pass::MyopiaPass::bind_source`]).
    serial: u64,
    capture_pipeline: wgpu::RenderPipeline,
    capture_bind: wgpu::BindGroup,
    capture_uniform: wgpu::Buffer,
    filter_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    filter_bind: wgpu::BindGroup,
    pipelines: [[wgpu::RenderPipeline; 2]; 2],
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    vertex_capacity: usize,
    index_capacity: usize,
    draws: Vec<Draw>,
    mode: u8,
    dimensions: [u32; 2],
}

fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

fn next_serial() -> u64 {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Fit to window: how far `camera`'s canvas window extends its retail
/// window on each axis, exactly `[1, 1]` when no canvas is set.
pub(crate) fn canvas_scale(camera: &lycoris_render::view::GameCamera) -> [f32; 2] {
    let (window, canvas) = (camera.window(), camera.canvas());
    std::array::from_fn(|axis| {
        let span = window[axis + 2] - window[axis];
        let wide = canvas[axis + 2] - canvas[axis];
        if wide == span { 1.0 } else { wide / span }
    })
}

/// The AA extent both bucket-8 filters work in: the retail 576x416 GS
/// pixels about 2048, grown with the Fit to window canvas so the UVs and
/// capture mode 0's right/bottom rejection span the whole canvas. Mosaic
/// blocks and wave amplitudes stay in GS pixels, following the 3-D camera.
/// Exactly `AA_SIZE` when no canvas is set.
pub(crate) fn canvas_aa_size(camera: &lycoris_render::view::GameCamera) -> [f32; 2] {
    let scale = canvas_scale(camera);
    std::array::from_fn(|axis| lycoris_render::overlay::AA_SIZE[axis] as f32 * scale[axis])
}

/// The shared texture's size: the capture profile grown with the canvas,
/// so a texel keeps its retail size in GS pixels (a mosaic block stays the
/// same size on screen as in 16:9). The profile itself when no canvas is set.
/// Where the composed 16:9 frame starts in the shared texture, in texels:
/// half the texels the canvas added on each axis. Mosaic blocks are counted
/// from here, so inside the frame they sit where 16:9 puts them. Zero when
/// no canvas is set.
pub(crate) fn snapshot_origin(
    camera: &lycoris_render::view::GameCamera,
    mode: u8,
) -> io::Result<[i32; 2]> {
    let profile = profile(mode)?;
    let dimensions = snapshot_dimensions(profile, canvas_scale(camera))?;
    Ok(std::array::from_fn(|axis| {
        (i64::from(dimensions[axis]) - i64::from(profile[axis])).div_euclid(2) as i32
    }))
}

fn snapshot_dimensions(profile: [u32; 2], scale: [f32; 2]) -> io::Result<[u32; 2]> {
    let mut dimensions = profile;
    for (dimension, scale) in dimensions.iter_mut().zip(scale) {
        if scale == 1.0 {
            continue;
        }
        // The canvas is capped at FIT_EXTENSION_MAX, far inside the shared
        // texture's 4096; a degenerate camera window keeps the retail size
        // rather than stopping the picture.
        let size = *dimension as f32 * scale;
        if size.is_finite() {
            *dimension = size.clamp(1.0, 4096.0).round() as u32;
        }
    }
    Ok(dimensions)
}

/// The shared bucket-8 texture and the wave filters' binding of it.
fn allocate_snapshot(
    device: &wgpu::Device,
    dimensions: [u32; 2],
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let snapshot = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("one shared bucket8 framebuffer"),
            size: wgpu::Extent3d {
                width: dimensions[0],
                height: dimensions[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&snapshot),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (snapshot, bind)
}

fn profile(mode: u8) -> io::Result<[u32; 2]> {
    match mode {
        0 => Ok([576, 416]),
        1 => Ok([512, 512]),
        2 => Ok([512, 256]),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "filter prepare0x001 d5638: capture mode is not transcribed",
        )),
    }
}

/// FilterPrepare's copy of the shared framebuffer into CFilterTexture,
/// `capture_fragment`, and the source binding it reads through.
struct CaptureProgram {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
}

impl CaptureProgram {
    fn new(device: &wgpu::Device, shader: &wgpu::ShaderModule) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("wave capture source"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    3,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("filter prepare"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("capture_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("capture_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::scene_pass::COLOUR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            layout,
            sampler,
            pipeline,
        }
    }

    /// Viewport, snapshot then target dimensions, and the mode: 12 floats.
    fn uniform(&self, device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("wave capture viewport"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

fn capture_shader(device: &wgpu::Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("radial screen filter snapshot and radial disk"),
        source: wgpu::ShaderSource::Wgsl(include_str!("wave_filter_pass.wgsl").into()),
    })
}

/// USA SearchTexture 0x269E40 hands records naming FilterTexture
/// CFilterTexture's own texture: the frame painted before bucket 8, through
/// FilterPrepare's PSMCT16/TEXA conversion. `_$Vu1ScreenUVShader` reads it back
/// at each vertex's own projected position, so the host copy keeps the
/// target's resolution and that mapping stays one pixel per pixel.
pub(crate) struct FilterTextureCapture {
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    target: [u32; 2],
    mode: std::cell::Cell<Option<u8>>,
}

impl FilterTextureCapture {
    pub(crate) fn new(device: &wgpu::Device, source: &wgpu::TextureView, target: [u32; 2]) -> Self {
        let program = CaptureProgram::new(device, &capture_shader(device));
        let uniform = program.uniform(device);
        let bind = program.bind(device, source, &uniform);
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("CFilterTexture"),
                size: wgpu::Extent3d {
                    width: target[0],
                    height: target[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::scene_pass::COLOUR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            view,
            pipeline: program.pipeline,
            bind,
            uniform,
            target,
            mode: std::cell::Cell::new(None),
        }
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Copy the resolved frame as it stands at the bucket-8 boundary.
    pub(crate) fn capture(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        mode: u8,
    ) -> io::Result<()> {
        profile(mode)?;
        if self.mode.get() != Some(mode) {
            let [width, height] = self.target.map(|v| v as f32);
            let data = floats([
                0.,
                0.,
                width,
                height,
                width,
                height,
                width,
                height,
                f32::from(mode),
                0.,
                0.,
                0.,
            ]);
            queue.write_buffer(&self.uniform, 0, &data);
            self.mode.set(Some(mode));
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("CFilterTexture before bucket8"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}

impl WaveFilterPass {
    pub(crate) fn snapshot(&self) -> &wgpu::TextureView {
        &self.snapshot
    }
    pub(crate) fn new(
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        samples: u32,
        mode: u8,
    ) -> io::Result<Self> {
        let dimensions = profile(mode)?;
        let shader = capture_shader(device);
        let program = CaptureProgram::new(device, &shader);
        let capture_uniform = program.uniform(device);
        let capture_bind = program.bind(device, source, &capture_uniform);
        let capture_pipeline = program.pipeline;
        let filter_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        // FilterPrepare0x001D5B28..50: mode0 TEX1=1 (nearest); the reduced
        // captures use TEX1=0x61 (linear). No host-dependent sampling choice.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: if mode == 0 {
                wgpu::FilterMode::Nearest
            } else {
                wgpu::FilterMode::Linear
            },
            min_filter: if mode == 0 {
                wgpu::FilterMode::Nearest
            } else {
                wgpu::FilterMode::Linear
            },
            ..Default::default()
        });
        let (snapshot, filter_bind) =
            allocate_snapshot(device, dimensions, &filter_layout, &sampler);
        let filter_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&filter_layout)],
                immediate_size: 0,
            });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4];
        let pipelines = std::array::from_fn(|always| {
            std::array::from_fn(|alpha_only| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("radial screen filter world disk"),
                    layout: Some(&filter_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("filter_vertex"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: 40,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attributes,
                        })],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(if alpha_only == 0 {
                            "filter_fragment"
                        } else {
                            "filter_alpha_fragment"
                        }),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: crate::scene_pass::COLOUR_FORMAT,
                            // FrameFilter ALPHA table0x00356A20 entry2=0x44. RGB is
                            // premultiplied in shader; GS writes source alpha directly.
                            blend: (alpha_only == 0).then_some(wgpu::BlendState {
                                color: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                    operation: wgpu::BlendOperation::Add,
                                },
                                alpha: wgpu::BlendComponent::REPLACE,
                            }),
                            write_mask: if alpha_only == 0 {
                                wgpu::ColorWrites::COLOR
                            } else {
                                wgpu::ColorWrites::ALPHA
                            },
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        cull_mode: None,
                        ..Default::default()
                    },

                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: crate::scene_pass::DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(if always == 1 {
                            wgpu::CompareFunction::Always
                        } else {
                            wgpu::CompareFunction::LessEqual
                        }),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 4,
                usage,
                mapped_at_creation: false,
            })
        };
        Ok(Self {
            snapshot,
            serial: next_serial(),
            capture_pipeline,
            capture_bind,
            capture_uniform,
            filter_layout,
            sampler,
            filter_bind,
            pipelines,
            vertices: buffer(wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
            indices: buffer(wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST),
            vertex_capacity: 4,
            index_capacity: 4,
            draws: Vec::new(),
            mode,
            dimensions,
        })
    }

    pub(crate) fn mode(&self) -> u8 {
        self.mode
    }

    /// Changes whenever [`Self::snapshot`] is a new texture.
    pub(crate) fn snapshot_serial(&self) -> u64 {
        self.serial
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        filters: &[FrameFilter<'_>],
        frame: Frame<'_>,
    ) -> io::Result<()> {
        let Frame {
            clip,
            camera,
            viewport,
            target,
        } = frame;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        // Fit to window: the viewport is the whole canvas, so the AA extent,
        // the snapshot and the GS-to-target mapping all span the canvas.
        let aa = camera.map_or(
            lycoris_render::overlay::AA_SIZE.map(|value| value as f32),
            canvas_aa_size,
        );
        let dimensions =
            snapshot_dimensions(profile(self.mode)?, camera.map_or([1.0; 2], canvas_scale))?;
        let (screen, window, depth_bounds) = if let Some(camera) = camera {
            (
                lycoris_assets::transform::multiply_rows(&camera.screen_matrix()?, camera.view()),
                camera.canvas(),
                [camera.placement().depth_3cc, camera.placement().depth_3d0],
            )
        } else {
            // Inspection policy: re-express its explicit orthographic clip in
            // the native GS window. Engine playback always uses screen_matrix.
            let far = 0.0;
            let near = 0x00ef_ffff as f32;
            (
                std::array::from_fn(|row| {
                    std::array::from_fn(|column| match row {
                        0 => clip[0][column] * aa[0] * 0.5 + clip[3][column] * 2048.,
                        1 => -clip[1][column] * aa[1] * 0.5 + clip[3][column] * 2048.,
                        2 => clip[3][column] * near - clip[2][column] * (near - far),
                        _ => clip[3][column],
                    })
                }),
                [
                    2048. - aa[0] * 0.5,
                    2048. - aa[1] * 0.5,
                    2048. + aa[0] * 0.5,
                    2048. + aa[1] * 0.5,
                ],
                [far, near],
            )
        };
        if window[2] == window[0] || window[3] == window[1] || depth_bounds[0] == depth_bounds[1] {
            return Err(io::Error::other("degenerate wave-filter camera window"));
        }
        for filter in filters {
            if filter.blend_index != 2 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "frame filter0x001 d6 f00: untranscribed blend index",
                ));
            }
            let mesh = filter.mesh;
            if vertices
                .len()
                .saturating_add(mesh.vertices.len().saturating_mul(40))
                > 256 * 1024 * 1024
                || indices
                    .len()
                    .saturating_add(mesh.triangles.len().saturating_mul(12))
                    > 64 * 1024 * 1024
            {
                return Err(io::Error::other("wave-filter geometry budget exceeded"));
            }
            let base = u32::try_from(vertices.len() / 40).map_err(io::Error::other)?;
            let start = u32::try_from(indices.len() / 4).map_err(io::Error::other)?;
            let matrix = lycoris_assets::transform::multiply_rows(&screen, filter.world);
            let context = lycoris_render::wave_filter::ProjectionContext {
                aa_size: aa,
                depth_bounds,
                texture_scale: filter.texture_scale,
                capture_mode: self.mode,
            };
            let project = |point: [f32; 3]| {
                let p = [point[0], point[1], point[2], 1.0];
                std::array::from_fn::<_, 4, _>(|row| {
                    ((matrix[row][0] * p[0] + matrix[row][1] * p[1]) + matrix[row][2] * p[2])
                        + matrix[row][3]
                })
            };
            let mut projected = Vec::new();
            for vertex in &mesh.vertices {
                let result = lycoris_render::wave_filter::project_vertex(
                    project(vertex.source),
                    project(vertex.destination),
                    &context,
                )?;
                let gs = result.destination_gs;

                let destination = [
                    (gs[0] - window[0]) / (window[2] - window[0]) * 2. - 1.,
                    1. - (gs[1] - window[1]) / (window[3] - window[1]) * 2.,
                    1. - (gs[2] - depth_bounds[0]) / (depth_bounds[1] - depth_bounds[0]),
                    1.,
                ];
                vertices.extend(floats(
                    destination
                        .into_iter()
                        .chain(result.uv)
                        .chain(vertex.colour.map(f32::from)),
                ));
                projected.push(result);
            }
            for (ordinal, triangle) in mesh.triangles.iter().enumerate() {
                // AddFilter0x001D6A20..38: the latest three bad bits suppress
                // this kick. Mesh records fan/strip kick history separately.
                if !lycoris_render::wave_filter::triangle_visible(mesh, ordinal, &projected)? {
                    continue;
                }
                for &index in triangle {
                    indices.extend(
                        base.checked_add(index)
                            .ok_or_else(|| io::Error::other("wave index overflow"))?
                            .to_le_bytes(),
                    );
                }
            }
            draws.push(Draw {
                indices: start..u32::try_from(indices.len() / 4).map_err(io::Error::other)?,
                always: filter.depth_always,
            });
        }
        if vertices.len() > 256 * 1024 * 1024 || indices.len() > 64 * 1024 * 1024 {
            return Err(io::Error::other("wave-filter geometry budget exceeded"));
        }
        // Validate every descriptor before publishing buffers for this frame.
        if vertices.len() > self.vertex_capacity {
            self.vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("wave vertices"),
                contents: &vertices,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            self.vertex_capacity = vertices.len();
        } else if !vertices.is_empty() {
            queue.write_buffer(&self.vertices, 0, &vertices);
        }
        if indices.len() > self.index_capacity {
            self.indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("wave indices"),
                contents: &indices,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            });
            self.index_capacity = indices.len();
        } else if !indices.is_empty() {
            queue.write_buffer(&self.indices, 0, &indices);
        }
        if dimensions != self.dimensions {
            (self.snapshot, self.filter_bind) =
                allocate_snapshot(device, dimensions, &self.filter_layout, &self.sampler);
            self.dimensions = dimensions;
            self.serial = next_serial();
        }
        let data = floats(
            viewport
                .map(|v| v as f32)
                .into_iter()
                .chain(self.dimensions.map(|v| v as f32))
                .chain([
                    target[0] as f32,
                    target[1] as f32,
                    self.mode as f32,
                    0.,
                    0.,
                    0.,
                ]),
        );
        queue.write_buffer(&self.capture_uniform, 0, &data);
        self.draws = draws;
        Ok(())
    }

    pub(crate) fn capture(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shared framebuffer before bucket8"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.snapshot,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.capture_pipeline);
        pass.set_bind_group(0, &self.capture_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn encode(&self, pass: &mut wgpu::RenderPass<'_>, index: usize) -> io::Result<()> {
        let draw = self
            .draws
            .get(index)
            .ok_or_else(|| io::Error::other("wave draw index absent"))?;
        pass.set_bind_group(0, &self.filter_bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for pipeline in &self.pipelines[usize::from(draw.always)] {
            pass.set_pipeline(pipeline);
            pass.draw_indexed(draw.indices.clone(), 0, 0..1);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/wave_filter_pass/tests.rs"]
mod tests;
