//! Independent framebuffer-alpha oracle for USA22E140/23F7B4 and313478.
use super::*;
use crate::{
    shadow_pass::{self, SceneShadowDraw, ShadowPhase},
    shadow_resolve::ShadowResolve,
    shadow_volume::ShadowVolume,
};
use egui_wgpu::wgpu;
use lycoris_engine::animation_shadow::ShadowObject;
use std::error::Error;

const SIDE: u32 = 64;
const RGB: [u8; 3] = [120, 90, 70];
const PRIMARY: [u8; 3] = [19, 51, 43];
const CLIP: lycoris_assets::skin::MatrixRows = [
    [1., 0., 0., 0.],
    [0., -1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];
const RIGHT: [[f32; 3]; 3] = [[-0.15, -0.7, 0.25], [0.85, -0.7, 0.25], [0.35, 0.75, 0.25]];
const LEFT: [[f32; 3]; 3] = [[-0.95, -0.7, 0.25], [-0.25, -0.7, 0.25], [-0.6, 0.75, 0.25]];
const MIDDLE: [[f32; 3]; 3] = [[-0.65, -0.7, 0.25], [0.25, -0.7, 0.25], [-0.2, 0.75, 0.25]];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    ThreeChildren,
    ChildOnly,
    UnprimedPrimary,
    LastChildClipped,
}

struct Harness {
    samples: u32,
    zero: wgpu::TextureView,
    one: wgpu::TextureView,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    depth: wgpu::TextureView,
    readback: wgpu::Buffer,
    volume: ShadowVolume,
    colour: ShadowResolve,
    bindings: shadow_pass::SceneBindCache,
    later_mesh: wgpu::RenderPipeline,
}

impl Harness {
    fn new(device: &wgpu::Device, samples: u32) -> Self {
        let texture = |format, count, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("USA grouped shadow counter oracle"),
                size: wgpu::Extent3d {
                    width: SIDE,
                    height: SIDE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let zero = texture(wgpu::TextureFormat::Rgba8Unorm, samples, usage)
            .create_view(&Default::default());
        let one = texture(wgpu::TextureFormat::Rgba8Unorm, samples, usage)
            .create_view(&Default::default());
        let output = texture(
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let output_view = output.create_view(&Default::default());
        let depth = texture(
            wgpu::TextureFormat::Depth24PlusStencil8,
            samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("USA counter oracle readback"),
            size: u64::from(SIDE * SIDE * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("later native FBA0 opaque polygon"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
@vertex fn vertex(@builtin(vertex_index) index:u32)->@builtin(position) vec4<f32> {
    let p=array<vec2<f32>,3>(vec2(-0.95,-0.7),vec2(-0.25,-0.7),vec2(-0.6,0.75));
    return vec4(p[index].x,-p[index].y,0.2,1.);
}
@fragment fn fragment()->@location(0) vec4<f32> { return vec4(69.,44.,17.,21.)/255.; }
"#
                .into(),
            ),
        });
        let mut state = crate::shadow_stencil::counter_state();
        state.stencil = wgpu::StencilState::default();
        state.depth_write_enabled = Some(true);
        let later_mesh = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("later native FBA0 opaque polygon"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: Some(state),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Self {
            samples,
            zero,
            one,
            output,
            output_view,
            depth,
            readback,
            volume: ShadowVolume::new(device, samples),
            colour: ShadowResolve::new(device, samples),
            bindings: Default::default(),
            later_mesh,
        }
    }

    fn check(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        case: Case,
        seed: u8,
        receiver: f32,
        fba: bool,
        clear: bool,
        scissor: Option<[u32; 4]>,
    ) -> Result<(), Box<dyn Error>> {
        let flatten = lycoris_assets::shadow::flatten_matrix(
            lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
            [0., 0., 1., -0.75],
        )?;
        let mut casters = Vec::new();
        let mut plan = shadow_pass::SceneShadowPlan::default();
        // Deliberately submit records in reverse. Native Add order is nodes
        //2/3/4, followed by primary1; the oracle below never reads the plan.
        for node in [1usize, 4, 3, 2] {
            let mut vertices = match node {
                1 | 4 => RIGHT.to_vec(),
                2 => LEFT.to_vec(),
                _ => MIDDLE.to_vec(),
            };
            if case == Case::LastChildClipped && node == 4 {
                for vertex in &mut vertices {
                    vertex[0] += 4.;
                }
            }
            let caster = casters.len();
            casters.push(RetainedShadow {
                framebuffer_alpha_msb: fba,
                native: ShadowObject {
                    tree_offset: 128,
                    node,
                    primary: 1,
                    class: ShadowClass::Volume,
                },
                model_index: 2,
                registration: 9,
                sorted_at_map_attach: false,
                records: Vec::new(),
                projected_parameters: None,
                attachment: None,
                mesh_segment: 0,
                flags: 0x4000,
                parameters: None,
                vertices: vertices.clone(),
                shadow_position: [0.; 3],
                caster_position: [0.; 3],
                caster_light_mask: 1,
                probe_y_offset: 0.,
                root_local_y: 0.,
                programmable_colour_rate: [1.; 4],
            });
            plan.selected_slots.push((caster, 1));
            if (case == Case::ChildOnly && node == 1)
                || (case == Case::UnprimedPrimary && node != 1)
            {
                continue;
            }
            plan.draws.push(SceneShadowDraw {
                setup: shadow_pass::SCENE_COUNTER_SETUP,
                phase: ShadowPhase::COLOUR,
                light_rank: 0,
                vertices: lycoris_assets::shadow::volume_vertices(
                    &vertices,
                    &[[0, 1, 2]],
                    &flatten,
                    1,
                )?,
                rgb: if node == 1 { PRIMARY } else { [210, 5, 160] },
                alpha: if node == 1 { 56 } else { 113 },
                light_index: 0,
                plane: [0., 0., 1., -0.75],
                caster_node: node as i32,
                caster,
                identity: node as u64,
            });
        }
        arrange(&casters, &mut plan)?;
        assert_eq!(
            plan.draws.len(),
            match case {
                Case::ChildOnly => 3,
                Case::UnprimedPrimary => 1,
                _ => 4,
            }
        );
        let mut submissions = Vec::new();
        for draw in &plan.draws {
            submissions.push(
                self.volume
                    .upload(device, &draw.vertices, &CLIP, 24)?
                    .ok_or("counter oracle volume absent")?,
            );
        }
        let references: Vec<_> = submissions
            .iter()
            .map(|submission| vec![submission])
            .collect();
        let batches: Vec<_> = references
            .iter()
            .zip(&plan.draws)
            .map(|(volumes, draw)| shadow_pass::SceneBatch {
                volumes,
                rgb: draw.rgb,
                alpha: draw.alpha,
                setup: draw.setup,
                phase: draw.phase,
            })
            .collect();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("source receiver alpha with retained low nibble"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.zero,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(RGB[0]) / 255.,
                            g: f64::from(RGB[1]) / 255.,
                            b: f64::from(RGB[2]) / 255.,
                            a: f64::from(seed) / 255.,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(receiver),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                ..Default::default()
            });
        }
        let slot = shadow_pass::encode_scene_slots(
            device,
            &mut encoder,
            &self.colour,
            &self.volume,
            shadow_pass::SceneTargets {
                scissor,
                colour: [&self.zero, &self.one],
                resolved: &self.output_view,
                depth: &self.depth,
                viewport: Some([SIDE, SIDE]),
                samples: self.samples,
                bindings: Some(&mut self.bindings),
                whole_target_copy: false,
            },
            &batches,
            4,
        )?;
        if clear {
            let colour = if self.samples == 1 {
                &self.output_view
            } else if slot == 0 {
                &self.zero
            } else {
                &self.one
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("source stencil clear followed by ordinary actor"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: colour,
                    depth_slice: None,
                    resolve_target: (self.samples > 1).then_some(&self.output_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                ..Default::default()
            });
            if let Some([x, y, w, h]) = scissor {
                pass.set_scissor_rect(x, y, w, h);
            }
            self.colour.clear_alpha128(&mut pass);
            pass.set_pipeline(&self.later_mesh);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIDE * 4),
                    rows_per_image: Some(SIDE),
                },
            },
            self.output.size(),
        );
        queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receive.recv()??;
        let bytes = self.readback.slice(..).get_mapped_range()?;
        let mut checked = 0;
        for (index, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let px = index as u32 % SIDE;
            let py = index as u32 / SIDE;
            let x = (px as f32 + 0.5) / 32. - 1.;
            let y = (py as f32 + 0.5) / 32. - 1.;
            let in_rect = scissor
                .is_none_or(|[sx, sy, w, h]| px >= sx && px < sx + w && py >= sy && py < sy + h);
            let (left, left_edge) = coverage(&LEFT, x, y);
            let (_, middle_edge) = coverage(&MIDDLE, x, y);
            let (right, right_edge) = coverage(&RIGHT, x, y);
            if in_rect && (left_edge || middle_edge || right_edge) {
                continue;
            }
            let mut expected = [RGB[0], RGB[1], RGB[2], seed];
            if in_rect {
                // Literal retail sequence: every child resets to0x70. Only
                // the last child's triangles remain when primary1 paints.
                let mut alpha = if case == Case::UnprimedPrimary {
                    seed
                } else {
                    112
                };
                let step = |alpha: u8, front: bool| -> u8 {
                    ((((alpha >> 4).wrapping_add(if front { 1 } else { 15 })) & 15) << 4) as u8
                };
                if case != Case::UnprimedPrimary && case != Case::LastChildClipped && right {
                    if 0.25 < receiver {
                        alpha = step(alpha, true);
                    }
                    if 0.75 < receiver {
                        alpha = step(alpha, false);
                    }
                }
                if case != Case::ChildOnly && right {
                    if 0.25 < receiver {
                        alpha = step(alpha, true);
                    }
                    if 0.75 < receiver {
                        alpha = step(alpha, false);
                    }
                }
                expected[3] = alpha;
                if case != Case::ChildOnly && alpha & 128 != 0 {
                    for lane in 0..3 {
                        // GS signed arithmetic floors negative fractions.
                        let numerator = (i32::from(PRIMARY[lane]) - i32::from(RGB[lane])) * 56;
                        expected[lane] = (i32::from(RGB[lane]) + numerator.div_euclid(128)) as u8;
                    }
                    expected[3] = 56 | if fba { 128 } else { 0 };
                }
                if clear {
                    expected[3] = 128;
                    if left && 0.2 < receiver {
                        expected = [69, 44, 17, 21];
                    }
                }
            }
            assert_eq!(
                *pixel, expected,
                "USA {case:?} {}x seed={seed} receiver={receiver} FBA={fba} clear={clear} scissor={scissor:?} pixel({px},{py})",
                self.samples
            );
            checked += 1;
        }
        assert!(
            checked > 1800,
            "oracle checks the full target away from triangle edges"
        );
        drop(bytes);
        self.readback.unmap();
        Ok(())
    }
}

fn coverage(triangle: &[[f32; 3]; 3], x: f32, y: f32) -> (bool, bool) {
    let mut inside = true;
    let mut edge = false;
    for i in 0..3 {
        let a = triangle[i];
        let b = triangle[(i + 1) % 3];
        let cross = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        inside &= cross > 0.;
        edge |= cross.abs() < 0.055;
    }
    (inside, edge)
}

#[test]
#[ignore = "requires DX12 and Vulkan; checks native multi-child resets and raw framebuffer alpha"]
fn usa_grouped_volume_counter_resets_alpha_clear_and_fba_match_gpu() -> Result<(), Box<dyn Error>> {
    let mut cases = 0;
    for backend in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let mut descriptor = wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        let dxc = if backend == wgpu::Backends::DX12 {
            crate::configured_dynamic_dxc_path()?
        } else {
            None
        };
        crate::apply_dynamic_dxc_override(&mut descriptor, dxc.as_deref());
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        eprintln!("USA counter alpha GPU {:?}", adapter.get_info());
        for samples in [1, 4] {
            let mut harness = Harness::new(&device, samples);
            for scissor in [None, Some([8, 12, 48, 40])] {
                for receiver in [0.1, 0.25, 0.5, 0.75, 0.9] {
                    for fba in [false, true] {
                        for clear in [false, true] {
                            harness.check(
                                &device,
                                &queue,
                                Case::ThreeChildren,
                                33,
                                receiver,
                                fba,
                                clear,
                                scissor,
                            )?;
                            cases += 1;
                        }
                        harness.check(
                            &device,
                            &queue,
                            Case::LastChildClipped,
                            33,
                            receiver,
                            fba,
                            false,
                            scissor,
                        )?;
                        cases += 1;
                    }
                    harness.check(
                        &device,
                        &queue,
                        Case::ChildOnly,
                        33,
                        receiver,
                        true,
                        false,
                        scissor,
                    )?;
                    cases += 1;
                    for seed in [33, 177] {
                        harness.check(
                            &device,
                            &queue,
                            Case::UnprimedPrimary,
                            seed,
                            receiver,
                            true,
                            false,
                            scissor,
                        )?;
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 360);
    eprintln!(
        "USA shadow counter alpha: {cases} actual GPU cases, both backends,1x/4x, raw counter writes,3child resets, child-only, unprimed low bits, FBA, strict depth, clipping, letterbox clear and later FBA0 mesh"
    );
    Ok(())
}
