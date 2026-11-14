//! Ordered GS destination snapshots. The frame owner ends the preceding colour
//! pass, captures the destination, then draws only primitives that cannot
//! overlap one another while sampling this snapshot.

use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};

/// Shared by the scene destination at group 2 and the copy source at group 0.
pub(crate) fn layout(device: &wgpu::Device, samples: u32) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("GS destination texture"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: samples > 1,
            },
            count: None,
        }],
    })
}

/// Select the matching texture type and sample index for both snapshot copying
/// and scene feedback. A single-sample fragment declares no sample builtin.
pub(crate) fn sample_frequency_source(source: &str, samples: u32) -> String {
    let (texture, parameter, index) = if samples > 1 {
        (
            "texture_multisampled_2d<f32>",
            ", @builtin(sample_index) gs_sample: u32",
            "i32(gs_sample)",
        )
    } else {
        ("texture_2d<f32>", "", "0")
    };
    source
        .replace("GS_DESTINATION_TEXTURE", texture)
        .replace("GS_SAMPLE_PARAM", parameter)
        .replace("GS_SAMPLE_INDEX", index)
        .replace("GS_SAMPLE_COUNT", &format!("{}u", samples.max(1)))
}

/// One full-size scratch texture, reused for ordered captures without resolving
/// or averaging stored samples. Bind groups may be retained with their source
/// views; no mutable uniform or queue write can change an earlier capture.
pub(crate) struct GsBlendSnapshot {
    scratch: wgpu::Texture,
    scratch_view: wgpu::TextureView,
    layout: wgpu::BindGroupLayout,
    feedback_bind: wgpu::BindGroup,
    copy: wgpu::RenderPipeline,
    staged: Option<StagedCopy>,
    target: [u32; 2],
    samples: u32,
}

/// A multisampled capture in two draws of one pass: once per pixel where the
/// source's samples agree, writing every sample and marking them in a scratch
/// stencil, then per sample on the samples left unmarked.
struct StagedCopy {
    stencil: wgpu::TextureView,
    pixel: wgpu::RenderPipeline,
    edges: wgpu::RenderPipeline,
    /// Writes zero over the whole stencil.
    reset: wgpu::RenderPipeline,
    /// The previous capture's mark. Each capture marks with the next value,
    /// so earlier marks need no clear until the values wrap.
    mark: AtomicU32,
}

impl GsBlendSnapshot {
    pub(crate) fn new(
        device: &wgpu::Device,
        shared_layout: &wgpu::BindGroupLayout,
        target: [u32; 2],
        samples: u32,
    ) -> io::Result<Self> {
        validate_target(target, samples, device.limits().max_texture_dimension_2d)?;
        let (scratch, view, feedback_bind) =
            snapshot_scratch(device, shared_layout, target, samples);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("GS destination copy"),
            bind_group_layouts: &[Some(shared_layout)],
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("GS destination copy"),
            source: wgpu::ShaderSource::Wgsl(
                sample_frequency_source(include_str!("scene_feedback.wgsl"), samples).into(),
            ),
        });
        let copy = copy_pipeline(
            device,
            &pipeline_layout,
            &shader,
            "copy_destination",
            samples,
            None,
            wgpu::ColorWrites::ALL,
        );
        // DX12 has no one-byte stencil format; there the marks would cost four
        // bytes a sample, so captures keep the single draw.
        let staged = (samples > 1 && device.adapter_info().backend != wgpu::Backend::Dx12)
            .then(|| StagedCopy::new(device, &pipeline_layout, &shader, target, samples))
            .flatten();
        Ok(Self {
            scratch,
            scratch_view: view,
            layout: shared_layout.clone(),
            feedback_bind,
            copy,
            staged,
            target,
            samples,
        })
    }

    /// The same snapshot for a target of a new size: new scratch and stencil
    /// textures, the copy pipelines kept. Its marks start again from zero, as
    /// a new snapshot's do.
    pub(crate) fn resized(&self, device: &wgpu::Device, target: [u32; 2]) -> io::Result<Self> {
        validate_target(
            target,
            self.samples,
            device.limits().max_texture_dimension_2d,
        )?;
        let (scratch, scratch_view, feedback_bind) =
            snapshot_scratch(device, &self.layout, target, self.samples);
        let staged = self
            .staged
            .as_ref()
            .and_then(|staged| staged.resized(device, target, self.samples));
        Ok(Self {
            scratch,
            scratch_view,
            layout: self.layout.clone(),
            feedback_bind,
            copy: self.copy.clone(),
            staged,
            target,
            samples: self.samples,
        })
    }

    pub(crate) fn feedback_bind(&self) -> &wgpu::BindGroup {
        &self.feedback_bind
    }

    /// The source must be the full colour view of a distinct equally sized
    /// Rgba8Unorm target with the same sample count. Reuse this binding for every
    /// capture from that target instead of allocating one per primitive.
    pub(crate) fn source_bind(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
    ) -> io::Result<wgpu::BindGroup> {
        let texture = source.texture();
        if texture == &self.scratch {
            return Err(io::Error::other(
                "GS snapshot source aliases its destination",
            ));
        }
        let size = texture.size();
        if [size.width, size.height] != self.target
            || size.depth_or_array_layers != 1
            || texture.dimension() != wgpu::TextureDimension::D2
            || texture.sample_count() != self.samples
            || texture.format() != wgpu::TextureFormat::Rgba8Unorm
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(io::Error::other(
                "GS snapshot source must match its Rgba8Unorm target size and sample count and permit texture binding",
            ));
        }
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("GS destination copy source"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        }))
    }

    /// Capture a full target or a validated `[x, y, width, height]` rectangle.
    /// Outside that rectangle, retain preceding captures; feedback primitives
    /// must read only the freshly captured rectangle.
    pub(crate) fn capture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source_bind: &wgpu::BindGroup,
        scissor: Option<[u32; 4]>,
    ) -> io::Result<()> {
        let rect = scissor.unwrap_or([0, 0, self.target[0], self.target[1]]);
        self.capture_rects(encoder, source_bind, &[rect])
    }

    /// [`Self::capture`] over several validated rectangles in one pass; empty
    /// ones copy nothing. The pass has no depth, resolve target, blending, or
    /// source/destination alias.
    pub(crate) fn capture_rects(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source_bind: &wgpu::BindGroup,
        rects: &[[u32; 4]],
    ) -> io::Result<()> {
        let mut scissors = Vec::with_capacity(rects.len());
        for &rect in rects {
            if let Some(scissor) = capture_scissor(Some(rect), self.target)? {
                scissors.push(scissor);
            }
        }
        if scissors.is_empty() {
            return Ok(());
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("GS destination snapshot capture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.scratch_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: self.staged.as_ref().map(|staged| {
                wgpu::RenderPassDepthStencilAttachment {
                    view: &staged.stencil,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                }
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, source_bind, &[]);
        let Some(staged) = &self.staged else {
            pass.set_pipeline(&self.copy);
            for &[x, y, width, height] in &scissors {
                pass.set_scissor_rect(x, y, width, height);
                pass.draw(0..3, 0..1);
            }
            return Ok(());
        };
        let previous = staged.mark.load(Ordering::Relaxed);
        if previous == u32::from(u8::MAX) {
            pass.set_scissor_rect(0, 0, self.target[0], self.target[1]);
            pass.set_stencil_reference(0);
            pass.set_pipeline(&staged.reset);
            pass.draw(0..3, 0..1);
        }
        let mark = previous % u32::from(u8::MAX) + 1;
        staged.mark.store(mark, Ordering::Relaxed);
        pass.set_stencil_reference(mark);
        for pipeline in [&staged.pixel, &staged.edges] {
            pass.set_pipeline(pipeline);
            for &[x, y, width, height] in &scissors {
                pass.set_scissor_rect(x, y, width, height);
                pass.draw(0..3, 0..1);
            }
        }
        Ok(())
    }
}

impl StagedCopy {
    /// `None` when the stencil or a pipeline cannot be created; captures then
    /// copy every sample in one draw.
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        target: [u32; 2],
        samples: u32,
    ) -> Option<Self> {
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let stencil = mark_stencil(device, target, samples);
        let stencil_state = |compare, pass_op, write_mask| {
            let face = wgpu::StencilFaceState {
                compare,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op,
            };
            Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Stencil8,
                depth_write_enabled: None,
                depth_compare: None,
                stencil: wgpu::StencilState {
                    front: face,
                    back: face,
                    read_mask: 0xFF,
                    write_mask,
                },
                bias: Default::default(),
            })
        };
        let write = stencil_state(
            wgpu::CompareFunction::Always,
            wgpu::StencilOperation::Replace,
            0xFF,
        );
        let pixel = copy_pipeline(
            device,
            layout,
            shader,
            "copy_uniform_pixel",
            samples,
            write.clone(),
            wgpu::ColorWrites::ALL,
        );
        let edges = copy_pipeline(
            device,
            layout,
            shader,
            "copy_destination",
            samples,
            stencil_state(
                wgpu::CompareFunction::NotEqual,
                wgpu::StencilOperation::Keep,
                0,
            ),
            wgpu::ColorWrites::ALL,
        );
        let reset = copy_pipeline(
            device,
            layout,
            shader,
            "reset_marks",
            samples,
            write,
            wgpu::ColorWrites::empty(),
        );
        let failed = pollster::block_on(validation.pop()).is_some()
            | pollster::block_on(memory.pop()).is_some();
        (!failed).then_some(Self {
            stencil,
            pixel,
            edges,
            reset,
            mark: AtomicU32::new(0),
        })
    }

    /// A new stencil for a target of a new size, with these pipelines. `None`
    /// when the stencil cannot be created.
    fn resized(&self, device: &wgpu::Device, target: [u32; 2], samples: u32) -> Option<Self> {
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let stencil = mark_stencil(device, target, samples);
        let failed = pollster::block_on(validation.pop()).is_some()
            | pollster::block_on(memory.pop()).is_some();
        (!failed).then(|| Self {
            stencil,
            pixel: self.pixel.clone(),
            edges: self.edges.clone(),
            reset: self.reset.clone(),
            mark: AtomicU32::new(0),
        })
    }
}

/// The snapshot's scratch target and the feedback binding that samples it.
fn snapshot_scratch(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    target: [u32; 2],
    samples: u32,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("GS destination snapshot"),
        size: wgpu::Extent3d {
            width: target[0],
            height: target[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("GS destination snapshot binding"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    (texture, view, bind)
}

/// The staged copy's mark stencil.
fn mark_stencil(device: &wgpu::Device, target: [u32; 2], samples: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("GS destination snapshot stencil"),
            size: wgpu::Extent3d {
                width: target[0],
                height: target[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Stencil8,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn copy_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment: &str,
    samples: u32,
    depth_stencil: Option<wgpu::DepthStencilState>,
    write_mask: wgpu::ColorWrites,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("GS destination copy"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("fullscreen"),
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
                write_mask,
            })],
        }),
        primitive: Default::default(),
        depth_stencil,
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

fn validate_target(target: [u32; 2], samples: u32, limit: u32) -> io::Result<()> {
    if !matches!(samples, 1 | 2 | 4 | 8) {
        return Err(io::Error::other(
            "GS destination snapshots require 1, 2, 4 or 8 samples",
        ));
    }
    if target
        .into_iter()
        .any(|dimension| dimension == 0 || dimension > limit)
    {
        return Err(io::Error::other(
            "GS destination snapshot dimensions exceed the device limit or are zero",
        ));
    }
    Ok(())
}

/// At most this many rectangles per capture.
const MAX_CAPTURE_RECTS: usize = 16;
/// Pixels a merge may add before two rectangles stay separate draws.
const MERGE_SLACK_PIXELS: u64 = 4096;

/// `[x, y, width, height]` rectangles covering every half-open
/// `[x0, y0, x1, y1]` box. Boxes share a rectangle when it copies at most
/// [`MERGE_SLACK_PIXELS`] more than two separate ones, or when the count
/// would exceed [`MAX_CAPTURE_RECTS`]; empty boxes are dropped.
pub(crate) fn covering_rects(boxes: impl IntoIterator<Item = [u32; 4]>) -> Vec<[u32; 4]> {
    fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    }
    fn area(a: [u32; 4]) -> u64 {
        u64::from(a[2] - a[0]) * u64::from(a[3] - a[1])
    }
    let mut merged: Vec<[u32; 4]> = Vec::new();
    for mut current in boxes {
        if current[0] >= current[2] || current[1] >= current[3] {
            continue;
        }
        loop {
            let worth = merged.iter().position(|&other| {
                area(union(current, other)) <= area(current) + area(other) + MERGE_SLACK_PIXELS
            });
            let index = match worth {
                Some(index) => index,
                None if merged.len() >= MAX_CAPTURE_RECTS => (0..merged.len())
                    .min_by_key(|&index| area(union(current, merged[index])) - area(merged[index]))
                    .unwrap_or(0),
                None => break,
            };
            current = union(current, merged.swap_remove(index));
        }
        merged.push(current);
    }
    merged
        .into_iter()
        .map(|[x0, y0, x1, y1]| [x0, y0, x1 - x0, y1 - y0])
        .collect()
}

fn capture_scissor(scissor: Option<[u32; 4]>, target: [u32; 2]) -> io::Result<Option<[u32; 4]>> {
    let rect = scissor.unwrap_or([0, 0, target[0], target[1]]);
    let [x, y, width, height] = rect;
    if width == 0 || height == 0 {
        return Ok(None);
    }
    if x.checked_add(width).is_none_or(|end| end > target[0])
        || y.checked_add(height).is_none_or(|end| end > target[1])
    {
        return Err(io::Error::other(
            "GS snapshot capture rectangle is outside its target",
        ));
    }
    Ok(Some(rect))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covers(rects: &[[u32; 4]], [x0, y0, x1, y1]: [u32; 4]) -> bool {
        (y0..y1).all(|y| {
            (x0..x1).all(|x| {
                rects.iter().any(|&[rx, ry, width, height]| {
                    (rx..rx + width).contains(&x) && (ry..ry + height).contains(&y)
                })
            })
        })
    }

    #[test]
    fn covering_rects_cover_every_box_and_merge_only_when_cheap() {
        // Two halves of one quad share a rectangle; a distant box keeps its own.
        let boxes = [[0, 0, 100, 100], [0, 0, 100, 100], [500, 500, 520, 510]];
        let rects = covering_rects(boxes);
        assert_eq!(rects, vec![[0, 0, 100, 100], [500, 500, 20, 10]]);
        // Close small boxes merge within the slack.
        assert_eq!(
            covering_rects([[0, 0, 10, 10], [20, 0, 30, 10]]),
            vec![[0, 0, 30, 10]]
        );
        // Empty boxes copy nothing.
        assert!(covering_rects([[5, 5, 5, 9], [7, 3, 9, 3]]).is_empty());
        // A wide spread is capped and still covered.
        let spread: Vec<[u32; 4]> = (0..100u32)
            .map(|index| {
                let [x, y] = [(index % 10) * 1000, (index / 10) * 1000];
                [x, y, x + 8 + index % 7, y + 8 + index % 5]
            })
            .collect();
        let rects = covering_rects(spread.iter().copied());
        assert!(rects.len() <= MAX_CAPTURE_RECTS);
        assert!(spread.iter().all(|&bounds| covers(&rects, bounds)));
    }

    const SIZE: [u32; 2] = [64, 48];

    const TEST_SHADER: &str = r#"
@group(0) @binding(0) var destination: texture_multisampled_2d<f32>;

// A triangle turning with the instance, one colour per pixel, so its edges
// leave pixels whose samples differ.
@vertex
fn paint_vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) step: u32,
) -> @builtin(position) vec4<f32> {
    let angle = f32(step) * 0.37 + f32(index) * 2.0944;
    return vec4(0.2 + 0.7 * cos(angle), -0.1 + 0.8 * sin(angle), 0., 1.);
}

@fragment
fn paint_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4(fract(position.xy * vec2(0.13, 0.07)), 0.5, 1.);
}

@vertex
fn read_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0., 1.);
}

// Each pixel's samples side by side in one row.
@fragment
fn read_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(position.x);
    return textureLoad(destination, vec2<i32>(i32(x / SAMPLES), i32(position.y)), i32(x % SAMPLES));
}
"#;

    fn test_pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        entries: [&str; 2],
        samples: u32,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(entries[0]),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(entries[1]),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    }

    /// Captures over changing pictures, through more captures than there
    /// are stencil marks: each captured rectangle holds the source's samples
    /// and every other sample keeps its earlier capture.
    fn check_staged_captures(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        samples: u32,
    ) -> io::Result<()> {
        let layout = layout(device, samples);
        let snapshot = GsBlendSnapshot::new(device, &layout, SIZE, samples)?;
        assert_eq!(
            snapshot.staged.is_some(),
            device.adapter_info().backend != wgpu::Backend::Dx12
        );
        let texture = |size: [u32; 2], samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            })
        };
        let source = texture(SIZE, samples, wgpu::TextureUsages::TEXTURE_BINDING);
        let source_view = source.create_view(&Default::default());
        let source_bind = snapshot.source_bind(device, &source_view)?;
        let wide = [SIZE[0] * samples, SIZE[1]];
        let row = wide[0] as usize * 4;
        let readback = texture(wide, 1, wgpu::TextureUsages::COPY_SRC);
        let readback_view = readback.create_view(&Default::default());
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * wide[1] as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                TEST_SHADER
                    .replace("SAMPLES", &format!("{samples}u"))
                    .into(),
            ),
        });
        let paint = test_pipeline(
            device,
            &device.create_pipeline_layout(&Default::default()),
            &shader,
            ["paint_vertex", "paint_fragment"],
            samples,
        );
        let read = test_pipeline(
            device,
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                ..Default::default()
            }),
            &shader,
            ["read_vertex", "read_fragment"],
            1,
        );
        let attachment = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let read_samples = |bind: &wgpu::BindGroup| -> io::Result<Vec<u8>> {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[attachment(
                        &readback_view,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    )],
                    ..Default::default()
                });
                pass.set_pipeline(&read);
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..3, 0..1);
            }
            encoder.copy_texture_to_buffer(
                readback.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row as u32),
                        rows_per_image: None,
                    },
                },
                readback.size(),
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
                .map_err(io::Error::other)?;
            receiver
                .recv()
                .map_err(io::Error::other)?
                .map_err(io::Error::other)?;
            let bytes = buffer
                .slice(..)
                .get_mapped_range()
                .map_err(io::Error::other)?
                .to_vec();
            buffer.unmap();
            Ok(bytes)
        };
        let mut expected = read_samples(snapshot.feedback_bind())?;
        // After the varied steps, a flat full capture, then single-pixel
        // captures until the next full capture reuses its mark over edges.
        const VARIED: u32 = 330;
        let marks = u32::from(u8::MAX);
        for step in 0..VARIED + marks + 1 {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let shade = f64::from(step % 17) / 16.0;
                let clear = wgpu::Color {
                    r: shade,
                    g: 0.25,
                    b: 1.0 - shade,
                    a: 1.0,
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[attachment(&source_view, wgpu::LoadOp::Clear(clear))],
                    ..Default::default()
                });
                if !(VARIED..VARIED + marks).contains(&step) {
                    pass.set_pipeline(&paint);
                    pass.draw(0..3, step..step + 1);
                }
            }
            let rects = match step.checked_sub(VARIED) {
                Some(0) => vec![[0, 0, SIZE[0], SIZE[1]]],
                Some(flat) if flat < marks => vec![[0, 0, 1, 1]],
                Some(_) => vec![[0, 0, SIZE[0], SIZE[1]]],
                None => match step % 5 {
                    0 => vec![[0, 0, SIZE[0], SIZE[1]]],
                    1 => vec![[5, 5, 0, 3]],
                    _ => vec![
                        [step % 40, step % 30, 20, 15],
                        [(step * 7) % 50, (step * 3) % 40, 14, 8],
                    ],
                },
            };
            snapshot.capture_rects(&mut encoder, &source_bind, &rects)?;
            queue.submit([encoder.finish()]);
            let source_samples = read_samples(&source_bind)?;
            for &[x, y, width, height] in &rects {
                for line in y as usize..(y + height) as usize {
                    let start = line * row + (x * samples * 4) as usize;
                    let end = start + (width * samples * 4) as usize;
                    expected[start..end].copy_from_slice(&source_samples[start..end]);
                }
            }
            assert!(
                read_samples(snapshot.feedback_bind())? == expected,
                "{samples}x capture {step} differs from its source"
            );
        }
        Ok(())
    }

    #[test]
    fn staged_captures_copy_every_sample_exactly() -> io::Result<()> {
        let adapter =
            pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
        let Ok(adapter) = adapter else {
            return Ok(());
        };
        let eight = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Stencil8,
        ]
        .into_iter()
        .all(|format| {
            adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(8)
        }) && adapter
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: if eight {
                wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
            } else {
                wgpu::Features::empty()
            },
            ..Default::default()
        }))
        .map_err(io::Error::other)?;
        check_staged_captures(&device, &queue, 4)?;
        if eight {
            check_staged_captures(&device, &queue, 8)?;
        }
        Ok(())
    }

    #[test]
    fn a_resized_snapshot_keeps_its_pipelines_and_takes_new_size_sources() -> io::Result<()> {
        let adapter =
            pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
        let Ok(adapter) = adapter else {
            return Ok(());
        };
        let (device, _queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(io::Error::other)?;
        let layout = layout(&device, 4);
        let snapshot = GsBlendSnapshot::new(&device, &layout, SIZE, 4)?;
        let resized = snapshot.resized(&device, [80, 40])?;
        assert_eq!(resized.target, [80, 40]);
        assert_eq!(resized.scratch.size().width, 80);
        assert_eq!(resized.scratch.size().height, 40);
        assert_eq!(resized.copy, snapshot.copy);
        assert_eq!(resized.staged.is_some(), snapshot.staged.is_some());
        let source = |size: [u32; 2]| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 4,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        assert!(resized.source_bind(&device, &source([80, 40])).is_ok());
        assert!(resized.source_bind(&device, &source(SIZE)).is_err());
        assert!(snapshot.resized(&device, [0, 40]).is_err());
        Ok(())
    }

    #[test]
    fn capture_bounds_reject_overflow_and_preserve_exact_edge_rectangles() -> io::Result<()> {
        let target = [64, 48];
        assert_eq!(capture_scissor(None, target)?, Some([0, 0, 64, 48]));
        assert_eq!(
            capture_scissor(Some([63, 47, 1, 1]), target)?,
            Some([63, 47, 1, 1])
        );
        assert_eq!(capture_scissor(Some([64, 48, 0, 0]), target)?, None);
        assert!(capture_scissor(Some([63, 47, 2, 1]), target).is_err());
        assert!(capture_scissor(Some([63, 47, 1, 2]), target).is_err());
        assert!(capture_scissor(Some([u32::MAX, 0, 1, 1]), target).is_err());
        assert!(capture_scissor(Some([0, u32::MAX, 1, 1]), target).is_err());
        Ok(())
    }
}
