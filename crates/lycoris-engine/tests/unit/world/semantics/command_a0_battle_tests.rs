use super::*;
use crate::{
    actors::CreateOutcome,
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        damage::DamageStats,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{NoAssets, PlaybackPolicy, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;

/// One live actor with a battle character whose Action plugin is `plugin`.
fn fighter(world: &mut World, number: u32, plugin: u16) -> io::Result<ActorId> {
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
    plugins.ids[2] = plugin;
    world.battle.plugins.insert(id, plugins);
    Ok(id)
}

fn action(world: &mut World, id: ActorId) -> &mut ActionState {
    &mut world.battle.character_mut(id).unwrap().action
}

/// The caller's flag store, with config event flag 0xDC as given.
fn interpreter(battle_flag: bool) -> Interpreter {
    let mut words = [0; 256];
    words[220 / 32] = u32::from(battle_flag) << (220 % 32);
    Interpreter::new(EventFlags::from_words(words), EngineRandom::from_seed(0))
}

fn a0(
    world: &mut World,
    interpreter: &mut Interpreter,
    argument: u8,
    operands: &[u32],
) -> io::Result<()> {
    let command = DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0xa0,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    };
    interpreter.with_script_value_access(0, |values| {
        world.actor_semantics_command_with_values(
            &mut NoAssets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            },
            &command,
            values,
        )
    })
}

/// SetStsInvincible 39EA00..39EA18: bit 0 of Action+0x2C0 takes arg bit 7
/// and the other bits stay.
#[test]
fn command_a0_mode_12_writes_the_status_invincible_bit() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let id = fighter(&mut world, 7, 0x301)?;
    action(&mut world, id).status_invincibility = 4;
    // 2DA498: flag 220 clear ends the arm.
    a0(&mut world, &mut interpreter(false), 0x80 | 12, &[])?;
    assert_eq!(action(&mut world, id).status_invincibility, 4);
    let mut battle = interpreter(true);
    a0(&mut world, &mut battle, 0x80 | 12, &[])?;
    assert_eq!(action(&mut world, id).status_invincibility, 5);
    a0(&mut world, &mut battle, 12, &[])?;
    assert_eq!(action(&mut world, id).status_invincibility, 4);
    // The base Action's SetStsInvincible is empty.
    world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x300;
    a0(&mut world, &mut battle, 0x80 | 12, &[])?;
    assert_eq!(action(&mut world, id).status_invincibility, 4);
    Ok(())
}

/// MagicChargeCountDownStart 39ED50..39ED60: Action+0x2D2 moves 3 -> 4 and
/// any other state stays.
#[test]
fn command_a0_mode_13_starts_the_magic_countdown_from_state_three() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let id = fighter(&mut world, 7, 0x301)?;
    let mut battle = interpreter(true);
    for (before, after) in [(3, 4), (2, 2), (4, 4)] {
        action(&mut world, id).charge_state = before;
        a0(&mut world, &mut battle, 13, &[])?;
        assert_eq!(action(&mut world, id).charge_state, after);
    }
    Ok(())
}

/// 2DA250..2DA310: value 0xFF clears the collision attribute's top ten bits
/// and takes the subject off every other battle character's re-hit locks.
#[test]
fn command_a0_mode_11_detach_clears_collision_bits_and_other_rehit_locks() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let subject = fighter(&mut world, 7, 0x301)?;
    let other = fighter(&mut world, 8, 0x301)?;
    let actor = world.actors.get_mut(subject).unwrap();
    actor.collision_present = true;
    actor.floor.attribute = 0xffc0_0003;
    for id in [subject, other] {
        action(&mut world, id).set_rehit_lock(subject, 5.0);
    }
    a0(&mut world, &mut interpreter(true), 11, &[0xff])?;
    assert_eq!(world.actors.get(subject).unwrap().floor.attribute, 3);
    assert!(action(&mut world, other).rehit_locks.is_empty());
    // SieveByBtlChr's inverted set (3B9300..3B9310) leaves the subject out.
    assert_eq!(action(&mut world, subject).rehit_locks.len(), 1);
    Ok(())
}
