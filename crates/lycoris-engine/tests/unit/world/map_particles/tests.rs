use super::*;
use crate::particles::parameters;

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
