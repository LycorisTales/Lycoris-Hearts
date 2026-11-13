use super::*;
use lycoris_engine::{animation_colour::ColourObjectId, lens_flare::LensFlarePresentation};
use lycoris_formats::lens_flare::{Element, LensFlare, Shape};
use std::sync::Arc;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 448;

/// The render crate's pinhole: GS x = 2048 + 256 x / z, z_gs = 1e6 / z,
/// over a 640x448 window, so window pixels are target pixels.
fn camera() -> FlareCamera {
    FlareCamera {
        projection: [
            [256.0, 0.0, 2048.0, 0.0],
            [0.0, 256.0, 2048.0, 0.0],
            [0.0, 0.0, 0.0, 1.0e6],
            [0.0, 0.0, 1.0, 0.0],
        ],
        position: [0.0; 3],
        axis: [0.0, 0.0, 500.0],
        window: [1728.0, 1824.0, 2368.0, 2272.0],
        canvas: [1728.0, 1824.0, 2368.0, 2272.0],
        scale_278: 512.0,
        roll: 0.0,
        screen: [640, 448],
    }
}

fn source() -> crate::materials::LensFlareSource {
    let element = Element {
        position: 0.0,
        alpha: 0.5,
        shape: Shape::Circle {
            colours: [0x00FF_FFFF, 0x0080_8080, 0x0040_4040, 0x0020_2020],
            radius: 10.0,
            inner_width: 5.0,
            outer_width: 5.0,
        },
    };
    crate::materials::LensFlareSource {
        key: ("test".to_owned(), 0, 1),
        light: lycoris_render::lens_flare::FlareLight {
            position: [0.0, 0.0, 1024.0],
            colour: 0x00FF_FFFF,
            intensity: 1.0,
        },
        flare: LensFlarePresentation {
            id: ColourObjectId {
                tree_offset: 0,
                node: 1,
            },
            definition: Arc::new(LensFlare {
                colour: 0x00FF_FFFF,
                intensity: 1.0,
                flag_23c: false,
                screen_wash: false,
                elements: vec![element],
            }),
            streaks: vec![None].into(),
            coverage: None,
        },
        actor_slot: None,
        picture: None,
    }
}

fn texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// Clear colour to black and depth to `depth`, then run `frames` frames of
/// prepare, draw and store. Returns the centre pixel after the last frame.
fn run(depth: f32, frames: usize) -> Result<[u8; 4], Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let colour = texture(
        &device,
        crate::scene_pass::COLOUR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth_texture = texture(
        &device,
        crate::scene_pass::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let colour_view = colour.create_view(&Default::default());
    let depth_view = depth_texture.create_view(&Default::default());
    let depth_sample = depth_texture.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
    let mut pass = LensFlarePass::new(&device, 1);
    let sources = [source()];
    for _ in 0..frames {
        let drawn = pass.prepare(
            &device,
            &queue,
            &sources,
            &camera(),
            [0, 0, WIDTH, HEIGHT],
            [WIDTH, HEIGHT],
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(depth),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if drawn {
            pass.encode_draw(&mut encoder, &colour_view, None, [0, 0, WIDTH, HEIGHT]);
        }
        pass.encode_coverage(&device, &mut encoder, &depth_sample);
        queue.submit([encoder.finish()]);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(WIDTH * 4 * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        colour.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receiver.recv()??;
    let bytes = readback.slice(..).get_mapped_range()?;
    // One pixel up-left of the fan's centre vertex, inside its first triangle
    // band either way.
    let at = ((224 - 2) * WIDTH as usize + (320 + 2)) * 4;
    Ok([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[test]
fn a_clear_window_draws_from_the_second_frame_and_a_covered_one_never_does()
-> Result<(), Box<dyn std::error::Error>> {
    // Frame one only requests: coverage starts at zero, so the cleared
    // black (alpha 255) is untouched.
    assert_eq!(run(1.0, 1)?, [0, 0, 0, 255]);
    // Depth 1.0 is GS Z 0, behind the light's 976 everywhere: coverage 1.
    let lit = run(1.0, 2)?;
    // The fan near its centre: white at alpha 63 adds about 255*63/128, and
    // the frame's alpha takes As.
    assert!(lit[0] > 100 && lit[0] <= 126, "{lit:?}");
    assert_eq!(lit[0], lit[1]);
    assert_eq!(lit[3], 63);
    // Depth 0.0 is the nearest Z: every pixel is in front of the light.
    assert_eq!(run(0.0, 3)?, [0, 0, 0, 255]);
    Ok(())
}

/// A new investigator's first call only requests a readback; one restored
/// from a loaded state has made that call, so it requests the saved window,
/// draws at the saved coverage and counts its next readback normally.
#[test]
fn restored_investigator_keeps_saved_coverage_and_skips_the_first_run() {
    let saved = lycoris_engine::lens_flare::FlareCoverage {
        id: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        window: [0, 92],
        coverage: 0.25,
        tick: 7,
        actor_slot: None,
    };
    let mut restored = Investigator::restored(saved);
    restored.state.run(None);
    assert_eq!(restored.state.window(), [0, 92]);
    assert_eq!(restored.state.coverage, 0.25);
    restored.state.query.z = 1;
    restored.state.run(Some(&[0u32; 256]));
    assert_eq!(restored.state.coverage, 1.0);

    let mut fresh = Investigator::new();
    fresh.state.query.z = 1;
    fresh.state.run(Some(&[0u32; 256]));
    assert_eq!(fresh.state.coverage, 0.0);
}

/// A saved row seeds only the picture of its own boundary tick, and a
/// capture's rows name the map's flares by owner and a character's by slot.
#[test]
fn coverage_rows_seed_their_own_tick_and_key_map_and_character_flares() {
    let picture = |tick| {
        Arc::new(crate::materials::LensFlarePicture {
            epoch: 3,
            tick,
            map_owner: "map".to_owned(),
            report: None,
        })
    };
    let row = lycoris_engine::lens_flare::FlareCoverage {
        id: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        window: [4, 4],
        coverage: 0.5,
        tick: 7,
        actor_slot: None,
    };
    let mut restored = source();
    restored.flare.coverage = Some(row);
    restored.picture = Some(picture(7));
    assert_eq!(restored_row(&restored), Some(row));
    restored.picture = Some(picture(8));
    assert_eq!(restored_row(&restored), None);
    restored.picture = None;
    assert_eq!(restored_row(&restored), None);

    let mut investigators = BTreeMap::new();
    investigators.insert(("map".to_owned(), 0, 1), Investigator::restored(row));
    let mut character = Investigator::new();
    character.actor_slot = Some(5);
    investigators.insert(("actor slot 5".to_owned(), 16, 2), character);
    investigators.insert(("elsewhere".to_owned(), 0, 1), Investigator::new());
    let rows = coverage_rows(&investigators, &picture(9));
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.tick == 9));
    assert_eq!(rows[0].actor_slot, Some(5));
    assert_eq!(rows[0].id.tree_offset, 16);
    assert_eq!(rows[1].actor_slot, None);
    assert_eq!(rows[1].coverage, 0.5);
    assert_eq!(rows[1].window, [4, 4]);
}
