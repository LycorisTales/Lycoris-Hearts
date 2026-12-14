use lycoris_engine::particles::{
    ParticleEvent, ParticleTreeEmitter, ParticleWorld, math, parameters,
};
use lycoris_formats::fisp::LoopMode;
use std::io;

fn emitter(node_index: usize, together: bool, partner: i32) -> io::Result<ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&4u32.to_le_bytes());
    payload[parameters::offsets::TOGETHER] = u8::from(together);
    payload[parameters::offsets::PARTNER_NODE..parameters::offsets::PARTNER_NODE + 4]
        .copy_from_slice(&partner.to_le_bytes());
    let decoded = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter was refused"))?;
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        specified_camera: false,
        light_mask: 0,
        parameters: decoded,
        sequence: Vec::new(),
        loop_mode: LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}

#[test]
fn linked_birth_completes_before_the_next_parent_and_survives_compaction() -> io::Result<()> {
    let mut parent = emitter(1, false, -1)?;
    parent.emitter_matrix[3][0] = 42.;
    parent.parameters.linked_birth = parameters::Inherit {
        node: Some(2),
        count: 1,
        flags: 1,
    };
    let mut child = emitter(2, false, -1)?;
    child.parameters.pool_size = 1;
    let mut world = ParticleWorld::new(0, 7);
    let old = world.add_tree(&[emitter(0, false, -1)?])?;
    world.add_tree(&[parent, child])?;
    world.remove_tree(&old)?;
    world.emit_now(0, 3, None);
    let owners: Vec<_> = world
        .report()
        .events
        .iter()
        .filter_map(|e| {
            if let ParticleEvent::Born { emitter, .. } = e {
                Some(*emitter)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(owners, [0, 1, 0, 0]);
    assert_eq!(world.engines[1].pool.position[0][0], 42.);
    Ok(())
}

fn births(world: &ParticleWorld) -> usize {
    world
        .report()
        .events
        .iter()
        .filter(|event| matches!(event, ParticleEvent::Born { .. }))
        .count()
}

/// A hidden or no-render engine's emitters skip their Run: no age, rate
/// clock, emission or Random draw. The engine's pool keeps ageing and its
/// matrix keeps following the frame writes.
#[test]
fn a_hidden_engine_stops_its_emitters_while_its_pool_ages() -> io::Result<()> {
    for flags in [0x40, 0x01] {
        let mut node = emitter(1, false, -1)?;
        node.parameters.rate = 120.0;
        node.parameters.rate_percent = 75.0;
        node.parameters.life = parameters::Life::Age;
        node.parameters.life_param = 0.15;
        let mut visible = ParticleWorld::new(5, 9);
        visible.add_tree(&[node])?;
        for _ in 0..3 {
            visible.tick(1.0 / 60.0);
        }
        assert!(visible.live_elements() > 0);
        let mut hidden = visible.clone();
        assert!(hidden.set_engine_visibility(0, flags));
        let mut drawn = Vec::new();
        hidden.sprite_elements(100, &mut drawn);
        assert!(
            drawn.is_empty(),
            "hiding omits already-live elements at once"
        );
        let random = hidden.random().parts();
        let (age, accumulator) = (hidden.emitters[0].age, hidden.emitters[0].accumulator);
        for tick in 0..12 {
            let mut matrix = math::IDENTITY;
            matrix[3][0] = tick as f32;
            visible.set_live_frame(0, matrix, Some(matrix));
            hidden.set_live_frame(0, matrix, Some(matrix));
            visible.tick(1.0 / 60.0);
            hidden.tick(1.0 / 60.0);
            assert_eq!(hidden.random().parts(), random, "flags {flags:#x}");
            assert_eq!(births(&hidden), 0);
            assert_eq!(hidden.emitters[0].age, age);
            assert_eq!(hidden.emitters[0].accumulator, accumulator);
            assert_eq!(visible.engines[0].matrix, hidden.engines[0].matrix);
        }
        // A life of 0.15 s is nine ticks: the hidden pool aged out.
        assert_eq!(hidden.live_elements(), 0);
        assert_ne!(visible.random().parts(), hidden.random().parts());
        // Shown, emission resumes from the held clock with no backlog.
        assert!(hidden.set_engine_visibility(0, 0));
        hidden.tick(1.0 / 60.0);
        assert!((1..=2).contains(&births(&hidden)));
        assert_ne!(hidden.random().parts(), random);
    }
    Ok(())
}

#[test]
fn a_together_emitter_stops_with_its_partner_engine() -> io::Result<()> {
    let mut together = emitter(2, true, 1)?;
    together.parameters.rate = 120.0;
    together.parameters.rate_percent = 75.0;
    let mut world = ParticleWorld::new(3, 9);
    let created = world.add_tree(&[emitter(1, false, -1)?, together])?;
    assert_eq!(
        world.emitters[created[1]].engine,
        world.emitters[created[0]].engine
    );
    // Only the partner writes the shared engine.
    assert!(!world.set_engine_visibility(created[1], 0x40));
    assert!(world.set_engine_visibility(created[0], 0x40));
    let random = world.random().parts();
    for _ in 0..6 {
        world.tick(1.0 / 60.0);
        assert_eq!(births(&world), 0);
    }
    assert_eq!(world.random().parts(), random);
    assert_eq!(world.emitters[created[1]].age, 0.0);
    assert!(world.set_engine_visibility(created[0], 0));
    world.tick(1.0 / 60.0);
    assert!(births(&world) > 0);
    Ok(())
}

#[test]
fn emit_now_still_emits_on_a_hidden_engine() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    world.add_tree(&[emitter(1, false, -1)?])?;
    assert!(world.set_engine_visibility(0, 0x40));
    assert_eq!(world.emit_now(0, 3, None), 3);
    assert_eq!(world.live_elements(), 3);
    Ok(())
}

#[test]
fn allocation_refusal_rolls_back_every_new_pool() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    world.add_tree(&[emitter(0, false, -1)?])?;
    let mut invalid = emitter(9, false, -1)?;
    invalid.parameters.pool_size = u32::MAX;
    assert!(world.add_tree(&[emitter(7, false, -1)?, invalid]).is_err());
    assert_eq!(world.emitters.len(), 1);
    assert_eq!(world.engines.len(), 1);
    Ok(())
}

/// The tree's second pass attaches a together emitter to its partner's
/// particle engine in node order; a null one leaves it engineless.
#[test]
fn together_emitters_take_their_partners_engine_in_node_order() -> io::Result<()> {
    use lycoris_engine::particles::NO_ENGINE;
    let mut world = ParticleWorld::new(3, 9);
    let created = world.add_tree(&[
        emitter(1, false, -1)?,
        emitter(2, true, 1)?, // owner
        emitter(3, true, 2)?, // earlier together partner: its engine
        emitter(4, true, 5)?, // later together partner: still null
        emitter(5, true, 9)?, // no emitter at node 9
        emitter(6, true, 6)?, // itself
    ])?;
    let engine = world.emitters[created[0]].engine;
    assert_eq!(world.emitters[created[1]].engine, engine);
    assert_eq!(world.emitters[created[2]].engine, engine);
    for index in &created[3..] {
        assert_eq!(world.emitters[*index].engine, NO_ENGINE);
    }
    assert_eq!(world.engines.len(), 1);
    // Run returns before the clock: an engineless emitter never ages.
    world.emitters[created[3]].parameters.rate = 120.0;
    world.tick(1.0 / 60.0);
    assert_eq!(world.emitters[created[3]].age, 0.0);
    assert_eq!(world.remove_tree(&created)?, [None; 6]);
    assert!(world.emitters.is_empty() && world.engines.is_empty());
    Ok(())
}

#[test]
fn tree_retirement_rebases_other_live_owners_without_resetting_rng() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    let removed = world.add_tree(&[emitter(0, false, -1)?, emitter(1, true, 0)?])?;
    let kept = world.add_tree(&[emitter(2, false, -1)?])?;
    let engine = world.emitters[kept[0]].engine;
    let slot = world.engines[engine]
        .pool
        .allocate()
        .ok_or_else(|| io::Error::other("missing slot"))?;
    world.engines[engine].pool.owner[slot] = u16::try_from(kept[0]).map_err(io::Error::other)?;
    world.engines[engine].pool.position[slot] = [5.0, 6.0, 7.0, 1.0];
    let _ = world.random_mut().unit();
    let random = world.random().parts();
    let mapping = world.remove_tree(&removed)?;
    assert_eq!(mapping, [None, None, Some(0)]);
    assert_eq!(world.emitters.len(), 1);
    assert_eq!(world.engines.len(), 1);
    assert_eq!(world.emitters[0].engine, 0);
    assert_eq!(world.engines[0].pool.owner[slot], 0);
    assert_eq!(world.engines[0].pool.position[slot], [5.0, 6.0, 7.0, 1.0]);
    assert_eq!(world.random().parts(), random);
    Ok(())
}

#[test]
fn displayed_map_constructs_runs_once_and_releases_particles_on_transition() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets {
        pack: Arc<MapParticlePack>,
        calls: usize,
    }
    impl EventAssets for Assets {
        crate::common::background::empty_controller_fixture!();

        fn map_particle_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            self.calls += 1;
            Ok((map == 6).then(|| Arc::clone(&self.pack)))
        }
    }
    let mut node = emitter(37, false, -1)?;
    node.parameters.rate = 60.0;
    node.parameters.rate_percent = 100.0;
    node.parameters.life_param = 100.0;
    let mut assets = Assets {
        pack: Arc::new(MapParticlePack {
            camera_hierarchy: None,
            map: 6,
            source_address: "fixture/3~0".to_owned(),
            content_digest: "fixture".to_owned(),
            package: Arc::from(Vec::new()),
            animation: None,
            names: Vec::new(),
            visibility_nodes: Vec::new(),
            tree: vec![node],
            materials: vec![None],
            diagnostics: Vec::new(),
        }),
        calls: 0,
    };
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    show_map(&mut world, 6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.emitters.len(), 1);
    assert_eq!(world.subsystems.particle_births, 1);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(assets.calls, 1);
    assert_eq!(world.subsystems.particle_births, 2);
    let random = world.particles.random().parts();
    show_map(&mut world, 7);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.particles.emitters.is_empty());
    assert!(world.particles.engines.is_empty());
    assert!(world.map_particle_owner.is_none());
    assert_eq!(world.particles.random().parts(), random);
    world.policy.particle_authored_map_frames = false;
    show_map(&mut world, 6);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.map_particle_owner.is_none());
    assert!(world.particles.emitters.is_empty());
    assert!(PlaybackPolicy::knobs().iter().any(|knob| {
        knob.name == "particle_authored_map_frames"
            && knob.default == "true"
            && knob
                .reason
                .contains("map SAF updates live attachment matrices")
            && knob.reason.contains("camera-relative frame writers")
    }));
    Ok(())
}

fn shaped_emitter(
    node_index: usize,
    pool: u32,
    edit: impl FnOnce(&mut [u8]),
) -> io::Result<ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&pool.to_le_bytes());
    payload[parameters::offsets::RATE_PERCENT..parameters::offsets::RATE_PERCENT + 4]
        .copy_from_slice(&100.0f32.to_le_bytes());
    edit(&mut payload);
    let decoded = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter was refused"))?;
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        specified_camera: false,
        light_mask: 0,
        parameters: decoded,
        sequence: Vec::new(),
        loop_mode: LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}

fn put_f32(payload: &mut [u8], at: usize, value: f32) {
    payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn a_dying_particle_bursts_into_its_inherit_target() -> io::Result<()> {
    // Node 1: the rocket. Life mode 0 (age) with a 0.5 s parameter, the
    // inherit block enabled onto node 2 with 80 particles, position and colour
    // inherited (flag bits 1 and 8, exactly map 407/2's `+0x71`/`+0x74`).
    let mut rocket = shaped_emitter(1, 10, |payload| {
        payload[parameters::offsets::LIFE_MODE] = 0;
        put_f32(payload, parameters::offsets::LIFE_PARAM, 0.5);
        put_f32(payload, parameters::offsets::COLOUR, 255.0);
        put_f32(payload, parameters::offsets::COLOUR + 4, 128.0);
        put_f32(payload, parameters::offsets::COLOUR + 8, 64.0);
        put_f32(payload, parameters::offsets::COLOUR + 12, 128.0);
        payload[parameters::offsets::INHERIT_NODE..parameters::offsets::INHERIT_NODE + 4]
            .copy_from_slice(&2i32.to_le_bytes());
        payload[parameters::offsets::INHERIT_ENABLE] = 1;
        payload[parameters::offsets::INHERIT_COUNT] = 80;
        payload[parameters::offsets::INHERIT_FLAG_BITS[0]] = 1;
        payload[parameters::offsets::INHERIT_FLAG_BITS[3]] = 1;
    })?;

    rocket.engine_matrix[3] = [100.0, 200.0, 300.0, 1.0];
    let burst = shaped_emitter(2, 1000, |payload| {
        // 407/2's burst emitters use life mode 2, the alpha test.
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 4, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 8, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 12, 100.0);
    })?;

    let mut world = ParticleWorld::new(0, 0);
    let created = world.add_tree(&[rocket, burst])?;
    let (&rocket_index, &burst_index) = (
        created
            .first()
            .ok_or_else(|| io::Error::other("no rocket"))?,
        created.get(1).ok_or_else(|| io::Error::other("no burst"))?,
    );
    let rocket_engine = world.emitters[rocket_index].engine;
    let burst_engine = world.emitters[burst_index].engine;
    assert_eq!(
        world.engines[rocket_engine].inherit.map(|b| b.emitter),
        Some(burst_index),
        "create tree's second pass resolves the node index to the emitter"
    );
    assert!(world.engines[burst_engine].inherit.is_none());

    assert_eq!(world.emit_now(rocket_index, 1, None), 1);
    assert_eq!(world.engines[burst_engine].pool.live(), 0);
    // 0.6 s takes the rocket past its 0.5 s life.
    world.tick(0.6);
    assert_eq!(world.engines[rocket_engine].pool.live(), 0);
    assert_eq!(
        world.engines[burst_engine].pool.live(),
        80,
        "the death arm asks the target emitter for SetEmitNumber particles"
    );
    let mut rows = Vec::new();
    world.world_sprite_elements(4096, &mut rows);
    let born: Vec<_> = rows
        .iter()
        .filter(|row| row.engine == burst_engine)
        .collect();
    assert_eq!(born.len(), 80);
    for row in &born {
        assert!(
            (row.position[0] - 100.0).abs() < 1e-3
                && (row.position[1] - 200.0).abs() < 1e-3
                && (row.position[2] - 300.0).abs() < 1e-3,
            "flag bit 1 puts the burst at the dead element's world point: {:?}",
            row.position
        );

        let colour = row.element_colour;
        assert!((colour[0] - 100.0).abs() < 1e-2, "{colour:?}");
        assert!(
            (colour[1] - 100.0 * 128.0 / 255.0).abs() < 1e-2,
            "{colour:?}"
        );
        assert!(
            (colour[2] - 100.0 * 64.0 / 255.0).abs() < 1e-2,
            "{colour:?}"
        );
        assert!((colour[3] - 100.0).abs() < 1e-2, "{colour:?}");
    }
    Ok(())
}

/// The other half of the same law: a live element hands particles to the
/// repeat emitter every SSF particle record `+0x90` seconds, which is how 407/2's
/// `P_FwC` comet head fills the 300-slot `P_FwD` trail with an authored rate
/// of zero.
#[test]
fn a_repeat_cycle_feeds_its_target_and_resets_the_countdown() -> io::Result<()> {
    let head = shaped_emitter(5, 10, |payload| {
        payload[parameters::offsets::REPEAT_NODE..parameters::offsets::REPEAT_NODE + 4]
            .copy_from_slice(&6i32.to_le_bytes());
        payload[parameters::offsets::REPEAT_ENABLE] = 1;
        payload[parameters::offsets::REPEAT_COUNT] = 2;
        payload[parameters::offsets::REPEAT_FLAG_BITS[0]] = 1;
        put_f32(payload, parameters::offsets::REPEAT_CYCLE, 0.05);
        put_f32(payload, parameters::offsets::REPEAT_SPEED_RATE, 1.0);
        // Life mode 2 is the alpha test; a fully opaque element never dies of
        // it, so this measures the repeat alone.
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR + 12, 255.0);
    })?;
    let trail = shaped_emitter(6, 300, |payload| {
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR + 12, 255.0);
    })?;
    let mut world = ParticleWorld::new(0, 0);
    let created = world.add_tree(&[head, trail])?;
    let (&head_index, &trail_index) = (
        created.first().ok_or_else(|| io::Error::other("no head"))?,
        created.get(1).ok_or_else(|| io::Error::other("no trail"))?,
    );
    let head_engine = world.emitters[head_index].engine;
    let trail_engine = world.emitters[trail_index].engine;
    assert_eq!(
        world.engines[head_engine].repeat.map(|b| b.emitter),
        Some(trail_index)
    );
    assert_eq!(
        world.engines[head_engine].repeat.map(|b| b.cycle),
        Some(0.05)
    );

    assert_eq!(world.emit_now(head_index, 1, None), 1);

    world.tick(0.01);
    assert_eq!(world.engines[trail_engine].pool.live(), 2);
    let countdown = world.engines[head_engine].pool.velocity[0][3];
    assert!(
        (countdown - 0.05).abs() < 1e-6,
        "RepeatInherit's tail writes +0x3C back into the lane: {countdown}"
    );
    // Four more 0.01 s Runs walk it back to zero and fire once more.
    for _ in 0..5 {
        world.tick(0.01);
    }
    assert_eq!(world.engines[trail_engine].pool.live(), 4);
    Ok(())
}

#[test]
fn a_map_transition_renumbers_the_actor_trees_that_survive_it() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets(Arc<MapParticlePack>);
    impl EventAssets for Assets {
        crate::common::background::empty_controller_fixture!();

        fn map_particle_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Ok((map == 6).then(|| Arc::clone(&self.0)))
        }
    }
    let mut assets = Assets(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/3~0".to_owned(),
        content_digest: "fixture".to_owned(),
        package: Arc::from(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![emitter(37, false, -1)?, emitter(39, false, -1)?],
        materials: vec![None, None],
        diagnostics: Vec::new(),
    }));
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    show_map(&mut world, 6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.emitters.len(), 2);

    // A live actor, so its tree survives `actor_particle_trees_stage`'s own
    // retirement pass. Its effect tree is installed after the map's and takes
    // emitter indices 2 and 3.
    let file = lycoris_engine::placement::character_file(1061, lycoris_core::GameBuild::Usa)
        .ok_or_else(|| io::Error::other("character 1061 has no file"))?;
    let id = match world.actors.create(1061, 0, Some(file), 0)? {
        lycoris_engine::actors::CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("no actor slot: {other:?}"))),
    };
    if let Some(entry) = world.actors.get_mut(id) {
        entry.data_attached = true;
    }
    let actor = world
        .particles
        .add_tree(&[emitter(1, false, -1)?, emitter(2, false, -1)?])?;
    assert_eq!(actor, vec![2, 3]);
    world
        .actor_particle_owners
        .push(lycoris_engine::world::ActorParticleOwner {
            actor: id,
            disk: file.disk,
            selector: None,
            pack: None,
            particle_tree_refused: false,
            emitters: actor,
            names: Vec::new(),
            skeleton: None,
            track_nodes: Vec::new(),
            track_clip: None,
            drives: Vec::new(),
            particle_pose_sample: u64::MAX,
        });

    show_map(&mut world, 7);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.map_particle_owner.is_none());
    assert_eq!(
        world.particles.emitters.len(),
        2,
        "only the map's two emitters are retired"
    );
    assert_eq!(
        world.actor_particle_owners[0].emitters,
        vec![0, 1],
        "the surviving actor tree is renumbered onto the compacted array"
    );
    for (index, emitter) in world.particles.emitters.iter().enumerate() {
        assert!(emitter.engine < world.particles.engines.len());
        assert!(
            world.particles.engines[emitter.engine]
                .emitters
                .contains(&index)
        );
    }
    Ok(())
}

/// A displayed map with its primary tree attached.
fn show_map(world: &mut lycoris_engine::world::World, map: u32) {
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots};
    world.map.displayed = Some(map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { map as u16 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(lycoris_engine::world::MapResource {
            map,
            serial: u64::from(map),
            disk: None,
        }),
    }));
}

/// Deleting a slot's data deletes its tree with its particle engines:
/// the picture may still name the map, but no slot holds it.
#[test]
fn a_deleted_map_slot_takes_its_particles_with_it() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets(Arc<MapParticlePack>);
    impl EventAssets for Assets {
        crate::common::background::empty_controller_fixture!();

        fn map_particle_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Ok((map == 6).then(|| Arc::clone(&self.0)))
        }
    }
    let mut assets = Assets(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/3~0".to_owned(),
        content_digest: "fixture".to_owned(),
        package: Arc::from(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![emitter(37, false, -1)?],
        materials: vec![None],
        diagnostics: Vec::new(),
    }));
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    show_map(&mut world, 6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.emitters.len(), 1);
    world.map.slots =
        lycoris_engine::background::BackgroundSlots::from_slots(std::array::from_fn(|_| {
            lycoris_engine::background::BackgroundSlot {
                map: 0,
                status: 0,
                flags: 0,
                resource: None,
            }
        }));
    assert_eq!(world.map.displayed, Some(6));
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.map_particle_owner.is_none());
    assert!(world.particles.emitters.is_empty());
    Ok(())
}
