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
    expand_particle_corners(
        &build,
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        None,
        ParticleFrame::default(),
        &mut first,
    )?;
    expand_particle_corners(
        &build,
        [0.0, 0.0, 1.0],
        [0.0, -1.0, 0.0],
        None,
        ParticleFrame::default(),
        &mut rotated,
    )?;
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
