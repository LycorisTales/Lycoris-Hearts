//! Standalone GPU target for source-authored save/load overlay packets.
//!
//! This is presentation only: drawing never advances a window, PAF, pad or
//! session. The caller supplies the same ordered overlay items and decoded
//! images used by the scene presenter; OverlayPass retains the GS equations.
use crate::overlay_pass::{OverlayDraw, OverlayFrame, OverlayPass};
use egui_wgpu::{RenderState, wgpu};
use lycoris_render::overlay::{Aspect, OverlayImage, OverlayItem, Placement};
use std::io;

pub(crate) struct SaveLoadSurface {
    placement: Placement,
    texture: Option<wgpu::Texture>,
    view: Option<wgpu::TextureView>,
    id: Option<egui::TextureId>,
    pass: Option<OverlayPass>,
}

impl SaveLoadSurface {
    pub fn new(render: &RenderState, canvas: [u32; 2], aspect: Aspect) -> io::Result<Self> {
        Self::with_placement(render, Placement::new(canvas, aspect)?)
    }

    pub fn with_placement(render: &RenderState, placement: Placement) -> io::Result<Self> {
        let [width, height] = placement.canvas;
        let limit = render.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "save/load surface canvas {width}x{height} exceeds nonzero device limit {limit}"
                ),
            ));
        }
        // Construct the fallible pass before registering an egui resource.
        let pass = OverlayPass::new(&render.device, &render.queue)?;
        let texture = render.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("save/load source overlay target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let id = render.renderer.write().register_native_texture(
            &render.device,
            &view,
            wgpu::FilterMode::Linear,
        );
        Ok(Self {
            placement,
            texture: Some(texture),
            view: Some(view),
            id: Some(id),
            pass: Some(pass),
        })
    }

    pub fn texture_id(&self) -> Option<egui::TextureId> {
        self.id
    }
    pub fn placement(&self) -> Placement {
        self.placement
    }

    /// Submit exactly the supplied picture. The pass checks source submission
    /// order and refuses missing images instead of substituting geometry.
    pub fn render(
        &mut self,
        render: &RenderState,
        items: &[OverlayItem],
        images: &[OverlayImage],
    ) -> io::Result<OverlayFrame> {
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| io::Error::other("save/load surface was retired"))?;
        let pass = self
            .pass
            .as_mut()
            .ok_or_else(|| io::Error::other("save/load overlay pass was retired"))?;
        // OverlayPass loads its destination and writes RGB only. An opaque
        // black destination also leaves the egui blit alpha fully opaque.
        let mut encoder = render
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("save/load source overlay clear"),
            });
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("save/load source overlay clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
        }
        render.queue.submit([encoder.finish()]);
        pass.composite(
            &render.device,
            &render.queue,
            OverlayDraw {
                target: view,
                canvas: self.placement.canvas,
                placement: &self.placement,
                items,
                images,
            },
        )
    }

    /// Call on the renderer that registered this target before discarding it.
    /// Safe to repeat; registration and all target-bound resources are released.
    pub fn retire(&mut self, render: &RenderState) {
        if let Some(id) = self.id.take() {
            render.renderer.write().free_texture(&id);
        }
        self.pass = None;
        self.view = None;
        self.texture = None;
    }
}
