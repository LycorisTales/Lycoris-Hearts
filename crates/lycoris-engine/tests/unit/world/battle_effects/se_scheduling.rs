// The level2 SE task and parameter timer integration over live World owners.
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
        }, &mut NoAssets, None)?, 0);
        assert_eq!(world.session_seed.as_ref().unwrap().state.config.party(), [1, 3, 0, 0, 0]);
        assert_eq!(world.application.task_readiness(4), 4);
        assert_eq!(world.battle.parameters[&actor].life, original_life);
        assert_eq!(world.battle.character(actor).unwrap().revisions, original_revisions);
        assert!(world.battle.effects.owner(identity).unwrap().elements.is_empty());
        // Removal does not delete the actor or start scene teardown, and a
        // repeated party release is a no-op, not a second inverse.
        assert!(world.battle.character(actor).is_some());
        assert!(world.apply_party_mutation(PartyMutation::Release {
            character: 2, compact: true, force: true,
        }, &mut NoAssets, None)? < 0);
        assert_eq!(world.battle.parameters[&actor].life, original_life);
    }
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
    // game's NULL allocation lane; damage/timing/cleanup use actual World owners.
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
    // The second auto-cure executes once, losing no interval count to a
    // fabricated loop; the first is strict and has not healed at exactly 60.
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
fn ko_ends_the_ailment_effects_before_the_death_control_is_made() -> io::Result<()> {
    // A party member keeps its ailment elements through the Death control's
    // battle-effect abort; anyone else loses them there.
    for party in [[1, 2, 3, 0, 0], [2, 3, 0, 0, 0]] {
        let (mut world, mut interpreter) = timer_world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_party(party);
        let actor = id(1);
        install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
        assert_eq!(world.battle.ailments[&actor].ailment, 6);
        set_hp(&mut world, actor, 1);
        let mut expected = interpreter.random.clone();
        expected.draw_modulo(100); // Standard's last-HP survival check.
        let before_requests = world.audio_requests.len();
        world.battle_apply_effect_output_with_random(
            EffectOutput {
                disposition: EffectDisposition::Applied,
                result_flags: [0; 2],
                commands: vec![EffectCommand::SpoilHp { actor, amount: 1 }],
            },
            Some(&mut interpreter.random),
        )?;
        let character = world.battle.character(actor).unwrap();
        assert_eq!(
            (character.hp, character.ailment),
            (0, 6),
            "the damage itself leaves the ailment"
        );
        assert!(!character.action.untargetable, "death is not untargetable");
        world.battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)?;
        let character = world.battle.character(actor).unwrap();
        assert_eq!(character.ailment, 10, "{party:?}");
        assert!(!character.action.untargetable);
        assert_eq!(
            world.battle.ailments[&actor].ailment, 10,
            "the Death control survives its battle-effect abort ({party:?})"
        );
        assert!(
            !world
                .battle
                .effects
                .contains(world.battle_effect_identity(actor)?, 6, 0xfff),
            "the full ailment cure removed the poison element ({party:?})"
        );
        assert_eq!(world.battle.parameters[&actor].life[0x54], 10);
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix()[0x54],
            10
        );
        assert_eq!(
            world.audio_requests[before_requests..]
                .iter()
                .filter(|request| matches!(
                    &request.kind,
                    audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id: 0x4d,
                        packed: 0x8000_0000,
                        ..
                    }
                ))
                .count(),
            1,
            "the poison control is deleted once"
        );
        assert_eq!(interpreter.random.state(), expected.state());
        assert!(world.battle.progression.pending_effects.is_empty());
    }
    Ok(())
}

#[test]
fn a_ko_ailment_request_keeps_hp_and_makes_the_death_control_at_once() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
    set_hp(&mut world, actor, 40);
    world.battle_set_ailment(
        &mut NoAssets,
        actor,
        10,
        -1.0,
        &mut BattleFormationRuntime::Full(&mut interpreter),
    )?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!((character.hp, character.ailment), (40, 10));
    let control = &world.battle.ailments[&actor];
    assert_eq!(control.ailment, 10);
    assert!(!control.neglect);
    assert!(world.battle.progression.pending_effects.is_empty());
    assert!(
        !world
            .battle
            .effects
            .contains(world.battle_effect_identity(actor)?, 6, 0xfff)
    );
    assert_eq!(world.battle.parameters[&actor].life[0x54], 10);
    Ok(())
}

fn cure_ailment(
    world: &mut World,
    interpreter: &mut Interpreter,
    actor: ActorId,
) -> io::Result<()> {
    world.battle_set_ailment(
        &mut NoAssets,
        actor,
        0,
        -1.0,
        &mut BattleFormationRuntime::Full(interpreter),
    )
}

#[test]
fn an_ailment_cure_finishes_every_effect_then_deletes_the_control() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
    assert_eq!(world.battle.ailments[&actor].ailment, 6);
    let random = interpreter.random.clone();
    let before_requests = world.audio_requests.len();
    cure_ailment(&mut world, &mut interpreter, actor)?;
    assert_eq!(world.battle.character(actor).unwrap().ailment, 0);
    assert!(!world.battle.ailments.contains_key(&actor));
    assert!(
        !world
            .battle
            .effects
            .contains(world.battle_effect_identity(actor)?, 6, 0xfff)
    );
    assert_eq!(world.battle.parameters[&actor].life[0x54], 0);
    assert!(world.battle.progression.pending_effects.is_empty());
    assert_eq!(
        world.audio_requests[before_requests..]
            .iter()
            .filter(|request| matches!(
                &request.kind,
                audio::AudioRequestKind::SePlay {
                    bank: 0,
                    id: 0x4d,
                    packed: 0x8000_0000,
                    ..
                }
            ))
            .count(),
        1,
        "the effect's finish deletes the poison control once"
    );
    assert_eq!(interpreter.random, random);
    Ok(())
}

#[test]
fn an_ailment_cure_keeps_the_ko_state_and_deletes_only_its_death_control() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
    set_hp(&mut world, actor, 40);
    world.battle_set_ailment(
        &mut NoAssets,
        actor,
        10,
        -1.0,
        &mut BattleFormationRuntime::Full(&mut interpreter),
    )?;
    assert_eq!(world.battle.ailments[&actor].ailment, 10);
    cure_ailment(&mut world, &mut interpreter, actor)?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!((character.hp, character.ailment), (40, 10));
    // With no control the KO state counts as long past.
    assert_eq!(character.ailment_elapsed, f32::MAX);
    assert!(!world.battle.ailments.contains_key(&actor));
    assert_eq!(world.battle.parameters[&actor].life[0x54], 10);
    assert!(world.battle.progression.pending_effects.is_empty());
    Ok(())
}

#[test]
fn an_ailment_cure_deletes_a_control_with_no_ailment_left() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    world
        .battle
        .ailments
        .insert(actor, AilmentControl::new(3, false)?);
    cure_ailment(&mut world, &mut interpreter, actor)?;
    assert_eq!(world.battle.character(actor).unwrap().ailment, 0);
    assert!(!world.battle.ailments.contains_key(&actor));
    Ok(())
}

#[test]
fn an_ailment_cure_keeps_an_ailment_with_no_effect_behind_it() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    set_periodic_control(&mut world, actor, 6)?;
    cure_ailment(&mut world, &mut interpreter, actor)?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!(
        (character.ailment, character.ailment_elapsed),
        (6, f32::MAX)
    );
    assert!(!world.battle.ailments.contains_key(&actor));
    Ok(())
}

#[test]
fn the_level_panel_cure_ends_the_effect_before_restoring_hp() -> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(2);
    install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
    set_hp(&mut world, actor, 15);
    world.battle_results_recover_character(
        &mut NoAssets,
        2,
        90,
        &mut BattleFormationRuntime::Full(&mut interpreter),
    )?;
    let character = world.battle.character(actor).unwrap();
    assert_eq!((character.hp, character.ailment), (90, 0));
    assert!(!world.battle.ailments.contains_key(&actor));
    assert!(
        !world
            .battle
            .effects
            .contains(world.battle_effect_identity(actor)?, 6, 0xfff)
    );
    assert!(world.battle.progression.pending_effects.is_empty());
    Ok(())
}

#[test]
fn battle_cleanup_cures_an_event_curable_ailment_or_any_neglected_one() -> io::Result<()> {
    // Fire is cured by events and poison is not; a neglected cure takes both.
    for (ailment, neglect, cured) in [
        (4u8, false, true),
        (4, true, true),
        (6, false, false),
        (6, true, true),
    ] {
        let (mut world, mut interpreter) = timer_world();
        let actor = id(1);
        let (kind, value) = (u32::from(ailment), (-1.0f32).to_bits());
        install(&mut world, &mut interpreter, actor, kind, value)?;
        assert_eq!(world.battle.ailments[&actor].ailment, ailment);
        world.battle_progression_lifecycle_effect(
            &mut NoAssets,
            Some(&mut interpreter),
            &BattleEffect::ClearAilment {
                character: BattleId {
                    number: 1,
                    instance: 0,
                },
                neglect,
            },
        )?;
        let case = format!("{ailment} {neglect}");
        assert_eq!(
            world.battle.character(actor).unwrap().ailment,
            if cured { 0 } else { ailment },
            "{case}"
        );
        assert_eq!(world.battle.ailments.contains_key(&actor), !cured, "{case}");
        assert_eq!(
            world
                .battle
                .effects
                .contains(world.battle_effect_identity(actor)?, kind, 0xfff),
            !cured,
            "{case}"
        );
        assert!(world.battle.progression.pending_effects.is_empty());
    }
    Ok(())
}

#[test]
fn attach_time_order_ailment_builds_a_silent_control() -> io::Result<()> {
    use crate::combat::{
        ailments::{AilmentObservation, AilmentOp},
        runtime::BattlePhase,
    };
    // The ailment state's battle start passes task 4's setup state as the
    // ailment control's flag. The order ailment set during attach (the
    // Tsuchinoko's Poison) runs at attach start, so the poison control never
    // reaches its onset SE (0x4C).
    for (phase, silent) in [
        (BattlePhase::AttachEtcStart, true),
        (BattlePhase::AttachPartyStart, true),
        (BattlePhase::BattleStart, true),
        (BattlePhase::BattleLoop, false),
    ] {
        let (mut world, _) = timer_world();
        world.battle.runtime = Some(BattleRuntime::test_at_phase(BattleSetup::default(), phase));
        assert_eq!(world.battle_effect_frame(false).during_setup, silent, "{phase:?}");
    }
    let (mut world, mut interpreter) = timer_world();
    world.battle.runtime = None;
    assert!(!world.battle_effect_frame(false).during_setup);
    world.battle.runtime = Some(BattleRuntime::test_at_phase(
        BattleSetup::default(),
        BattlePhase::AttachEtcStart,
    ));
    let actor = id(1);
    world.battle_set_ailment(
        &mut NoAssets,
        actor,
        6,
        -1.0,
        &mut BattleFormationRuntime::Full(&mut interpreter),
    )?;
    world.battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)?;
    let control = world.battle.ailments[&actor].clone();
    assert_eq!(control.ailment, 6);
    assert!(control.carried_from_field);
    let ops = control.clone().run_onset(AilmentObservation::default());
    assert!(ops.contains(&AilmentOp::MakeEffect {
        number: 0xfa8,
        animation: 1
    }));
    assert!(!ops.iter().any(|op| matches!(op, AilmentOp::Sound(_))));
    // The same onset outside setup announces itself.
    let mut loud = crate::combat::ailments::AilmentControl::new(6, false)?;
    assert!(
        loud.run_onset(AilmentObservation::default())
            .contains(&AilmentOp::Sound(0x4c))
    );
    Ok(())
}

#[test]
fn mid_battle_attach_battle_start_builds_an_audible_control() -> io::Result<()> {
    use crate::{
        combat::runtime::BattlePhase,
        world::special_effects::{CharacterEffects, SpecialEffectCollection, SpecialEffectElement},
    };
    // Attaching a battle character calls each element's battle start with no
    // flag; the ailment state takes the silent byte from task 4's state alone.
    // The attach therefore passes `false`, and a character attached during the
    // battle loop gets an ordinary (audible) onset.
    for (phase, silent) in [
        (BattlePhase::AttachPartyStart, true),
        (BattlePhase::BattleLoop, false),
    ] {
        let (mut world, mut interpreter) = timer_world();
        world.battle.runtime = Some(BattleRuntime::test_at_phase(BattleSetup::default(), phase));
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            owners: vec![CharacterEffects {
                character: 1,
                variant: 0,
                elements: vec![SpecialEffectElement {
                    id: 0x9006,
                    value: (-1.0f32).to_bits(),
                    runtime: [0; 2],
                }],
            }],
            ..Default::default()
        });
        world.battle_character_battle_start_effects(
            &mut NoAssets,
            id(1),
            &mut interpreter.random,
            false,
        )?;
        let control = &world.battle.ailments[&id(1)];
        assert_eq!(control.ailment, 6, "{phase:?}");
        assert_eq!(control.carried_from_field, silent, "{phase:?}");
    }
    Ok(())
}

mod ailment_reentrancy {
    use super::*;
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/unit/world/battle_effects/ailment_reentrancy.rs"
    ));
}
