//! Hidden native combat work must affect the production World digest even
//! while its published actors and HUD remain identical.
use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        runtime::{BattleId, BattleRuntime},
        setup::{BattleOrder, BattleSetup, OrderFlags},
    },
    fall_control::MotionGroupRequest,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
};

fn interpreter() -> Interpreter {
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    interpreter.context.build = GameBuild::Usa;
    interpreter
}

fn actor(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other("digest fixture actor was not created"));
    };
    world.battle.characters.push(BattleCharacter::new(
        actor,
        BattleOrder {
            character: number,
            instance,
            stand: 0,
            placement_a: 0,
            placement_b: 3,
            placement_c: 0,
            flags: OrderFlags(if number < 305 { 1 } else { 2 }),
        },
        CharacterParameters::default(),
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = battle_actors::BattlePlugins::default();
    plugin.ids[2] = 0x301;
    world.battle.plugins.insert(actor, plugin);
    Ok(actor)
}

fn digest(world: &World, interpreter: &Interpreter) -> io::Result<(String, String)> {
    let published =
        crate::session::battle_digest_publication_tests::snapshot_for(world, interpreter)?.digest();
    let retained = interpreter.signal_digest(world.seeded_digest(published.clone()));
    Ok((published, retained))
}

#[test]
fn private_magic_and_pending_motion_are_owned_by_world_digest_and_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = actor(&mut world, 36, 0)?;
    let action = &mut world.battle.character_mut(actor).unwrap().action;
    action.charge_state = 2;
    action.magic_level = 1;
    let interpreter = interpreter();
    let random = interpreter.random.clone();
    let checkpoint = WorldState::capture(&world);
    let before = digest(&world, &interpreter)?;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .magic_level = 3;
    let charged = digest(&world, &interpreter)?;
    assert_eq!(
        charged.0, before.0,
        "the charge decision has not yet changed a displayed actor"
    );
    assert_ne!(
        charged.1, before.1,
        "Action+2D4 determines authored CharaPara54 branches"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(digest(&world, &interpreter)?, before);
    // Exact automatic-fall request shape held pending before Motion.Process.
    world
        .battle
        .plugins
        .get_mut(&actor)
        .unwrap()
        .pending_motion_group = Some(MotionGroupRequest {
        motion: 3,
        group: 0,
        priority: 8,
        speed: 1.0,
        flags: 0x16,
    });
    let requested = digest(&world, &interpreter)?;
    assert_eq!(requested.0, before.0);
    assert_ne!(
        requested.1, before.1,
        "unconsumed native motion work changes the next Process"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(digest(&world, &interpreter)?, before);
    assert_eq!(interpreter.random, random);
    Ok(())
}

#[test]
fn retained_battle_task_and_killer_lifetime_affect_world_digest_without_hud() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let interpreter = interpreter();
    let absent = digest(&world, &interpreter)?;
    world.battle.runtime = Some(BattleRuntime::test_with_initialized_finish(
        BattleSetup::default(),
        true,
    ));
    let running = digest(&world, &interpreter)?;
    assert_eq!(running.0, absent.0);
    assert_ne!(
        running.1, absent.1,
        "native task/FinishCheck ownership changes future lifecycle work"
    );
    let checkpoint = WorldState::capture(&world);
    let killer = BattleId {
        number: 1,
        instance: 0,
    };
    world.battle.runtime.as_mut().unwrap().record_killer(killer);
    let killed = digest(&world, &interpreter)?;
    assert_eq!(killed.0, running.0);
    assert_ne!(
        killed.1, running.1,
        "victory killer ownership is retained before end presentation"
    );
    world
        .battle
        .runtime
        .as_mut()
        .unwrap()
        .character_deleted(BattleId {
            number: 2,
            instance: 0,
        });
    assert_eq!(digest(&world, &interpreter)?, killed);
    world
        .battle
        .runtime
        .as_mut()
        .unwrap()
        .character_deleted(killer);
    assert_eq!(digest(&world, &interpreter)?, running);
    checkpoint.restore(&mut world)?;
    assert_eq!(digest(&world, &interpreter)?, running);
    Ok(())
}
