//! Copies a finished single-sample picture into every sample of a
//! multisampled colour attachment, so a pass drawn after the overlay (the
//! bust-up portraits over the event obi) continues on what is on screen and
//! its resolve keeps the overlay's pixels.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;

pub(crate) struct MsaaSeed {
    pipeline: wgpu::RenderPipeline,
    samples: u32,
}

impl MsaaSeed {
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("seed multisampled picture"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var source: texture_2d<f32>;
                 @vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{
                 let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
                 return vec4(p[i],0.,1.);}
                 @fragment fn fs(@builtin(position) p:vec4<f32>)->@location(0) vec4<f32>{
                 return textureLoad(source, vec2<i32>(p.xy), 0);}"
                    .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("seed multisampled picture"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::scene_pass::COLOUR_FORMAT,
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
        Self { pipeline, samples }
    }

    pub fn samples(&self) -> u32 {
        self.samples
    }

    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("seed multisampled picture source"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        });
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("seed multisampled picture"),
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
