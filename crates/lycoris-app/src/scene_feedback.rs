//! Ordered GS destination snapshots. The frame owner ends the preceding colour
//! pass, captures the destination, then draws only primitives that cannot
//! overlap one another while sampling this snapshot.

use egui_wgpu::wgpu;
use std::io;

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
    target: [u32; 2],
    samples: u32,
}

impl GsBlendSnapshot {
    pub(crate) fn new(
        device: &wgpu::Device,
        shared_layout: &wgpu::BindGroupLayout,
        target: [u32; 2],
        samples: u32,
    ) -> io::Result<Self> {
        validate_target(target, samples, device.limits().max_texture_dimension_2d)?;
        let scratch = device.create_texture(&wgpu::TextureDescriptor {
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
        let view = scratch.create_view(&Default::default());
        let feedback_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("GS destination snapshot binding"),
            layout: shared_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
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
        let copy = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("GS destination copy"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("copy_destination"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            scratch,
            scratch_view: view,
            layout: shared_layout.clone(),
            feedback_bind,
            copy,
            target,
            samples,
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
    /// must read only the freshly captured rectangle. This pass has no depth,
    /// stencil, resolve target, blending, or source/destination alias.
    pub(crate) fn capture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source_bind: &wgpu::BindGroup,
        scissor: Option<[u32; 4]>,
    ) -> io::Result<()> {
        let Some([x, y, width, height]) = capture_scissor(scissor, self.target)? else {
            return Ok(());
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&self.copy);
        pass.set_bind_group(0, source_bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}

fn validate_target(target: [u32; 2], samples: u32, limit: u32) -> io::Result<()> {
    if !matches!(samples, 1 | 4) {
        return Err(io::Error::other(
            "GS destination snapshots require 1 or 4 samples",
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

    #[test]
    fn snapshot_rejects_unsupported_targets_before_gpu_allocation() -> io::Result<()> {
        for samples in [1, 4] {
            validate_target([1024, 768], samples, 1024)?;
            assert!(validate_target([0, 768], samples, 1024).is_err());
            assert!(validate_target([1025, 768], samples, 1024).is_err());
        }
        for samples in [0, 2, 8] {
            assert!(validate_target([64, 64], samples, 1024).is_err());
        }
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
