use crate::{
    actors::{ActorId, CreateOutcome},
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        damage::DamageStats,
        setup::{BattleOrder, OrderFlags},
    },
    commands::{DecodedCommand, request::RequestOrigin},
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{NoAssets, PlaybackPolicy, World, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;
use std::io;

/// One live actor with a battle character whose Action plugin is Standard.
fn fighter(world: &mut World, number: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        panic!("fighter allocation failed");
    };
    world.battle.characters.push(BattleCharacter::new(
        id,
        BattleOrder {
            character: number,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        },
        CharacterParameters {
            hp: 100,
            hp_max: 100,
            damage: DamageStats::default(),
            volty: 0,
            ailment: 0,
        },
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugins = BattlePlugins::default();
    plugins.ids[2] = 0x301;
    world.battle.plugins.insert(id, plugins);
    Ok(id)
}

fn locks(world: &World, id: ActorId) -> usize {
    world.battle.character(id).unwrap().action.rehit_locks.len()
}

/// Command_a0 mode 11, value 0xFF (2DA250..2DA310) from a session script:
/// the searcher's invert byte is set (2DA2A0..2DA2B4), so SieveByBtlChr
/// 3B9304..3B9310 leaves the subject out and SetDamageInvincibleDisable
/// reaches every other battle character.
#[test]
fn session_a0_mode_11_detach_leaves_the_subject_out_of_the_broadcast() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let subject = fighter(&mut world, 7)?;
    let other = fighter(&mut world, 8)?;
    for id in [subject, other] {
        world
            .battle
            .character_mut(id)
            .unwrap()
            .action
            .set_rehit_lock(subject, 5.0);
    }
    // Config event flag 0xDC set, and the caller's default subject.
    let mut words = [0; 256];
    words[220 / 32] = 1 << (220 % 32);
    let mut interpreter =
        Interpreter::new(EventFlags::from_words(words), EngineRandom::from_seed(0));
    let defaults = &mut interpreter.slot_mut(0).unwrap().defaults;
    defaults.character = 7;
    defaults.variant = 0;
    let command = DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0xa0,
        argument: 11,
        operand_count: 1,
        keep_going: false,
        operands: vec![0xff],
    };
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 0,
    };
    assert!(world.battle_motion_script_command_with_interpreter(
        &mut NoAssets,
        &command,
        origin,
        &mut interpreter,
    )?);
    assert_eq!(locks(&world, other), 0);
    assert_eq!(locks(&world, subject), 1);
    Ok(())
}
