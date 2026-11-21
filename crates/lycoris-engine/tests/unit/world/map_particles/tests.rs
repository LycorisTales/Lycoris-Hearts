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

const MAP: u32 = 31;

fn tree_entry(node_index: usize) -> io::Result<crate::particles::ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&8u32.to_le_bytes());
    let decoded = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter was refused"))?;
    Ok(crate::particles::ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        specified_camera: false,
        light_mask: 0,
        parameters: decoded,
        sequence: Vec::new(),
        loop_mode: lycoris_formats::fisp::LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: crate::particles::math::IDENTITY,
        engine_matrix: crate::particles::math::IDENTITY,
        engine_inverse: crate::particles::math::IDENTITY,
    })
}

fn pack(tree: Vec<crate::particles::ParticleTreeEmitter>) -> crate::world::MapParticlePack {
    crate::world::MapParticlePack {
        map: MAP,
        source_address: "fixture/3~0".to_owned(),
        content_digest: "fixture".to_owned(),
        package: std::sync::Arc::from(Vec::new()),
        animation: None,
        camera_hierarchy: None,
        materials: tree.iter().map(|_| None).collect(),
        tree,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        diagnostics: Vec::new(),
    }
}

/// A root and an emitter under it whose engine is `engine`.
fn engine_tree(
    engine: crate::background::VisibilityEngine,
) -> io::Result<crate::background::VisibilityTree> {
    use crate::background::{VisibilityEmitter, VisibilityObject};
    let mut emitter = VisibilityObject::new(b"EMIT", 0, 0x0a);
    emitter.parent = Some(0);
    emitter.emitter = Some(VisibilityEmitter {
        together: false,
        partner: None,
        engine: Some(engine),
    });
    crate::background::VisibilityTree::from_objects(
        vec![VisibilityObject::new(b"P", 0, 2), emitter],
        Vec::new(),
    )
}

fn request(name: &[u8], value: f32) -> crate::background::VisibilityRequest {
    let mut bytes = [0u8; crate::background::VISIBILITY_NAME_BYTES];
    bytes[..name.len()].copy_from_slice(name);
    crate::background::VisibilityRequest {
        slot: 0,
        target: crate::background::VisibilityTarget::Named,
        value,
        with_children: false,
        light_shadow_mode: None,
        name: bytes,
        name_len: name.len(),
    }
}

fn flags(
    pack: &crate::world::MapParticlePack,
    visibility: &crate::background::BackgroundVisibility,
    tree: &crate::background::VisibilityTree,
    inputs: &crate::background::VisibilityInputs,
    state: &crate::background::ObjectVisibility,
    slot: usize,
) -> io::Result<u16> {
    visibility_flags(pack, visibility, Some((tree, inputs, state, MAP)), slot)
}

#[test]
fn an_engine_takes_its_named_latch() -> io::Result<()> {
    let tree = engine_tree(crate::background::VisibilityEngine {
        parent: None,
        inherits: false,
        gated: false,
    })?;
    let pack = pack(vec![tree_entry(1)?]);
    let inputs = crate::background::VisibilityInputs::default();
    let mut state = crate::background::ObjectVisibility::default();
    let shown = crate::background::BackgroundVisibility::default();
    assert_eq!(flags(&pack, &shown, &tree, &inputs, &state, 0)?, 0);
    tree.resolve_named(&request(b"EMIT", 0.0), &inputs, MAP, &mut state)?;
    assert_eq!(flags(&pack, &shown, &tree, &inputs, &state, 0)?, 0x40);
    let mut hidden = crate::background::BackgroundVisibility::default();
    hidden.set_display(0, false);
    assert_eq!(flags(&pack, &hidden, &tree, &inputs, &state, 0)?, 0x41);
    tree.resolve_named(&request(b"EMIT", 1.0), &inputs, MAP, &mut state)?;
    assert_eq!(flags(&pack, &shown, &tree, &inputs, &state, 0)?, 0);
    Ok(())
}

#[test]
fn a_gated_engine_follows_its_parent_every_run() -> io::Result<()> {
    let tree = engine_tree(crate::background::VisibilityEngine {
        parent: Some(0),
        inherits: true,
        gated: true,
    })?;
    let pack = pack(vec![tree_entry(1)?]);
    let state = crate::background::ObjectVisibility::default();
    let shown = crate::background::BackgroundVisibility::default();
    let parent = |value: f32| crate::background::VisibilityInputs {
        sampled: vec![Some(value)],
        ..Default::default()
    };
    assert_eq!(flags(&pack, &shown, &tree, &parent(0.0), &state, 0)?, 0x40);
    assert_eq!(flags(&pack, &shown, &tree, &parent(1.0), &state, 0)?, 0);
    Ok(())
}

#[test]
fn no_tree_leaves_only_the_no_render_bit() -> io::Result<()> {
    let pack = pack(vec![tree_entry(1)?, tree_entry(9)?]);
    let mut visibility = crate::background::BackgroundVisibility::default();
    visibility.push(request(b"EMIT", 0.0), 8)?;
    assert_eq!(visibility_flags(&pack, &visibility, None, 0)?, 0);
    visibility.set_display(0, false);
    assert_eq!(visibility_flags(&pack, &visibility, None, 0)?, 1);
    // An entry outside the tree takes no bit 0x40 either.
    let tree = engine_tree(crate::background::VisibilityEngine {
        parent: None,
        inherits: false,
        gated: false,
    })?;
    let inputs = crate::background::VisibilityInputs::default();
    let mut state = crate::background::ObjectVisibility::default();
    tree.resolve_named(&request(b"EMIT", 0.0), &inputs, MAP, &mut state)?;
    let shown = crate::background::BackgroundVisibility::default();
    assert_eq!(flags(&pack, &shown, &tree, &inputs, &state, 0)?, 0x40);
    assert_eq!(flags(&pack, &shown, &tree, &inputs, &state, 1)?, 0);
    Ok(())
}

#[test]
fn a_staged_tree_draws_no_random_while_staged() -> io::Result<()> {
    struct Assets;
    impl EventAssets for Assets {}
    let mut entry = tree_entry(1)?;
    entry.parameters.rate = 120.0;
    entry.parameters.rate_percent = 75.0;
    entry.parameters.life_param = 100.0;
    let pack = std::sync::Arc::new(pack(vec![entry]));
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.particles = crate::particles::ParticleWorld::new(5, 9);
    let emitters = world.particles.add_tree(&pack.tree)?;
    world.staged_particle_owners.push((
        MAP,
        crate::world::MapParticleOwner {
            pack,
            emitters: emitters.clone(),
            locals: Vec::new(),
            euler: [0.0; 3],
            hidden: Vec::new(),
        },
    ));
    world.map_particle_frames(&mut Assets)?;
    assert_eq!(world.staged_particle_owners[0].1.hidden, [true]);
    let random = world.particles.random().parts();
    for _ in 0..6 {
        world.particles.tick(1.0 / 60.0);
    }
    assert_eq!(world.particles.random().parts(), random);
    assert_eq!(world.particles.live_elements(), 0);
    assert_eq!(world.particles.emitters[emitters[0]].age, 0.0);
    // Shown, it emits and draws again.
    world.particles.set_engine_visibility(emitters[0], 0);
    for _ in 0..6 {
        world.particles.tick(1.0 / 60.0);
    }
    assert_ne!(world.particles.random().parts(), random);
    assert!(world.particles.live_elements() > 0);
    Ok(())
}
