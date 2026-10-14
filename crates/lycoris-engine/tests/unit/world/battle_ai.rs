use super::*;

#[path = "battle_ai/leader_tactics.rs"]
mod leader_tactics;

fn digest(aux: &BattleAiAux) -> Vec<u32> {
    let mut words = Vec::new();
    aux.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn usa_3ae2b0_guard_zero_reads_explicit_portable_heap_byte() {
    let aux = BattleAiAux::default();
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::GuardAttackRate, 0).unwrap(),
        0
    );
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::GuardAttackRate, 1).unwrap(),
        20
    );
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::GuardAttackRate, 5).unwrap(),
        95
    );
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::GuardAttackRate, 500).unwrap(),
        95
    );

    // These getters have the same native index -1 but start at later bytes;
    // zero damage chains therefore read the previous rate, not portable +53.
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::DamageAttackRate, 0).unwrap(),
        95
    );
    assert_eq!(
        revenge_rate(&aux, AiStatusParam::DamageGuardRate, 0).unwrap(),
        20
    );
}

#[test]
fn usa_3ae640_apc_rate_replacement_does_not_replace_predecessor() {
    let mut aux = BattleAiAux::default();
    // A restored native byte is retained exactly, including values above 100.
    aux.revenge_predecessor = 213;
    aux.revenge = [11, 22, 33, 44, 55, 66, 77, 88, 99, 110, 121, 132, 143];
    let restored = aux.clone();
    assert_eq!(digest(&aux), digest(&restored));
    assert_eq!(
        revenge_rate(&restored, AiStatusParam::GuardAttackRate, 0).unwrap(),
        213
    );
    assert_eq!(
        revenge_rate(&restored, AiStatusParam::GuardAttackRate, 1).unwrap(),
        11
    );
    assert_eq!(
        revenge_rate(&restored, AiStatusParam::GuardAttackRate, 6).unwrap(),
        55
    );
    assert_eq!(
        revenge_rate(&restored, AiStatusParam::DamageAttackRate, 0).unwrap(),
        55
    );
    assert_eq!(
        revenge_rate(&restored, AiStatusParam::DamageGuardRate, 0).unwrap(),
        99
    );
    aux.revenge_predecessor = 0;
    assert_ne!(digest(&aux), digest(&restored));
}

#[test]
fn revenge_query_keeps_native_byte_bounds_and_explicit_invalid_input_faults() {
    let aux = BattleAiAux::default();
    assert!(revenge_rate(&aux, AiStatusParam::GuardAttackRate, u32::MAX).is_err());
    assert!(revenge_rate(&aux, AiStatusParam::Volty, 0).is_err());
}

type VmCommand = (u16, u8, Vec<u32>);

fn vm_register(class: u8, index: u8) -> u32 {
    u32::from_le_bytes([class, index, 0xff, 0])
}

struct TacticsSource {
    bytes: Vec<u8>,
}

impl TacticsSource {
    fn new() -> Self {
        let mut source = Self {
            bytes: vec![0; 0x100],
        };
        source.bytes[..4].copy_from_slice(b"1bcb");
        source.word(4, 0x11600);
        for (at, value) in [(10, 1), (0x40, 7), (0x42, 1), (0x50, 9), (0x52, 1)] {
            source.bytes[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
        }
        source.word(0x44, 0x50);
        source.word(0x54, 0x64);
        source
    }
    fn word(&mut self, at: usize, value: u32) {
        self.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn handler(&mut self, at: usize, commands: &[VmCommand]) {
        self.word(at, self.bytes.len() as u32);
        for (opcode, flags, operands) in commands {
            self.bytes.extend_from_slice(&opcode.to_le_bytes());
            self.bytes
                .extend_from_slice(&[operands.len() as u8, *flags]);
            for operand in operands {
                self.bytes.extend_from_slice(&operand.to_le_bytes());
            }
        }
        self.bytes.extend_from_slice(&[0; 4]);
    }
    fn finish(self) -> std::sync::Arc<lycoris_formats::bcb::BcbFile> {
        std::sync::Arc::new(
            lycoris_formats::bcb::BcbFile::parse(
                &self.bytes,
                lycoris_formats::bcb::BcbLimits::default(),
            )
            .unwrap(),
        )
    }
}

fn tactics_source(
    step: &[VmCommand],
    down: &[VmCommand],
) -> std::sync::Arc<lycoris_formats::bcb::BcbFile> {
    let mut source = TacticsSource::new();
    // Event1 records its delivery count, the new Think ID in T0, and the
    // earlier event's random result before making its own single draw.
    source.handler(
        0x20,
        &[
            (0x1001, 1, vec![vm_register(0, 0), 1]),
            (0x1000, 0, vec![vm_register(0, 1), vm_register(4, 0)]),
            (0x1000, 0, vec![vm_register(0, 3), vm_register(0, 2)]),
            (0x0006, 0, vec![11, 107]),
            (0x1000, 0, vec![vm_register(0, 4), vm_register(5, 0)]),
        ],
    );
    if !step.is_empty() {
        source.handler(0x64, step);
    }
    if !down.is_empty() {
        source.handler(0x28, down);
    }
    let source = source.finish();
    // Retail header+0x1C is Event0; the notification and Down entries are
    // Event1/+0x20 and Event3/+0x28 (InitEngine USA 0x3D7CD0).
    assert!(source.events[0].is_none());
    assert!(source.events[1].is_some());
    assert!(source.events[2].is_none());
    assert_eq!(source.events[3].is_some(), !down.is_empty());
    source
}

fn tactics_world(
    source: std::sync::Arc<lycoris_formats::bcb::BcbFile>,
) -> io::Result<(World, ActorId, Interpreter)> {
    use crate::{
        actors::CreateOutcome,
        combat::{
            action::ActionState,
            character::CharacterParameters,
            setup::{BattleOrder, OrderFlags},
        },
        flags::EventFlags,
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(actor) = world.actors.create(1008, 0, None, 0)? else {
        unreachable!()
    };
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(3);
    let order = BattleOrder {
        character: 1008,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 3,
        flags: OrderFlags(0),
    };
    let mut action = ActionState::new(false, [0, 1, 2, 3, 4], 4);
    action.base_status = 1;
    let mut character = BattleCharacter::new(
        actor,
        order,
        CharacterParameters {
            hp: 100,
            hp_max: 100,
            ..Default::default()
        },
        action,
    )?;
    character.attach_status = 4;
    world.battle.characters.push(character);
    let mut plugin = super::super::battle_actors::BattlePlugins::default();
    plugin.ids[0] = 0x102;
    plugin.ids[3] = 0x401;
    plugin.ai_aux.stage = 4;
    plugin.ai = Some(ComThinkEngine::new(source, 1008));
    world.battle.plugins.insert(actor, plugin);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(321),
    );
    world.with_battle_ai(
        &mut NoAssets,
        actor,
        &mut interpreter,
        |engine, host, shared| {
            engine.initialize(host, shared, AiBudget::default())?;
            Ok(())
        },
    )?;
    // An already-active native permanent Think history. Negative selector
    // deletion does not read APT metadata and executes the real World adapter.
    let mut user = crate::combat::tactics::TacticsUser::default();
    user.permanent.push(crate::combat::tactics::TacticsHistory {
        serial: 1,
        order: crate::combat::tactics::TacticsOrder {
            id: 4,
            sender: actor,
            target: None,
            lifetime: f32::MAX,
        },
        active: true,
        finished: false,
        kind: crate::combat::tactics::TacticsHistoryKind::Think {
            elapsed: 0.0,
            breach_timer: 0.0,
            check: crate::combat::tactics::TacticsBreachCheck::None,
        },
    });
    world.battle.progression.tactics_users.insert(actor, user);
    Ok((world, actor, interpreter))
}

#[test]
fn tutorial_comthink_uses_authored_file_two_and_disabled_order_stays_inert() -> io::Result<()> {
    let source = TacticsSource::new().finish();
    let (mut world, actor, mut interpreter) = tactics_world(source.clone())?;
    world.battle.algorithms.insert((1008, 0), source.clone());
    world.battle.algorithms.insert((1008, 1), source.clone());
    world.battle.algorithms.insert((1008, 2), source);
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.ids[0] = 0x100;
    plugin.ai = None;
    plugin.ai_aux = BattleAiAux::default();
    plugin.attachment = 2;
    world.battle_activate_plugin(&mut NoAssets, Some(&mut interpreter), actor, 0x102, 0)?;
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(world.battle.plugins[&actor].ai_aux.algorithm, Some(2));
    assert_eq!(world.battle.plugins[&actor].ai_aux.stage, 2);
    assert!(world.battle.plugins[&actor].ai.is_some());
    // A new control's -2 is deliberately engine-less; it must not silently
    // run the ordinary file0/1 selector merely because those files exist.
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.ids[0] = 0x100;
    plugin.cached_ids[0].clear();
    plugin.ai = None;
    plugin.ai_aux = BattleAiAux::default();
    plugin.attachment = -2;
    world.battle_activate_plugin(&mut NoAssets, Some(&mut interpreter), actor, 0x102, 0)?;
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(world.battle.plugins[&actor].ai_aux.stage, 4);
    assert!(world.battle.plugins[&actor].ai.is_none());
    Ok(())
}

fn local_integer(world: &World, actor: ActorId, register: usize) -> i32 {
    world.battle.plugins[&actor]
        .ai
        .as_ref()
        .unwrap()
        .register_l(register)
        .unwrap()
        .as_integer()
        .unwrap()
}

#[test]
fn usa_3ae810_remove_tactics_inside_step_delivers_next_frame_and_restores() -> io::Result<()> {
    // DeleteTactics3AE810 -> active Control.TacticsReceive3A1420 -> bit0x10
    // at3D59F0. Step follows the event scan, so delivery belongs to next frame.
    let (mut world, actor, mut interpreter) =
        tactics_world(tactics_source(&[(0x2022, 1, vec![u32::MAX])], &[]))?;
    let before = interpreter.random.clone();
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(world.battle_active_tactics(actor, 0), None);
    assert_eq!(local_integer(&world, actor, 0), 0);
    assert_eq!(interpreter.random, before);
    assert!(!world.battle.plugins[&actor].ai_aux.engine_lent);
    assert!(!world.battle.plugins[&actor].ai_aux.tactics_received_pending);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected_random = before.clone();
    let expected = 11 + expected_random.draw_modulo(96) as i32;
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(local_integer(&world, actor, 0), 1);
    assert_eq!(local_integer(&world, actor, 1), 0); // native new Think ID is0
    assert_eq!(local_integer(&world, actor, 4), expected);
    assert_eq!(interpreter.random, expected_random);
    let delivered = world.seeded_digest("tactics-delete".into());
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(local_integer(&world, actor, 0), 1);
    assert_eq!(interpreter.random, expected_random);
    checkpoint.restore(&mut world)?;
    interpreter.random = before;
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(world.seeded_digest("tactics-delete".into()), delivered);
    assert_eq!(interpreter.random, expected_random);
    Ok(())
}

#[test]
fn usa_remove_tactics_inside_earlier_event_delivers_same_scan_with_shared_rng() -> io::Result<()> {
    let down = [
        (0x2022, 1, vec![u32::MAX]),
        (0x0006, 0, vec![1000, 1100]),
        (0x1000, 0, vec![vm_register(0, 2), vm_register(5, 0)]),
    ];
    let (mut world, actor, mut interpreter) = tactics_world(tactics_source(&[], &down))?;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .base_status = 10;
    let mut expected_random = interpreter.random.clone();
    let earlier = 1000 + expected_random.draw_modulo(100) as i32;
    let later = 11 + expected_random.draw_modulo(96) as i32;
    world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
    assert_eq!(world.battle_active_tactics(actor, 0), None);
    assert_eq!(local_integer(&world, actor, 0), 1);
    assert_eq!(local_integer(&world, actor, 1), 0);
    assert_eq!(local_integer(&world, actor, 2), earlier);
    assert_eq!(local_integer(&world, actor, 3), earlier);
    assert_eq!(local_integer(&world, actor, 4), later);
    assert_eq!(interpreter.random, expected_random);
    Ok(())
}

#[test]
fn usa_tactics_receive_skips_inactive_cached_control_and_native_null_engine() -> io::Result<()> {
    for native_null in [false, true] {
        let source = tactics_source(&[], &[]);
        let (mut world, actor, mut interpreter) = tactics_world(source.clone())?;
        let before = interpreter.random.clone();
        if native_null {
            world.battle.plugins.get_mut(&actor).unwrap().ai = None;
        } else {
            world.battle.plugins.get_mut(&actor).unwrap().ids[0] = 0x104;
        }
        world.battle_remove_tactics(actor, u32::MAX)?;
        assert!(!world.battle.plugins[&actor].ai_aux.tactics_received_pending);
        if native_null {
            world.battle.plugins.get_mut(&actor).unwrap().ai =
                Some(ComThinkEngine::new(source, 1008));
            world.with_battle_ai(
                &mut NoAssets,
                actor,
                &mut interpreter,
                |engine, host, shared| {
                    engine.initialize(host, shared, AiBudget::default())?;
                    Ok(())
                },
            )?;
        } else {
            world.battle.plugins.get_mut(&actor).unwrap().ids[0] = 0x102;
        }
        world.battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)?;
        assert_eq!(local_integer(&world, actor, 0), 0);
        assert_eq!(interpreter.random, before);
    }
    Ok(())
}

#[test]
fn tactics_notification_survives_fault_after_native_remove_callback() -> io::Result<()> {
    let (mut world, actor, mut interpreter) = tactics_world(tactics_source(
        &[(0x2022, 1, vec![u32::MAX]), (0xeeee, 0, vec![])],
        &[],
    ))?;
    let mut expected_random = interpreter.random.clone();
    assert!(
        world
            .battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)
            .is_err()
    );
    assert_eq!(local_integer(&world, actor, 0), 0);
    assert_eq!(interpreter.random, expected_random);
    assert!(!world.battle.plugins[&actor].ai_aux.engine_lent);
    world
        .battle
        .plugins
        .get_mut(&actor)
        .unwrap()
        .ai
        .as_mut()
        .unwrap()
        .clear_fault();
    assert!(
        world
            .battle_ai_run(&mut NoAssets, actor, 1.0, &mut interpreter)
            .is_err()
    );
    assert_eq!(local_integer(&world, actor, 0), 1);
    let expected = 11 + expected_random.draw_modulo(96) as i32;
    assert_eq!(local_integer(&world, actor, 4), expected);
    assert_eq!(interpreter.random, expected_random);
    Ok(())
}

#[test]
fn usa_ai_radius_reads_collision_cache_without_moveatr_walk_record() -> io::Result<()> {
    use crate::animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    };
    let (mut world, actor, mut interpreter) = tactics_world(tactics_source(&[], &[]))?;
    let field = world.actors.get_mut(actor).unwrap();
    field.collision_present = true;
    field.data_attached = true;
    assert!(world.battle_move_collision_radius(actor).is_err());
    let field = world.actors.get_mut(actor).unwrap();
    // Flee4136's Root -> AtrDummy01 list has spheres30000/75 but only hit
    // bit4. SetupCollisionData skips that list because it lacks movement bit0x20.
    field.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: vec![
                CollisionNode {
                    child_index: Some(1),
                    ..Default::default()
                },
                CollisionNode {
                    volume_index: 0,
                    broad_channel: 4,
                    last_sibling: true,
                    ..Default::default()
                },
            ],
            volume_count: 2,
            volume_words: vec![
                [0, 0, 0, 1, 0, 0, 0, 30000.0f32.to_bits()],
                [0, 0, 0, 0x21, 0, 0, 0, 75.0f32.to_bits()],
            ],
        })?;
    assert!(field.camera_walk.is_none());
    assert_eq!(world.battle_move_collision_radius(actor)?, 0.0);
    world.with_battle_ai(&mut NoAssets, actor, &mut interpreter, |_, host, _| {
        assert_eq!(ComThinkHost::character(host, 1008).unwrap().radius, 0.0);
        Ok(())
    })?;
    world.battle_set_move_collision_radius(actor, 220.0)?;
    assert_eq!(world.battle_move_collision_radius(actor)?, 220.0);
    assert!(world.actors.get(actor).unwrap().camera_walk.is_none());
    world
        .actors
        .get_mut(actor)
        .unwrap()
        .animation
        .collision_fields = CollisionRuntimeState::null_handler();
    assert_eq!(world.battle_move_collision_radius(actor)?, 0.0);
    world.actors.get_mut(actor).unwrap().collision_present = false;
    world.battle_set_move_collision_radius(actor, 555.0)?;
    assert_eq!(world.battle_move_collision_radius(actor)?, 0.0);
    Ok(())
}

#[test]
fn usa_modeling_sieve_reads_attached_base_shell_constructor_and_selected_byte() -> io::Result<()> {
    use crate::combat::setup::{BattleOrder, OrderFlags};

    let mut source = TacticsSource::new();
    source.handler(
        0x10,
        &[
            // Continue an initially lazy search: native SetAll then Modeling0,
            // without adding a controller, effect, or targetability sieve.
            (0x201f, 0x15, vec![0x10018, 0, 0]),
            (0x1000, 0, vec![vm_register(0, 0), vm_register(5, 0)]),
        ],
    );
    let (mut world, thinker, mut interpreter) = tactics_world(source.finish())?;
    world.battle.managers_present = true;
    let effect = world
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: 4043,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 1,
                flags: OrderFlags(0xf),
            },
            None,
        )?
        .unwrap();
    assert_eq!(world.battle.character(effect).unwrap().attach_status, 4);
    assert_eq!(world.actors.get(effect).unwrap().modelling_selector, None);
    assert_eq!(world.battle.plugins[&effect].ids[0], 0x100);
    assert!(world.battle.plugins[&effect].ai.is_none());

    // The direct getter's constructor value does not fabricate source model
    // data. Genuine unsupported source admission still refuses unchanged.
    assert_eq!(
        world
            .load_shared_actor_model(&mut NoAssets, effect, 1, 0, false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(world.actors.get(effect).unwrap().modelling_selector, None);

    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let saved_interpreter = interpreter.clone();
    let before_random = interpreter.random.clone();
    let mut expected = None;
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
            interpreter = saved_interpreter.clone();
        }
        let mut observed = Vec::new();
        for (selector, model_byte, search_result) in
            [(None, 0, 4043), (Some(1), 1, -1), (None, 0, 4043)]
        {
            // These are the retained native LoadModelingData / clear writes;
            // no tree, controller, or RNG is supplied by the model-byte read.
            world.actors.get_mut(effect).unwrap().modelling_selector = selector;
            world.with_battle_ai(
                &mut NoAssets,
                thinker,
                &mut interpreter,
                |_, host, shared| {
                    assert_eq!(host.characters().len(), 2);
                    let shell = ComThinkHost::character(host, 4043).unwrap();
                    assert_eq!(shell.modeling_type, model_byte);
                    assert!(!shell.comthink_controlled);
                    shared.search = Default::default();
                    Ok(())
                },
            )?;
            world.battle_ai_run(&mut NoAssets, thinker, 1.0, &mut interpreter)?;
            assert_eq!(local_integer(&world, thinker, 0), search_result);
            observed.push(world.seeded_digest("modeling-native-byte".into()));
            assert!(world.battle.plugins[&effect].ai.is_none());
            assert_eq!(interpreter.random, before_random);
        }
        if let Some(expected) = &expected {
            assert_eq!(&observed, expected);
        } else {
            expected = Some(observed);
        }
    }
    Ok(())
}

#[test]
fn native_script_shot_deletion_retires_battle_shell_before_next_ai_scan_and_replay()
-> io::Result<()> {
    use crate::combat::setup::{BattleOrder, OrderFlags};
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };

    let (mut world, thinker, mut interpreter) = tactics_world(tactics_source(&[], &[]))?;
    // This fixture exercises ControlComThink's release callback with the
    // native Base parameter view, without unrelated Standard status sources.
    world.battle.plugins.get_mut(&thinker).unwrap().ids[3] = 0x400;
    let item_parameters: std::sync::Arc<[u8]> =
        std::sync::Arc::from(vec![0; crate::game_state::ITEM_PARAMETER_BYTES]);
    let mut seed = crate::game_state::SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "native-shot-release".into(),
        item_parameters.clone(),
    )?;
    world.install_session_seed(seed.ready_mut().unwrap().clone());
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables {
            item_parameters,
            ..Default::default()
        },
    ));
    world.battle.managers_present = true;
    let shot = world
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: 4136,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 1,
                flags: OrderFlags(0xf),
            },
            None,
        )?
        .unwrap();
    world.actors.get_mut(shot).unwrap().modelling_selector = Some(1);
    world.battle.character_mut(thinker).unwrap().target = Some(shot);
    world.battle.plugins.get_mut(&thinker).unwrap().item_target = Some(shot);
    world.slot_defaults = (4136, 0);
    interpreter.slot_mut(0).unwrap().defaults.character = 4136;
    let command = EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 2,
            script: 3,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x121,
            opcode: 0x21,
            argument: 0,
            operand_count: 1,
            keep_going: false,
            operands: vec![1],
        },
    });
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let saved_interpreter = interpreter.clone();
    let before_random = interpreter.random.clone();
    let mut expected = None;
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
            interpreter = saved_interpreter.clone();
        }
        // CharacterRelease's AI callbacks see the still-live field actor;
        // afterwards the same source command retires both manager entries.
        world.with_battle_ai(&mut NoAssets, thinker, &mut interpreter, |_, host, _| {
            assert_eq!(host.characters().len(), 2);
            assert!(ComThinkHost::character(host, 4136).is_some());
            Ok(())
        })?;
        assert!(crate::interpreter::ScriptHost::prepare_script_request(
            &mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            },
            &command,
            &mut interpreter,
        )?);
        assert!(world.actors.get(shot).is_none());
        assert!(world.battle.character(shot).is_none());
        assert!(!world.battle.plugins.contains_key(&shot));
        assert!(world.battle.character(thinker).unwrap().target.is_none());
        assert!(world.battle.plugins[&thinker].item_target.is_none());
        assert_eq!(world.battle.deleted_by_team, [0; 16]);
        world.with_battle_ai(&mut NoAssets, thinker, &mut interpreter, |_, host, _| {
            assert_eq!(host.characters().len(), 1);
            assert!(ComThinkHost::character(host, 4136).is_none());
            Ok(())
        })?;
        assert_eq!(interpreter.random, before_random);
        let digest = world.seeded_digest("native-shot-release".into());
        if let Some(expected) = &expected {
            assert_eq!(&digest, expected);
        } else {
            expected = Some(digest);
        }
    }
    Ok(())
}

#[test]
fn usa_3db630_ai_status18_uses_selected_move_virtual_and_engine_navigator() -> io::Result<()> {
    use crate::combat::movement::MovementResult;

    let (mut world, actor, mut interpreter) = tactics_world(tactics_source(&[], &[]))?;
    let saved_random = interpreter.random.clone();
    let cases = [
        // The Base500 virtual at3AC550 returns1, even when its inactive
        // Standard cache has no request or carries a terminal result.
        (0x500, false, false, 1),
        (0x500, true, false, 1),
        (0x501, false, false, 0),
        (0x501, true, false, 1),
        (0x502, false, false, 0),
        (0x502, true, false, 1),
        // Only the native false Move result reaches engine+4/+14.
        (0x501, false, true, 1),
        (0x502, false, true, 1),
    ];
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
        }
        let mut observed = Vec::new();
        for (selected, active, navigator_active, value) in cases {
            let plugin = world.battle.plugins.get_mut(&actor).unwrap();
            plugin.ids[4] = selected;
            plugin.movement.stop();
            plugin.movement.result = MovementResult::TargetHeld;
            if active {
                plugin.movement.start(
                    actor,
                    MovementRequest::Direction {
                        mode: -1,
                        magnitude: 1.0,
                        yaw: 0.0,
                        flags: 0,
                    },
                    0.0,
                )?;
            }
            let context = AiStatusContext {
                sender_timer: -1.0,
                combo_branch_taken: false,
                formation_damage_chains: None,
                formation_guard_chains: None,
                navigator_active,
            };
            world.with_battle_ai(&mut NoAssets, actor, &mut interpreter, |_, host, _| {
                assert_eq!(
                    host.query(
                        1008,
                        AiHostQuery::StatusParam {
                            character: 1008,
                            param: AiStatusParam::IsMoving,
                            context,
                        },
                    )?,
                    AiHostAnswer::Status([value, 0]),
                    "selected Move{selected:03X}, active={active}, navigator={navigator_active}",
                );
                Ok(())
            })?;
            assert_eq!(interpreter.random, saved_random);
            observed.push(world.seeded_digest("native-ai-moving".into()));
        }
        if let Some(expected) = &expected {
            assert_eq!(&observed, expected);
        } else {
            expected = Some(observed);
        }
    }
    // Unqualified plugin IDs still fail explicitly rather than inheriting
    // an unrelated retained Standard request or navigator success.
    world.battle.plugins.get_mut(&actor).unwrap().ids[4] = 0x5ff;
    world.with_battle_ai(&mut NoAssets, actor, &mut interpreter, |_, host, _| {
        let error = host
            .status(
                actor,
                actor,
                AiStatusParam::IsMoving,
                AiStatusContext {
                    sender_timer: -1.0,
                    combo_branch_taken: false,
                    formation_damage_chains: None,
                    formation_guard_chains: None,
                    navigator_active: true,
                },
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        Ok(())
    })?;
    assert_eq!(interpreter.random, saved_random);
    Ok(())
}
