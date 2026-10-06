// Literal USA level2 SE task / Param401 timer integration over live World owners.
use crate::{
    checkpoint::WorldState,
    combat::{ailments::AilmentControl, runtime::BattleRuntime, setup::BattleSetup},
    flags::EventFlags,
};

fn timer_world() -> (World, Interpreter) {
    let mut world = world();
    effect_field_actors(&mut world);
    effect_ready_battle(&mut world, true);
    world.application.installed = true;
    world.application.flags_176 = 0x30;
    world.battle.runtime = Some(BattleRuntime::test_with_initialized_finish(
        BattleSetup::default(),
        true,
    ));
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 2, 3, 0, 0]);
    for plugin in world.battle.plugins.values_mut() {
        plugin.ids[2] = 0x301;
        plugin.attached = true;
    }
    world.battle_sync_effect_attached();
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(220, true);
    let interpreter = Interpreter::new(flags, EngineRandom::from_seed(17));
    (world, interpreter)
}

#[test]
fn party_release_finishes_live_effects_before_battle_teardown() -> io::Result<()> {
    use crate::world::party::PartyMutation;
    for attached in [true, false] {
        let (mut world, mut interpreter) = timer_world();
        let actor = id(2);
        let original_life = world.battle.parameters[&actor].life.clone();
        let original_revisions = world.battle.character(actor).unwrap().revisions;
        install(&mut world, &mut interpreter, actor, 0x201a, 30)?;
        install(&mut world, &mut interpreter, actor, 0x203e, 3)?;
        world.battle.plugins.get_mut(&actor).unwrap().attached = attached;
        assert_ne!(world.battle.parameters[&actor].life, original_life);
        assert_ne!(world.battle.character(actor).unwrap().revisions, original_revisions);
        let identity = world.battle_effect_identity(actor)?;
        assert_eq!(world.apply_party_mutation(PartyMutation::Release {
            character: 2, compact: true, force: true,
        })?, 0);
        assert_eq!(world.session_seed.as_ref().unwrap().state.config.party(), [1, 3, 0, 0, 0]);
        assert_eq!(world.application.task_readiness(4), 4);
        assert_eq!(world.battle.parameters[&actor].life, original_life);
        assert_eq!(world.battle.character(actor).unwrap().revisions, original_revisions);
        assert!(world.battle.effects.owner(identity).unwrap().elements.is_empty());
        // Removal does not delete the actor or start scene teardown, and a
        // repeated ReleaseParty is a native no-op, not a second inverse.
        assert!(world.battle.character(actor).is_some());
        assert!(world.apply_party_mutation(PartyMutation::Release {
            character: 2, compact: true, force: true,
        })? < 0);
        assert_eq!(world.battle.parameters[&actor].life, original_life);
    }
    Ok(())
}

#[test]
fn tutorial_party_cleanup_operands_run_while_battle_task_is_ready() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    for actor in [id(2), id(3)] {
        install(&mut world, &mut interpreter, actor, 0x201a, 30)?;
    }
    // Original event8006/1 bytes4F8..530; Ganz and Gerald use this sequence.
    // Party abstractions must be resolved anew after each compaction.
    let bytes = [
        0x0144_5645u32, 0, 0,
        0x8080_0118, 0x26b1, 0x8080_0118, 0x26b0,
        0x8080_0118, 0x26af, 0x8080_0118, 0x26ae,
        0x8001_0118, 1, 0x8002_0118, 1, 0x8003_0118, 1, 0,
    ].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    interpreter.set_prepared_script_number(
        &mut WorldHost { world: &mut world, assets: &mut NoAssets },
        bytes.into(), 1, 1, 1, 0, 0.0,
    )?;
    interpreter.run(&mut WorldHost { world: &mut world, assets: &mut NoAssets })?;
    assert_eq!(world.session_seed.as_ref().unwrap().state.config.party(), [1, 0, 0, 0, 0]);
    assert_eq!(world.application.task_readiness(4), 4);
    for actor in [id(2), id(3)] {
        let identity = world.battle_effect_identity(actor)?;
        assert!(world.battle.effects.owner(identity).unwrap().elements.is_empty());
    }
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn party_release_finishes_retained_field_owner_with_native_null_life_lookup() -> io::Result<()> {
    use crate::world::{party::PartyMutation, special_effects::SpecialEffectElement as E};
    let (mut world, _) = timer_world();
    world.special_effects = Some(field_timer_owner(20, vec![
        E { id: 8, value: (-2.0f32).to_bits(), runtime: [1, 0] },
        E { id: 0x2023, value: 17, runtime: [17, 1] },
    ]));
    let state = &mut world.session_seed.as_mut().unwrap().state;
    state.config.set_party([1, 20, 0, 0, 0]);
    let person = state.people.get_mut(20).unwrap();
    person.prefix_mut()[0x54] = 8;
    person.prefix_mut()[0x1e..0x20].copy_from_slice(&(-9990i16).to_le_bytes());
    let life = person.prefix()[0..0x54].to_vec();
    world.apply_party_mutation(PartyMutation::Release {
        character: 20, compact: true, force: true,
    })?;
    let person = world.session_seed.as_ref().unwrap().state.people.get(20).unwrap();
    assert_eq!(person.prefix()[0x54], 0, "QueerState Finish clears personal status directly");
    assert_eq!(&person.prefix()[0..0x54], life, "ready4 + no actor yields NULL life data");
    assert!(world.special_effects.as_ref().unwrap().owners[0].elements.iter().all(|e| e.id == 0));
    assert!(!world.battle.effects.owner_identities().iter().any(|owner| owner.character == 20));
    Ok(())
}

#[test]
fn party_release_all_rolls_back_earlier_finishes_if_later_owner_is_unqualified() -> io::Result<()> {
    use crate::world::{party::PartyMutation, special_effects::SpecialEffectElement as E};
    let (mut world, mut interpreter) = timer_world();
    install(&mut world, &mut interpreter, id(2), 0x201a, 30)?;
    world.session_seed.as_mut().unwrap().state.config.set_current_character(1);
    world.session_seed.as_mut().unwrap().state.config.set_party([1, 2, 20, 0, 0]);
    world.special_effects = Some(field_timer_owner(20, vec![
        E { id: 0xffff, value: 0, runtime: [0, 0] },
    ]));
    let before = world.seeded_digest("party Finish transaction".into());
    assert!(world.apply_party_mutation(PartyMutation::ReleaseAll { keep_current: true }).is_err());
    assert_eq!(world.seeded_digest("party Finish transaction".into()), before);
    Ok(())
}

fn install(
    world: &mut World,
    interpreter: &mut Interpreter,
    actor: ActorId,
    kind: u32,
    value: u32,
) -> io::Result<()> {
    world.battle_stage_effect_revisions()?;
    let subject = effect_subject(
        &world.battle.characters,
        &world.battle.parameters,
        &world.battle.progression,
        actor,
    )?;
    let output = world.battle.effects.execute(
        EffectRequest {
            id: kind,
            value,
            executor: None,
            target: subject.identity,
            damage: 0,
            aux: -1,
            result_flags: [0; 2],
        },
        &subject,
        None,
        world.battle_effect_frame(false),
        &mut interpreter.random,
    )?;
    world.battle_apply_effect_output_with_random(output, Some(&mut interpreter.random))?;
    world.battle_flush_effects_with_scripts(&mut NoAssets, interpreter)
}

fn set_hp(world: &mut World, actor: ActorId, hp: u32) {
    world.battle.character_mut(actor).unwrap().hp = hp;
    world.battle_publish_effect_parameters();
}

fn set_periodic_control(world: &mut World, actor: ActorId, ailment: u8) -> io::Result<()> {
    world.battle.character_mut(actor).unwrap().ailment = ailment;
    let mut control = AilmentControl::new(ailment, false)?;
    // Declared post-onset controller snapshot. The absent visual effect is the
    // native NULL allocation lane; damage/timing/cleanup use actual World owners.
    control.stage = if ailment == 4 { 1 } else { 2 };
    control.initialised = true;
    world.battle.ailments.insert(actor, control);
    Ok(())
}

#[test]
fn live_regeneration_keeps_strict_deadlines_pill_rng_and_expiration() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    set_hp(&mut world, id(1), 30);
    install(&mut world, &mut interpreter, id(1), 0x2037, 7)?;
    install(&mut world, &mut interpreter, id(1), 0x9038, 120)?;
    let mut expected = interpreter.random.clone();
    let first_pill = expected.draw_modulo(5) + 1;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.battle.character(id(1)).unwrap().hp, 30 + first_pill);
    assert_eq!(interpreter.random.state(), expected.state());
    world.battle.elapsed = 60.0;
    let pill = expected.draw_modulo(5) + 1;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 100.0)?;
    assert_eq!(
        world.battle.character(id(1)).unwrap().hp,
        30 + first_pill + pill
    );
    // AutoCureHP2 executes once, losing no interval count to a fabricated loop;
    // AutoCureHP itself is strict and has not healed at exactly60.
    let at60 = world.battle.character(id(1)).unwrap().hp;
    assert!(at60 <= 40);
    assert_eq!(interpreter.random.state(), expected.state());
    world.battle.elapsed = 61.0;
    let pill = expected.draw_modulo(5) + 1;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 0.0)?;
    assert_eq!(world.battle.character(id(1)).unwrap().hp, at60 + 7 + pill);
    assert_eq!(interpreter.random.state(), expected.state());
    world.battle.elapsed = 120.0;
    let before = interpreter.random.state();
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert!(
        !world
            .battle
            .effects
            .contains(world.battle_effect_identity(id(1))?, 0x9038, 0xffff)
    );
    assert_eq!(
        interpreter.random.state(),
        before,
        "expiration precedes the Random5 callback"
    );
    Ok(())
}

#[test]
fn live_expiration_runs_inverse_once_and_replays_without_actor_tick() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    let before = world.battle.parameters[&actor].life.clone();
    install(&mut world, &mut interpreter, actor, 0xb01a, 0x0001_001e)?;
    assert_ne!(world.battle.parameters[&actor].life, before);
    let saved = WorldState::capture(&world);
    let rng = interpreter.random.clone();
    world.battle.elapsed = 1.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert!(
        !world
            .battle
            .effects
            .contains(world.battle_effect_identity(actor)?, 0xb01a, 0xffff)
    );
    assert_eq!(world.battle.parameters[&actor].life, before);
    let finished = world.seeded_digest("SE expiration".into());
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.seeded_digest("SE expiration".into()), finished);
    saved.restore(&mut world)?;
    interpreter.random = rng;
    world.battle.elapsed = 1.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.seeded_digest("SE expiration".into()), finished);
    Ok(())
}

#[test]
fn live_timer_resolves_retained_variant_after_physical_actor_rebinding() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    set_hp(&mut world, id(1), 30);
    install(&mut world, &mut interpreter, id(1), 0x2037, 7)?;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    // Keep the native number/variant, replace the portable handle only.
    let old = id(1);
    let replacement = id(3);
    world.battle.character_mut(old).unwrap().order.character = 99;
    world
        .battle
        .character_mut(replacement)
        .unwrap()
        .order
        .character = 1;
    set_hp(&mut world, replacement, 40);
    world.battle.elapsed = 61.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.battle.character(old).unwrap().hp, 30);
    assert_eq!(world.battle.character(replacement).unwrap().hp, 47);
    let owner = &world.battle.effects.owners[0];
    assert_eq!((owner.identity.character, owner.identity.instance), (1, 0));
    assert_eq!(owner.identity.actor, replacement);
    Ok(())
}

#[test]
fn native_null_life_updates_runtime_without_personal_or_rng_writes() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    install(&mut world, &mut interpreter, id(1), 0x2023, 5)?;
    install(&mut world, &mut interpreter, id(1), 0x9038, 120)?;
    world.battle.character_mut(id(1)).unwrap().order.character = 99;
    world.map.world_clock.counters[0] = 2_000_000;
    let personal = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .to_bytes();
    let rng = interpreter.random.state();
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(
        interpreter.random.state(),
        rng,
        "NULL actor must not draw pill Random5"
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .to_bytes(),
        personal
    );
    assert!(
        world.battle.effects.owners[0]
            .elements
            .iter()
            .any(|element| matches!(
                element.runtime,
                EffectRuntime::TimeWindow { active: true, .. }
            ))
    );
    assert!(
        world.battle.effects.owners[0]
            .elements
            .iter()
            .any(|element| matches!(
                element.runtime,
                EffectRuntime::AutoCureHp2 { next: 20.0, .. }
            ))
    );
    Ok(())
}

#[test]
fn param_poison_is_independent_of_global_pause_and_resets_once_after_overshoot() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    set_hp(&mut world, id(1), 70);
    world.battle.parameters.get_mut(&id(1)).unwrap().life[0x25] = 10;
    set_periodic_control(&mut world, id(1), 6)?;
    let mut expected = interpreter.random.clone();
    let damage = crate::combat::ailments::poison_damage(10, expected.draw_modulo(3))? as u32;
    world.battle_ailment_run(&mut NoAssets, &mut interpreter, id(1), 500.0)?;
    assert_eq!(world.battle.character(id(1)).unwrap().hp, 70 - damage);
    assert_eq!(interpreter.random.state(), expected.state());
    let control = &world.battle.ailments[&id(1)];
    assert_eq!(control.poison_timer, 180.0);
    assert_eq!(control.elapsed, 500.0);
    let hp = world.battle.character(id(1)).unwrap().hp;
    world.battle.ailments.get_mut(&id(1)).unwrap().neglect = true;
    world.battle_ailment_run(&mut NoAssets, &mut interpreter, id(1), 10.0)?;
    assert_eq!(world.battle.character(id(1)).unwrap().hp, hp);
    assert_eq!(world.battle.ailments[&id(1)].poison_timer, 180.0);
    assert_eq!(world.battle.ailments[&id(1)].elapsed, 510.0);
    assert_eq!(interpreter.random.state(), expected.state());
    Ok(())
}

#[test]
fn live_fire_uses_source_rounding_and_keeps_refused_jump_countdown() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    world.battle.character_mut(actor).unwrap().hp_max = 101;
    world.battle.parameters.get_mut(&actor).unwrap().life[4..8]
        .copy_from_slice(&101i32.to_le_bytes());
    set_hp(&mut world, actor, 70);
    set_periodic_control(&mut world, actor, 4)?;
    let rng = interpreter.random.state();
    world.battle_ailment_run(&mut NoAssets, &mut interpreter, actor, 200.0)?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 69);
    assert_eq!(interpreter.random.state(), rng);
    let control = &world.battle.ailments[&actor];
    assert_eq!(control.fire_timer, 60.0);
    assert_eq!(
        control.fire_jump_timer, -20.0,
        "missing source motion refuses the jump without resetting its timer"
    );
    assert_eq!(control.elapsed, 200.0);
    Ok(())
}

#[test]
fn lethal_periodic_damage_keeps_the_new_death_control_and_shared_rng_order() -> io::Result<()> {
    for ailment in [4, 6] {
        let (mut world, mut interpreter) = timer_world();
        let actor = id(1);
        set_hp(&mut world, actor, 1);
        world.battle.parameters.get_mut(&actor).unwrap().life[0x25] = 10;
        set_periodic_control(&mut world, actor, ailment)?;
        let mut expected = interpreter.random.clone();
        if ailment == 6 {
            expected.draw_modulo(3);
        }
        expected.draw_modulo(100); // Standard's last-HP survival check, even rate0.
        let before_requests = world.audio_requests.len();
        world.battle_ailment_run(&mut NoAssets, &mut interpreter, actor, 180.0)?;
        let character = world.battle.character(actor).unwrap();
        assert_eq!(character.hp, 0);
        assert_eq!(character.ailment, 10);
        let control = &world.battle.ailments[&actor];
        assert_eq!(
            control.ailment, 10,
            "old subclass must not overwrite synchronous Death creation"
        );
        assert_eq!(
            control.elapsed, 0.0,
            "lethal return skips inherited elapsed"
        );
        assert_eq!(
            (
                control.poison_timer,
                control.fire_timer,
                control.fire_jump_timer
            ),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(interpreter.random.state(), expected.state());
        assert!(world.battle.progression.pending_effects.is_empty());
        let delete_sound = if ailment == 4 { 0x57 } else { 0x4d };
        assert_eq!(
            world.audio_requests[before_requests..]
                .iter()
                .filter(|request| matches!(
                    &request.kind,
                    audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id,
                        packed: 0x8000_0000,
                        ..
                    } if *id == delete_sound
                ))
                .count(),
            1,
            "old controller's Delete sound is published once by the live owner"
        );
    }
    Ok(())
}

#[test]
fn paused_cleanup_follows_synchronous_finish_without_double_inverse() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    let before = world.battle.parameters[&actor].life.clone();
    install(&mut world, &mut interpreter, actor, 0xb01a, 0x0001_001e)?;
    let output = world.battle_abort_special_effect(actor, 0xb01a, 0xffff, None, true)?;
    world.battle_apply_effect_output_with_random(output, Some(&mut interpreter.random))?;
    world.battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)?;
    assert_eq!(world.battle.parameters[&actor].life, before);
    assert_eq!(world.battle.effects.owners.len(), 1);
    assert!(world.battle.effects.owners[0].elements.is_empty());
    install(&mut world, &mut interpreter, id(2), 0x9038, 120)?;
    world.system_parameters =
        crate::world::system_parameters::SystemParameterState::from_app_flags_177(0x80);
    world.battle.elapsed = 120.0;
    let rng = interpreter.random.state();
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(interpreter.random.state(), rng);
    assert_eq!(world.battle.parameters[&actor].life, before);
    assert_eq!(
        world.battle.effects.owners.len(),
        1,
        "empty owners are reclaimed despite pause"
    );
    assert!(
        world
            .battle
            .effects
            .contains(world.battle_effect_identity(id(2))?, 0x9038, 0xffff),
        "paused active pass cannot expire pills"
    );
    Ok(())
}

#[test]
fn null_queer_finish_clears_personal_state_but_cannot_restore_battle_null_life_bonus()
-> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    world.special_effects = Some(crate::world::special_effects::SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    });
    world.battle.character_mut(id(1)).unwrap().order.character = 99;
    let person = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap();
    person.prefix_mut()[0x54] = 8;
    person.prefix_mut()[0x1e..0x20].copy_from_slice(&(-9990i16).to_le_bytes());
    world.battle.effects.owners.push(EffectOwner {
        identity: EffectActor {
            actor: id(1),
            character: 1,
            instance: 0,
        },
        revision_owner: Some(id(1)),
        revisions: EffectRevisions::default(),
        elements: vec![EffectElement {
            serial: 1,
            id: 8,
            value: (-1.0f32).to_bits(),
            buff_blinked: false,
            runtime: EffectRuntime::Ailment {
                ailment: 8,
                end: 1.0,
                struggle: 0.0,
                threshold: f32::MAX,
                active: true,
                myopia_penalty: true,
            },
        }],
    });
    world.battle.elapsed = 1.0;
    let rng = interpreter.random.state();
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    let person = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert_eq!(
        person.prefix()[0x54],
        0,
        "native direct PersonalData cure is independent of ready4"
    );
    assert_eq!(
        i16::from_le_bytes(person.prefix()[0x1e..0x20].try_into().unwrap()),
        -9990,
        "Myopia inverse uses battle GetLifeData and must skip NULL"
    );
    assert_eq!(interpreter.random.state(), rng);
    assert!(world.battle.effects.owners.is_empty());
    Ok(())
}

mod ailment_reentrancy {
    use super::*;
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/unit/world/battle_effects/ailment_reentrancy.rs"
    ));
}

fn field_timer_owner(
    character: u32,
    elements: Vec<crate::world::special_effects::SpecialEffectElement>,
) -> crate::world::special_effects::SpecialEffectCollection {
    crate::world::special_effects::SpecialEffectCollection {
        equipment_owned: true,
        owners: vec![crate::world::special_effects::CharacterEffects {
            character,
            variant: 0,
            elements,
        }],
        ..Default::default()
    }
}

#[test]
fn dormant_field_timers_run_in_battle_without_a_null_life_write_and_replay() -> io::Result<()> {
    use crate::world::special_effects::SpecialEffectElement as E;
    let (mut world, mut interpreter) = timer_world();
    world.special_effects = Some(field_timer_owner(
        20,
        vec![
            E {
                id: 0x2023,
                value: 5,
                runtime: [5, 0],
            },
            E {
                id: 0x2037,
                value: 7,
                runtime: [(-1f32).to_bits(), 7],
            },
        ],
    ));
    world.map.world_clock.counters[0] = 2_000_000;
    let people = world.session_seed.as_ref().unwrap().state.people.clone();
    let rng = interpreter.random.clone();
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    let record = &world.special_effects.as_ref().unwrap().owners[0].elements;
    assert_eq!(record[0].runtime[1], 1);
    assert_eq!(record[1].runtime[0], 60f32.to_bits());
    world.battle.elapsed = 60.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(
        world.special_effects.as_ref().unwrap().owners[0].elements[1].runtime[0],
        60f32.to_bits()
    );
    let saved = WorldState::capture(&world);
    world.battle.elapsed = 61.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(
        world.special_effects.as_ref().unwrap().owners[0].elements[1].runtime[0],
        120f32.to_bits()
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state.people, people);
    assert_eq!(interpreter.random.state(), rng.state());
    let digest = world.seeded_digest("remaining field timers".into());
    saved.restore(&mut world)?;
    world.battle.elapsed = 61.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.seeded_digest("remaining field timers".into()), digest);
    Ok(())
}

#[test]
fn no_owned_run_preserves_query_only_lists_without_requiring_pause_facts() -> io::Result<()> {
    use crate::world::special_effects::SpecialEffectElement as E;
    let mut world = world();
    world.script_pause = crate::world::script_pause::ScriptPauseFloat::from_bits(5f32.to_bits());
    assert!(
        world
            .script_pause
            .pause_mask(world.native_pause_gate())
            .is_none()
    );
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    world.special_effects = Some(field_timer_owner(
        20,
        vec![E {
            id: 0x2023,
            value: 5,
            runtime: [5, 0],
        }],
    ));
    world.special_effects.as_mut().unwrap().equipment_owned = false;
    let manager = world.special_effects.clone();
    let digest = world.seeded_digest("query-only SE".into());
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.special_effects, manager);
    assert!(world.battle.progression.effect_owner_order.is_empty());
    assert_eq!(world.seeded_digest("query-only SE".into()), digest);
    Ok(())
}

#[test]
fn walking_runtime_survives_handoff_and_direct_hp_preserves_death_action_and_rng() -> io::Result<()>
{
    use crate::world::special_effects::{CharacterEffects, SpecialEffectElement as E};
    let (mut world, mut interpreter) = timer_world();
    world.special_effects = Some(field_timer_owner(20, Vec::new()));
    world.application.records[1] = super::super::super::application::ProcessTask {
        status: 7,
        number: 2,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    let actor = id(1);
    assert_eq!(world.application.task_readiness(2), 4);
    assert_eq!(
        world.effect_walking_distance(&interpreter.flags, 1)?,
        None,
        "blank config hero0 has no physical field actor"
    );
    // CureHpWalk resolves9900 from field config, independently of the battle
    // leader/party. Declare the physical hero read by USA2E6274 before Run.
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_current_character(1);
    assert_eq!(world.resolve_inventory_character(9900)?, 1);
    assert_eq!(world.actors.find(1, 0), Some(actor));
    set_hp(&mut world, actor, 70);
    world.battle.character_mut(actor).unwrap().ailment = 10;
    world.battle.parameters.get_mut(&actor).unwrap().life[0x54] = 10;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .prefix_mut()[0x54] = 10;
    let field = CharacterEffects {
        character: 1,
        variant: 0,
        elements: vec![E {
            id: 0x2078,
            value: 4f32.to_bits(),
            runtime: [2f32.to_bits(), 2f32.to_bits()],
        }],
    };
    let subject = effect_subject(
        &world.battle.characters,
        &world.battle.parameters,
        &world.battle.progression,
        actor,
    )?;
    let frame = world.battle_effect_frame(false);
    let output = world.battle.effects.import_field(&subject, &field, frame)?;
    world.battle_apply_effect_output_with_random(output, Some(&mut interpreter.random))?;
    world.battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)?;
    assert_eq!(
        world
            .battle
            .effects
            .export_field(subject.identity)
            .unwrap()
            .elements[0]
            .runtime,
        field.elements[0].runtime
    );
    let action = world.battle.character(actor).unwrap().action.clone();
    let rng = interpreter.random.state();
    world.actors.get_mut(actor).unwrap().walking_distance = 3.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 70);
    let saved = WorldState::capture(&world);
    world.actors.get_mut(actor).unwrap().walking_distance = 4.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 71);
    assert_eq!(world.battle.character(actor).unwrap().ailment, 10);
    assert_eq!(world.battle.character(actor).unwrap().action, action);
    assert_eq!(interpreter.random.state(), rng);
    let digest = world.seeded_digest("walking direct HP".into());
    saved.restore(&mut world)?;
    world.actors.get_mut(actor).unwrap().walking_distance = 4.0;
    world.battle_tick_effects(&mut NoAssets, &mut interpreter, 1.0)?;
    assert_eq!(world.seeded_digest("walking direct HP".into()), digest);
    Ok(())
}
