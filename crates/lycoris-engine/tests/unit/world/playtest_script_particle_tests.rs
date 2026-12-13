//! Playtest batch 2: native main identity and handler-owned particle lifetime.
use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    checkpoint::WorldState,
    interpreter::Interpreter,
    life_controller::LifeCondition,
    particles::{ParticleTreeEmitter, math, parameters},
};
use lycoris_formats::fisp::LoopMode;

fn actor(world: &mut World, variant: u32) -> io::Result<ActorId> {
    let file = crate::placement::character_file(4013, GameBuild::Usa);
    match world.actors.create(4013, variant, file, 0)? {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!("actor creation: {other:?}"))),
    }
}

fn pack() -> io::Result<Arc<MapParticlePack>> {
    let mut node = [0u8; 160];
    node[0..2].copy_from_slice(&160u16.to_le_bytes());
    node[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[15] = 10;
    node[0x30..0x34].copy_from_slice(&1f32.to_le_bytes());
    node[0x60..0x64].copy_from_slice(&1f32.to_le_bytes());
    for offset in [0x44, 0x48, 0x4c, 0x74, 0x78, 0x7c] {
        node[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    node[0x90..0x96].copy_from_slice(b"EFFECT");
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&180u32.to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    for word in [2u32, 1, 1, 3] {
        package.extend_from_slice(&word.to_le_bytes());
    }
    package.extend_from_slice(&node);
    package.extend_from_slice(&1u32.to_le_bytes());
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    bytes[parameters::offsets::CONNECTION] = 2;
    bytes[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&8u32.to_le_bytes());
    bytes[parameters::offsets::RATE_PERCENT..parameters::offsets::RATE_PERCENT + 4]
        .copy_from_slice(&100f32.to_le_bytes());
    let parameters = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("particle fixture refused"))?;
    Ok(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 2139,
        source_address: "batch2-fixture".into(),
        content_digest: "batch2-fixture".into(),
        package: Arc::from(package),
        animation: None,
        tree: vec![ParticleTreeEmitter {
            node_index: 0,
            camera_frame_flags: 0,
            multipass: Default::default(),
            specified_camera: false,
            light_mask: 0,
            parameters,
            sequence: Vec::new(),
            loop_mode: LoopMode::Restart,
            mesh: None,
            emitter_matrix: math::IDENTITY,
            engine_matrix: math::IDENTITY,
            engine_inverse: math::IDENTITY,
        }],
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        materials: vec![None],
        diagnostics: Vec::new(),
    }))
}

fn live_pack() -> io::Result<Arc<MapParticlePack>> {
    let mut pack = pack()?;
    let parameters = &mut Arc::get_mut(&mut pack).unwrap().tree[0].parameters;
    parameters.life = parameters::Life::Age;
    parameters.life_param = 0.08;
    parameters.launch = parameters::Launch::Spot;
    parameters.launch_base = [1.0, 2.0, 3.0, 0.0];
    parameters.colour_mode = parameters::ColourMode::ConstantWithRange;
    parameters.colour = [1.0; 4];
    parameters.colour_range = [0.2; 4];
    Ok(pack)
}

struct Source {
    pack: Option<Arc<MapParticlePack>>,
    refusal: bool,
    asks: usize,
}
impl EventAssets for Source {
    fn actor_particle_pack(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<MapParticlePack>>> {
        self.asks += 1;
        if self.refusal {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                MapParticleRefusal { renderer: 1 },
            ));
        }
        Ok(self.pack.clone())
    }
}

fn particle_pending(world: &mut World, source: &mut Source, variant: u32) -> Option<bool> {
    WorldHost {
        world,
        assets: source,
    }
    .character_state_trigger_native(TriggerRecord {
        kind: 6,
        flags: 0x80,
        payload: 4013 | (variant << 16),
        ..Default::default()
    })
}

fn life(world: &mut World, id: ActorId, timer: Option<f32>, all: bool) -> io::Result<()> {
    let actor = world.actors.get(id).unwrap();
    let target = actor.number | ((actor.packed & 255) << 16);
    let state = world.equipment_fades.life.ensure(id)?;
    state.flags = u32::from(all);
    state.conditions = vec![LifeCondition {
        kind: 6,
        subkind: 0,
        flags: 0x80,
        value: target,
    }];
    if let Some(frames) = timer {
        state.conditions.push(LifeCondition {
            kind: 1,
            subkind: 0,
            flags: 0,
            value: frames.to_bits(),
        });
    }
    Ok(())
}

fn scripts() -> Interpreter {
    Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    )
}

#[test]
fn script_life_timer_retires_actor_and_emitters_in_sync_frames() -> io::Result<()> {
    use crate::animation_driver::{AnimationStage, ENGINE_STAGES};
    use crate::commands::{DecodedCommand, request::RequestOrigin};

    // Both the full character walk and the separate Move stage poll life.
    for stages in [&ENGINE_STAGES[..], &[AnimationStage::Move][..]] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let mut source = Source {
            pack: Some(live_pack()?),
            refusal: false,
            asks: 0,
        };
        let id = actor(&mut world, 0)?;
        world.attach_actor_model_handler_with_scripts(&mut source, None, id, false)?;
        // This synthetic model has no Option controller.
        world.actors.get_mut(id).unwrap().option_qualified = true;
        let mut interpreter = scripts();
        let command = DecodedCommand {
            offset: 0,
            header: 0x8001_0335,
            opcode: 0x35,
            argument: 1,
            operand_count: 3,
            keep_going: true,
            operands: vec![world.actors.get(id).unwrap().number, 1, 90],
        };
        let origin = RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 1,
            script: 0,
        };
        let mutation = world.decode_actor_mutation(&command, None).unwrap();
        world.apply_mutation_with_scripts(&mut source, origin, 0x35, mutation, &mut interpreter)?;

        for sync in std::iter::repeat_n(1.0, 89).chain([0.5]) {
            world.run_actor_stages(&mut source, sync, Some(&mut interpreter), stages, false)?;
        }
        let life = world.equipment_fades.life.get(id).unwrap();
        assert_eq!(f32::from_bits(life.conditions[0].value), 0.5);
        assert_eq!(world.actor_particle_owners[0].actor, id);
        world.run_actor_stages(&mut source, 0.5, Some(&mut interpreter), stages, false)?;
        assert!(world.actors.get(id).is_none());
        assert!(world.equipment_fades.life.get(id).is_none());
        assert!(world.actor_particle_owners.is_empty());
        assert!(world.particles.engines.is_empty());
    }
    Ok(())
}

#[test]
fn cold_explicit_attach_refuses_pending_model_and_warm_attach_qualifies_without_autoattach()
-> io::Result<()> {
    struct SharedSource {
        bytes: Arc<[u8]>,
        particles: Source,
    }
    impl EventAssets for SharedSource {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            _: u16,
            kind: u8,
            _: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            Ok(
                matches!(kind, 0 | 2 | 6).then_some(crate::character_files::SourceSpan {
                    disk: 2139,
                    offset: 0,
                    length: self.bytes.len() as u64,
                }),
            )
        }
        fn prepare_character_file(
            &mut self,
            _: crate::character_files::SourceSpan,
        ) -> io::Result<Option<Arc<[u8]>>> {
            Ok(Some(self.bytes.clone()))
        }
        fn actor_particle_pack(
            &mut self,
            disk: DiskIndex,
            selector: Option<u8>,
        ) -> io::Result<Option<Arc<MapParticlePack>>> {
            self.particles.actor_particle_pack(disk, selector)
        }
    }
    let mut packet = b"Kods".to_vec();
    packet.extend_from_slice(&8u32.to_le_bytes());
    packet.resize(40, 255);
    for (member, bytes) in [
        (0, b"attributes".as_slice()),
        (1, b"model".as_slice()),
        (7, b"Kods\0\0\0\0".as_slice()),
    ] {
        let offset = (packet.len() - 40) as u32;
        packet[8 + member * 4..12 + member * 4].copy_from_slice(&offset.to_le_bytes());
        packet.extend_from_slice(b"SLZ\0");
        packet.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        packet.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        packet.extend_from_slice(&0u32.to_le_bytes());
        packet.extend_from_slice(bytes);
    }
    let mut source = SharedSource {
        bytes: packet.into(),
        particles: Source {
            pack: Some(live_pack()?),
            refusal: false,
            asks: 0,
        },
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, 9)?;
    let mut interpreter = scripts();
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, id, 1, 0, false)?,
        0
    );
    assert!(!world.attach_actor_model_handler_with_scripts(
        &mut source,
        Some(&mut interpreter),
        id,
        false
    )?);
    assert!(!world.actors.get(id).unwrap().data_attached);
    assert!(world.actor_particle_owners.is_empty());
    assert_eq!(source.particles.asks, 0);
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(1));
    world.prepare_pending_shared_model_reads(&mut source)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut source)?;
    world.shared_model_load_check_actor_with_scripts(&mut source, Some(&mut interpreter), id)?;
    assert!(
        !world.actors.get(id).unwrap().data_attached,
        "a failed explicit attach does not queue native autoattachment"
    );
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0));
    assert_eq!(
        world.load_shared_actor_model_with_scripts(&mut source, None, id, 1, 0, true)?,
        1
    );
    assert_eq!(
        world.actors.get(id).unwrap().shared_model_load,
        Some(0),
        "same selector does not arm800 even if the caller asks"
    );
    assert!(world.attach_actor_model_handler_with_scripts(
        &mut source,
        Some(&mut interpreter),
        id,
        false
    )?);
    assert!(world.actors.get(id).unwrap().data_attached);
    assert_eq!(source.particles.asks, 1);
    assert_eq!(world.actor_particle_owners[0].actor, id);
    assert_eq!(world.actor_particle_owners[0].emitters.len(), 1);
    Ok(())
}

#[test]
fn particle_life_uses_previous_draw_count_and_restores_active_state_until_deletion()
-> io::Result<()> {
    const DT: f32 = f32::from_bits(0x3c88_8889);
    for variant in [0, 9] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let mut source = Source {
            pack: Some(pack()?),
            refusal: false,
            asks: 0,
        };
        let id = actor(&mut world, variant)?;
        world.attach_actor_model_handler_with_scripts(&mut source, None, id, false)?;
        assert!(world.particle_emit_request(id, None, 1, None, None)?);
        world.particles.tick(DT);
        assert_eq!(world.particles.engines[0].drawn_count, 2);
        assert_eq!(
            world.particles.engines[0].pool.live(),
            0,
            "death occurred after procedure counted vertices"
        );
        life(&mut world, id, Some(0.0), true)?;
        let saved = WorldState::capture(&world);
        let mut results = Vec::new();
        for replay in 0..2 {
            let mut interpreter = scripts();
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            assert!(!world.character_life_run_timed(
                &mut source,
                Some(&mut interpreter),
                id,
                1.
            )?);
            world.particles.tick(0.0);
            assert_eq!(
                particle_pending(&mut world, &mut source, variant),
                Some(true)
            );
            world.particles.tick(DT);
            assert_eq!(
                particle_pending(&mut world, &mut source, variant),
                Some(false)
            );
            assert!(world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)?);
            assert!(world.actors.get(id).is_none());
            assert!(world.actor_particle_owners.is_empty());
            assert!(world.particle_owners.is_empty());
            assert!(world.particles.engines.is_empty());
            results.push(world.seeded_digest("particle-life-restore".into()));
        }
        assert_eq!(results[0], results[1]);
    }
    Ok(())
}

#[test]
fn live_pool_positions_colour_rng_and_deletion_repeat_after_checkpoint_restore() -> io::Result<()> {
    const DT: f32 = f32::from_bits(0x3c88_8889);
    for variant in [0, 9] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let mut source = Source {
            pack: Some(live_pack()?),
            refusal: false,
            asks: 0,
        };
        let id = actor(&mut world, variant)?;
        world.attach_actor_model_handler_with_scripts(&mut source, None, id, false)?;
        let initial_fast = world.faces.fast_random_state().seed();
        world.particle_emit_request(id, None, 1, None, None)?;
        assert!(world.subsystems.particle_fast_draws > 0);
        assert_ne!(world.particles.random().parts().0.seed(), initial_fast);
        world.particles.tick(DT);
        assert_eq!(world.particles.engines[0].pool.live(), 1);
        assert_eq!(world.particles.engines[0].drawn_count, 2);
        life(&mut world, id, None, true)?;
        let saved = WorldState::capture(&world);
        let initial = world.seeded_digest("live-particle-checkpoint".into());
        let mut traces = Vec::new();
        for replay in 0..2 {
            let mut interpreter = scripts();
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            assert_eq!(
                world.seeded_digest("live-particle-checkpoint".into()),
                initial
            );
            assert_eq!(world.particles.engines[0].pool.live(), 1);
            let mut trace = Vec::new();
            let mut deleted = false;
            for tick in 1..20 {
                world.set_tick(tick);
                if tick == 2 {
                    let previous_fast = world.faces.fast_random_state().seed();
                    let previous_draws = world.subsystems.particle_fast_draws;
                    world.particle_emit_request(id, None, 1, None, None)?;
                    assert!(world.subsystems.particle_fast_draws > previous_draws);
                    assert_ne!(world.particles.random().parts().0.seed(), previous_fast);
                    assert!(world.particles.engines[0].pool.live() >= 2);
                }
                let pending = particle_pending(&mut world, &mut source, variant);
                let engine = &world.particles.engines[0];
                let positions = engine
                    .pool
                    .position
                    .iter()
                    .map(|v| v.map(f32::to_bits))
                    .collect::<Vec<_>>();
                let colours = engine
                    .pool
                    .colour
                    .iter()
                    .map(|v| v.map(f32::to_bits))
                    .collect::<Vec<_>>();
                trace.push((
                    tick,
                    pending,
                    engine.drawn_count,
                    engine.pool.live(),
                    positions,
                    colours,
                    world.particles.random().parts().0.seed(),
                    world.particles.random().counts(),
                    world.seeded_digest("live-particle-step".into()),
                ));
                if world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)? {
                    assert_eq!(pending, Some(false));
                    assert!(world.particles.emitters.is_empty());
                    assert!(world.particles.engines.is_empty());
                    assert!(world.actor_particle_owners.is_empty());
                    assert!(world.particle_owners.is_empty());
                    deleted = true;
                    break;
                }
                world.particles.tick(DT);
            }
            assert!(
                deleted,
                "a finite live pool must retire at the next native life poll after drawn count settles"
            );
            traces.push((trace, world.seeded_digest("live-particle-deleted".into())));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}

#[test]
fn master_detach_retires_every_clone_tree_and_emission_tag_synchronously() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(live_pack()?),
        refusal: false,
        asks: 0,
    };
    let master = actor(&mut world, 0)?;
    world.attach_actor_model_handler_with_scripts(&mut source, None, master, false)?;
    for variant in [8, 9] {
        let CloneOutcome::Created(clone) = world.actors.create_clone(master, 0, variant, 0)? else {
            return Err(io::Error::other("clone was not created"));
        };
        world.ensure_actor_particle_tree(&mut source, clone)?;
        world.particle_emit_request(clone, None, variant as u16, None, None)?;
    }
    world.particle_emit_request(master, None, 1, None, None)?;
    world.particles.tick(1.0 / 60.0);
    assert_eq!(world.actor_particle_owners.len(), 3);
    assert!(
        world
            .particles
            .engines
            .iter()
            .all(|engine| engine.pool.live() > 0)
    );
    assert!(world.detach_actor_model(master)?);
    assert!(world.actor_particle_owners.is_empty());
    assert!(world.particle_owners.is_empty());
    assert!(world.particles.emitters.is_empty());
    assert!(world.particles.engines.is_empty());
    for actor in world.actors.iter() {
        assert!(!actor.data_attached);
        assert!(actor.clone_of.is_none());
        assert!(actor.clone_next.is_none());
    }
    Ok(())
}
