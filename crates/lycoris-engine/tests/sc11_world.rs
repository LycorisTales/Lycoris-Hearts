//! Production WorldHost coverage for native type-6 mixed waits and particle count.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    interpreter::ScriptHost,
    particles::{ParticleTreeEmitter, math, parameters},
    wait::TriggerRecord,
    world::{ActorParticleOwner, EventAssets, MapParticlePack, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::fisp::LoopMode;
use std::{io, sync::Arc};

struct NoAssets;
impl EventAssets for NoAssets {}

fn record(flags: u16) -> TriggerRecord {
    TriggerRecord {
        kind: 6,
        flags,
        payload: 7,
        ..TriggerRecord::default()
    }
}

fn actor(world: &mut World) -> io::Result<lycoris_engine::actors::ActorId> {
    match world.actors.create(7, 0, None, 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => Ok(id),
        other => Err(io::Error::other(format!("actor not created: {other:?}"))),
    }
}

fn check(world: &mut World, record: &mut TriggerRecord) -> (Option<bool>, Option<String>) {
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world,
        assets: &mut assets,
    };
    let answer = host.check_trigger_mut(record);
    (
        answer,
        host.accuracy_fault().map(|fault| fault.finding.to_owned()),
    )
}

fn particle_owner(world: &mut World, id: lycoris_engine::actors::ActorId) -> io::Result<()> {
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    bytes[parameters::offsets::CONNECTION] = 2;
    bytes[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&4u32.to_le_bytes());
    let parameters = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("particle fixture refused"))?;
    let tree = vec![ParticleTreeEmitter {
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
    }];
    let emitters = world.particles.add_tree(&tree)?;
    let pack = Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 0,
        source_address: "sc11-fixture".into(),
        content_digest: "sc11-fixture".into(),
        package: Arc::new(Vec::new()),
        animation: None,
        tree,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        materials: vec![None],
        diagnostics: Vec::new(),
    });
    world.actor_particle_owners.push(ActorParticleOwner {
        actor: id,
        disk: DiskIndex(0),
        selector: None,
        pack: Some(pack),
        particle_tree_refused: false,
        emitters,
        names: Vec::new(),
        skeleton: None,
        track_nodes: Vec::new(),
        track_clip: None,
        particle_pose_sample: u64::MAX,
        drives: Vec::new(),
    });
    Ok(())
}

/// Install a selected FSS model and its live +0x200 fields as a coherent
/// handler/snapshot pair. Command32's omitted-from arm reads this existing
/// object state; a name-only AutoRate layout cannot supply its constructor.
fn install_visibility_snapshot(
    actor: &mut lycoris_engine::actors::Actor,
    layout: Arc<lycoris_engine::animation_colour::ColourModelLayout>,
    particle_tree: Option<&[ParticleTreeEmitter]>,
) -> io::Result<()> {
    use lycoris_engine::{animation_colour::ModelColourState, dynamics::NodeChannels};
    let mut model = ModelColourState::new(layout)?;
    if let Some(tree) = particle_tree {
        model.bind_particle_tree(tree).map_err(io::Error::other)?;
    }
    let names = model
        .layout
        .nodes
        .iter()
        .map(|node| node.name)
        .collect::<Vec<_>>();
    let authored = vec![
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: math::IDENTITY,
            runtime_root: false,
        };
        names.len()
    ];
    actor.animation.applied.prepare_nodes(&names, &authored)?;
    actor
        .animation
        .complement
        .prepare_nodes(&names, &authored)?;
    for node in 0..names.len() {
        actor
            .animation
            .applied
            .write_visibility_for_node(&model, node as u32, 1.0)?;
        actor
            .animation
            .complement
            .write_visibility_for_node(&model, node as u32, 1.0)?;
    }
    actor.animation.colours = Some(model);
    Ok(())
}
#[test]
fn earlier_motion_holds_before_later_idle_arms_and_restores() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_position([0.0; 3], [10.0, 0.0, 0.0], 10.0, 1.0);
    let saved = WorldState::capture(&world);
    let mut wait = record(0x0086); // motion, status bit, particle, in native order
    let original = wait;
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    assert_eq!(
        wait, original,
        "native type-6 Checking does not mutate the record"
    );
    world.actors.get_mut(id).unwrap().movement.clear();
    assert_eq!(check(&mut world, &mut wait).0, Some(false));
    saved.restore(&mut world)?;
    assert_eq!(check(&mut world, &mut wait).0, Some(true));
    assert_eq!(wait, original);
    Ok(())
}

#[test]
fn actor_handler_drawn_count_answers_last_arm_and_checkpoint_restores_it() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    particle_owner(&mut world, id)?;
    let mut wait = record(0x0080);
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    let idle_digest = world.seeded_digest("sc11-snapshot".into());
    world.particles.engines[0].drawn_count = 2;
    let drawn_digest = world.seeded_digest("sc11-snapshot".into());
    assert_ne!(
        drawn_digest, idle_digest,
        "a final dying draw has no live sprite row"
    );
    let saved = WorldState::capture(&world);
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    // A later proven particle hold settles the OR after an idle status bit.
    let mut mixed = record(0x0084);
    assert_eq!(check(&mut world, &mut mixed).0, Some(true));
    world.particles.engines[0].drawn_count = 0;
    assert_eq!(check(&mut world, &mut wait).0, Some(false));
    saved.restore(&mut world)?;
    assert_eq!(world.particles.engines[0].drawn_count, 2);
    assert_eq!(world.seeded_digest("sc11-snapshot".into()), drawn_digest);
    assert_eq!(check(&mut world, &mut wait).0, Some(true));
    Ok(())
}

#[test]
fn known_empty_tree_settles_but_refused_tree_remains_unanswered() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut wait = record(0x0080);
    assert_eq!(
        check(&mut world, &mut wait).0,
        Some(false),
        "native [ch+0x58] null handler settles before GetDraw"
    );
    world.actors.get_mut(id).unwrap().data_attached = true;
    assert_eq!(
        check(&mut world, &mut wait).0,
        None,
        "attached handler without Particle-stage owner is unanswered"
    );
    particle_owner(&mut world, id)?;
    let owner = &mut world.actor_particle_owners[0];
    owner.pack = None;
    owner.emitters.clear();
    assert_eq!(
        check(&mut world, &mut wait).0,
        Some(false),
        "Ok(None) is a native empty tree"
    );
    world.actor_particle_owners[0].particle_tree_refused = true;
    assert_eq!(
        check(&mut world, &mut wait).0,
        None,
        "refused tree cannot prove zero"
    );
    Ok(())
}

#[test]
fn retained_status_bit_one_drives_both_native_arms_and_restores() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut bit4 = record(0x0004);
    let mut bit8 = record(0x0008);
    assert_eq!(check(&mut world, &mut bit4), (Some(false), None));
    assert_eq!(check(&mut world, &mut bit8), (Some(false), None));
    // Inject the retained native field directly to test the query without
    // claiming an as-yet-untraced game command writes this bit.
    world.actors.get_mut(id).unwrap().status_bit1 = true;
    assert_eq!(
        world.actors.create(7, 0, None, 0)?,
        CreateOutcome::Existing(id),
        "duplicate CreateCharacter returns the existing live object"
    );
    let held_digest = world.seeded_digest("sc11-status".into());
    let saved = WorldState::capture(&world);
    assert_eq!(check(&mut world, &mut bit4), (Some(true), None));
    assert_eq!(check(&mut world, &mut bit8), (Some(true), None));
    world.actors.get_mut(id).unwrap().status_bit1 = false;
    assert_ne!(world.seeded_digest("sc11-status".into()), held_digest);
    assert_eq!(check(&mut world, &mut bit4).0, Some(false));
    saved.restore(&mut world)?;
    assert!(world.actors.get(id).unwrap().status_bit1);
    assert_eq!(world.seeded_digest("sc11-status".into()), held_digest);
    assert_eq!(check(&mut world, &mut bit8).0, Some(true));
    Ok(())
}

#[test]
fn native_scale_wait_excludes_same_node_visibility_and_restores() -> io::Result<()> {
    use lycoris_engine::auto_rate::{SCALE_KIND, VISIBILITY_KIND};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let rates = &mut world.actors.get_mut(id).unwrap().auto_rate;
    rates.sync_node_scale_value(3, [1.0; 3]);
    rates.sync_node_visibility(3, 1.0);
    assert!(rates.play_scale_nodes(&[3], 0, 8.0, None, [2.0; 3]));
    assert!(rates.play_visibility(0, &[3], 8.0, None, 0.0));
    assert_eq!(
        rates.active_record_targets(),
        [(3, SCALE_KIND), (3, VISIBILITY_KIND)]
    );
    let held = world.seeded_digest("sc11-scale".into());
    let saved = WorldState::capture(&world);
    let mut scale = record(0x0040);
    let mut mixed = record(0x0048); // idle status bit precedes kind-5 Scale.
    assert_eq!(check(&mut world, &mut scale), (Some(true), None));
    assert_eq!(check(&mut world, &mut mixed), (Some(true), None));
    world.actors.get_mut(id).unwrap().auto_rate.stop_scale();
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .active_record_targets(),
        [(3, VISIBILITY_KIND)]
    );
    assert_eq!(check(&mut world, &mut scale), (Some(false), None));
    assert_eq!(check(&mut world, &mut mixed), (Some(false), None));
    assert_ne!(world.seeded_digest("sc11-scale".into()), held);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("sc11-scale".into()), held);
    assert_eq!(check(&mut world, &mut scale), (Some(true), None));
    Ok(())
}

#[test]
fn native_clone_scale_record_holds_wait_after_rebinding() -> io::Result<()> {
    use lycoris_engine::{
        actors::CloneOutcome,
        animation_colour::{
            ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
        },
        auto_rate::SCALE_KIND,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let layout = ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 429,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    };
    let source = world.actors.get_mut(id).unwrap();
    source.data_attached = true;
    source.anim.set_data_attached();
    source.animation.colours = Some(ModelColourState::new(Arc::new(layout))?);
    source.auto_rate.sync_node_scale_value(0, [1.0; 3]);
    assert!(
        source
            .auto_rate
            .play_scale_nodes(&[0], 0, 8.0, None, [2.0; 3])
    );
    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 0x4000_00F0, 1)? else {
        return Err(io::Error::other("native scale clone was refused"));
    };
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .auto_rate
            .active_record_targets(),
        [(0, SCALE_KIND)]
    );
    assert!(
        world
            .actors
            .get(clone)
            .unwrap()
            .auto_rate
            .node_scales()
            .iter()
            .all(|slot| slot.ramp.is_none()),
        "native clone moves active scale into an independent rebound record"
    );
    let saved = WorldState::capture(&world);
    let held = world.seeded_digest("sc11-clone-scale".into());
    let mut clone_wait = TriggerRecord {
        payload: 7 | (0xF0 << 16),
        ..record(0x0040)
    };
    assert_eq!(check(&mut world, &mut clone_wait), (Some(true), None));
    world.actors.get_mut(clone).unwrap().auto_rate.stop_scale();
    assert_eq!(check(&mut world, &mut clone_wait), (Some(false), None));
    assert_ne!(world.seeded_digest("sc11-clone-scale".into()), held);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("sc11-clone-scale".into()), held);
    assert_eq!(check(&mut world, &mut clone_wait), (Some(true), None));
    Ok(())
}
#[test]
fn native_clone_and_recreated_slot_start_with_clear_status_bit() -> io::Result<()> {
    use lycoris_engine::actors::CloneOutcome;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let source = world.actors.get_mut(id).unwrap();
    source.data_attached = true;
    source.status_bit1 = true;
    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 0x4000_00F0, 1)? else {
        return Err(io::Error::other("native clone fixture was refused"));
    };
    assert!(world.actors.get(id).unwrap().status_bit1);
    assert!(
        !world.actors.get(clone).unwrap().status_bit1,
        "CreateClone calls fresh Create, and copies only status +0x0A bit 0"
    );
    let mut clone_wait = TriggerRecord {
        payload: 7 | (0xF0 << 16),
        ..record(0x0004)
    };
    assert_eq!(check(&mut world, &mut clone_wait).0, Some(false));
    assert!(world.actors.remove(id));
    let recreated = actor(&mut world)?;
    assert!(!world.actors.get(recreated).unwrap().status_bit1);
    assert_ne!(id, recreated, "slot generation changes on destruction");
    Ok(())
}

#[test]
fn named_command_32_colour_and_transparency_wait_run_and_restore() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::{ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId},
        auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement,
    };

    struct NamedAssets {
        rates: Arc<AutoRateModelLayout>,
        colours: Arc<ColourModelLayout>,
    }
    impl EventAssets for NamedAssets {
        fn actor_auto_rate_layout(
            &mut self,
            _disk: DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
            Ok(Some(self.rates.clone()))
        }
        fn actor_colour_layout(
            &mut self,
            _disk: DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<Arc<ColourModelLayout>>> {
            Ok(Some(self.colours.clone()))
        }
    }
    let name = |value: &[u8]| {
        let mut bytes = [0u8; 16];
        bytes[..value.len()].copy_from_slice(value);
        bytes
    };
    let object = |node| ColourObjectId {
        tree_offset: 0,
        node,
    };
    let mut assets = NamedAssets {
        rates: Arc::new(AutoRateModelLayout {
            nodes: vec![
                AutoRateModelNode {
                    name: name(b"shade"),
                    class: AutoRateNodeClass::Renderer,
                    node_type: 1,
                    category: 0,
                    parent: None,
                    children: Vec::new(),
                },
                AutoRateModelNode {
                    name: name(b"other"),
                    class: AutoRateNodeClass::Renderer,
                    node_type: 1,
                    category: 0,
                    parent: None,
                    children: Vec::new(),
                },
            ],
        }),
        colours: Arc::new(ColourModelLayout {
            nodes: [b"shade".as_slice(), b"other".as_slice()]
                .into_iter()
                .enumerate()
                .map(|(index, value)| ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name_hash: 0,
                    name: name(value),
                    object: object(index),
                    destination: ColourDestination::Mesh(object(index)),
                })
                .collect(),
        }),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = placement::character_file(1061, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("fixture character has no model file"))?;
    let id = match world.actors.create(1061, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("actor not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.slot_defaults = (1061, 0);
    let mut wait = TriggerRecord {
        payload: 1061,
        ..record(0x0020)
    };
    let mut alpha_wait = TriggerRecord {
        flags: 0x0010,
        ..wait
    };
    let mut both_wait = TriggerRecord {
        flags: 0x0030,
        ..wait
    };
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(false), None));
    let make_command = |word0: u32, duration: u32, values: &[u32]| {
        let mut operands = vec![word0, duration];
        operands.extend(
            name(b"shade")
                .chunks_exact(4)
                .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())),
        );
        operands.extend(values);
        let count = operands.len() as u8;
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command: DecodedCommand {
                offset: 24,
                header: 0x32 | (u32::from(count) << 8) | (0x02 << 16),
                opcode: 0x32,
                argument: 0x02,
                operand_count: count,
                keep_going: false,
                operands,
            },
        })
    };
    let colours = |world: &World| {
        let actor = world.actors.get(id).unwrap();
        let colour = actor.animation.colours.as_ref().unwrap();
        [
            colour.colour_value_for_node(0).unwrap(),
            colour.colour_value_for_node(1).unwrap(),
        ]
    };
    world.execute(
        &mut assets,
        make_command(
            0x42,
            10,
            &[
                0.5f32.to_bits(),
                0.6f32.to_bits(),
                0.7f32.to_bits(),
                0.25f32.to_bits(),
            ],
        ),
    )?;
    assert_eq!(
        colours(&world),
        [[1.0; 4]; 2],
        "positive-duration Play only allocates rates"
    );
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(true), None));
    assert_eq!(check(&mut world, &mut both_wait), (Some(true), None));
    let actor = world.actors.get(id).unwrap();
    assert!(actor.auto_rate.named_rate(0).is_some());
    assert!(actor.auto_rate.named_rate(1).is_none());
    let pending_digest = world.seeded_digest("sc11-named".into());
    let saved = WorldState::capture(&world);
    world.run_actors(&mut assets, 5.0)?;
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    assert_eq!(
        colours(&world),
        [[1.0; 4]; 2],
        "native GetValue publishes t=0 before Base::Run advances to t=5"
    );
    assert_ne!(world.seeded_digest("sc11-named".into()), pending_digest);
    world.run_actors(&mut assets, 5.0)?;
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    let after_half = colours(&world);
    for (actual, expected) in after_half[0].into_iter().zip([0.75, 0.8, 0.85, 0.625]) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "actual {actual}, expected {expected}"
        );
    }
    assert_eq!(
        after_half[1], [1.0; 4],
        "unselected renderer stays untouched"
    );
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    assert_eq!(colours(&world), [[0.5, 0.6, 0.7, 0.25], [1.0; 4]]);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(false), None));
    assert_eq!(check(&mut world, &mut both_wait), (Some(false), None));
    assert_eq!(colours(&world), [[0.5, 0.6, 0.7, 0.25], [1.0; 4]]);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("sc11-named".into()), pending_digest);
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(true), None));
    assert_eq!(colours(&world), [[1.0; 4]; 2]);
    world.execute(
        &mut assets,
        make_command(
            0x2,
            0,
            &[0.2f32.to_bits(), 0.3f32.to_bits(), 0.4f32.to_bits()],
        ),
    )?;
    assert_eq!(colours(&world), [[0.2, 0.3, 0.4, 1.0], [1.0; 4]]);
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(true), None));
    let rgb_digest = world.seeded_digest("sc11-named".into());
    let saved_rgb = WorldState::capture(&world);
    world.execute(&mut assets, make_command(0x40, 0, &[0.35f32.to_bits()]))?;
    assert_eq!(colours(&world), [[0.2, 0.3, 0.4, 0.35], [1.0; 4]]);
    assert_eq!(check(&mut world, &mut both_wait), (Some(false), None));
    saved_rgb.restore(&mut world)?;
    assert_eq!(world.seeded_digest("sc11-named".into()), rgb_digest);
    assert_eq!(colours(&world), [[0.2, 0.3, 0.4, 1.0], [1.0; 4]]);
    assert_eq!(check(&mut world, &mut alpha_wait), (Some(true), None));
    Ok(())
}

#[test]
fn main_wait_reads_parked_ring_before_idle_running_clip_and_restores() -> io::Result<()> {
    use lycoris_engine::complement::{AnimationRequest, ClipFacts, SwitchArm};
    let facts = ClipFacts {
        length: 20.0,
        root_position_type: None,
        root_rotation_type: None,
        root_velocity: [0.0; 3],
        had_controller: false,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut wait = record(0x0001);
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    let idle = AnimationRequest {
        index: 1,
        ..Default::default()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(0, 1 << lycoris_engine::animation_driver::ANIM_KIND_SHIFT);
    actor.anim.set_animation(idle).map_err(io::Error::from)?;
    assert_eq!(
        check(&mut world, &mut wait),
        (Some(true), None),
        "native [anim+A0+read_cursor*4] holds before a clip runs"
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .switch(SwitchArm::NothingRunning, &facts, 1.0)?;
    assert_eq!(
        check(&mut world, &mut wait),
        (Some(false), None),
        "field motion 1 is idle once its blend has ended"
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            ..Default::default()
        })
        .map_err(io::Error::from)?;
    let pending_digest = world.seeded_digest("sc11-main-ring".into());
    let saved = WorldState::capture(&world);
    assert_eq!(
        check(&mut world, &mut wait),
        (Some(true), None),
        "queued replacement holds even while the current clip is idle"
    );
    world.actors.get_mut(id).unwrap().anim.stop();
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("sc11-main-ring".into()), pending_digest);
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    Ok(())
}

#[test]
fn main_wait_checks_retained_running_word_even_with_finished_control_bit() -> io::Result<()> {
    use lycoris_engine::complement::{AnimationRequest, ClipFacts, SwitchArm, running_flags};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(0, 5 << lycoris_engine::animation_driver::ANIM_KIND_SHIFT);
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            end_frame: 1.0,
            ..Default::default()
        })
        .map_err(io::Error::from)?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 5.0,
            root_position_type: None,
            root_rotation_type: None,
            root_velocity: [0.0; 3],
            had_controller: false,
        },
        1.0,
    )?;
    assert_eq!(
        actor.anim.advance(2.0),
        lycoris_engine::complement::TickState::Finished
    );
    assert_ne!(actor.anim.flags() & running_flags::FINISHED, 0);
    assert!(actor.anim.running().is_some());
    let mut wait = record(0x0001);
    assert_eq!(
        check(&mut world, &mut wait),
        (Some(true), None),
        "Checking tests the retained running identity, not FINISHED"
    );
    let saved = WorldState::capture(&world);
    world.actors.get_mut(id).unwrap().anim.stop();
    assert_eq!(check(&mut world, &mut wait), (Some(false), None));
    saved.restore(&mut world)?;
    assert_eq!(check(&mut world, &mut wait), (Some(true), None));
    Ok(())
}

#[test]
fn native_command_32_visibility_selection_uses_authored_child_order() -> io::Result<()> {
    use lycoris_engine::{
        auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement,
    };
    struct VisibilityAssets(Arc<AutoRateModelLayout>);
    impl EventAssets for VisibilityAssets {
        fn actor_auto_rate_layout(
            &mut self,
            _disk: DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
            Ok(Some(self.0.clone()))
        }
    }
    let name = |value: &[u8]| {
        let mut bytes = [0u8; 16];
        bytes[..value.len()].copy_from_slice(value);
        bytes
    };
    let node = |label: &[u8], category, node_type, parent, children: Vec<u32>| AutoRateModelNode {
        name: name(label),
        class: AutoRateNodeClass::Ignored,
        node_type,
        category,
        parent,
        children,
    };
    let mut assets = VisibilityAssets(Arc::new(AutoRateModelLayout {
        nodes: vec![
            node(b"root", 3, 0, None, vec![2, 6, 1]),
            node(b"root_a", 0, 1, Some(0), vec![]),
            node(b"root_b", 0, 9, Some(0), vec![]),
            node(b"root_null", 0, 0, None, vec![4]),
            node(b"leaf", 0, 1, Some(3), vec![]),
            node(b"root_ignored", 0, 2, None, vec![]),
            node(b"leaf_two", 0, 2, Some(0), vec![]),
        ],
    }));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = placement::character_file(1061, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("fixture character has no model file"))?;
    let id = match world.actors.create(1061, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("actor not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    // The AutoRate hierarchy and the live colour/snapshot owner describe the
    // same selected FSS ordinals; every omitted-from read has a +0x200 value.
    let colour_nodes = assets
        .0
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let object = lycoris_engine::animation_colour::ColourObjectId {
                tree_offset: 0,
                node: index,
            };
            let destination = match (node.category, node.node_type) {
                (0 | 2, 1 | 8) => lycoris_engine::animation_colour::ColourDestination::Mesh(object),
                (0 | 2, 10) => {
                    lycoris_engine::animation_colour::ColourDestination::ParticleEngine(object)
                }
                _ => lycoris_engine::animation_colour::ColourDestination::Unqualified {
                    category: node.category,
                    node_type: node.node_type,
                },
            };
            lycoris_engine::animation_colour::ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: node.name,
                name_hash: node
                    .name
                    .iter()
                    .take_while(|byte| **byte != 0)
                    .map(|byte| u32::from(*byte))
                    .sum(),
                object,
                destination,
            }
        })
        .collect();
    install_visibility_snapshot(
        world.actors.get_mut(id).unwrap(),
        Arc::new(lycoris_engine::animation_colour::ColourModelLayout {
            nodes: colour_nodes,
        }),
        None,
    )?;
    world.slot_defaults = (1061, 0);
    let command = |prefix: &[u8], argument: u8| {
        let mut operands = vec![0x4002_0000, 0];
        operands.extend(
            name(prefix)
                .chunks_exact(4)
                .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())),
        );
        operands.push(0.25f32.to_bits());
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command: DecodedCommand {
                offset: 24,
                header: 0x32 | ((operands.len() as u32) << 8) | ((argument as u32) << 16),
                opcode: 0x32,
                argument,
                operand_count: operands.len() as u8,
                keep_going: false,
                operands,
            },
        })
    };
    world.execute(&mut assets, command(b"root", 0x02))?;
    let rows = world.actors.get(id).unwrap().auto_rate.node_visibilities();
    assert_eq!(
        rows.iter().map(|row| row.node).collect::<Vec<_>>(),
        [0, 2, 6, 1]
    );
    assert!(rows.iter().all(|row| row.value == 0.25));
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .clear_node_visibilities();
    // Empty inclusive names clear bit25 before the per-id call.
    world.execute(&mut assets, command(b"", 0x02))?;
    let rows = world.actors.get(id).unwrap().auto_rate.node_visibilities();
    assert_eq!(
        rows.iter().map(|row| row.node).collect::<Vec<_>>(),
        [0, 1, 2, 4]
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .clear_node_visibilities();
    // Bit26 inverts the nonempty prefix, leaving only the independently
    // named leaf; the type2 source is ineligible for the named overload.
    world.execute(&mut assets, command(b"root", 0x0A))?;
    let rows = world.actors.get(id).unwrap().auto_rate.node_visibilities();
    assert_eq!(rows.iter().map(|row| row.node).collect::<Vec<_>>(), [4]);
    saved.restore(&mut world)?;
    let rows = world.actors.get(id).unwrap().auto_rate.node_visibilities();
    assert_eq!(
        rows.iter().map(|row| row.node).collect::<Vec<_>>(),
        [0, 2, 6, 1]
    );
    Ok(())
}

#[test]
fn native_visibility_null_particle_redirect_skips_one_but_visits_child() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::{ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId},
        auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement,
    };
    struct ParticleVisibilityAssets {
        rates: Arc<AutoRateModelLayout>,
        colours: Arc<ColourModelLayout>,
        pack: Arc<MapParticlePack>,
    }
    impl EventAssets for ParticleVisibilityAssets {
        fn actor_auto_rate_layout(
            &mut self,
            _: DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
            Ok(Some(self.rates.clone()))
        }
        fn actor_colour_layout(
            &mut self,
            _: DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<ColourModelLayout>>> {
            Ok(Some(self.colours.clone()))
        }
        fn actor_particle_pack(
            &mut self,
            _: DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<MapParticlePack>>> {
            Ok(Some(self.pack.clone()))
        }
    }
    let name = |value: &[u8]| {
        let mut bytes = [0u8; 16];
        bytes[..value.len()].copy_from_slice(value);
        bytes
    };
    let object = |node| ColourObjectId {
        tree_offset: 0,
        node,
    };
    let mut assets = ParticleVisibilityAssets {
        rates: Arc::new(AutoRateModelLayout {
            nodes: vec![
                AutoRateModelNode {
                    name: name(b"smoke"),
                    class: AutoRateNodeClass::Renderer,
                    node_type: 10,
                    category: 0,
                    parent: None,
                    children: vec![1],
                },
                AutoRateModelNode {
                    name: name(b"smoke_child"),
                    class: AutoRateNodeClass::Renderer,
                    node_type: 1,
                    category: 0,
                    parent: Some(0),
                    children: vec![],
                },
            ],
        }),
        colours: Arc::new(ColourModelLayout {
            nodes: vec![
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name_hash: 0,
                    name: name(b"smoke"),
                    object: object(0),
                    destination: ColourDestination::ParticleEngine(object(0)),
                },
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name_hash: 0,
                    name: name(b"smoke_child"),
                    object: object(1),
                    destination: ColourDestination::Mesh(object(1)),
                },
            ],
        }),
        pack: Arc::new(MapParticlePack {
            camera_hierarchy: None,
            map: 0,
            source_address: "visibility-null-fixture".into(),
            content_digest: "visibility-null-fixture".into(),
            package: Arc::new(Vec::new()),
            animation: None,
            tree: Vec::new(),
            names: Vec::new(),
            visibility_nodes: Vec::new(),
            materials: Vec::new(),
            diagnostics: Vec::new(),
        }),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = placement::character_file(1061, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("fixture character has no model file"))?;
    let id = match world.actors.create(1061, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("actor not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    // The emitter has no particle-engine redirect, while its mesh child has
    // a real selected object and prior +0x200 value.
    install_visibility_snapshot(
        world.actors.get_mut(id).unwrap(),
        assets.colours.clone(),
        Some(&assets.pack.tree),
    )?;
    world.slot_defaults = (1061, 0);
    let mut operands = vec![0x4002_0000, 0];
    operands.extend(
        name(b"smoke")
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())),
    );
    operands.push(0.5f32.to_bits());
    world.execute(
        &mut assets,
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command: DecodedCommand {
                offset: 24,
                header: 0x32 | ((operands.len() as u32) << 8) | (0x02 << 16),
                opcode: 0x32,
                argument: 0x02,
                operand_count: operands.len() as u8,
                keep_going: false,
                operands,
            },
        }),
    )?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .renderer_node_binding(0),
        Ok(None)
    );
    let rows = world.actors.get(id).unwrap().auto_rate.node_visibilities();
    assert_eq!(rows.iter().map(|row| row.node).collect::<Vec<_>>(), [1]);
    Ok(())
}

#[test]
fn native_visibility_empty_inverse_returns_before_model_lookup() -> io::Result<()> {
    use lycoris_engine::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.slot_defaults = (7, 0);
    let operands = vec![0x4002_0000, 0, 0, 0, 0, 0, 0.5f32.to_bits()];
    let command = EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 24,
            header: 0x32 | ((operands.len() as u32) << 8) | (0x0A << 16),
            opcode: 0x32,
            argument: 0x0A,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
    });
    world.execute(&mut NoAssets, command)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .node_visibilities()
            .is_empty()
    );
    Ok(())
}
