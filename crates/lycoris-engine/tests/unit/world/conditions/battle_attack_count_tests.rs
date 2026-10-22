//! USA CheckCondition_19: current attack contacts, not damage-chain counters.
use super::*;
use crate::{
    actors::{ActorId, CreateOutcome},
    checkpoint::WorldState,
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

struct NoAssets;
impl EventAssets for NoAssets {}

fn actor(world: &mut World, number: u32, instance: u32, parameter: u16) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other("condition fixture actor not created"));
    };
    world.battle.characters.push(BattleCharacter::new(
        id,
        BattleOrder {
            character: number,
            instance,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        },
        CharacterParameters::default(),
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = super::super::battle_actors::BattlePlugins::default();
    plugin.ids[3] = parameter;
    world.battle.plugins.insert(id, plugin);
    Ok(id)
}

fn counts(world: &mut World, id: ActorId, hits: u32, guards: u32) {
    let character = world.battle.character_mut(id).unwrap();
    character.attack_hit_times = hits;
    character.attack_guard_times = guards;
}

fn flags(battle: bool) -> EventFlags {
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(220, battle);
    flags
}

#[test]
fn native_word_addition_uses_signed_compare_and_draws_rhs_once_after_lookup() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, 1, 0, 0x401)?;
    counts(&mut world, id, u32::MAX, 0);
    let mut interpreter = Interpreter::new(flags(true), EngineRandom::from_seed(17));
    let random = interpreter.random.clone();
    let result = interpreter.field_condition(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        0x13,
        u64::from(0x4000_0001u32),
    );
    assert_eq!(result.left, -1);
    assert!(!result.result, "native signed -1 is not >= zero");
    assert_eq!(interpreter.random, random);
    counts(&mut world, id, u32::MAX, 2);
    interpreter.values.global[17] = 1;
    let result = interpreter.field_condition(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        0x93,
        u64::from(0x8000_0001u32) | (17u64 << 32),
    );
    assert_eq!((result.left, result.right), (1, 1));
    assert!(!result.result, "inverted equality selects != once");
    assert!(result.substituted_event_value);
    assert_eq!(interpreter.random, random);
    let previous_rhs = 0x7654_3210u32;
    interpreter.values.global[0] = previous_rhs;
    let mut expected_random = random;
    let refreshed_rhs = expected_random.next_event_value() & 0x7fff_ffff;
    let result = interpreter.field_condition(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        0x13,
        u64::from(0x8000_0001u32),
    );
    // GetEventValueForScript2C7390 reads the old event0 into s0, refreshes
    // global0 with one draw at2C73CC..E8, and returns s0. The comparator must
    // consume that previous word; the refreshed word belongs to the next read.
    assert_eq!(result.right, previous_rhs as i32);
    assert!(result.substituted_event_value);
    assert_eq!(interpreter.values.global[0], refreshed_rhs);
    assert_eq!(interpreter.random, expected_random);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn authored_camp_contact_branch_reads_a_same_run_flag_write_and_replays() -> io::Result<()> {
    for (hits, guards, expected) in [(0, 0, 111), (0, 1, 222), (1, 0, 222)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let id = actor(&mut world, 1, 0, 0x401)?;
        counts(&mut world, id, hits, guards);
        let mut interpreter = Interpreter::new(flags(false), EngineRandom::from_seed(19));
        interpreter.context.build = GameBuild::Usa;
        let words = [
            0x0144_5645u32,
            0,
            0,
            // The script changes actual config220 before the condition. No
            // profile snapshot exists from which to guess the battle flag.
            0x8000_0314,
            0x0000_0f00,
            220,
            1,
            // The original Camp item check: current caller contacts >= 1.
            0x8000_0302,
            0x1300_0009,
            0x4000_0000,
            1,
            0x8000_0314,
            0x0000_0f10,
            34,
            111,
            0,
            0,
            0,
            0,
            0,
            0x8000_0314,
            0x0000_0f10,
            34,
            222,
            0,
        ];
        let payload: Arc<[u8]> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let started = interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            },
            payload,
            1,
            1,
            1,
            0,
            0.0,
        )?;
        assert!(started.slot.is_some());
        let checkpoint = WorldState::capture(&world);
        let saved_interpreter = interpreter.clone();
        let random = interpreter.random.clone();
        for replay in 0..2 {
            if replay != 0 {
                checkpoint.restore(&mut world)?;
                interpreter = saved_interpreter.clone();
            }
            // World diagnostic stats deliberately remain cumulative across
            // a simulation checkpoint restore. Count this Run's answer only.
            let answered_before = world.stats.condition_bases_answered;
            interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            })?;
            assert_eq!(interpreter.values.global[34], expected);
            assert!(interpreter.flags.get(220));
            assert_eq!(interpreter.random, random);
            assert_eq!(world.stats.condition_bases_answered - answered_before, 1);
            assert!(world.accuracy_fault.is_none());
            assert!(
                world
                    .diagnostics()
                    .iter()
                    .all(|event| { event.code != "script.condition.base_unimplemented" })
            );
            assert!(!interpreter.slot(started.slot.unwrap()).unwrap().live());
        }
    }
    Ok(())
}
