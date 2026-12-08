use super::*;
use crate::{
    checkpoint::WorldState,
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::{Interpreter, ScriptHost, ScriptSlot},
    rng::EngineRandom,
};

fn setup() -> (World, Interpreter) {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "P06 native branch fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )
    .unwrap();
    world.install_session_seed(seed.ready().unwrap().clone());
    world.persons.initialized = true;
    world.map.displayed = Some(101);
    (
        world,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
    )
}
fn evd(commands: &[u32]) -> Arc<[u8]> {
    [0x01445645, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}
fn header(opcode: u8, words: u8, arg: u8, more: bool) -> u32 {
    u32::from(opcode) | (u32::from(words) << 8) | (u32::from(arg) << 16) | (u32::from(more) << 31)
}
fn admit(world: &mut World, number: u16, priority: u8, map: u16) {
    let p = world.persons.get_mut(number).unwrap();
    p.map = map;
    p.priority = priority;
    p.model = 1;
    p.schedule = Some(ScriptSlot::empty(48));
}
#[test]
fn opcode41_admits_in_priority_then_number_order_before_next_command() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    for (n, p, m) in [
        (9, 5, 101),
        (6, 0, 101),
        (4, 5, 101),
        (3, 6, 101),
        (8, 4, 102),
    ] {
        admit(&mut world, n, p, m);
    }
    // Same function run: 0x41 places the persons, then 0x21 deletes person 9. Placing
    // them later in the Actors phase would miss this delete and leave person 9 alive.
    let payload = evd(&[
        header(0x41, 0, 0, true),
        header(0x21, 2, 1, false),
        9,
        1,
        header(0, 0, 0, false),
    ]);
    interpreter.set_prepared_script_number(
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
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(world.actors.find(4, 0).unwrap().index, 0);
    assert_eq!(world.actors.find(6, 0).unwrap().index, 2);
    assert!(world.actors.find(9, 0).is_none());
    assert!(world.actors.find(3, 0).is_none());
    assert!(world.actors.find(8, 0).is_none());
    assert!(world.persons.map_requests.is_empty());
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|d| d.message.contains("FL06"))
    );
    Ok(())
}
#[test]
fn state5_departure_uses_swapped_map_and_preserves_destination_and_reload() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    for n in [4, 6] {
        admit(&mut world, n, 0, 101);
    }
    world.all_person_map_membership(&mut NoAssets, &mut interpreter, 1, false)?;
    world.persons.get_mut(6).unwrap().map = 102;
    let mut slots = world.map.slots.slots().clone();
    slots[0].map = 102;
    world.map.slots = BackgroundSlots::from_slots(slots);
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 102,
        started_tick: 0,
        fade_frames: 0,
        state: 5,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let saved = WorldState::capture(&world);
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.map.transition.unwrap().state, 6);
    assert_eq!(world.map.displayed, Some(101));
    assert!(world.actors.find(4, 0).is_none());
    assert!(world.actors.find(6, 0).is_some());
    assert!(world.persons.get(4).unwrap().schedule.is_some());
    saved.restore(&mut world)?;
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert!(world.actors.find(4, 0).is_none());
    // Same-map reload must not delete the already resident destination person.
    world.map.transition.as_mut().unwrap().state = 5;
    let id = world.actors.find(6, 0);
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.actors.find(6, 0), id);
    Ok(())
}
#[test]
fn reaction_latch_survives_restore_before_next_clock_phase() -> io::Result<()> {
    let (mut world, _) = setup();
    world.field_active = true;
    world.talk_action_running = true;
    world.map.world_clock.enabled = true;
    world.map.world_clock.set_running(0, true);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("p06".into());
    world.talk_action_running = false;
    assert_ne!(world.seeded_digest("p06".into()), digest);
    saved.restore(&mut world)?;
    world.advance_world_clock_gated(1.0, &EventFlags::from_words([0; 256]));
    assert_eq!(world.map.world_clock.counter(0), 0);
    assert!(world.accuracy_fault.is_none());
    world.talk_action_running = false;
    world.advance_world_clock_gated(1.0, &EventFlags::from_words([0; 256]));
    assert!(world.map.world_clock.counter(0) > 0);
    Ok(())
}

#[test]
fn selector15_16_first_nonzero_store_into_unset_byte_adds_one() {
    // Character parameters 15/16: an authored kick counter's first +1 lands
    // on 2, so its >=3 battle branch is reached on the second kick.
    let (mut world, _) = setup();
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    };
    for code in [15, 16] {
        let mut stored = Vec::new();
        for request in [0, 1, 3, 300, u32::MAX] {
            assert_eq!(host.character_parameter(6, 0, code, Some(request)), Some(0));
            stored.push(host.character_parameter(6, 0, code, None).unwrap());
        }
        assert_eq!(stored, [0, 2, 3, 255, 255], "code {code}");
        host.character_parameter(6, 0, code, Some(0));
        host.character_parameter(6, 0, code, Some(u32::MAX));
        assert_eq!(host.character_parameter(6, 0, code, None), Some(0));
    }
}

#[test]
fn field_initializer_gate_preserves_authored_clear_and_normal_completion() -> io::Result<()> {
    for map in [101, 222] {
        for saved_fast in [false, true] {
            for authored_clear in [false, true] {
                let (mut world, mut interpreter) = setup();
                world.policy.loading_wait_runs = 0;
                world.model_resources.set_fast(saved_fast);
                world
                    .session_seed
                    .as_mut()
                    .unwrap()
                    .state
                    .set_config_event_flag(562, true);
                interpreter.flags.set(562, true);
                map_change::resume_field_initializer(&mut world, map);
                WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                }
                .flush_script_side_effects(&mut interpreter)?;
                assert!(interpreter.flags.get(99));
                assert!(world.session_seed.as_ref().unwrap().state.flags.get(99));
                assert!(world.model_resources.fast());
                assert_eq!(world.map.transition.unwrap().saved_model_fast, saved_fast);
                let checkpoint = WorldState::capture(&world);
                // An actual synchronous land-style prologue must end while
                // the shared initializer owns flag99, for any map number.
                let mut land = evd(&[0x80010205, 99, 1, 0x0000000f, 0]).to_vec();
                land[4] = 3;
                let rejected = interpreter.set_prepared_script_number(
                    &mut WorldHost {
                        world: &mut world,
                        assets: &mut NoAssets,
                    },
                    land.clone().into(),
                    3,
                    173,
                    1,
                    0,
                    0.0,
                )?;
                assert!(rejected.completed_during_install);
                let initializer = if authored_clear {
                    evd(&[0x0000000f, 0x80000110, 99, 0])
                } else {
                    evd(&[0x0000000f, 0])
                };
                interpreter.set_prepared_script_number(
                    &mut WorldHost {
                        world: &mut world,
                        assets: &mut NoAssets,
                    },
                    initializer,
                    3,
                    0,
                    0,
                    0,
                    0.0,
                )?;
                world.map_script_running = interpreter.script_running(3, 0);
                map_change::process_with_scripts(
                    &mut world,
                    &mut NoAssets,
                    Some(&mut interpreter),
                )?;
                assert_eq!(world.map.transition.unwrap().state, 8);
                // First Run's NOP yields; second Run clears (when authored)
                // and ends. No arbitrary delay or synthetic script completion.
                interpreter.run(&mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                })?;
                interpreter.run(&mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                })?;
                assert!(!interpreter.script_running(3, 0));
                assert_eq!(interpreter.flags.get(99), !authored_clear);
                world.sync_session_seed(&interpreter.flags, interpreter.values.global);
                world.map_script_running = false;
                map_change::process_with_scripts(
                    &mut world,
                    &mut NoAssets,
                    Some(&mut interpreter),
                )?;
                assert_eq!(world.map.transition.unwrap().state, 9);
                assert_eq!(world.model_resources.fast(), saved_fast);
                assert_eq!(
                    interpreter.flags.get(99),
                    !authored_clear,
                    "state8 must not reassert an authored clear"
                );
                map_change::process_with_scripts(
                    &mut world,
                    &mut NoAssets,
                    Some(&mut interpreter),
                )?;
                assert!(!interpreter.flags.get(562));
                map_change::process_with_scripts(
                    &mut world,
                    &mut NoAssets,
                    Some(&mut interpreter),
                )?;
                assert!(world.map.transition.is_none());
                assert!(!interpreter.flags.get(99));
                assert!(!world.session_seed.as_ref().unwrap().state.flags.get(99));
                let admitted = interpreter.set_prepared_script_number(
                    &mut WorldHost {
                        world: &mut world,
                        assets: &mut NoAssets,
                    },
                    land.into(),
                    3,
                    173,
                    1,
                    0,
                    0.0,
                )?;
                assert!(admitted.slot.is_some());
                checkpoint.restore(&mut world)?;
                assert!(world.model_resources.fast());
                assert_eq!(world.map.transition.unwrap().state, 8);
                assert_eq!(world.map.transition.unwrap().saved_model_fast, saved_fast);
                assert!(world.session_seed.as_ref().unwrap().state.flags.get(99));
            }
        }
    }
    Ok(())
}
