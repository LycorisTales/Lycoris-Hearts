use super::*;

#[test]
fn kamikaze_line_runtime_root_reaches_the_other_character() -> io::Result<()> {
    use crate::{
        actors::CreateOutcome,
        dynamics::{IDENTITY, NodeChannels},
    };
    let (mut world, other) = native_action_visual_owner()?;
    let mut assets = NativeActionVisualAssets::new();
    let mut endpoint = [0; 16];
    endpoint[..3].copy_from_slice(b"End");
    assets.tree = Arc::new((
        vec![[0; 16], endpoint],
        vec![
            // USA4233's category3 record has zero scale. The live object is
            // constructed at identity, then Line.Run38FA64 writes its length.
            NodeChannels {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [0.0; 3],
                pivot: IDENTITY,
                runtime_root: true,
            },
            NodeChannels {
                position: [0.0, 0.0, 1.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                pivot: IDENTITY,
                runtime_root: false,
            },
        ],
        vec![None, Some(0)],
        vec![0; 2],
    ));
    let CreateOutcome::Created(line) =
        world
            .actors
            .create(4233, 0, placement::character_file(4233, GameBuild::Usa), 0)?
    else {
        panic!("line fixture absent")
    };
    let actor = world.actors.get_mut(line).unwrap();
    actor.data_attached = true;
    actor.set_local_position(Vector3::new(100.0, 20.0, 50.0));
    for point in [
        [400.0, 99.0, 450.0],
        [-200.0, 99.0, -350.0],
        [100.0, 99.0, 50.0],
    ] {
        world
            .actors
            .get_mut(other)
            .unwrap()
            .set_local_position(Vector3::new(point[0], point[1], point[2]));
        world.battle_formation_line_run(&mut assets, line, other)?;
        let matrix = world
            .actor_node_matrix(&mut assets, line, &endpoint)?
            .unwrap();
        for (actual, expected) in [matrix[0][3], matrix[1][3], matrix[2][3]]
            .into_iter()
            .zip([point[0], 20.0, point[2]])
        {
            assert!(
                (actual - expected).abs() < 0.01,
                "line endpoint {actual} != {expected}"
            );
        }
        let root = world.actors.get(line).unwrap().hierarchy_root();
        let tip = crate::dynamics::transform_point(&root, [0.0, 0.0, 1.0]);
        assert!((tip[0] - point[0]).abs() < 0.01);
        assert!((tip[2] - point[2]).abs() < 0.01);
    }
    Ok(())
}

/// Prepared model/animation ownership is real, while the tiny model hierarchy
/// is a fixture. Rules below are from retail399C40/38E1D0, not capture offsets.
struct NativeActionVisualAssets {
    model: Arc<[u8]>,
    animation: Arc<[u8]>,
    tree: Arc<crate::particles::tree::Hierarchy>,
    reads: usize,
}

impl NativeActionVisualAssets {
    fn new() -> Self {
        let stored = |bytes: &[u8]| {
            let mut block = b"SLZ\0".to_vec();
            block.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            block.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            block.extend_from_slice(&0u32.to_le_bytes());
            block.extend_from_slice(bytes);
            block
        };
        let attributes = stored(b"fixture attributes");
        let mut model = b"Kods".to_vec();
        model.extend_from_slice(&2u32.to_le_bytes());
        model.extend_from_slice(&0u32.to_le_bytes());
        model.extend_from_slice(&(attributes.len() as u32).to_le_bytes());
        model.extend_from_slice(&attributes);
        model.extend_from_slice(&stored(b"fixture model"));
        Self {
            model: model.into(),
            animation: Arc::from(b"Kods\0\0\0\0".as_slice()),
            tree: Arc::new((
                vec![[0; 16]],
                vec![crate::dynamics::NodeChannels {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    pivot: crate::dynamics::IDENTITY,
                    runtime_root: false,
                }],
                vec![None],
                vec![0],
            )),
            reads: 0,
        }
    }
}

impl EventAssets for NativeActionVisualAssets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        list: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        let bytes = match (character, kind, list) {
            (0x1030 | 0xfd6 | 0xfcb | 4001, 0, 1) => &self.model,
            (0x1030 | 0xfd6 | 0xfcb | 4001, 5, 1) => &self.animation,
            _ => return Ok(None),
        };
        Ok(Some(crate::character_files::SourceSpan {
            disk: u32::from(character),
            offset: u64::from(kind),
            length: bytes.len() as u64,
        }))
    }
    fn prepare_character_file(
        &mut self,
        span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.reads += 1;
        Ok(Some(if span.offset == 0 {
            self.model.clone()
        } else {
            self.animation.clone()
        }))
    }
    fn ground_height(
        &mut self,
        _: Option<u32>,
        _: [f32; 3],
    ) -> io::Result<Option<crate::movement::GroundHit>> {
        // The native aura's height selector6 requires actual ground evidence;
        // this fixture supplies a prepared horizontal plane at y0.
        Ok(Some(crate::movement::GroundHit {
            height: 0.0,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        Ok(Some(self.tree.clone()))
    }
    fn actor_auto_rate_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::auto_rate_named::AutoRateModelLayout>>> {
        use crate::auto_rate_named::*;
        Ok(Some(Arc::new(AutoRateModelLayout {
            nodes: vec![AutoRateModelNode {
                name: [0; 16],
                class: AutoRateNodeClass::Renderer,
                node_type: 1,
                category: 0,
                parent: None,
                children: Vec::new(),
            }],
        })))
    }
    fn actor_colour_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        use crate::animation_colour::*;
        let object = ColourObjectId {
            tree_offset: 0,
            node: 0,
        };
        Ok(Some(Arc::new(ColourModelLayout {
            nodes: vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: [0; 16],
                name_hash: 0,
                object,
                destination: ColourDestination::Mesh(object),
            }],
        })))
    }
}

fn native_action_visual_owner() -> io::Result<(World, ActorId)> {
    use crate::combat::{
        action::ActionState,
        setup::{BattleOrder, OrderFlags},
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.managers_present = true;
    // Real battle-character teardown also finishes its reward/effect owners.
    // This fixture owns no items or skills, but still admits the reserved item0
    // record so those managers use the same validated table path as production.
    world.battle.tables = Some(Arc::new(crate::combat::assets::BattleSourceTables {
        item_parameters: Arc::from([0u8; 28]),
        ..Default::default()
    }));
    let owner = world
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: 1000,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(1),
            },
            None,
        )?
        .unwrap();
    let character = world.battle.character_mut(owner).unwrap();
    character.action = ActionState::new(false, [0, 1, 2, 3, 0xff], 4);
    character.action.kind = 1;
    character.action.base_status = 1;
    character.attach_status = 4;
    character.team = 1;
    character.action.motion_attribute = 2;
    character.volty_enabled = true;
    character.volty.set(100);
    character.owned_volty = character.volty;
    let actor = world.actors.get_mut(owner).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.collision_present = true;
    actor.camera_walk = Some(crate::character_display::CharacterWalk {
        height: 170.0,
        radius: 37.5,
        half_x: 0.0,
        half_z: 0.0,
        kind: 0,
        centre_x: 0.0,
        centre_z: 0.0,
    });
    actor.set_local_position(Vector3::new(10.0, 20.0, 30.0));
    actor.run_display_matrix();
    Ok((world, owner))
}

fn prepare_native_action_visuals(
    world: &mut World,
    assets: &mut NativeActionVisualAssets,
    characters: &[u16],
) -> io::Result<()> {
    world
        .battle
        .sources
        .character_orders
        .extend(
            characters
                .iter()
                .map(|character| crate::combat::runtime::CharacterLoadOrder {
                    character: *character,
                    model: 1,
                    animation: 0x1401,
                    action: 0,
                }),
        );
    world.battle_prepare_character_orders(assets)?;
    world.prepare_pending_shared_model_reads(assets)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(assets)
}

fn hitmark_missing_motion_life_boundary(animation: Arc<[u8]>) -> io::Result<()> {
    use crate::{
        animation_driver::AnimationDiagnostic, checkpoint::SessionCheckpoint, flags::EventFlags,
        interpreter::Interpreter, rng::EngineRandom,
    };
    let (mut world, owner) = native_action_visual_owner()?;
    let mut assets = NativeActionVisualAssets::new();
    assets.animation = animation;
    prepare_native_action_visuals(&mut world, &mut assets, &[4001])?;
    let reads = assets.reads;
    let parked = world.animation.stats().parked;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(19),
    );
    let random = interpreter.random.clone();
    let mut hitmark_random = random.clone();
    world.battle_hit_mark_at(
        &mut assets,
        Some(&mut interpreter),
        owner,
        owner,
        [10.0, 20.0, 30.0],
        0.5,
        4001,
        5,
        &mut hitmark_random,
    )?;
    let missing = world
        .actors
        .iter()
        .find(|actor| actor.number == 4001)
        .unwrap();
    let missing_id = missing.id;
    assert!(missing.data_attached);
    assert_eq!(missing.modelling_selector, Some(1));
    assert_eq!(missing.animation_slot(3), Some(0x1401));
    assert_eq!(missing.local_position(), Vector3::new(10.0, 20.0, 30.0));
    assert!(missing.anim.next_parked().is_none());
    assert!(missing.anim.running().is_none());
    assert_eq!(missing.animation.direct_motion_count, 0);
    assert_eq!(missing.animation.motion_status, 0);
    assert_eq!(world.animation.stats().parked, parked);
    assert!(world.animation.diagnostics().iter().any(|diagnostic| {
        matches!(diagnostic, AnimationDiagnostic::ClipRefusedAbsent { actor, address }
            if *actor == missing_id && address.slot == 3 && address.index == 5)
    }));
    let life = world.equipment_fades.life.get(missing_id).unwrap();
    assert_eq!(life.flags & 1, 1);
    assert_eq!(
        life.conditions
            .iter()
            .map(|condition| (condition.kind, condition.flags))
            .collect::<Vec<_>>(),
        [(6, 1), (6, 0x80)]
    );
    assert_eq!(
        world.battle.visual_effects.hitmark_rotation_tasks,
        [missing_id]
    );
    // A neighbouring authored motion must retain its genuine request. The
    // absence rule cannot delete the model early or disable the whole set.
    let present = world
        .battle_play_character_effect_with_scripts(
            &mut assets,
            Some(&mut interpreter),
            [4001, 1, 1, 4],
            [0.0; 3],
            Posture::default(),
            None,
            0,
        )?
        .unwrap();
    let request = world
        .actors
        .get(present)
        .unwrap()
        .anim
        .next_parked()
        .unwrap();
    assert_eq!(
        (
            request.slot,
            request.index,
            request.behaviour,
            request.repeats
        ),
        (3, 4, 1, 0)
    );
    assert_eq!(world.animation.stats().parked, parked + 1);
    // This fixture has no numbered rotation nodes or particle emitter, so
    // both native predicates can settle at Life's first admitted Run. No
    // animation Run is needed to discover the absent FAS.
    world.battle_run_hitmark_rotation_tasks(&mut assets, &mut hitmark_random)?;
    assert_eq!(hitmark_random, random);
    let checkpoint = SessionCheckpoint::capture(
        lycoris_core::SessionGeneration(1),
        &interpreter,
        &world,
        "missing hitmark motion before native Life",
    );
    let before = world.seeded_digest("missing-motion-before-life".into());
    let mut deleted = None;
    for _ in 0..2 {
        assert_eq!(
            world.seeded_digest("missing-motion-before-life".into()),
            before
        );
        assert!(world.equipment_life_run_with_scripts(
            &mut assets,
            Some(&mut interpreter),
            missing_id,
        )?);
        assert!(world.actors.get(missing_id).is_none());
        assert!(world.equipment_fades.life.get(missing_id).is_none());
        assert!(!world.equipment_life_run_with_scripts(
            &mut assets,
            Some(&mut interpreter),
            present,
        )?);
        assert!(world.actors.get(present).is_some());
        let digest = world.seeded_digest("missing-motion-after-life".into());
        if let Some(expected) = &deleted {
            assert_eq!(&digest, expected);
        } else {
            deleted = Some(digest);
        }
        checkpoint.restore(&mut interpreter, &mut world)?;
    }
    assert_eq!(
        assets.reads, reads,
        "admission and Life use retained source"
    );
    assert_eq!(interpreter.random, random);
    Ok(())
}

#[test]
fn hitmark_absent_motion_is_refused_before_queue_and_life_replays_native_boundary() -> io::Result<()>
{
    let mut archive = b"Kods".to_vec();
    archive.extend_from_slice(&14u32.to_le_bytes());
    for member in 0..14 {
        let pointer = match member {
            8 => 0u32,
            12 => 1,
            _ => u32::MAX,
        };
        archive.extend_from_slice(&pointer.to_le_bytes());
    }
    archive.extend_from_slice(&[0, 0]);
    hitmark_missing_motion_life_boundary(archive.into())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_hitmark4001_motion5_source_absence_preserves_model_and_native_life() -> io::Result<()> {
    use lycoris_formats::{datacenter::DataCenter, kods::Kods, source};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)?;
    let disk = placement::character_file(4001, GameBuild::Usa)
        .unwrap()
        .disk;
    assert_eq!(disk, DiskIndex(2127));
    let mut index = DataCenter::load(source.as_ref(), 16 * 1024 * 1024)?;
    let region = index
        .regions_of_disk(disk, source.size(disk)?)?
        .into_iter()
        .find(|region| region.kind == 5)
        .ok_or_else(|| io::Error::other("USA4001 event animation region absent"))?;
    let entry = region
        .entries
        .iter()
        .find(|entry| entry.slot == 1)
        .ok_or_else(|| io::Error::other("USA4001 event selector1 absent"))?;
    let animation = source.read_range(disk, entry.offset, entry.bytes)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&animation),
        "6a77fdebb421310a8a4069e8a79f4f31554bd2b94334e26174793a66ec891b6c"
    );
    let archive = Kods::parse(&animation, 0)?;
    assert_eq!(archive.count, 22);
    assert_eq!(archive.internal_address(10)?, None);
    assert!(archive.internal_address(8)?.is_some());
    assert!(archive.internal_address(12)?.is_some());
    // Only the package comes from the disc; the tiny model hierarchy above
    // deliberately has no emitted particles or RandomRotate nodes.
    hitmark_missing_motion_life_boundary(animation.into())
}

#[test]
fn full_volty_aura_owns_prepared_actor_cooldown_fade_and_destructor() -> io::Result<()> {
    use crate::{flags::EventFlags, interpreter::Interpreter, rng::EngineRandom};
    let (mut world, owner) = native_action_visual_owner()?;
    let mut assets = NativeActionVisualAssets::new();
    prepare_native_action_visuals(&mut world, &mut assets, &[0xfd6])?;
    let reads = assets.reads;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_state([0; crate::rng::TABLE_WORDS], 1).unwrap(),
    );
    let random = interpreter.random.clone();
    world.battle_full_volty_aura_run_with_scripts(
        &mut assets,
        Some(&mut interpreter),
        owner,
        1.0,
    )?;
    let effect = world.battle.plugins[&owner].full_volty_aura.unwrap();
    let actor = world.actors.get(effect).unwrap();
    assert_eq!(actor.number, 4054);
    assert!(actor.data_attached);
    assert_eq!(actor.clone_of, None);
    assert_eq!(actor.modelling_selector, Some(1));
    assert_eq!(actor.animation_slot(0), Some(0x1401));
    // Observe both real queue entries without consuming the actor's queue.
    let mut queue = actor.anim.clone();
    let onset = queue.refuse_parked().unwrap();
    let looping = queue.refuse_parked().unwrap();
    assert_eq!(
        (onset.slot, onset.index, onset.behaviour, onset.repeats),
        (0, 1, 7, 0)
    );
    assert_eq!(
        (
            looping.slot,
            looping.index,
            looping.behaviour,
            looping.repeats
        ),
        (0, 2, 6, -1)
    );
    assert_eq!((onset.play_speed, looping.play_speed), (1.0, 1.0));
    let sync = world.battle.visual_effects.effects[&effect]
        .synchronizer
        .as_ref()
        .unwrap();
    assert_eq!(sync.position, Some(VisualNode::root(owner)));
    assert_eq!(sync.rotation, Some(VisualNode::root(owner)));
    assert_eq!(sync.scale, Some(VisualNode::root(owner)));
    assert_eq!(sync.height, None);
    assert!(sync.ground_height);
    assert!(world.equipment_fades.life.get(effect).is_none());
    assert_eq!(
        world.battle.character(owner).unwrap().action.volty_cooldown,
        299.0
    );
    assert!(
        !world
            .battle
            .character(owner)
            .unwrap()
            .action
            .can_volty_break()
    );
    let retained = world.battle.plugins[&owner].clone();
    assert_eq!(retained.full_volty_aura, Some(effect));
    let mut with_aura = Vec::new();
    retained.fold_digest(&mut |value| with_aura.push(value));
    let mut cleared = retained.clone();
    cleared.full_volty_aura = None;
    let mut without_aura = Vec::new();
    cleared.fold_digest(&mut |value| without_aura.push(value));
    assert_ne!(with_aura, without_aura);

    world.battle_full_volty_aura_run_with_scripts(
        &mut assets,
        Some(&mut interpreter),
        owner,
        2.0,
    )?;
    assert_eq!(world.battle.plugins[&owner].full_volty_aura, Some(effect));
    assert_eq!(
        world.battle.character(owner).unwrap().action.volty_cooldown,
        297.0
    );
    assert_eq!(
        world
            .actors
            .iter()
            .filter(|actor| actor.number == 4054)
            .count(),
        1
    );
    world.battle.character_mut(owner).unwrap().volty.set(99);
    world.battle_full_volty_aura_run_with_scripts(
        &mut assets,
        Some(&mut interpreter),
        owner,
        1.0,
    )?;
    assert_eq!(world.battle.plugins[&owner].full_volty_aura, None);
    assert_eq!(
        world.battle.character(owner).unwrap().action.volty_cooldown,
        0.0
    );
    let actor = world.actors.get(effect).unwrap();
    assert!(
        actor
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency_is_working(1)
    );
    assert_eq!(actor.auto_rate.named_rate(0).unwrap().transparency(1), 1.0);
    let life = world.equipment_fades.life.get(effect).unwrap();
    assert_eq!(life.flags & 1, 1);
    assert_eq!(
        life.conditions
            .iter()
            .map(|row| (row.kind, row.flags))
            .collect::<Vec<_>>(),
        [(6, 1), (6, 0x80), (6, 0x10)]
    );
    assert!(!world.equipment_life_run_with_scripts(&mut assets, Some(&mut interpreter), effect)?);
    world.actors.get_mut(effect).unwrap().auto_rate.run(20.0);
    // AutoRate publishes the prior clock's value before advancing it, and
    // keeps its source end-margin before retiring the ramp.
    world.actors.get_mut(effect).unwrap().auto_rate.run(1.0);
    world.actors.get_mut(effect).unwrap().auto_rate.run(0.0);
    assert_eq!(
        world
            .actors
            .get(effect)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency(1),
        0.0
    );
    // An alpha ramp is not a fabricated FAS end or particle completion.
    assert!(world.actors.get(effect).is_some());

    world.battle.character_mut(owner).unwrap().volty.set(100);
    world.battle_full_volty_aura_run_with_scripts(
        &mut assets,
        Some(&mut interpreter),
        owner,
        0.0,
    )?;
    let second = world.battle.plugins[&owner].full_volty_aura.unwrap();
    assert_ne!(second, effect);
    world.battle_delete_character(&mut assets, Some(&mut interpreter), owner, true)?;
    assert!(world.battle.character(owner).is_none());
    assert!(world.actors.get(owner).is_some());
    assert!(
        world
            .actors
            .get(second)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency_is_working(1)
    );
    assert!(world.equipment_fades.life.get(second).is_some());
    assert_eq!(
        assets.reads, reads,
        "Run uses only admitted immutable source"
    );
    assert_eq!(
        interpreter.random, random,
        "aura and visual deletion draw no random value"
    );
    Ok(())
}

#[test]
fn action_revival_requests_native_type2_cure_motion3() -> io::Result<()> {
    use crate::{
        combat::action::ActionEffect, flags::EventFlags, interpreter::Interpreter,
        rng::EngineRandom,
    };
    let (mut world, owner) = native_action_visual_owner()?;
    let mut assets = NativeActionVisualAssets::new();
    prepare_native_action_visuals(&mut world, &mut assets, &[0xfcb])?;
    let reads = assets.reads;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_state([0; crate::rng::TABLE_WORDS], 1).unwrap(),
    );
    world.apply_battle_action_effects_with_scripts(
        &mut assets,
        owner,
        &[ActionEffect::Revive { fraction: 0.2 }],
        &mut interpreter,
    )?;
    let actor = world
        .actors
        .iter()
        .find(|actor| actor.number == 4043)
        .unwrap();
    let request = actor.anim.next_parked().unwrap();
    assert_eq!(
        (
            request.slot,
            request.index,
            request.behaviour,
            request.repeats
        ),
        (0, 3, 7, 0)
    );
    assert_eq!(request.play_speed, 1.0);
    assert!(world.equipment_fades.life.get(actor.id).is_some());
    assert_eq!(
        world.battle.presentation.colour_controllers[&owner].modes,
        [0, 0, 1]
    );
    assert_eq!(assets.reads, reads);
    Ok(())
}

#[test]
fn saints_trophy_lifecycle_requests_native_type1_cure_motion4() -> io::Result<()> {
    use crate::{
        combat::runtime::{BattleEffect, BattleId, BattleReply},
        flags::EventFlags,
        interpreter::Interpreter,
        rng::EngineRandom,
    };
    let (mut world, owner) = native_action_visual_owner()?;
    let mut assets = NativeActionVisualAssets::new();
    prepare_native_action_visuals(&mut world, &mut assets, &[0xfcb])?;
    let reads = assets.reads;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_state([0; crate::rng::TABLE_WORDS], 1).unwrap(),
    );
    let random = interpreter.random.clone();
    let identity = BattleId::from(world.battle.character(owner).unwrap().order);
    assert_eq!(
        world.battle_presentation_lifecycle_effect(
            &mut assets,
            Some(&mut interpreter),
            &BattleEffect::CureEffect(identity),
        )?,
        Some(BattleReply::Done)
    );
    let effect = world
        .actors
        .iter()
        .find(|actor| actor.number == 4043)
        .unwrap();
    let request = effect.anim.next_parked().unwrap();
    assert_eq!(
        (
            request.slot,
            request.index,
            request.behaviour,
            request.repeats
        ),
        (0, 4, 7, 0)
    );
    assert_eq!(request.play_speed, 1.0);
    assert_eq!(effect.modelling_selector, Some(1));
    assert_eq!(effect.animation_slot(0), Some(0x1401));
    let life = world.equipment_fades.life.get(effect.id).unwrap();
    assert_eq!(
        life.conditions
            .iter()
            .map(|row| (row.kind, row.flags))
            .collect::<Vec<_>>(),
        [(6, 1), (6, 0x80), (6, 0x10)]
    );
    assert_eq!(assets.reads, reads);
    assert_eq!(interpreter.random, random);
    Ok(())
}

#[test]
fn ordinary_guarded_hit_then_followup_owns_native_counter_colour_effect_and_life() -> io::Result<()>
{
    use crate::{
        combat::{
            action::{
                ActionAnimationEvent, ActionCatalog, ActionEffect, ActionState, AttackProperties,
                AttackRequest,
            },
            collision::{HitFacts, HitRequest, NoHitEffects, RuntimeAttack, resolve_hit},
            damage::{DamageAttack, DamageStats},
            runtime::CharacterLoadOrder,
            setup::{BattleOrder, OrderFlags},
        },
        flags::EventFlags,
        interpreter::Interpreter,
        rng::EngineRandom,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.managers_present = true;
    let mut ids = Vec::new();
    for (number, team) in [(1000, 1), (1, 0)] {
        let id = world
            .battle_make_character(
                &mut NoAssets,
                None,
                BattleOrder {
                    character: number,
                    instance: 0,
                    stand: 0,
                    placement_a: 0,
                    placement_b: 0,
                    placement_c: 0,
                    flags: OrderFlags(0),
                },
                None,
            )?
            .unwrap();
        ids.push(id);
        let character = world.battle.character_mut(id).unwrap();
        character.team = team;
        character.attach_status = 4;
        character.hp_writable = true;
        character.hp = 1000;
        character.hp_max = 1000;
        character.damage_stats = DamageStats {
            level: 10,
            attack: 100,
            defence: 100,
            ..Default::default()
        };
        character.collision.on_ground = true;
        character.collision.hurt_enabled = true;
        // The fixture admits an ordinary battle action catalog, after the
        // native constructor's absent-animation/empty-combo state.
        character.action = ActionState::new(number == 1, [0, 1, 2, 3, 0xff], 4);
        character.action.kind = 1;
        character.action.base_status = 1;
    }
    let (attacker, owner) = (ids[0], ids[1]);
    let victim = world.battle.character_mut(owner).unwrap();
    victim.action.kind = 2;
    victim.action.base_status = 5;
    victim.action.guard_latch = 1;
    victim.revisions.guard_damage_zero = -1;
    victim.yaw = std::f32::consts::PI;
    let mut attack = RuntimeAttack::native_dummy();
    attack.damage = DamageAttack {
        power: 1.0,
        damage_type: 1,
        flags: 0,
        element: 0,
        attack_class: 0,
    };
    attack.target_filter = 3;
    let mut random_words = [0; crate::rng::TABLE_WORDS];
    random_words[6] = 99;
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_state(random_words, 1).unwrap(),
    );
    let outcome = resolve_hit(
        &mut world.battle.characters,
        &HitRequest {
            attacker,
            victim: owner,
            attack,
            point: [1.0, 2.0, 3.0],
            volty_index: None,
            equipment_effects: Vec::new(),
        },
        HitFacts::default(),
        &mut interpreter.random,
        &mut NoHitEffects,
    )?;
    assert!(outcome.guarded);
    assert_eq!(
        world
            .battle
            .character(owner)
            .unwrap()
            .action
            .guard_counter_source,
        45.0
    );

    let mut catalog = ActionCatalog::default();
    catalog.motions.extend([1, 25]);
    catalog.attacks.insert(
        25,
        AttackProperties {
            class: 0,
            target_filter: 3,
            script: 0,
        },
    );
    world.battle.plugins.get_mut(&owner).unwrap().catalog = catalog.clone();
    let parameters = world.battle.character(owner).unwrap().action_parameters();
    // The authored guard-end event permits the next ordinary attack. The
    // 45-frame guard-counter source survives this actual action-kind change.
    world
        .battle
        .character_mut(owner)
        .unwrap()
        .action
        .apply_animation_event(ActionAnimationEvent::ChangeKind(1), parameters, &catalog)?;
    let effects = world
        .battle
        .character_mut(owner)
        .unwrap()
        .action
        .do_attack(AttackRequest::NextCombo, None, parameters, &catalog)?;
    assert!(effects.contains(&ActionEffect::GuardCounter));
    let action = &world.battle.character(owner).unwrap().action;
    assert_eq!(
        (
            action.guard_counter_source,
            action.guard_counter_window,
            action.revenge_window
        ),
        (0.0, 30.0, 60.0)
    );

    let entry = world.actors.get_mut(owner).unwrap();
    entry.data_attached = true;
    entry.anim.set_data_attached();
    entry.collision_present = true;
    entry.camera_walk = Some(crate::character_display::CharacterWalk {
        height: 170.0,
        radius: 37.5,
        half_x: 0.0,
        half_z: 0.0,
        kind: 0,
        centre_x: 0.0,
        centre_z: 0.0,
    });
    entry.set_local_position(Vector3::new(10.0, 20.0, 30.0));
    entry.run_display_matrix();
    let mut assets = NativeActionVisualAssets::new();
    world
        .battle
        .sources
        .character_orders
        .push(CharacterLoadOrder {
            character: 0x1030,
            model: 1,
            animation: 0x1401,
            action: 0,
        });
    world.battle_prepare_character_orders(&mut assets)?;
    world.prepare_pending_shared_model_reads(&mut assets)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut assets)?;
    let reads = assets.reads;
    let random = interpreter.random.clone();
    world.apply_battle_action_effects_with_scripts(
        &mut assets,
        owner,
        &effects,
        &mut interpreter,
    )?;
    assert_eq!(
        assets.reads, reads,
        "counter creation uses already prepared source"
    );
    assert_eq!(
        interpreter.random, random,
        "native counter creation draws no random value"
    );
    assert_eq!(
        world.battle.presentation.colour_controllers[&owner].modes,
        [0, 1, 0]
    );
    let effect = world
        .actors
        .iter()
        .find(|actor| actor.number == 0x1030)
        .unwrap();
    let id = effect.id;
    assert!(effect.data_attached);
    assert_eq!(effect.clone_of, None);
    assert_eq!(effect.modelling_selector, Some(1));
    assert_eq!(effect.animation_slot(0), Some(0x1401));
    let request = effect.anim.next_parked().unwrap();
    assert_eq!(
        (
            request.slot,
            request.index,
            request.behaviour,
            request.repeats
        ),
        (0, 1, 7, 0)
    );
    assert_eq!(request.play_speed, 1.0);
    let sync = world.battle.visual_effects.effects[&id]
        .synchronizer
        .as_ref()
        .unwrap();
    assert_eq!(sync.position, Some(VisualNode::root(owner)));
    assert_eq!(sync.height, Some(VisualNode::root(owner)));
    assert_eq!(sync.rotation, None);
    assert_eq!(sync.scale, Some(VisualNode::root(owner)));
    assert_eq!(sync.offset[3], -85.0);
    let life = world.equipment_fades.life.get(id).unwrap();
    assert_eq!(
        life.conditions
            .iter()
            .map(|row| (row.kind, row.flags))
            .collect::<Vec<_>>(),
        [(6, 1), (6, 0x80), (6, 0x10)]
    );
    assert!(
        world.actors.get(id).is_some(),
        "class deletion retains the genuine motion-owned actor"
    );
    Ok(())
}

#[test]
fn surround_three_member_centroid_precedes_missing_corner_midpoint() {
    let members = [
        None,
        Some([3.0, 10.0, 0.0]),
        Some([0.0, 10.0, 6.0]),
        Some([6.0, 10.0, 6.0]),
    ];
    let (centre, points) =
        surround_member_points(members, [[1, 2], [0, 3], [0, 3], [1, 2]]).unwrap();
    assert_eq!(centre, [3.0, 10.0, 4.0]);
    assert_eq!(points[0], [1.5, 10.0, 3.0]);
    assert_ne!(
        centre[0],
        points.iter().map(|point| point[0]).sum::<f32>() * 0.25
    );
    assert!(
        surround_member_points(
            [None, None, members[2], members[3]],
            [[1, 2], [0, 3], [0, 3], [1, 2]]
        )
        .is_none()
    );
}

#[test]
fn surround_crossing_rejects_touching_and_retains_signed_side_ties() {
    let a = [0.0, 0.0, 0.0];
    let b = [2.0, 0.0, 2.0];
    let c = [0.0, 0.0, 2.0];
    let d = [2.0, 0.0, 0.0];
    assert!(surround_lines_cross(a, b, c, d));
    assert!(!surround_lines_cross(a, b, b, d));
    assert!(!surround_lines_cross(
        a,
        b,
        [1.0, 0.0, 1.0],
        [3.0, 0.0, 3.0]
    ));
    assert_eq!(surround_line_side(a, b, [1.0, 999.0, 1.0]), 0);
    assert_ne!(surround_line_side(a, b, c), surround_line_side(a, b, d));
}

#[test]
fn prs_position_offset_and_secondary_frame_keep_distinct_translation_rules() {
    let matrix = crate::dynamics::root_matrix([0.0; 3], [10.0, 20.0, 30.0]);
    assert_eq!(
        transform_offset(&matrix, [1.0, 2.0, 3.0, 91.0], true),
        [11.0, 22.0, 33.0]
    );
    assert_eq!(
        transform_offset(&matrix, [1.0, 2.0, 3.0, 91.0], false),
        [1.0, 2.0, 3.0]
    );
}

#[test]
fn native_quaternion_matrix_branch_retains_scaled_trace_and_diagonal_ties() {
    let matrix = crate::dynamics::root_matrix([0.0; 3], [0.0; 3]);
    assert_eq!(quaternion_from_matrix(&matrix), [0.0, 0.0, 0.0, 1.0]);
    let mut scaled = matrix;
    for (axis, row) in scaled.iter_mut().enumerate().take(3) {
        row[axis] = 2.0;
    }
    assert_eq!(
        quaternion_from_matrix(&scaled)[3].to_bits(),
        (0.5f32 * 7.0f32.sqrt()).to_bits()
    );
    let turn = [1.0, 0.0, 0.0, 0.0];
    assert_eq!(
        quaternion_from_matrix(&crate::dynamics::quaternion_rows(turn, [0.0; 3])),
        turn
    );
}

#[test]
fn native_node_setters_share_retained_fields_with_authored_axis_writes() {
    let mut pose = crate::animation_driver::PoseSnapshot::default();
    let name = VisualNode::named(
        ActorId {
            index: 1,
            generation: 1,
        },
        b"base01",
    )
    .name
    .unwrap();
    pose.prepare_nodes(
        &[name],
        &[crate::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )
    .unwrap();
    assert!(pose.set_node_transform(
        0,
        Some([1.0, 2.0, 3.0]),
        Some([0.0, 0.0, 0.0, 1.0]),
        Some([0.5; 3])
    ));
    let point = pose.point(0).unwrap();
    assert_eq!(point.position, [1.0, 2.0, 3.0]);
    assert_eq!(point.scale, [0.5; 3]);
    assert!(point.stamped);
    assert!(pose.set_node_transform(0, None, None, Some([2.0; 3])));
    assert_eq!(pose.point(0).unwrap().position, [1.0, 2.0, 3.0]);
    assert_eq!(pose.point(0).unwrap().scale, [2.0; 3]);
}

#[test]
fn synchronizer_offset_links_are_retained_and_folded() {
    let owner = ActorId {
        index: 2,
        generation: 3,
    };
    let effect = ActorId {
        index: 4,
        generation: 5,
    };
    let mut effects = BattleVisualEffects::default();
    effects.effects.insert(
        effect,
        VisualEffect {
            owner,
            synchronizer: Some(EffectSynchronizer::default()),
            surround_smoke_scale: None,
            formation_line_other: None,
            surround_area: None,
        },
    );
    let mut before = Vec::new();
    effects.fold_digest(&mut |word| before.push(word));
    effects
        .effects
        .get_mut(&effect)
        .unwrap()
        .synchronizer
        .as_mut()
        .unwrap()
        .offset_frame = Some(VisualNode::named(owner, b"Bip01"));
    let mut after = Vec::new();
    effects.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
    assert!(effects.retained_bytes() > 0);
    assert_eq!(effects.clone().effects, effects.effects);
}

fn prs_notification_fixture(root_links_only: bool) -> io::Result<(World, [ActorId; 3])> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut ids = Vec::new();
    for number in [1000, 1001, 4233] {
        let CreateOutcome::Created(id) = world.actors.create(
            number,
            1,
            placement::character_file(number, GameBuild::Usa),
            0,
        )?
        else {
            panic!("PRS notification fixture allocation");
        };
        world.equipment_character_created(id)?;
        world.actors.get_mut(id).unwrap().data_attached = true;
        ids.push(id);
    }
    let ids: [ActorId; 3] = ids.try_into().unwrap();
    let [owner, other, visual] = ids;
    let actor = world.actors.get_mut(visual).unwrap();
    actor.set_local_position(Vector3::new(50.0, 60.0, 70.0));
    actor.run_display_matrix();
    world.battle.visual_effects.effects.insert(
        visual,
        VisualEffect {
            owner,
            synchronizer: Some(EffectSynchronizer {
                position: Some(VisualNode::root(owner)),
                root_links_only,
                ..Default::default()
            }),
            surround_smoke_scale: None,
            formation_line_other: Some(other),
            surround_area: None,
        },
    );
    world.battle.visual_effects.classes.insert(
        7,
        VisualClass {
            kind: VisualClassKind::RunLine,
            owner,
            visual: Some(visual),
            countdown: 0.0,
        },
    );
    Ok((world, ids))
}

#[test]
fn prs_line_second_actor_release_retires_task_before_model_writes() -> io::Result<()> {
    let (mut world, [_, other, visual]) = prs_notification_fixture(true)?;
    // Actual submanager callback, while the released actor is still present.
    world.battle_character_released_with_scripts(&mut NoAssets, None, other)?;
    assert!(world.actors.get(other).is_some());
    let state = &world.battle.visual_effects.effects[&visual];
    assert_eq!(state.synchronizer, None);
    assert_eq!(state.formation_line_other, None);
    assert_eq!(world.battle.visual_effects.classes[&7].visual, Some(visual));
    assert!(world.equipment_fades.life.get(visual).is_none());
    world.battle_run_visual_synchronizers(&mut NoAssets)?;
    assert_eq!(
        world.actors.get(visual).unwrap().local_position(),
        Vector3::new(50.0, 60.0, 70.0)
    );
    // Releasing the visual clears its base-class field without retiring the
    // still-owned class handle or substituting an elapsed completion.
    world.battle_character_released_with_scripts(&mut NoAssets, None, visual)?;
    assert!(!world.battle.visual_effects.effects.contains_key(&visual));
    assert_eq!(world.battle.visual_effects.classes[&7].visual, None);
    Ok(())
}

#[test]
fn prs_model_detach_preserves_root_links_and_retires_all_bone_task_state() -> io::Result<()> {
    let (mut world, [_, other, visual]) = prs_notification_fixture(false)?;
    world.equipment_character_detached(&mut NoAssets, other, 2)?;
    assert!(
        world.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_some()
    );
    world.equipment_character_detached(&mut NoAssets, other, 1)?;
    assert!(world.actors.get(other).unwrap().data_attached);
    assert!(
        world.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_none()
    );
    assert_eq!(
        world.battle.visual_effects.effects[&visual].formation_line_other,
        None
    );
    assert!(world.equipment_fades.life.get(visual).is_none());

    let (mut root_only, [_, other, visual]) = prs_notification_fixture(true)?;
    root_only.equipment_character_detached(&mut NoAssets, other, 1)?;
    assert!(
        root_only.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_some()
    );
    assert_eq!(
        root_only.battle.visual_effects.effects[&visual].formation_line_other,
        Some(other)
    );
    // The effect's model is tracked independently of both source actors.
    let (mut bone, [_, _, visual]) = prs_notification_fixture(false)?;
    bone.equipment_character_detached(&mut NoAssets, visual, 1)?;
    assert!(
        bone.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_none()
    );
    Ok(())
}

#[test]
fn retained_node_setter_reaches_live_particle_emitter_frame() -> io::Result<()> {
    use crate::{
        dynamics::{IDENTITY, NodeChannels, Skeleton},
        particles::{ParticleTreeEmitter, math, parameters},
    };
    use lycoris_formats::fisp::LoopMode;
    let name = *b"EmitterNode\0\0\0\0\0";
    let channel = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    struct Source(Arc<crate::particles::tree::Hierarchy>);
    impl EventAssets for Source {
        fn actor_node_tree(
            &mut self,
            _disk: DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
            Ok(Some(self.0.clone()))
        }
    }
    let mut source = Source(Arc::new((vec![name], vec![channel], vec![None], vec![0])));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(actor) =
        world
            .actors
            .create(4014, 1, placement::character_file(4014, GameBuild::Usa), 0)?
    else {
        panic!("fixture actor allocation")
    };
    let entry = world.actors.get_mut(actor).unwrap();
    entry.data_attached = true;
    entry.modelling_selector = Some(1);
    let mut raw = vec![0; parameters::PAYLOAD_BYTES];
    raw[parameters::offsets::VERSION] = parameters::VERSION;
    raw[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&1u32.to_le_bytes());
    let params = parameters::decode(&raw, &mut Vec::new())?.expect("fixture particle parameters");
    let emitter = world
        .particles
        .add_emitter(params.clone(), Vec::new(), LoopMode::Restart)?;
    let pack = MapParticlePack {
        camera_hierarchy: None,
        map: 0,
        source_address: "retained-node-fixture".into(),
        content_digest: "retained-node-fixture".into(),
        package: Arc::new(Vec::new()),
        animation: None,
        tree: vec![ParticleTreeEmitter {
            node_index: 0,
            camera_frame_flags: 0,
            multipass: Default::default(),
            light_mask: 0,
            parameters: params,
            sequence: Vec::new(),
            loop_mode: LoopMode::Restart,
            mesh: None,
            emitter_matrix: math::IDENTITY,
            engine_matrix: math::IDENTITY,
            engine_inverse: math::IDENTITY,
        }],
        names: vec![name],
        visibility_nodes: Vec::new(),
        materials: vec![None],
        diagnostics: Vec::new(),
    };
    world.actor_particle_owners.push(ActorParticleOwner {
        actor,
        disk: world.actors.get(actor).unwrap().file.unwrap().disk,
        selector: Some(1),
        pack: Some(Arc::new(pack)),
        particle_tree_refused: false,
        emitters: vec![emitter],
        names: vec![name],
        skeleton: Some(Box::new(Skeleton::new(&[channel], &[None], IDENTITY)?)),
        track_nodes: Vec::new(),
        track_clip: None,
        particle_pose_sample: u64::MAX,
        drives: Vec::new(),
    });
    assert!(world.battle_set_visual_node_transform(
        &mut source,
        actor,
        &name,
        Some([5.0, 6.0, 7.0]),
        None,
        Some([2.0; 3])
    )?);
    world.actor_particle_frame(0);
    assert_eq!(
        world.particles.emitters[emitter].frame.emitter[3],
        [5.0, 6.0, 7.0, 1.0]
    );
    assert_eq!(world.particles.emitters[emitter].frame.emitter[0][0], 2.0);
    Ok(())
}
