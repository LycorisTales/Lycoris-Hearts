use super::*;
use lycoris_engine::{actors::ActorId, tail_effects::TailVertex};

fn ribbon() -> TailDraw {
    TailDraw {
        owner: ActorId {
            index: 7,
            generation: 2,
        },
        serial: 42,
        id: 3,
        vertices: [
            ([-0.6, -0.3, 0.5], [0.0, 0.0]),
            ([-0.6, 0.3, 0.5], [0.0, 1.0]),
            ([0.6, -0.3, 0.5], [1.0, 0.0]),
            ([0.6, 0.3, 0.5], [1.0, 1.0]),
        ]
        .into_iter()
        .map(|(position, uv)| TailVertex {
            position,
            uv,
            rgba: [128, 40, 12, 160],
        })
        .collect(),
        texture: None,
        transparent_mode: 1,
        fog: true,
        forced_transparent: true,
        alpha: 0.5,
        sphere: [0.0, 0.0, 0.5, 1.0],
    }
}

fn content(tails: Vec<TailDraw>) -> SceneParticles {
    SceneParticles {
        tick: 1,
        page: None,
        sources: Vec::new(),
        tails,
        notes: Vec::new(),
    }
}

#[test]
fn fixed_strips_keep_world_positions_uv_colour_and_native_render_state() -> io::Result<()> {
    let draw = ribbon();
    let mut build = ParticleBuild::default();
    append_content(&[draw.clone()], SceneOptions::default(), &mut build)?;
    assert_eq!(
        build.positions,
        draw.vertices.iter().map(|v| v.position).collect::<Vec<_>>()
    );
    assert_eq!(build.items[0].triangles, [[0, 1, 2], [1, 2, 3]]);
    assert_eq!(build.paint[0].model_index, 0x8000_002a);
    assert_eq!(build.paint[0].blend, BlendMode::Add);
    assert_eq!(build.paint[0].bucket, bucket::BLENDED_DEFAULT);
    assert!(build.paint[0].two_sided);
    assert_eq!(build.paint[0].zmsk, Some(true));
    assert!(!build.paint[0].lit);
    let mut first = Vec::new();
    let mut rotated = Vec::new();
    expand_particle_corners(&build, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], &mut first)?;
    expand_particle_corners(&build, [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], &mut rotated)?;
    assert_eq!(
        first, rotated,
        "ribbon vertices must not follow billboard axes"
    );
    for (bytes, vertex) in first.chunks_exact(VERTEX_STRIDE_BYTES).zip(&draw.vertices) {
        for (lane, value) in vertex.position.iter().chain(&vertex.uv).enumerate() {
            assert_eq!(
                f32::from_le_bytes(bytes[lane * 4..lane * 4 + 4].try_into().unwrap()),
                *value
            );
        }
        assert_eq!(&bytes[20..24], &[128, 40, 12, 80]);
        assert_ne!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()) & 8, 0);
        assert_eq!(&bytes[28..], &[0; VERTEX_STRIDE_BYTES - 28]);
    }
    Ok(())
}

#[test]
fn settings_and_motion_change_content_and_empty_publication_removes_the_strips() -> io::Result<()> {
    let mut input = content(vec![ribbon()]);
    let original = input.digest();
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    assert_eq!(prepared.particles.items.len(), 1);
    input.tails[0].vertices[0].position[0] += 0.2;
    input.tails[0].fog = false;
    input.tails[0].transparent_mode = 0;
    input.tails[0].forced_transparent = false;
    input.tails[0].alpha = 1.0;
    assert_ne!(input.digest(), original);
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    let paint = &prepared.particles.paint[0];
    assert_eq!(paint.zmsk, Some(false));
    assert_eq!(paint.bucket, bucket::OPAQUE_DEFAULT);
    let bytes = &prepared.particles.tail_vertex_bytes;
    assert_eq!(
        f32::from_le_bytes(bytes[..4].try_into().unwrap()),
        input.tails[0].vertices[0].position[0]
    );
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()) & 8, 0);
    input.tails.clear();
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    assert!(prepared.particles.items.is_empty());
    assert!(prepared.particles.tail_vertex_bytes.is_empty());
    assert!(prepared.particles.tail_textures.is_empty());
    Ok(())
}

#[test]
fn incomplete_strip_and_invalid_registration_are_explicit_errors() {
    let mut draw = ribbon();
    draw.vertices.pop();
    assert!(
        append_content(
            &[draw],
            SceneOptions::default(),
            &mut ParticleBuild::default()
        )
        .is_err()
    );
    assert!(model_index(0x8000_0000).is_err());
    assert!(model_index(u64::MAX).is_err());
}

#[test]
fn mixed_particle_and_tail_registration_preserves_ordinary_births_and_tail_order() -> io::Result<()>
{
    let mut build = ParticleBuild::default();
    append_content(&[ribbon()], SceneOptions::default(), &mut build)?;
    let tail = build.paint[0].clone();
    let mut ordinary = tail.clone();
    ordinary.model_index = 7;
    let mut another = tail.clone();
    another.model_index = model_index(19)?;
    let mut boundary = ordinary.clone();
    boundary.model_index = 0x7fff_ffff;
    build.paint = vec![ordinary, tail, boundary, another];
    let mut births = BTreeMap::from([(7, 31), (0x7fff_ffff, 64)]);
    births.extend(registration_order(&build.paint));
    assert_eq!(births.get(&7), Some(&31));
    assert_eq!(births.get(&0x7fff_ffff), Some(&64));
    assert_eq!(births.get(&0x8000_002a), Some(&42));
    assert_eq!(births.get(&0x8000_0013), Some(&19));
    let mut native_order = births.into_iter().collect::<Vec<_>>();
    native_order.sort_by_key(|(_, serial)| *serial);
    assert_eq!(
        native_order
            .iter()
            .map(|(model, _)| *model)
            .collect::<Vec<_>>(),
        [0x8000_0013, 7, 0x8000_002a, 0x7fff_ffff]
    );
    Ok(())
}

#[test]
#[ignore = "requires GPU"]
fn gpu_tail_only_publication_rewrites_geometry_and_deletes_without_a_particle_owner()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let identity = lycoris_engine::dynamics::IDENTITY;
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
    let mut input = content(vec![ribbon()]);
    input.tails[0].fog = false;
    let extra = input.tails[0].vertices.clone();
    input.tails[0].vertices.extend(extra);
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    let target = CaptureTarget::console_draw_target();
    let mut retained = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &[],
        &[],
        target,
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    retained.render_frame(&device, &queue, &frame)?;
    let initial = retained.read_pixels(&device, &queue)?;
    assert!(
        initial.chunks_exact(4).any(|pixel| pixel[0] != 0),
        "the real strip must reach rasterization"
    );
    input.tails[0].vertices.truncate(4);
    for vertex in &mut input.tails[0].vertices {
        vertex.position[0] += 0.25;
    }
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    let change =
        retained.rewrite_scene_content(&device, &queue, &[], &[], None, Some(&prepared))?;
    assert!(change.particles_rewritten);
    retained.render_frame(&device, &queue, &frame)?;
    let moved = retained.read_pixels(&device, &queue)?;
    assert_ne!(moved, initial);
    let fresh = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &[],
        &[],
        target,
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    fresh.render_frame(&device, &queue, &frame)?;
    assert_eq!(moved, fresh.read_pixels(&device, &queue)?);
    input.tails.clear();
    prepared.prepare_with_particles(&[], &[], None, Some(&input))?;
    retained.rewrite_scene_content(&device, &queue, &[], &[], None, Some(&prepared))?;
    retained.render_frame(&device, &queue, &frame)?;
    assert!(
        retained
            .read_pixels(&device, &queue)?
            .chunks_exact(4)
            .all(|pixel| pixel[..3] == [0, 0, 0])
    );
    Ok(())
}
