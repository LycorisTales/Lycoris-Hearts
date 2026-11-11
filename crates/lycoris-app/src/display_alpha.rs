use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;

pub(crate) struct DisplayAlpha(wgpu::RenderPipeline);

impl DisplayAlpha {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("finished display alpha"),
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{
                 let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
                 return vec4(p[i],0.,1.);}
                 @fragment fn fs()->@location(0) vec4<f32>{return vec4(0.,0.,0.,1.);}"
                    .into(),
            ),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("finished display alpha only"),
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
                        write_mask: wgpu::ColorWrites::ALPHA,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }),
        )
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("seal completed GUI picture alpha"),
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
        pass.set_pipeline(&self.0);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
#[path = "../tests/unit/display_alpha/tests.rs"]
mod tests;
