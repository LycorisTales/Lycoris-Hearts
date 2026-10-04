//! CMosaicFilterForMyopia consumes the shared native bucket8 filter texture.
use egui_wgpu::wgpu;
use lycoris_engine::combat::myopia::MyopiaFrame;
use std::io;

pub(crate) struct MyopiaPass {
    pipeline: wgpu::RenderPipeline,
    source_bind: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    draws: Vec<std::ops::Range<u32>>,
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
        let source_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &source_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Myopia GS destination feedback"),
            bind_group_layouts: &[Some(&source_layout), Some(feedback_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("USA mosaic REGION_REPEAT and ALPHA44"),
            source: wgpu::ShaderSource::Wgsl(
                crate::scene_feedback::sample_frequency_source(
                    include_str!("myopia_pass.wgsl"),
                    samples,
                )
                .into(),
            ),
        });
        let attributes = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x2,2=>Float32,3=>Uint32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("native world-XY Myopia rectangle"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 32,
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
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Myopia retained filter vertices"),
            size: 128 * lycoris_engine::actors::ACTOR_SLOTS as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Myopia retained strip kicks"),
            size: 24 * lycoris_engine::actors::ACTOR_SLOTS as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            source_bind,
            vertices,
            indices,
            draws: Vec::new(),
            mode,
        }
    }
    pub(crate) fn mode(&self) -> u8 {
        self.mode
    }
    pub(crate) fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        camera: &lycoris_render::view::GameCamera,
        frame: MyopiaFrame,
    ) -> io::Result<()> {
        if usize::from(frame.extra_count) > frame.extra_intensities.len() {
            return Err(io::Error::other(
                "Myopia filter count exceeds the source actor pool",
            ));
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        for (index, intensity) in frame.intensities().enumerate() {
            let (points, triangles) = geometry(camera, MyopiaFrame::single(intensity), self.mode)?;
            let start = (indices.len() / 4) as u32;
            vertices.extend(points);
            for word in triangles.chunks_exact(4) {
                indices.extend(
                    (u32::from_le_bytes(word.try_into().unwrap()) + index as u32 * 4).to_le_bytes(),
                );
            }
            draws.push(start..(indices.len() / 4) as u32);
        }
        queue.write_buffer(&self.vertices, 0, &vertices);
        if !indices.is_empty() {
            queue.write_buffer(&self.indices, 0, &indices);
        }
        self.draws = draws;
        Ok(())
    }
    pub(crate) fn draw_count(&self) -> usize {
        self.draws.len()
    }
    pub(crate) fn encode(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        feedback: &wgpu::BindGroup,
        index: usize,
    ) -> io::Result<()> {
        let draw = self
            .draws
            .get(index)
            .ok_or_else(|| io::Error::other("Myopia draw index is absent"))?;
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.source_bind, &[]);
        pass.set_bind_group(1, feedback, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(draw.clone(), 0, 0..1);
        Ok(())
    }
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
            "Myopia shared filter texture mode is not qualified",
        ));
    }
    let distance = camera.screen_scales()[0];
    let point = lycoris_engine::dynamics::transform_point(camera.world(), [0.0, 0.0, distance]);
    // InitObject's PRS is identity; Run translates it without billboard rotation.
    let world = lycoris_engine::dynamics::root_matrix([0.0; 3], point);
    let screen = lycoris_assets::transform::multiply_rows(&camera.screen_matrix()?, camera.view());
    let matrix = lycoris_assets::transform::multiply_rows(&screen, &world);
    let context = lycoris_render::wave_filter::ProjectionContext {
        aa_size: lycoris_render::overlay::AA_SIZE.map(|value| value as f32),
        depth_bounds: [camera.placement().depth_3cc, camera.placement().depth_3d0],
        texture_scale: [MyopiaFrame::UV_SCALE; 2],
        capture_mode: mode,
    };
    let half = MyopiaFrame::HALF_EXTENT;
    let points = [
        [-half, -half, 0.0],
        [half, -half, 0.0],
        [-half, half, 0.0],
        [half, half, 0.0],
    ];
    let window = camera.window();
    let depth = context.depth_bounds;
    let mut vertices = Vec::with_capacity(128);
    let mut rejected = [false; 4];
    for (index, point) in points.into_iter().enumerate() {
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
                .chain([f32::from(frame.alpha())])
                .flat_map(f32::to_le_bytes),
        );
        vertices.extend((u32::from(frame.blended()) | (u32::from(mode) << 8)).to_le_bytes());
    }
    let mut indices = Vec::with_capacity(24);
    // Rectangle mode1's triangle-strip ADC history uses the latest3 vertices.
    for triangle in [[0u32, 1, 2], [2, 1, 3]] {
        if triangle.iter().all(|index| !rejected[*index as usize]) {
            indices.extend(triangle.into_iter().flat_map(u32::to_le_bytes));
        }
    }
    Ok((vertices, indices))
}

#[cfg(test)]
#[path = "../tests/unit/myopia_pass/tests.rs"]
mod tests;
