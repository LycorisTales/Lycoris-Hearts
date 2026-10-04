use super::*;
use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
use lycoris_render::particle_draw::{DrawElement, ElementShape, EngineDraw};

fn stationary_particle() -> SceneParticles {
    let colour = [255.0, 128.0, 16.0, 128.0];
    SceneParticles {
        tick: 1,
        page: Some(Arc::new(Vec::new())),
        sources: vec![ParticleSourceDraws {
            pack: Arc::new(lycoris_engine::world::MapParticlePack {
                camera_hierarchy: None,
                map: 0,
                source_address: "test/stationary-particle".into(),
                content_digest: "stationary-particle".into(),
                package: Arc::new(Vec::new()),
                animation: None,
                names: Vec::new(),
                visibility_nodes: Vec::new(),
                tree: Vec::new(),
                materials: Vec::new(),
                diagnostics: Vec::new(),
            }),
            draws: vec![EngineDraw {
                label: "stationary particle".into(),
                model_index: 2,
                node_index: 0,
                render_pass: 0,
                clone_passes: 0,
                bucket: lycoris_render::sprites::PARTICLE_BUCKET,
                blend: BlendMode::Add,
                textured: false,
                shape: ElementShape::Sprite,
                image: None,
                sphere: lycoris_render::paint::BoundingSphere {
                    center: [0.0, 0.0, 0.5],
                    radius: 0.4,
                },
                sphere_complete: true,
                elements: vec![DrawElement {
                    centre: [0.0, 0.0, 0.5],
                    tail: None,
                    rotation: [0.0, 1.0, 1.0],
                    colour,
                    tail_colour: None,
                    element_colour: colour,
                    tail_element_colour: None,
                    record_rgba: [1.0; 4],
                    corners: [[-0.25, -0.25], [0.25, -0.25], [-0.25, 0.25], [0.25, 0.25]],
                    uvs: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
                }],
                lit: false,
                light_rate: 0.0,
                position: [0.0; 3],
                light_mask: 0,
                programmable_colour_rate: [1.0; 4],
                colour_rate: None,
            }],
        }],
        tails: Vec::new(),
        notes: Vec::new(),
    }
}

fn coloured_pixels(pixels: &[u8]) -> usize {
    pixels
        .chunks_exact(4)
        .filter(|pixel| pixel[..3].iter().any(|channel| *channel != 0))
        .count()
}

#[test]
#[ignore = "requires GPU"]
fn native_point_particle_covers_one_raster_pixel_at_every_camera_distance()
-> Result<(), Box<dyn std::error::Error>> {
    let mut particles = stationary_particle();
    let draw = &mut particles.sources[0].draws[0];
    draw.shape = ElementShape::Point;
    draw.sphere.radius = 0.0;
    draw.elements[0].centre = [0.1234, -0.2317, 0.5];
    // These sprite-only lanes deliberately describe a huge quad. Program 3
    // must use only position and RGBA, with its one-pixel GS POINT primitive.
    draw.elements[0].rotation = [2.0, 400.0, 500.0];
    draw.elements[0].corners = [
        [-1000.0; 2],
        [1000.0, -1000.0],
        [-1000.0, 1000.0],
        [1000.0; 2],
    ];
    let centre = draw.elements[0].centre;
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare_with_particles(&[], &[], None, Some(&particles))?;
    let target = CaptureTarget::console_draw_target();
    let view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &[],
        &[],
        target,
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    for distance in [1.0, 4.0, 16.0] {
        let mut clip = identity;
        clip[3][3] = distance;
        let frame = FrameRequest {
            projected: &[],
            clip,
            view: identity,
            viewport: None,
            background: wgpu::Color::BLACK,
            shadows: &[],
            camera: None,
            focus: None,
            shadow_clip: None,
        };
        view.render_frame(&device, &queue, &frame)?;
        let pixels = view.read_pixels(&device, &queue)?;
        let lit: Vec<_> = pixels
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, pixel)| pixel[..3].iter().any(|lane| *lane != 0))
            .collect();
        assert_eq!(
            lit.len(),
            1,
            "POINT at clip W={distance} expanded beyond one native raster pixel"
        );
        let x = ((centre[0] / distance + 1.0) * target.width as f32 / 2.0).floor() as usize;
        let y = ((1.0 - centre[1] / distance) * target.height as f32 / 2.0).floor() as usize;
        assert_eq!(
            lit[0].0,
            y * target.width as usize + x,
            "native XY truncation selected the wrong pixel"
        );
    }
    Ok(())
}

/// The package stays registered while an ordinary node visibility change
/// shrinks, then restores, its vertex range. Particle content and camera stay
/// fixed throughout: replacing the flat buffer must still upload their
/// expanded corners at the new particle-tail offset.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and GPU"]
fn mesh_visibility_relayout_preserves_unchanged_particle_pixels()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::{source, ssf, vfs};

    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), source::DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"2139#0.1/1~0".parse()?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or("effect tree missing")?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let cross = tree
        .nodes
        .iter()
        .position(|node| {
            node.name.is_some_and(|name| {
                name.split(|byte| *byte == 0).next() == Some(b"cross02".as_slice())
            })
        })
        .ok_or("cross02 missing")? as u32;
    let mut visible = lycoris_render::pose::ScenePose::stored();
    visible.set_node_visibilities(tree.nodes.len(), [(cross, 1.0)])?;
    let mut hidden = visible.clone();
    hidden.set_node_visibilities(tree.nodes.len(), [(cross, 0.0)])?;

    // Keep the real mesh outside this fixed view, so only the stationary
    // particle contributes pixels. Its visibility still changes buffer size.
    let root = lycoris_assets::transform::translated_root([1000.0, 0.0, 1000.0])?;
    let packages = [package(1, &bytes)];
    let poses = [&visible, &hidden, &visible];
    let live = |index: usize| {
        [Some(LivePlacement {
            root,
            pose: poses[index],
            page: index as u64 + 1,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })]
    };
    let particles = stationary_particle();
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let frame = FrameRequest {
        projected: &[],
        clip: identity,
        view: identity,
        viewport: None,
        background: wgpu::Color::BLACK,
        shadows: &[],
        camera: None,
        focus: None,
        shadow_clip: None,
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare_with_particles(&packages, &live(0), None, Some(&particles))?;
    let mut retained = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &packages,
        &live(0),
        CaptureTarget::console_draw_target(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    retained.render_frame(&device, &queue, &frame)?;
    let initial = retained.read_pixels(&device, &queue)?;
    assert!(
        coloured_pixels(&initial) > 100,
        "particle must be visible before relayout"
    );
    let particle_key = retained.scene().particles.key.clone();
    let camera_axes = retained.scene().particle_axes.get();
    assert!(camera_axes.is_some());

    for step in 1..poses.len() {
        let live = live(step);
        let old_base = retained.scene().particle_offset.vertex_base;
        prepared.prepare_with_particles(&packages, &live, None, Some(&particles))?;
        let rewrite = retained.rewrite_scene_content(
            &device,
            &queue,
            &packages,
            &live,
            None,
            Some(&prepared),
        )?;
        assert!(rewrite.relaid_out, "visibility must force mesh relayout");
        assert!(
            !rewrite.particles_rewritten,
            "particle content must remain unchanged"
        );
        assert_eq!(retained.scene().particles.key, particle_key);
        assert_ne!(retained.scene().particle_offset.vertex_base, old_base);

        retained.render_frame(&device, &queue, &frame)?;
        let actual = retained.read_pixels(&device, &queue)?;
        let fresh = GeometryView::new_with_scene_content(
            &device,
            &queue,
            &packages,
            &live,
            CaptureTarget::console_draw_target(),
            SceneOptions::default(),
            None,
            Some(&prepared),
        )?;
        fresh.render_frame(&device, &queue, &frame)?;
        let expected = fresh.read_pixels(&device, &queue)?;
        assert_eq!(retained.scene().particle_axes.get(), camera_axes);
        assert!(
            coloured_pixels(&expected) > 100,
            "fresh particle must remain visible"
        );
        assert!(
            actual == expected,
            "relayout step {step}: retained particle has {} coloured pixels; fresh scene has {}",
            coloured_pixels(&actual),
            coloured_pixels(&expected),
        );
    }
    Ok(())
}
