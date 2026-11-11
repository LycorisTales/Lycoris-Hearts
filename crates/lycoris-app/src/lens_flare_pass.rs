//! CLensFlare: its packet's triangles and the coverage investigators'
//! Z readbacks (`lycoris_render::lens_flare`).
//!
//! Each investigator's Run counts the window the previous frame stored, so
//! a frame encodes its readback after the scene and the next frame maps it
//! before preparing: the console's one frame of latency.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use lycoris_engine::lens_flare::FlareCoverage;
use lycoris_render::lens_flare::{CoverageInvestigator, FlareCamera};
use std::{collections::BTreeMap, io};

/// Investigators read back per frame; flares past this draw at their last
/// coverage rather than growing the readback.
const MAX_QUERIES: usize = 64;
const WORDS: usize = 256;
const VERTEX_STRIDE: u64 = 24;

type Key = (String, usize, usize);

struct Investigator {
    state: CoverageInvestigator,
    /// What the last completed request returned.
    previous: Option<Box<[u32; WORDS]>>,
    /// The window this frame's Run requested (`SetDefStoreImage` at
    /// max(0, +0x420/+0x424 - 8)), kept for a saved state's row.
    window: [i32; 2],
    /// [`crate::materials::LensFlareSource::actor_slot`] as last prepared.
    actor_slot: Option<u16>,
}

impl Investigator {
    fn new() -> Self {
        let state = CoverageInvestigator::default();
        Self {
            window: state.window(),
            state,
            previous: None,
            actor_slot: None,
        }
    }

    /// An investigator a loaded state restored. Run 1D93F0 clears the
    /// first-run flag +0x1C on its first call (1D9498..1D94A8); a saved
    /// investigator has made that call, so the flag is clear, the next
    /// request is the saved window and +0x42C is the saved coverage. No
    /// readback is held: the next Run counts what this frame requests.
    fn restored(saved: FlareCoverage) -> Self {
        let mut state = CoverageInvestigator::default();
        state.run(None);
        // window() is max(0, query - 8); the saved window gives the query.
        state.query.x = saved.window[0].saturating_add(8);
        state.query.y = saved.window[1].saturating_add(8);
        state.coverage = saved.coverage;
        Self {
            window: saved.window,
            state,
            previous: None,
            actor_slot: saved.actor_slot,
        }
    }
}

/// The saved row `source` restores, if any: only the picture of the row's
/// own boundary tick seeds from it, so a row a state keeps after its
/// boundary never resets a later investigator.
fn restored_row(source: &crate::materials::LensFlareSource) -> Option<FlareCoverage> {
    let saved = source.flare.coverage?;
    source
        .picture
        .as_ref()
        .is_some_and(|picture| picture.tick == saved.tick)
        .then_some(saved)
}

/// The rows a `.lycostate` capture stores for `picture`: every map flare
/// (owner [`crate::materials::LensFlarePicture::map_owner`]) and every
/// character flare (keyed by its slot), each with the window its Run
/// requested and its +0x42C. Flares of any other owner are left out.
fn coverage_rows(
    investigators: &BTreeMap<Key, Investigator>,
    picture: &crate::materials::LensFlarePicture,
) -> Vec<FlareCoverage> {
    investigators
        .iter()
        .filter(|((owner, _, _), investigator)| {
            investigator.actor_slot.is_some() || *owner == picture.map_owner
        })
        .map(|((_, tree_offset, node), investigator)| FlareCoverage {
            id: lycoris_engine::animation_colour::ColourObjectId {
                tree_offset: *tree_offset,
                node: *node,
            },
            window: investigator.window,
            coverage: investigator.state.coverage,
            tick: picture.tick,
            actor_slot: investigator.actor_slot,
        })
        .collect()
}

pub(crate) struct LensFlarePass {
    samples: u32,
    pipeline: wgpu::RenderPipeline,
    vertices: Option<wgpu::Buffer>,
    vertex_count: u32,
    coverage_pipeline: wgpu::ComputePipeline,
    coverage_layout: wgpu::BindGroupLayout,
    origins: wgpu::Buffer,
    words: wgpu::Buffer,
    readback: wgpu::Buffer,
    frame: wgpu::Buffer,
    investigators: BTreeMap<Key, Investigator>,
    /// This frame's requests, in readback slot order.
    requests: Vec<Key>,
    /// The requests a submitted readback holds, not yet mapped.
    pending: Vec<Key>,
}

impl LensFlarePass {
    pub(crate) fn new(device: &wgpu::Device, samples: u32) -> Self {
        let depth_kind = if samples > 1 {
            "texture_depth_multisampled_2d"
        } else {
            "texture_depth_2d"
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("CLensFlare"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("lens_flare_pass.wgsl")
                    .replace("DEPTH_TEXTURE_TYPE", depth_kind)
                    .into(),
            ),
        });
        let draw_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("CLensFlare packet"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("CLensFlare packet"),
            layout: Some(&draw_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: VERTEX_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::scene_pass::COLOUR_FORMAT,
                    // The shader already formed Cs*As/128; the unorm target
                    // clamps the sum as COLCLAMP does.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let coverage_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("CFlareCoverageInvestigator"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: samples > 1,
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, false),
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
        let coverage_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("CFlareCoverageInvestigator"),
                bind_group_layouts: &[Some(&coverage_layout)],
                immediate_size: 0,
            });
        let coverage_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("CFlareCoverageInvestigator Z store"),
            layout: Some(&coverage_pipeline_layout),
            module: &module,
            entry_point: Some("coverage"),
            compilation_options: Default::default(),
            cache: None,
        });
        let buffer = |label, size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            samples,
            pipeline,
            vertices: None,
            vertex_count: 0,
            coverage_pipeline,
            coverage_layout,
            origins: buffer(
                "lens flare coverage origins",
                MAX_QUERIES * 16,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            words: buffer(
                "lens flare coverage words",
                MAX_QUERIES * WORDS * 4,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
            readback: buffer(
                "lens flare coverage readback",
                MAX_QUERIES * WORDS * 4,
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
            frame: buffer(
                "lens flare coverage frame",
                32,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            investigators: BTreeMap::new(),
            requests: Vec::new(),
            pending: Vec::new(),
        }
    }

    pub(crate) fn samples(&self) -> u32 {
        self.samples
    }

    /// Map the readback the previous frame submitted into each requester.
    fn collect(&mut self, device: &wgpu::Device) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let size = (self.pending.len() * WORDS * 4) as u64;
        let slice = self.readback.slice(..size);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(io::Error::other)?;
        receiver
            .recv()
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        {
            let mapped = slice.get_mapped_range().map_err(io::Error::other)?;
            for (slot, key) in self.pending.iter().enumerate() {
                let Some(investigator) = self.investigators.get_mut(key) else {
                    continue;
                };
                let mut words = Box::new([0u32; WORDS]);
                for (word, bytes) in words
                    .iter_mut()
                    .zip(mapped[slot * WORDS * 4..(slot + 1) * WORDS * 4].chunks_exact(4))
                {
                    *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                }
                investigator.previous = Some(words);
            }
        }
        self.readback.unmap();
        self.pending.clear();
        Ok(())
    }

    /// One frame: each investigator runs (counting what its last request
    /// returned) and requests its next window, then each flare's
    /// PrepareForRendering builds its triangles and its next query.
    /// Returns whether anything is to be drawn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sources: &[crate::materials::LensFlareSource],
        flare_camera: &FlareCamera,
        viewport: [u32; 4],
        target: [u32; 2],
    ) -> io::Result<bool> {
        self.collect(device)?;
        self.investigators
            .retain(|key, _| sources.iter().any(|source| &source.key == key));
        self.requests.clear();
        self.vertex_count = 0;
        // `viewport` shows the canvas: the retail window outside Fit to
        // window, the wider canvas in it. Queries are relative to it too.
        let [x0, y0, x1, y1] = flare_camera.canvas;
        let (width, height) = (x1 - x0, y1 - y0);
        if !(width > 0.0 && height > 0.0) {
            return Ok(false);
        }
        let scale = [viewport[2] as f32 / width, viewport[3] as f32 / height];
        let mut origins = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        for source in sources {
            let investigator = self
                .investigators
                .entry(source.key.clone())
                .or_insert_with(Investigator::new);
            // Only a restored boundary's picture carries a row for its own
            // tick; it replaces whatever this pass held for the flare, since
            // the console's investigator at that boundary is the saved one.
            // A flare with no row keeps its own state, and a genuinely new
            // one starts with +0x1C set.
            if let Some(saved) = restored_row(source) {
                *investigator = Investigator::restored(saved);
            }
            investigator.actor_slot = source.actor_slot;
            investigator
                .state
                .run(investigator.previous.as_deref().map(|w| &w[..]));
            investigator.window = investigator.state.window();
            if self.requests.len() < MAX_QUERIES {
                let [x, y] = investigator.window;
                origins.extend_from_slice(&[x, y, 0, 0]);
                self.requests.push(source.key.clone());
            }
            let frame = lycoris_render::lens_flare::prepare(
                flare_camera,
                source.light,
                &source.flare,
                Some(investigator.state.coverage),
            )?;
            if let Some(query) = frame.query {
                investigator.state.query = query;
            }
            for vertex in frame.triangles.iter().flatten() {
                let gs = [f32::from(vertex.x) / 16.0, f32::from(vertex.y) / 16.0];
                let pixel = [
                    viewport[0] as f32 + (gs[0] - x0) * scale[0],
                    viewport[1] as f32 + (gs[1] - y0) * scale[1],
                ];
                let position = [
                    pixel[0] / target[0] as f32 * 2.0 - 1.0,
                    1.0 - pixel[1] / target[1] as f32 * 2.0,
                ];
                let lane = |shift: u32| ((vertex.rgba >> shift) & 0xff) as f32;
                for value in [
                    position[0],
                    position[1],
                    lane(0),
                    lane(8),
                    lane(16),
                    lane(24),
                ] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        // Every flare has run this frame: hand the simulation the rows a
        // capture of this picture's boundary stores (latest value only).
        if let Some(picture) = sources.iter().find_map(|source| source.picture.as_ref())
            && let Some(report) = &picture.report
        {
            let rows = coverage_rows(&self.investigators, picture);
            if !rows.is_empty() {
                report.submit(picture.epoch, lycoris_core::Tick(picture.tick), rows);
            }
        }
        if !origins.is_empty() {
            let words: Vec<u8> = origins
                .iter()
                .flat_map(|value: &i32| value.to_le_bytes())
                .collect();
            queue.write_buffer(&self.origins, 0, &words);
            let mut frame = Vec::with_capacity(32);
            for value in [viewport[0] as f32, viewport[1] as f32, scale[0], scale[1]] {
                frame.extend_from_slice(&value.to_le_bytes());
            }
            for value in [
                target[0] as i32,
                target[1] as i32,
                width as i32,
                height as i32,
            ] {
                frame.extend_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(&self.frame, 0, &frame);
        }
        if bytes.is_empty() {
            return Ok(false);
        }
        let needed = bytes.len() as u64;
        if self
            .vertices
            .as_ref()
            .is_none_or(|buffer| buffer.size() < needed)
        {
            self.vertices = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("CLensFlare packet vertices"),
                size: needed.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let vertices = self
            .vertices
            .as_ref()
            .ok_or_else(|| io::Error::other("lens flare vertex buffer absent"))?;
        queue.write_buffer(vertices, 0, &bytes);
        self.vertex_count = u32::try_from(needed / VERTEX_STRIDE).map_err(io::Error::other)?;
        Ok(true)
    }

    /// The packet, additive over whatever the target holds.
    pub(crate) fn encode_draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
    ) {
        let Some(vertices) = self.vertices.as_ref().filter(|_| self.vertex_count > 0) else {
            return;
        };
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("CLensFlare packet"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        let [x, y, w, h] = viewport;
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(
            0,
            vertices.slice(..u64::from(self.vertex_count) * VERTEX_STRIDE),
        );
        pass.draw(0..self.vertex_count, 0..1);
    }

    /// The investigators' store requests, read from the finished frame.
    pub(crate) fn encode_coverage(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
    ) {
        if self.requests.is_empty() {
            return;
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("CFlareCoverageInvestigator"),
            layout: &self.coverage_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.origins.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.words.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.frame.as_entire_binding(),
                },
            ],
        });
        {
            let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("CFlareCoverageInvestigator Z store"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.coverage_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(self.requests.len() as u32, 1, 1);
        }
        let size = (self.requests.len() * WORDS * 4) as u64;
        encoder.copy_buffer_to_buffer(&self.words, 0, &self.readback, 0, size);
        self.pending = std::mem::take(&mut self.requests);
    }
}

#[cfg(test)]
#[path = "../tests/unit/lens_flare_pass/tests.rs"]
mod tests;
