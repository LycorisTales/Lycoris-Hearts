use super::*;
use crate::particles::parameters;

#[test]
fn additional_scalar_particle_writes_reach_spawn_and_pool_consumers() -> io::Result<()> {
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("fixture parameters refused"))?;

    // The scalar launch handlers address the same first float that the
    // vector setters write; both representations must stay in step.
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
    // Setting a span alone cannot add a texture record to a dot pool.
    assert_eq!(crate::particles::spawn::spawn_knuth_draws(&p), 0);
    p.renderer = 3;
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

#[derive(Default)]
struct MapAssets {
    installs: usize,
    samples: Vec<(Option<f32>, bool)>,
}

impl EventAssets for MapAssets {
    crate::world::background_global::empty_controller_fixture!();

    fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
        Ok(Some(8))
    }

    fn map_particle_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<std::sync::Arc<crate::world::MapParticlePack>>> {
        assert_eq!(map, MAP);
        self.installs += 1;
        let mut entry = tree_entry(1)?;
        entry.parameters.rate = 30.;
        entry.parameters.rate_percent = 100.;
        entry.parameters.life_param = 100.;
        Ok(Some(std::sync::Arc::new(pack(vec![entry]))))
    }

    fn sample_map_particles_with_camera(
        &mut self,
        _: &crate::world::MapParticlePack,
        frame: Option<f32>,
        day: Option<f32>,
        _: &[crate::world::map_object_animation::Frame],
        _: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        _: &mut [f32; 3],
        _: Option<crate::world::background_vibration::RootPosition>,
        _: Option<crate::particles::frame::CameraFrame>,
        _: &[bool],
    ) -> io::Result<Vec<ParticleFrame>> {
        self.samples.push((frame, day.is_some()));
        Ok(Vec::new())
    }
}

fn particle_world(slot: usize) -> World {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    let mut world = World::new(lycoris_core::GameBuild::Debug, Default::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|i| BackgroundSlot {
        map: if i == slot { MAP as u16 } else { 0 },
        status: if i == slot { 4 } else { 0 },
        flags: 0,
        resource: (i == slot).then_some(crate::world::MapResource {
            map: MAP,
            serial: 1,
            disk: None,
        }),
    }));
    world
}

fn step_particles(world: &mut World, assets: &mut MapAssets) -> io::Result<()> {
    world.map_particles_stage(assets)?;
    world.map_particle_frames(assets)?;
    world.particles_stage(1., None);
    Ok(())
}

#[test]
fn primary_tree_runs_through_the_packing_wait_and_keeps_its_pool_on_setting_map() -> io::Result<()>
{
    use crate::world::{MapTransition, map_change};
    let mut world = particle_world(0);
    let mut assets = MapAssets::default();
    // A picture can still name a map whose replacement is only raw data.
    world.map.displayed = Some(MAP);
    step_particles(&mut world, &mut assets)?;
    assert_eq!(assets.installs, 0);
    assert!(world.particles.emitters.is_empty());

    // Keep an explicit packing request pending until the test completes it.
    world.packing_files.load(1, MAP as u16, Some(8), true);
    world.map.displayed = Some(MAP + 1);
    world.map.transition = Some(MapTransition {
        from_slot: 1,
        to_slot: 0,
        map: MAP,
        started_tick: 0,
        fade_frames: 0,
        state: 6,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    for _ in 0..5 {
        map_change::process(&mut world, &mut assets)?;
        assert_eq!(world.map.transition.unwrap().state, 7);
        assert_eq!(world.map.displayed, Some(MAP + 1));
        world.map.animation.run(1.);
        step_particles(&mut world, &mut assets)?;
    }
    assert_eq!(assets.samples, [(None, false); 5]);
    assert_eq!(world.map.animation.frame, 0.);
    assert_eq!(world.particles.live_elements(), 2);
    assert_eq!(world.particles.emitters[0].accumulator, 0.5);
    let age = world.particles.emitters[0].age;

    let (row, _, _, generation) = world.packing_files.pending().next().unwrap();
    world
        .packing_files
        .complete(row, generation, vec![0; 8].into())?;
    map_change::process(&mut world, &mut assets)?;
    assert_eq!(world.map.displayed, Some(MAP));
    world.map.animation.run(1.);
    step_particles(&mut world, &mut assets)?;
    assert_eq!(assets.samples.last(), Some(&(Some(0.), true)));
    assert_eq!(assets.installs, 1);
    assert_eq!(world.particles.emitters.len(), 1);
    assert!(world.particles.emitters[0].age > age);
    assert_eq!(world.particles.live_elements(), 3);
    Ok(())
}

#[test]
fn staged_tree_starts_emitting_on_primary_attachment_and_retires_on_detach() -> io::Result<()> {
    let mut assets = MapAssets::default();
    let mut world = particle_world(1);
    assert!(world.map.slots.attach_main(1));
    step_particles(&mut world, &mut assets)?;
    assert_eq!(world.particles.emitters[0].age, 0.);
    assert_eq!(world.staged_particle_owners.len(), 1);
    assert!(world.map.slots.swap_bg_data(1, true));
    step_particles(&mut world, &mut assets)?;
    assert!(world.staged_particle_owners.is_empty());
    assert_eq!(
        world.particles.emitters[0].age,
        crate::particles::step::FRAME_DT
    );
    assert_eq!(assets.installs, 1);
    world.map.displayed = Some(MAP);
    assert!(world.map.slots.swap_bg_data(1, false));
    step_particles(&mut world, &mut assets)?;
    assert!(world.particles.emitters.is_empty());
    assert!(world.map_particle_owner.is_none());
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
            tree_key: (1, 0),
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

#[test]
fn same_number_trees_keep_independent_particle_lifetimes() -> io::Result<()> {
    let mut assets = MapAssets::default();
    let mut world = particle_world(0);
    let mut slots = world.map.slots.slots().clone();
    slots[0].status = 0x40;
    slots[1] = slots[0].clone();
    slots[1].resource.as_mut().unwrap().serial = 2;
    world.map.slots = crate::background::BackgroundSlots::from_slots(slots);
    world.map_particles_stage(&mut assets)?;
    assert_eq!(world.particles.emitters.len(), 2);
    assert_eq!(assets.installs, 2);
    let first = world.map_particle_owner.as_ref().unwrap().emitters[0];
    world.particles.emitters[first].age = 7.;
    world.map.slots.swap(0, 1);
    world.map_particles_stage(&mut assets)?;
    assert_eq!(assets.installs, 2);
    assert_eq!(world.map_particle_owner.as_ref().unwrap().tree_key.0, 2);
    assert_eq!(world.particles.emitters[first].age, 7.);
    let resource = world.map.slots.slots()[0].resource.unwrap();
    world
        .object_registration
        .register_map_tree(resource, true)?;
    world.map_particles_stage(&mut assets)?;
    assert_eq!(assets.installs, 3);
    assert_eq!(world.particles.emitters.len(), 2);
    Ok(())
}

#[test]
fn clearing_live_particles_preserves_clock_cursor_and_other_owners() -> io::Result<()> {
    let mut particles = crate::particles::ParticleWorld::new(1, 2);
    let a = particles.add_tree(&[tree_entry(1)?])?;
    let b = particles.add_tree(&[tree_entry(2)?])?;
    let engine = particles.emitters[a[0]].engine;
    let other = particles.emitters[b[0]].engine;
    particles.emitters[a[0]].age = 4.;
    particles.emitters[a[0]].accumulator = 0.25;
    particles.engines[engine].pool.allocate().unwrap();
    particles.engines[other].pool.allocate().unwrap();
    particles.clear_live_particles(&a)?;
    assert_eq!(particles.engines[engine].pool.live(), 0);
    assert_eq!(particles.engines[engine].pool.cursor(), 1);
    assert_eq!(particles.engines[other].pool.live(), 1);
    assert_eq!(particles.emitters[a[0]].age, 4.);
    assert_eq!(particles.emitters[a[0]].accumulator, 0.25);
    Ok(())
}

#[test]
fn task_snapshot_survives_removal_and_index_reuse() -> io::Result<()> {
    let mut particles = crate::particles::ParticleWorld::new(1, 2);
    let first = particles.add_tree(&[tree_entry(1)?])?;
    particles.add_tree(&[tree_entry(2)?])?;
    particles.begin_dispatch();
    particles.remove_tree(&first)?;
    let later = particles.add_tree(&[tree_entry(3)?])?[0];
    particles.tick_frames(1., None);
    assert!(particles.emitters[0].age > 0.);
    assert_eq!(particles.emitters[later].age, 0.);
    particles.begin_dispatch();
    particles.tick_frames(1., None);
    assert!(particles.emitters[later].age > 0.);
    Ok(())
}
