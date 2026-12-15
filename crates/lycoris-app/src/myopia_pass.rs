//! The myopia mosaic filter and the per-character mosaic filters both consume
//! the shared bucket-8 filter texture.
use egui_wgpu::wgpu;
use lycoris_engine::combat::myopia::MyopiaFrame;
use std::io;

pub(crate) struct MyopiaPass {
    pipeline: wgpu::RenderPipeline,
    /// The base frame filter's depth test (test flag clear): ZTST GEQUAL.
    depth_pipeline: wgpu::RenderPipeline,
    source_layout: wgpu::BindGroupLayout,
    source_bind: wgpu::BindGroup,
    /// The [`crate::wave_filter_pass::WaveFilterPass::snapshot_serial`]
    /// `source_bind` reads, once [`Self::bind_source`] has run.
    source_serial: Option<u64>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    draws: Vec<(std::ops::Range<u32>, bool, bool)>,
    mode: u8,
}
impl MyopiaPass {
    pub(crate) fn new(
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        feedback_layout: &wgpu::BindGroupLayout,
        samples: u32,
        mode: u8,
    ) -> Self {
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Myopia shared filter texture"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let source_bind = texture_bind(device, &source_layout, source);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Myopia GS destination feedback"),
            bind_group_layouts: &[Some(&source_layout), Some(feedback_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mosaic REGION_REPEAT and ALPHA44"),
            source: wgpu::ShaderSource::Wgsl(
                crate::scene_feedback::sample_frequency_source(
                    include_str!("myopia_pass.wgsl"),
                    samples,
                )
                .into(),
            ),
        });
        let attributes =
            wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x2,2=>Float32,3=>Uint32,4=>Sint32x2];
        let pipeline_for = |compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("native world-XY Myopia rectangle"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attributes,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::scene_pass::COLOUR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::scene_pass::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(compare),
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
        };
        // Myopia's depth test is ZTST ALWAYS; the base filter's is GEQUAL,
        // a forward-depth LessEqual like the scene's.
        let pipeline = pipeline_for(wgpu::CompareFunction::Always);
        let depth_pipeline = pipeline_for(wgpu::CompareFunction::LessEqual);
        let (vertices, indices) = buffers(device, 128 * lycoris_engine::actors::ACTOR_SLOTS as u64);
        Self {
            pipeline,
            depth_pipeline,
            source_layout,
            source_bind,
            source_serial: None,
            vertices,
            indices,
            draws: Vec::new(),
            mode,
        }
    }
    pub(crate) fn mode(&self) -> u8 {
        self.mode
    }
    /// Read `wave`'s shared texture, which Fit to window reallocates when the
    /// canvas changes size. Rebinds only when the texture is a new one.
    pub(crate) fn bind_source(
        &mut self,
        device: &wgpu::Device,
        wave: &crate::wave_filter_pass::WaveFilterPass,
    ) {
        let serial = wave.snapshot_serial();
        if self.source_serial != Some(serial) {
            self.source_bind = texture_bind(device, &self.source_layout, wave.snapshot());
            self.source_serial = Some(serial);
        }
    }
    /// Myopia entries first, then the character mosaics, in the order
    /// [`registration_keys`] lists their registration keys.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &lycoris_render::view::GameCamera,
        frame: Option<MyopiaFrame>,
        mosaics: &[lycoris_engine::tail_effects::MosaicDraw],
    ) -> io::Result<()> {
        if let Some(frame) = frame
            && usize::from(frame.extra_count) > frame.extra_intensities.len()
        {
            return Err(io::Error::other(
                "Myopia filter count exceeds the source actor pool",
            ));
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        let mut push = |(points, triangles): (Vec<u8>, Vec<u8>),
                        depth_tested: bool,
                        blended: bool| {
            let base = (vertices.len() / VERTEX_BYTES as usize) as u32;
            let start = (indices.len() / 4) as u32;
            vertices.extend(points);
            for word in triangles.chunks_exact(4) {
                indices.extend((u32::from_le_bytes(word.try_into().unwrap()) + base).to_le_bytes());
            }
            draws.push((start..(indices.len() / 4) as u32, depth_tested, blended));
        };
        for intensity in frame.iter().flat_map(MyopiaFrame::intensities) {
            push(
                geometry(camera, MyopiaFrame::single(intensity), self.mode)?,
                false,
                MyopiaFrame::single(intensity).blended(),
            );
        }
        for mosaic in mosaics {
            push(
                mosaic_geometry(camera, mosaic, self.mode)?,
                true,
                mosaic.intensity != 1.0,
            );
        }
        let needed = vertices.len().max(indices.len()) as u64;
        if needed > self.vertices.size().min(self.indices.size()) {
            (self.vertices, self.indices) = buffers(device, needed.next_power_of_two());
        }
        if !vertices.is_empty() {
            queue.write_buffer(&self.vertices, 0, &vertices);
        }
        if !indices.is_empty() {
            queue.write_buffer(&self.indices, 0, &indices);
        }
        self.draws = draws;
        Ok(())
    }
    pub(crate) fn needs_snapshot(&self, index: usize) -> bool {
        self.draws
            .get(index)
            .is_some_and(|(range, _, blended)| *blended && !range.is_empty())
    }

    pub(crate) fn encode(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        feedback: &wgpu::BindGroup,
        index: usize,
    ) -> io::Result<()> {
        let (draw, depth_tested, _) = self
            .draws
            .get(index)
            .ok_or_else(|| io::Error::other("Myopia draw index is absent"))?;
        pass.set_pipeline(if *depth_tested {
            &self.depth_pipeline
        } else {
            &self.pipeline
        });
        pass.set_bind_group(0, &self.source_bind, &[]);
        pass.set_bind_group(1, feedback, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(draw.clone(), 0, 0..1);
        Ok(())
    }
}

fn texture_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    source: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(source),
        }],
    })
}

fn buffers(device: &wgpu::Device, size: u64) -> (wgpu::Buffer, wgpu::Buffer) {
    let size = size.max(256);
    (
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Mosaic filter vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Mosaic filter triangles"),
            size,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
    )
}

/// The paint-order keys of [`MyopiaPass::prepare`]'s draws, in draw order.
pub(crate) fn registration_keys(
    frame: Option<&MyopiaFrame>,
    mosaics: &[lycoris_engine::tail_effects::MosaicDraw],
) -> Vec<u64> {
    frame
        .iter()
        .flat_map(|frame| frame.registrations())
        .chain(mosaics.iter().map(|mosaic| mosaic.registration))
        .collect()
}

/// Position, UV, alpha, flags and the composed frame's texel origin.
const VERTEX_BYTES: u64 = 40;

/// Myopia's mosaic level 1 mask, carried in the vertex flags like the
/// character filters' own level.
const MYOPIA_MASK: u32 = 0x1f8;

/// Fit to window: the shared texture spans the canvas and can pass the 512
/// texels where REGION_REPEAT's MINU (0x1F8) wraps, so the mask keeps its
/// block bits and sets every bit above them; the side areas never repeat
/// the picture's left or top. Applied only when a canvas is set.
fn canvas_mask(mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let top = (u32::BITS - mask.leading_zeros()).min(16);
    ((0xffff_u32 >> top) << top) | mask
}

/// Shape 0 is a fan of the centre, sixteen `(w sin, h cos)` ring points at π/8
/// steps (normalised by the larger half extent) and a closing `(0, max)`
/// point; shape 1 is the `±w, ±h` strip. Both lie in the filter's local XY
/// plane at its placement, turned to the camera ([`billboard_world`]), with
/// texture scale 1.
pub(crate) fn mosaic_geometry(
    camera: &lycoris_render::view::GameCamera,
    mosaic: &lycoris_engine::tail_effects::MosaicDraw,
    mode: u8,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    if !mosaic.intensity.is_finite() || !(0.0..=1.0).contains(&mosaic.intensity) {
        return Err(io::Error::other(
            "character mosaic intensity is out of range",
        ));
    }
    let [width, height] = mosaic.half;
    let points: Vec<[f32; 3]> = if mosaic.shape == 0 {
        let (x_scale, y_scale, radius) = if height < width {
            (1.0, height / width, width)
        } else {
            (width / height, 1.0, height)
        };
        let mut points = vec![[0.0; 3]];
        for step in 0..16 {
            let [cosine, sine] =
                lycoris_assets::trig::precious_sincos(f32::from_bits(0x3ec9_0fdb) * step as f32)?;
            points.push([radius * sine * x_scale, radius * cosine * y_scale, 0.0]);
        }
        points.push([0.0, radius, 0.0]);
        points
    } else {
        vec![
            [-width, -height, 0.0],
            [width, -height, 0.0],
            [-width, height, 0.0],
            [width, height, 0.0],
        ]
    };
    let triangles: Vec<[u32; 3]> = if mosaic.shape == 0 {
        (1..17).map(|ring| [0, ring, ring + 1]).collect()
    } else {
        vec![[0, 1, 2], [2, 1, 3]]
    };
    let alpha = (128.0 * mosaic.intensity).round_ties_even();
    let flags = u32::from(mosaic.intensity != 1.0)
        | (u32::from(mode) << 8)
        | (u32::from(mosaic.mask) << 16);
    project(
        camera,
        billboard_world(camera, mosaic.position),
        &points,
        &triangles,
        1.0,
        alpha,
        flags,
        mode,
    )
}

/// The filter is a billboard (object flags 0x1C0): every frame it takes the
/// camera's pitch and yaw, by the Euler rule billboard nodes use. Its roll
/// stays the identity posture's zero.
fn billboard_world(
    camera: &lycoris_render::view::GameCamera,
    position: [f32; 3],
) -> lycoris_engine::dynamics::Matrix {
    use lycoris_engine::node_billboard::{
        BILLBOARD_X, BILLBOARD_Y, billboard_rotation, camera_euler,
    };
    let rotation = billboard_rotation(
        lycoris_engine::dynamics::root_quaternion([0.0; 3]),
        camera_euler(camera.world()),
        BILLBOARD_X | BILLBOARD_Y,
    );
    lycoris_engine::dynamics::quaternion_rows(rotation, position)
}

#[allow(clippy::too_many_arguments)]
fn project(
    camera: &lycoris_render::view::GameCamera,
    world: lycoris_engine::dynamics::Matrix,
    points: &[[f32; 3]],
    triangles: &[[u32; 3]],
    texture_scale: f32,
    alpha: f32,
    flags: u32,
    mode: u8,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let screen = lycoris_assets::transform::multiply_rows(&camera.screen_matrix()?, camera.view());
    let matrix = lycoris_assets::transform::multiply_rows(&screen, &world);
    // Fit to window: the AA extent, the shared texture and the viewport span
    // the canvas; see `crate::wave_filter_pass::canvas_aa_size`.
    let context = lycoris_render::wave_filter::ProjectionContext {
        aa_size: crate::wave_filter_pass::canvas_aa_size(camera),
        depth_bounds: [camera.placement().depth_3cc, camera.placement().depth_3d0],
        texture_scale: [texture_scale; 2],
        capture_mode: mode,
    };
    let flags = if crate::wave_filter_pass::canvas_scale(camera) == [1.0; 2] {
        flags
    } else {
        flags | (canvas_mask(flags >> 16) << 16)
    };
    let origin = crate::wave_filter_pass::snapshot_origin(camera, mode)?;
    let window = camera.canvas();
    let depth = context.depth_bounds;
    let mut vertices = Vec::with_capacity(points.len() * 32);
    let mut rejected = vec![false; points.len()];
    for (index, point) in points.iter().enumerate() {
        let p = [point[0], point[1], point[2], 1.0];
        let projected = std::array::from_fn::<_, 4, _>(|row| {
            ((matrix[row][0] * p[0] + matrix[row][1] * p[1]) + matrix[row][2] * p[2])
                + matrix[row][3]
        });
        let result = lycoris_render::wave_filter::project_vertex(projected, projected, &context)?;
        rejected[index] = result.rejected;
        let gs = result.destination_gs;
        let position = [
            (gs[0] - window[0]) / (window[2] - window[0]) * 2.0 - 1.0,
            1.0 - (gs[1] - window[1]) / (window[3] - window[1]) * 2.0,
            1.0 - (gs[2] - depth[0]) / (depth[1] - depth[0]),
            1.0,
        ];
        vertices.extend(
            position
                .into_iter()
                .chain(result.uv)
                .chain([alpha])
                .flat_map(f32::to_le_bytes),
        );
        vertices.extend(flags.to_le_bytes());
        vertices.extend(origin.into_iter().flat_map(i32::to_le_bytes));
    }
    let mut indices = Vec::with_capacity(triangles.len() * 12);
    for triangle in triangles {
        if triangle.iter().all(|index| !rejected[*index as usize]) {
            indices.extend(triangle.iter().flat_map(|index| index.to_le_bytes()));
        }
    }
    Ok((vertices, indices))
}

pub(crate) fn geometry(
    camera: &lycoris_render::view::GameCamera,
    frame: MyopiaFrame,
    mode: u8,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    if !frame.intensity.is_finite() || !(0.0..=1.0).contains(&frame.intensity) {
        return Err(io::Error::other(
            "Myopia intensity is outside its native controller range",
        ));
    }
    if mode > 2 {
        return Err(io::Error::other(
            "Myopia shared filter texture mode unsupported",
        ));
    }
    let distance = camera.screen_scales()[0];
    let point = lycoris_engine::dynamics::transform_point(camera.world(), [0.0, 0.0, distance]);
    // The filter sits its distance along the view, turned to the camera.
    let half = MyopiaFrame::HALF_EXTENT;
    let points = [
        [-half, -half, 0.0],
        [half, -half, 0.0],
        [-half, half, 0.0],
        [half, half, 0.0],
    ];
    // Rectangle mode1's triangle-strip ADC history uses the latest3 vertices.
    let flags = u32::from(frame.blended()) | (u32::from(mode) << 8) | (MYOPIA_MASK << 16);
    project(
        camera,
        billboard_world(camera, point),
        &points,
        &[[0, 1, 2], [2, 1, 3]],
        MyopiaFrame::UV_SCALE,
        f32::from(frame.alpha()),
        flags,
        mode,
    )
}

#[cfg(test)]
#[path = "../tests/unit/myopia_pass/tests.rs"]
mod tests;
