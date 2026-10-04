//! Playtest batch 2: native main identity and handler-owned particle lifetime.
use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    checkpoint::WorldState,
    complement::{AnimationRequest, ClipFacts, SwitchArm},
    interpreter::{Interpreter, ScriptHost},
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

fn query_motion(world: &mut World, variant: u32, store: Option<u32>) -> Option<u32> {
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .character_parameter(4013, variant, 31, store)
}

fn run_motion(world: &mut World, id: ActorId, index: u32) -> io::Result<()> {
    let anim = &mut world.actors.get_mut(id).unwrap().anim;
    anim.set_animation(AnimationRequest {
        index,
        slot: 3,
        ..Default::default()
    })
    .map_err(io::Error::from)?;
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    Ok(())
}

#[test]
fn parameter31_reads_own_current_main_without_playback_admission_or_store_mutation()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(query_motion(&mut world, 0, None), Some(0));
    let id = actor(&mut world, 0)?;
    assert_eq!(query_motion(&mut world, 0, None), Some(0));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 8,
            slot: 3,
            ..Default::default()
        })
        .map_err(io::Error::from)?;
    assert_eq!(
        query_motion(&mut world, 0, None),
        Some(0),
        "a parked request is not main +C0"
    );
    world.actors.get_mut(id).unwrap().anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    let entry = world.actors.get_mut(id).unwrap();
    entry.action = Some(57);
    entry.halt_mask = 1;
    entry.render.no_render = true;
    assert!(!entry.data_attached);
    entry
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .map_err(io::Error::from)?;
    assert_eq!(query_motion(&mut world, 0, None), Some(8));
    let before = world.seeded_digest("parameter31-store".into());
    assert_eq!(query_motion(&mut world, 0, Some(57)), Some(0));
    assert_eq!(world.seeded_digest("parameter31-store".into()), before);
    world.actors.get_mut(id).unwrap().anim.stop();
    assert_eq!(query_motion(&mut world, 0, None), Some(0));
    run_motion(&mut world, id, 0xfe00_0039)?;
    assert_eq!(
        query_motion(&mut world, 0, None),
        Some(57),
        "native masks the high byte"
    );
    Ok(())
}

#[test]
fn parameter31_clone_and_restored_motion_use_their_own_main_identity() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, 0)?;
    world.actors.get_mut(id).unwrap().data_attached = true;
    run_motion(&mut world, id, 8)?;
    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 9, 0)? else {
        return Err(io::Error::other("clone was not created"));
    };
    let variant = world.actors.get(clone).unwrap().packed & 255;
    assert_eq!(query_motion(&mut world, variant, None), Some(0));
    run_motion(&mut world, clone, 1)?;
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 57,
            slot: 3,
            ..Default::default()
        })
        .map_err(io::Error::from)?;
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("parameter31-restore".into());
    world.actors.get_mut(id).unwrap().anim.stop();
    world.actors.get_mut(clone).unwrap().anim.stop();
    saved.restore(&mut world)?;
    assert_eq!(query_motion(&mut world, 0, None), Some(8));
    assert_eq!(query_motion(&mut world, variant, None), Some(1));
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .anim
            .next_parked()
            .unwrap()
            .index,
        57
    );
    assert_eq!(world.seeded_digest("parameter31-restore".into()), digest);
    Ok(())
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
        package: Arc::new(package),
        animation: None,
        tree: vec![ParticleTreeEmitter {
            node_index: 0,
            camera_frame_flags: 0,
            multipass: Default::default(),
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

#[test]
fn model_attach_qualifies_both_particle_targets_before_the_late_stage() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(pack()?),
        refusal: false,
        asks: 0,
    };
    for variant in [0, 9] {
        let id = actor(&mut world, variant)?;
        assert_eq!(
            particle_pending(&mut world, &mut source, variant),
            Some(false)
        );
        world.actors.get_mut(id).unwrap().data_attached = true;
        assert_eq!(particle_pending(&mut world, &mut source, variant), None);
        world.actors.get_mut(id).unwrap().data_attached = false;
        assert!(world.attach_actor_model_handler(&mut source, id, false)?);
        assert_eq!(
            particle_pending(&mut world, &mut source, variant),
            Some(false)
        );
        assert!(
            world
                .actor_particle_owners
                .iter()
                .any(|owner| owner.actor == id && owner.emitters.len() == 1)
        );
    }
    assert_eq!(source.asks, 2);
    world.actor_particle_trees_stage(&mut source)?;
    assert_eq!(
        source.asks, 2,
        "the later stage cannot install a duplicate tree"
    );
    Ok(())
}

#[test]
fn qualified_empty_refused_budget_and_unread_trees_keep_distinct_answers() -> io::Result<()> {
    for (empty, refused, emitter_budget, pool_budget, expected) in [
        (true, false, false, false, Some(false)),
        (false, true, false, false, None),
        (false, false, true, false, None),
        (false, false, false, true, None),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        if emitter_budget {
            world.limits.particle_emitters = 0;
        }
        if pool_budget {
            world.limits.particle_sprites = 0;
        }
        let mut source = Source {
            pack: if empty { None } else { Some(pack()?) },
            refusal: refused,
            asks: 0,
        };
        let id = actor(&mut world, 9)?;
        world.attach_actor_model_handler(&mut source, id, false)?;
        assert_eq!(particle_pending(&mut world, &mut source, 9), expected);
        world.actor_particle_trees_stage(&mut source)?;
        assert_eq!(
            source.asks, 1,
            "a refusal stays unresolved without repeated decoding"
        );
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: None,
        refusal: false,
        asks: 0,
    };
    let id = actor(&mut world, 0)?;
    world.actors.get_mut(id).unwrap().file = None;
    world.attach_actor_model_handler(&mut source, id, false)?;
    assert_eq!(particle_pending(&mut world, &mut source, 0), None);
    assert_eq!(
        source.asks, 0,
        "an unread source is not a proven empty tree"
    );
    Ok(())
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
    if let Some(seconds) = timer {
        state.conditions.push(LifeCondition {
            kind: 1,
            subkind: 0,
            flags: 0,
            value: seconds.to_bits(),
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
        world.load_shared_actor_model(&mut source, id, 1, 0, false)?,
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
        world.load_shared_actor_model(&mut source, id, 1, 0, true)?,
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
fn particle_life_uses_previous_draw_count_and_restores_active_state_until_native_deletion()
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
        world.attach_actor_model_handler(&mut source, id, false)?;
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
                DT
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
            assert!(world.character_life_run_timed(&mut source, Some(&mut interpreter), id, DT)?);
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
        world.attach_actor_model_handler(&mut source, id, false)?;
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
                if world.character_life_run_timed(&mut source, Some(&mut interpreter), id, DT)? {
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
fn any_life_timer_and_all_life_animation_preserve_their_native_composition() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(pack()?),
        refusal: false,
        asks: 0,
    };
    let mut interpreter = scripts();
    let id = actor(&mut world, 9)?;
    world.attach_actor_model_handler(&mut source, id, false)?;
    world.particles.emit_now(0, 1, None);
    world.particles.tick(1.0 / 60.0);
    life(&mut world, id, Some(0.0), false)?;
    assert!(
        world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.0 / 60.0)?,
        "any mode settles on its timer despite the retained draw count"
    );
    let id = actor(&mut world, 0)?;
    world.attach_actor_model_handler(&mut source, id, false)?;
    run_motion(&mut world, id, 4)?;
    life(&mut world, id, None, true)?;
    world
        .equipment_fades
        .life
        .get_mut(id)
        .unwrap()
        .conditions
        .push(LifeCondition {
            kind: 6,
            subkind: 0,
            flags: 1,
            value: 4013,
        });
    assert!(
        !world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.0 / 60.0)?,
        "all mode retains its owned main animation after particles settle"
    );
    world.actors.get_mut(id).unwrap().anim.stop();
    assert!(world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.0 / 60.0)?);
    Ok(())
}

#[test]
fn synchronous_detach_remaps_survivors_and_same_key_reattach_has_a_fresh_tree() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(live_pack()?),
        refusal: false,
        asks: 0,
    };
    let a = actor(&mut world, 0)?;
    let b = actor(&mut world, 9)?;
    for id in [a, b] {
        world.attach_actor_model_handler(&mut source, id, false)?;
    }
    assert!(world.particle_emit_request(a, None, 5, None, None)?);
    assert!(world.particle_emit_request(b, None, 6, None, None)?);
    let map_pack = source.pack.clone().unwrap();
    let map_emitters = world.particles.add_tree(&map_pack.tree)?;
    assert_eq!(map_emitters, [2]);
    world.particles.emit_now(2, 2, None);
    world.map_particle_owner = Some(MapParticleOwner {
        pack: map_pack,
        emitters: map_emitters,
        locals: Vec::new(),
        euler: [0.0; 3],
        hidden: vec![false],
    });
    world.particles.tick(1.0 / 60.0);
    let actor_positions = world.particles.engines[1].pool.position.clone();
    let map_positions = world.particles.engines[2].pool.position.clone();
    assert_eq!(world.particles.engines[1].pool.live(), 6);
    assert_eq!(world.particles.engines[2].pool.live(), 2);
    assert!(world.detach_actor_model(a)?);
    assert_eq!(world.actor_particle_owners.len(), 1);
    assert_eq!(world.actor_particle_owners[0].actor, b);
    assert_eq!(world.actor_particle_owners[0].emitters, [0]);
    assert_eq!(world.particle_owners.len(), 1);
    assert_eq!(
        (
            world.particle_owners[0].actor,
            world.particle_owners[0].emitter
        ),
        (b, 0)
    );
    assert_eq!(world.map_particle_owner.as_ref().unwrap().emitters, [1]);
    assert_eq!(world.particles.engines[0].pool.live(), 6);
    assert_eq!(world.particles.engines[0].pool.position, actor_positions);
    assert_eq!(world.particles.engines[1].pool.live(), 2);
    assert_eq!(world.particles.engines[1].pool.position, map_positions);
    for (index, engine) in world.particles.engines.iter().enumerate() {
        for slot in engine.pool.live_slots() {
            assert_eq!(usize::from(engine.pool.owner[slot]), index);
        }
    }
    assert_eq!(particle_pending(&mut world, &mut source, 9), Some(true));
    world.attach_actor_model_handler(&mut source, a, false)?;
    assert_eq!(source.asks, 3);
    assert_eq!(particle_pending(&mut world, &mut source, 0), Some(false));
    let fresh_emitter = world
        .actor_particle_owners
        .iter()
        .find(|owner| owner.actor == a)
        .unwrap()
        .emitters[0];
    assert_eq!(
        world.particles.engines[world.particles.emitters[fresh_emitter].engine]
            .pool
            .live(),
        0
    );
    let mut interpreter = scripts();
    world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), a)?;
    let replacement = actor(&mut world, 0)?;
    assert_eq!(replacement.index, a.index);
    assert_ne!(replacement.generation, a.generation);
    world.attach_actor_model_handler(&mut source, replacement, false)?;
    assert!(
        !world
            .actor_particle_owners
            .iter()
            .any(|owner| owner.actor == a)
    );
    assert_eq!(particle_pending(&mut world, &mut source, 0), Some(false));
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
    world.attach_actor_model_handler(&mut source, master, false)?;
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

#[test]
fn failed_child_retirement_preserves_master_chain_for_repeated_detach() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(live_pack()?),
        refusal: false,
        asks: 0,
    };
    let master = actor(&mut world, 0)?;
    world.attach_actor_model_handler(&mut source, master, false)?;
    let CloneOutcome::Created(clone) = world.actors.create_clone(master, 0, 9, 0)? else {
        return Err(io::Error::other("clone was not created"));
    };
    world.ensure_actor_particle_tree(&mut source, clone)?;
    world.particle_emit_request(clone, None, 1, None, None)?;
    let owner = world
        .actor_particle_owners
        .iter_mut()
        .find(|owner| owner.actor == clone)
        .unwrap();
    owner.emitters.push(owner.emitters[0]);
    let original = world.seeded_digest("failed-clone-detach".into());
    for _ in 0..2 {
        assert_eq!(
            world.detach_actor_model(master).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(world.actors.get(master).unwrap().clone_next, Some(clone));
        assert_eq!(world.actors.get(clone).unwrap().clone_of, Some(master));
        assert!(world.actors.get(master).unwrap().data_attached);
        assert!(world.actors.get(clone).unwrap().data_attached);
        assert_eq!(world.actor_particle_owners.len(), 2);
        assert_eq!(world.particles.emitters.len(), 2);
        assert_eq!(world.particle_owners.len(), 1);
        assert_eq!(world.seeded_digest("failed-clone-detach".into()), original);
    }
    world
        .actor_particle_owners
        .iter_mut()
        .find(|owner| owner.actor == clone)
        .unwrap()
        .emitters
        .pop();
    assert!(world.detach_actor_model(master)?);
    assert!(world.particles.emitters.is_empty());
    assert!(world.actor_particle_owners.is_empty());
    assert!(world.particle_owners.is_empty());
    Ok(())
}

#[test]
fn detach_invalid_particle_ownership_propagates_a_typed_teardown_error() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut source = Source {
        pack: Some(pack()?),
        refusal: false,
        asks: 0,
    };
    let id = actor(&mut world, 9)?;
    world.attach_actor_model_handler(&mut source, id, false)?;
    world.particle_emit_request(id, None, 19, None, None)?;
    world.actor_particle_owners[0].emitters.push(0);
    let actor = world.actors.get_mut(id).unwrap();
    actor.fall_character_bits = 0x421;
    let fall = actor.fall.as_mut().unwrap();
    fall.clock_bits = 7.5f32.to_bits();
    fall.set_selector(3);
    let retained_fall = fall.clone();
    let option_qualified = actor.option_qualified;
    let original = world.seeded_digest("failed-detach".into());
    for _ in 0..2 {
        let error = world.detach_actor_model(id).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            world.actors.get(id).unwrap().data_attached,
            "an ownership error cannot claim successful handler detach"
        );
        assert_eq!(world.actor_particle_owners[0].emitters, [0, 0]);
        assert_eq!(world.particles.emitters.len(), 1);
        assert_eq!(world.particles.engines.len(), 1);
        assert_eq!(world.particle_owners.len(), 1);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.fall.as_ref(), Some(&retained_fall));
        assert_eq!(actor.fall_character_bits, 0x421);
        assert!(actor.collision_present);
        assert_eq!(actor.option_qualified, option_qualified);
        assert_eq!(world.seeded_digest("failed-detach".into()), original);
    }
    Ok(())
}
