use super::*;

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
        // The visual effects request motions 1 and 2, and the guard follow-up
        // motion 25. SetAnimation's IsAnimOn (USA 28E0D0) reads even Kods
        // member 2 * motion before queueing, so an empty archive is an absent
        // motion; give each one a member.
        let mut animation = b"Kods".to_vec();
        animation.extend_from_slice(&52u32.to_le_bytes());
        for member in 0..52u32 {
            let offset = if matches!(member, 2 | 4 | 50) {
                0
            } else {
                u32::MAX
            };
            animation.extend_from_slice(&offset.to_le_bytes());
        }
        // A complete, empty-controller FAS/HFAS package keeps the retained
        // members valid if this fixture later admits animation sampling.
        animation.extend_from_slice(b"FAS\0");
        for word in [0u32, 0, 16] {
            animation.extend_from_slice(&word.to_le_bytes());
        }
        animation.extend_from_slice(b"HFAS");
        for word in [32u32, 16, 0] {
            animation.extend_from_slice(&word.to_le_bytes());
        }
        let mut header = [0u8; 32];
        header[8..12].copy_from_slice(&lycoris_formats::fas::HFAS_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&40.0f32.to_le_bytes());
        animation.extend_from_slice(&header);
        Self {
            model: model.into(),
            animation: animation.into(),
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
    assert!(!world.character_life_run_timed(
        &mut assets,
        Some(&mut interpreter),
        effect,
        1. / 60.
    )?);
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
    // The owner's battle set, as attach leaves it: the follow-up's motion 25
    // passes SetAnimation's IsAnimOn (USA 28E0D0) only with Kods member 50.
    entry.set_animation_slot(0, 0x1401);
    entry.animation.loaded_sources[0] = Some(assets.animation.clone());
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
fn prs_model_detach_preserves_root_links_and_retires_all_bone_task_state() -> io::Result<()> {
    let (mut world, [_, other, visual]) = prs_notification_fixture(false)?;
    world.equipment_character_detached_with_scripts(&mut NoAssets, None, other, 2)?;
    assert!(
        world.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_some()
    );
    world.equipment_character_detached_with_scripts(&mut NoAssets, None, other, 1)?;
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
    root_only.equipment_character_detached_with_scripts(&mut NoAssets, None, other, 1)?;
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
    bone.equipment_character_detached_with_scripts(&mut NoAssets, None, visual, 1)?;
    assert!(
        bone.battle.visual_effects.effects[&visual]
            .synchronizer
            .is_none()
    );
    Ok(())
}

#[test]
fn hitmark_roll_is_one_random_float_times_two_pi_with_ee_mul() {
    // 39E430 RandomFloat, 39E44C `mul.s` 2pi * value.
    let mut random = crate::rng::EngineRandom::from_seed(11);
    let mut expected = random.clone();
    let value = expected.draw_float();
    assert_eq!(
        hitmark_roll(&mut random).to_bits(),
        crate::fall_control::ee::mul(f32::from_bits(0x40c9_0fdb), value).to_bits()
    );
    assert_eq!(random, expected);
}

#[test]
fn formation_line_length_rounds_like_sqrt_s() {
    // 38FA44 `sqrt.s` of 1 + 4 rounds to nearest, 0x400F1BBD
    // (ee-division-rounding.md case C); a truncated root is 0x400F1BBC.
    assert_eq!(
        formation_line_length(1.0, 2.0, [0.0; 3]).to_bits(),
        0x400f_1bbd
    );
}
