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
        depth_always: false,
        depth_write: false,
        alpha_masked: false,
        samples: Vec::new(),
        drawing_frame: false,
    }
}

#[test]
fn fixed_strips_keep_world_positions_uv_colour_and_render_state() -> io::Result<()> {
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

#[test]
fn effect_strips_carry_their_depth_test_and_writes() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    append_content(&[ribbon()], SceneOptions::default(), &mut build)?;
    assert!(!build.items[0].key.depth_always && !build.items[0].key.depth_write);
    let mut draw = ribbon();
    draw.depth_always = true;
    draw.depth_write = true;
    let mut build = ParticleBuild::default();
    append_content(&[draw], SceneOptions::default(), &mut build)?;
    assert_eq!(build.paint[0].zmsk, Some(false));
    assert!(build.items[0].key.depth_always && build.items[0].key.depth_write);
    Ok(())
}

#[test]
fn alpha_masked_strips_keep_the_frame_alpha() -> io::Result<()> {
    let plain = ribbon();
    let masked = TailDraw {
        alpha_masked: true,
        ..ribbon()
    };
    let mut build = ParticleBuild::default();
    append_content(&[plain, masked], SceneOptions::default(), &mut build)?;
    assert!(!build.items[0].key.alpha_masked);
    assert!(build.items[1].key.alpha_masked);
    assert_ne!(build.items[0].key, build.items[1].key);
    // An Alpha strip (slot 2) blends in hardware when masked, exactly when not.
    let alpha = |alpha_masked| TailDraw {
        transparent_mode: 2,
        alpha_masked,
        ..ribbon()
    };
    let mut build = ParticleBuild::default();
    append_content(
        &[alpha(false), alpha(true)],
        SceneOptions::default(),
        &mut build,
    )?;
    assert_eq!(build.items[1].key.blend, BlendMode::Alpha);
    assert!(build.items[0].key.exact_alpha());
    assert!(build.items[1].key.hardware_alpha && !build.items[1].key.exact_alpha());
    Ok(())
}

#[test]
fn drawing_frame_strips_paint_after_the_bucket_8_copy() -> io::Result<()> {
    let draw = TailDraw {
        transparent_mode: 2,
        alpha_masked: true,
        samples: vec![[0.0; 3]; 4],
        drawing_frame: true,
        ..ribbon()
    };
    let mut build = ParticleBuild::default();
    append_content(&[draw], SceneOptions::default(), &mut build)?;
    assert_eq!(build.tail_screens, [TailFrame::Drawing]);
    assert_eq!(build.paint[0].bucket, bucket::SPECIAL_TEXTURE);
    let flags = u32::from_le_bytes(build.tail_vertex_bytes[24..28].try_into().unwrap());
    let both = FLAG_DISPLAYED_FRAME | FLAG_DRAWING_FRAME;
    assert_eq!(flags & both, both);
    Ok(())
}

#[test]
fn displayed_frame_strips_carry_their_sample_points() -> io::Result<()> {
    let samples: Vec<[f32; 3]> = (0..4).map(|i| [i as f32, 2.0, 3.0]).collect();
    let draw = TailDraw {
        transparent_mode: 2,
        alpha_masked: true,
        samples: samples.clone(),
        ..ribbon()
    };
    let mut build = ParticleBuild::default();
    append_content(&[draw.clone()], SceneOptions::default(), &mut build)?;
    assert!(build.items[0].key.textured);
    assert_eq!(build.tail_screens, [TailFrame::Displayed]);
    for (bytes, sample) in build
        .tail_vertex_bytes
        .chunks_exact(VERTEX_STRIDE_BYTES)
        .zip(&samples)
    {
        let flags = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        assert_eq!(
            flags & (FLAG_DISPLAYED_FRAME | FLAG_TEXTURED | FLAG_ALPHA_TEST),
            FLAG_DISPLAYED_FRAME | FLAG_TEXTURED
        );
        for (lane, value) in sample.iter().enumerate() {
            let at = 28 + lane * 4;
            assert_eq!(
                f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()),
                *value
            );
        }
    }
    let short = TailDraw {
        samples: samples[..3].to_vec(),
        ..draw
    };
    assert!(
        append_content(
            &[short],
            SceneOptions::default(),
            &mut ParticleBuild::default()
        )
        .is_err()
    );
    Ok(())
}

/// Every strip the KH2 effects build (any blend slot, depth test and write,
/// texture, fog, strength) draws with a prewarmed pipeline.
#[test]
fn effect_strip_pipelines_are_prewarmed() -> io::Result<()> {
    let options = SceneOptions::default();
    let prewarmed: Vec<PipelineKey> = pipeline_keys().chain(effect_strip_keys(options)).collect();
    let texture = Arc::new(TailTexture {
        bytes: vec![0; 16].into(),
        content_digest: "t".into(),
        fis_offset: 0,
        csa: 0,
        width: 2,
        height: 2,
        raw_rgba: true,
        clamp: true,
    });
    let mut checked = 0;
    for mode in 1..12u8 {
        for bits in 0..32u8 {
            let draw = TailDraw {
                transparent_mode: mode,
                texture: (bits & 1 != 0).then(|| Arc::clone(&texture)),
                fog: bits & 2 != 0,
                depth_always: bits & 4 != 0,
                depth_write: bits & 8 != 0,
                forced_transparent: false,
                alpha: if bits & 16 != 0 { 1.0 } else { 0.5 },
                alpha_masked: true,
                ..ribbon()
            };
            let mut build = ParticleBuild::default();
            if append_content(&[draw], options, &mut build).is_err() {
                continue;
            }
            for item in &build.items {
                assert!(
                    prewarmed.contains(&item.key),
                    "{mode} {bits}: {:?}",
                    item.key
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
    let extra = effect_strip_keys(options);
    assert!(extra.iter().all(|key| key.alpha_masked));
    eprintln!("effect strip keys: {}", extra.len());
    Ok(())
}
