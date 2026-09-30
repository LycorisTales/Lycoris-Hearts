use super::*;
use crate::particles::parameters;

#[test]
fn set_value_002340b0_writes_live_particle_fields_without_unit_conversion() -> io::Result<()> {
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("fixture parameters refused"))?;

    p.colour[3] = 27.0;
    assert!(
        ParticleWrite::Vector {
            id: 154,
            value: [-2.0, 3.0, 400.0]
        }
        .apply(&mut p)
    );
    assert_eq!(p.colour, [-2.0, 3.0, 400.0, 27.0]);
    assert!(
        ParticleWrite::Scalar {
            id: 156,
            value: -9.0
        }
        .apply(&mut p)
    );

    assert!(
        ParticleWrite::Vector {
            id: 158,
            value: [4.0, 5.0, 6.0]
        }
        .apply(&mut p)
    );
    assert_eq!(p.colour_range, [4.0, 5.0, 6.0, -9.0]);
    for id in [92, 94, 164, 168, 170, 174, 176] {
        assert!(ParticleWrite::Scalar { id, value: -12.5 }.apply(&mut p));
    }

    assert_eq!(p.rotation[1], -12.5);
    assert_eq!(p.rotation_speed[1], -12.5);
    assert_eq!(p.scale[0], -12.5);
    assert_eq!(p.scale_speed, [-12.5; 2]);
    assert_eq!((p.rate, p.rate_percent), (-12.5, -12.5));
    Ok(())
}

#[test]
fn additional_scalar_particle_writes_reach_spawn_and_pool_consumers() -> io::Result<()> {
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("fixture parameters refused"))?;

    // The scalar launch handlers address the same first float that the
    // native vector setters write; both representations must stay joined.
    for id in [115, 116] {
        assert!(ParticleWrite::Scalar { id, value: 7.25 }.apply(&mut p));
        assert_eq!(p.launch_base[0], 7.25);
        assert_eq!(p.launch_scalars[0], 7.25);
    }
    for id in [117, 118] {
        assert!(ParticleWrite::Scalar { id, value: 1.5 }.apply(&mut p));
    }
    assert_eq!(p.launch_range[0], 1.5);
    assert_eq!(p.launch_scalars[1], 1.5);
    assert!(
        ParticleWrite::Scalar {
            id: 98,
            value: -0.75
        }
        .apply(&mut p)
    );
    assert_eq!(p.falloff, -0.75);
    p.colour_speed_range[3] = 0.75;
    p.colour_accel[3] = 0.5;
    for id in [181, 182] {
        assert!(
            ParticleWrite::Vector {
                id,
                value: [3., 4., 5.]
            }
            .apply(&mut p)
        );
        assert_eq!(p.colour_speed_range, [3., 4., 5., 0.75]);
    }
    for id in [185, 186] {
        assert!(
            ParticleWrite::Vector {
                id,
                value: [6., 7., 8.]
            }
            .apply(&mut p)
        );
        assert_eq!(p.colour_accel, [6., 7., 8., 0.5]);
    }
    // Native adds 0.5, truncates to a word,
    // then stores only the low byte. The spawn consumes base and span.
    assert!(
        ParticleWrite::Scalar {
            id: 265,
            value: 2.5
        }
        .apply(&mut p)
    );
    assert!(
        ParticleWrite::Scalar {
            id: 265,
            value: 1.2
        }
        .apply(&mut p)
    );
    assert_eq!(p.record[0], 1);
    assert!(
        ParticleWrite::Scalar {
            id: 265,
            value: 2.5
        }
        .apply(&mut p)
    );
    assert!(
        ParticleWrite::Scalar {
            id: 267,
            value: 257.0
        }
        .apply(&mut p)
    );
    assert_eq!(p.record, [3, 1, 0]);
    assert_eq!(crate::particles::spawn::spawn_knuth_draws(&p), 1);
    assert!(
        ParticleWrite::Scalar {
            id: 267,
            value: -0.5
        }
        .apply(&mut p)
    );
    assert_eq!(p.record[1], 0);
    assert_eq!(crate::particles::spawn::spawn_knuth_draws(&p), 0);

    // SetValue90 is a pool write, so it must not mutate emitter defaults.
    p.life = parameters::Life::Age;
    p.life_param = 10.0;
    p.rate = 0.0;
    p.volume = parameters::Volume::Point;
    let mut world = crate::particles::ParticleWorld::new(1, 2);
    let emitter = world.add_emitter(p, vec![], lycoris_formats::fisp::LoopMode::Restart)?;
    let engine = world.emitters[emitter].engine;
    assert!(!ParticleWrite::Scalar { id: 90, value: 2.0 }.apply_to(&mut world, emitter + 10));
    assert_eq!(world.engines[engine].life_param, 10.0);
    let mut together_parameters = world.emitters[emitter].parameters.clone();
    together_parameters.together = true;
    let together = world.add_emitter(
        together_parameters,
        vec![],
        lycoris_formats::fisp::LoopMode::Restart,
    )?;
    assert!(!ParticleWrite::Scalar { id: 90, value: 2.0 }.apply_to(&mut world, together));
    world.attach(together, emitter)?;
    let mut digest_world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    digest_world.particles = world.clone();
    let before_digest = digest_world.seeded_digest("snapshot".to_owned());
    assert!(ParticleWrite::Scalar { id: 90, value: 2.0 }.apply_to(&mut world, together));
    digest_world.particles = world.clone();
    assert_ne!(
        digest_world.seeded_digest("snapshot".to_owned()),
        before_digest
    );
    assert_eq!(world.emitters[emitter].parameters.life_param, 10.0);
    assert_eq!(world.engines[engine].life_param, 2.0);

    let slot = world.engines[engine].pool.allocate().unwrap();
    world.engines[engine].pool.owner[slot] = emitter as u16;
    world.engines[engine].pool.travel[slot][3] = 3.0;
    let mut restored = world.clone();
    world.tick(0.1);
    restored.tick(0.1);
    assert_eq!(world.engines[engine].pool.live(), 0);
    assert_eq!(restored.engines[engine].pool.live(), 0);
    assert_eq!(restored.engines[engine].life_param, 2.0);
    Ok(())
}

#[test]
fn setvalue_sibling_stores_and_launch_mode_seven_preserve_other_lanes() -> io::Result<()> {
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("fixture parameters refused"))?;

    for (pair, lane) in [
        (91, 0),
        (93, 1),
        (155, 2),
        (159, 3),
        (161, 4),
        (163, 5),
        (165, 6),
        (167, 7),
        (169, 8),
        (171, 9),
        (173, 10),
        (175, 11),
        (179, 12),
        (183, 13),
        (187, 14),
    ] {
        for id in [pair, pair + 1] {
            let value = -f32::from(id);
            assert!(ParticleWrite::Scalar { id, value }.apply(&mut p));
            let actual = [
                p.rate,
                p.rate_percent,
                p.colour[3],
                p.colour_range[3],
                p.rotation[0],
                p.rotation[1],
                p.rotation_speed[0],
                p.rotation_speed[1],
                p.scale[0],
                p.scale[1],
                p.scale_speed[0],
                p.scale_speed[1],
                p.colour_speed[3],
                p.colour_speed_range[3],
                p.colour_accel[3],
            ][lane];
            assert_eq!(actual, value, "SetValue id{id} destination{lane}");
        }
    }

    for id in [95, 96] {
        assert!(
            ParticleWrite::Vector {
                id,
                value: [11., 12., 13.]
            }
            .apply(&mut p)
        );
        assert_eq!(p.extent[..3], [11., 12., 13.]);
    }

    for id in [177, 178] {
        p.colour_speed[3] = 123.;
        assert!(
            ParticleWrite::Vector {
                id,
                value: [11., 12., 13.]
            }
            .apply(&mut p)
        );
        assert_eq!(p.colour_speed, [11., 12., 13., 123.]);
    }

    for id in [111, 112, 113, 114] {
        p.launch = parameters::Launch::PositionBasedXz;
        p.launch_base = [1., 2., 3., 4.];
        p.launch_range = [5., 6., 7., 8.];
        p.launch_scalars = [9., 10., 11.];
        assert!(
            ParticleWrite::Vector {
                id,
                value: [21., 22., 23.]
            }
            .apply(&mut p)
        );
        if id <= 112 {
            assert_eq!(p.launch_base, [1., 22., 3., 4.]);
            assert_eq!(p.launch_range, [5., 6., 7., 8.]);
        } else {
            assert_eq!(p.launch_range, [5., 22., 7., 8.]);
            assert_eq!(p.launch_base, [1., 2., 3., 4.]);
        }
        assert_eq!(p.launch_scalars, [9., 10., 11.]);
        p.launch = parameters::Launch::PositionBased;
        assert!(
            ParticleWrite::Vector {
                id,
                value: [21., 22., 23.]
            }
            .apply(&mut p)
        );
        if id <= 112 {
            assert_eq!(p.launch_base[..3], [21., 22., 23.]);
            assert_eq!(p.launch_scalars, [21., 10., 23.]);
        } else {
            assert_eq!(p.launch_range[..3], [21., 22., 23.]);
            assert_eq!(p.launch_scalars, [9., 21., 11.]);
        }
    }
    Ok(())
}
