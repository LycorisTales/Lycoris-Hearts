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
fn selector17_matches_raw_compare_and_both_native_gates() {
    for gate in [false, true] {
        for attribute in [false, true] {
            for old in [0, 2, 255] {
                for value in [0, 2, 255, 256, u32::MAX, u32::MAX - 254] {
                    for companion in [0, 1, 7] {
                        let (mut world, _) = setup();
                        let p = world.persons.get_mut(6).unwrap();
                        p.flags[2] = if gate { 64 } else { 0 };
                        p.attributes = 3 | if attribute { 64 } else { 0 };
                        let bytes = world
                            .session_seed
                            .as_mut()
                            .unwrap()
                            .state
                            .people
                            .get_mut(6)
                            .unwrap()
                            .prefix_mut();
                        bytes[0x7c] = companion;
                        bytes[0x7d] = 7;
                        bytes[0x7e] = old;
                        let saved = WorldState::capture(&world);
                        let result = WorldHost {
                            world: &mut world,
                            assets: &mut NoAssets,
                        }
                        .character_parameter(6, 9, 17, Some(value));
                        assert_eq!(result, Some(0));
                        assert!(world.accuracy_fault.is_none());
                        let changed = u32::from(old) != value;
                        let normalize = gate && changed && !attribute;
                        let bytes = world
                            .session_seed
                            .as_ref()
                            .unwrap()
                            .state
                            .people
                            .get(6)
                            .unwrap()
                            .prefix();
                        assert_eq!(
                            bytes[0x7c],
                            if normalize && companion != 0 {
                                1
                            } else {
                                companion
                            }
                        );
                        assert_eq!(bytes[0x7d], if normalize { 1 } else { 7 });
                        assert_eq!(
                            bytes[0x7e],
                            if (value as i32) < 256 {
                                value as u8
                            } else {
                                255
                            }
                        );
                        assert_eq!(
                            world.persons.get(6).unwrap().attributes,
                            3 | if attribute && !(gate && changed) {
                                64
                            } else {
                                0
                            }
                        );
                        saved.restore(&mut world).unwrap();
                        assert_eq!(
                            world
                                .session_seed
                                .as_ref()
                                .unwrap()
                                .state
                                .people
                                .get(6)
                                .unwrap()
                                .prefix()[0x7e],
                            old
                        );
                    }
                }
            }
        }
    }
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
    // Same FuncRun: admit, then delete the newly admitted person 9. Deferred
    // Actors-phase admission would miss this delete and leave person 9 alive.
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
fn opcode41_absent_manager_is_noop_and_admission_does_not_finish_loading() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    admit(&mut world, 6, 5, 101);
    world.persons.initialized = false;
    world.all_person_map_membership(&mut NoAssets, &mut interpreter, 1, true)?;
    assert!(world.actors.find(6, 0).is_none());
    world.persons.initialized = true;
    world.policy.loading_wait_runs = 3;
    world.all_person_map_membership(&mut NoAssets, &mut interpreter, 1, true)?;
    assert_eq!(world.persons.get(6).unwrap().phase, 1);
    world.run_person_actor_entry(&mut NoAssets, &mut interpreter, 6)?;
    assert_eq!(world.persons.get(6).unwrap().phase, 1);
    let saved = WorldState::capture(&world);
    let id = world.actors.find(6, 0);
    world.all_person_map_membership(&mut NoAssets, &mut interpreter, 1, true)?;
    assert_eq!(world.actors.find(6, 0), id);
    saved.restore(&mut world)?;
    assert_eq!(world.persons.get(6).unwrap().phase, 1);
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
fn attachment_words_resolve_common_default_without_actor_and_restore() -> io::Result<()> {
    let (mut world, _) = setup();
    world.policy.current_character = 6;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_current_character(6);
    world.persons.get_mut(6).unwrap().includes = [0x070a0bb9, 0];
    assert_eq!(
        world.person_attachment_reference(9970, 9900),
        Some((3001, 10))
    );
    assert_eq!(world.person_attachment_reference(9971, 6), Some((0, 0)));
    assert_eq!(world.person_attachment_reference(9970, 400), Some((0, 0)));
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("p06".into());
    world.persons.get_mut(6).unwrap().includes[0] = 0;
    assert_ne!(world.seeded_digest("p06".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.person_attachment_reference(9970, 6), Some((3001, 10)));
    assert_eq!(world.seeded_digest("p06".into()), digest);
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
fn attachment_condition_uses_caller_defaults_and_actor_operand_resolves_same_word() -> io::Result<()>
{
    use crate::{condition::BaseResult, interpreter::ConditionSlots};
    let (mut world, mut interpreter) = setup();
    world.persons.get_mut(6).unwrap().includes = [0x070a0bb9, 0];
    world.actors.create(3001, 10, None, 0)?;
    let id = world.actors.find(3001, 10).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut caller = ScriptSlot::empty(0);
    caller.defaults.character = 6;
    world.slot_defaults = (7, 0);
    let slots = [caller];
    let view = ConditionSlots::new(&slots, 0);
    let result = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    }
    .condition_base(0x0e, 9970, 0, &view);
    assert_eq!(result, Some(BaseResult::returned(true)));
    let result = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    }
    .condition_base(0x0e, 9971, 0, &view);
    assert_eq!(result, Some(BaseResult::returned(false)));
    // Actual actor-command decoder must resolve the same ID/variant.
    let payload = evd(&[header(0x21, 2, 1, false), 9970, 1, header(0, 0, 0, false)]);
    interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        payload,
        1,
        8,
        6,
        0,
        0.0,
    )?;
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    })?;
    assert!(world.actors.find(3001, 10).is_none());
    // Native include record survives a plain actor deletion.
    assert_eq!(world.person_attachment_reference(9970, 6), Some((3001, 10)));
    Ok(())
}
#[test]
fn departure_retires_owned_script_before_state6() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    admit(&mut world, 6, 0, 101);
    world.all_person_map_membership(&mut NoAssets, &mut interpreter, 1, false)?;
    let payload = evd(&[
        header(0x0f, 0, 0, false),
        header(0x0f, 0, 0, false),
        header(0, 0, 0, false),
    ]);
    let outcome = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        payload,
        1,
        9,
        6,
        0,
        0.0,
    )?;
    let slot = outcome.slot.unwrap();
    assert!(interpreter.slots()[slot].live());
    world.persons.get_mut(6).unwrap().flags[2] |= 2;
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
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert!(!interpreter.slots()[slot].live());
    assert!(world.actors.find(6, 0).is_none());
    assert_eq!(world.map.transition.unwrap().state, 6);
    Ok(())
}
#[test]
fn real_slot_scan_keeps_reaction_latch_across_flag562_and_completion() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.field_active = true;
    world.actors.create(3001, 0, None, 0)?;
    let payload = evd(&[
        header(0x0f, 0, 0, false),
        header(0x0f, 0, 0, false),
        header(0, 0, 0, false),
    ]);
    let outcome = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        payload,
        13,
        1,
        3001,
        0,
        0.0,
    )?;
    assert!(outcome.slot.is_some());
    world.refresh_person_script_ownership(&interpreter);
    assert!(world.talk_action_running);
    interpreter.stop_script_slot(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        outcome.slot.unwrap(),
    )?;
    interpreter.flags.set(562, true);
    world.refresh_person_script_ownership(&interpreter);
    assert!(world.talk_action_running);
    interpreter.flags.set(562, false);
    world.refresh_person_script_ownership(&interpreter);
    assert!(!world.talk_action_running);
    Ok(())
}

#[test]
fn post_swap_actor_pass_does_not_respawn_outgoing_people_before_setting_map() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    admit(&mut world, 4, 0, 101);
    admit(&mut world, 6, 0, 102);
    world.run_person_map_membership(&mut NoAssets, &mut interpreter, 4, 1)?;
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
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    // State6 leaves state7 for the Actors phase; publication is still outgoing.
    world.map.transition.as_mut().unwrap().state = 7;
    world.run_person_map_membership(&mut NoAssets, &mut interpreter, 4, 3)?;
    world.run_person_map_membership(&mut NoAssets, &mut interpreter, 6, 3)?;
    assert!(world.actors.find(4, 0).is_none());
    assert!(world.actors.find(6, 0).is_some());
    assert_eq!(world.map.displayed, Some(101));
    world.set_tick(10);
    world.run_person_actor_entry(&mut NoAssets, &mut interpreter, 6)?;
    assert_eq!(world.persons.get(6).unwrap().phase, 3);
    world.persons.cohort = 3;
    assert!(crate::person::act_run_due(
        &world.persons,
        6,
        world.person_current_map()
    ));
    assert!(!crate::person::act_run_due(
        &world.persons,
        4,
        world.person_current_map()
    ));
    Ok(())
}
#[test]
fn include_word_without_allocated_variant_resolves_zero() {
    let (mut world, _) = setup();
    world.persons.get_mut(6).unwrap().includes = [0x07000bb9, 0x070b0bb9];
    assert_eq!(world.person_attachment_reference(9970, 6), Some((0, 0)));
    assert_eq!(world.person_attachment_reference(9971, 6), Some((3001, 11)));
}

#[test]
fn authored_command14_selector17_commits_companions_through_interpreter() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.persons.get_mut(6).unwrap().flags[2] = 64;
    let bytes = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(6)
        .unwrap()
        .prefix_mut();
    bytes[0x7c] = 9;
    bytes[0x7d] = 0;
    let payload = evd(&[
        header(0x14, 3, 0, false),
        0xf20,
        (17 << 24) | 6,
        2,
        header(0, 0, 0, false),
    ]);
    interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        payload,
        1,
        12,
        6,
        0,
        0.0,
    )?;
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    })?;
    let bytes = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(6)
        .unwrap()
        .prefix();
    assert_eq!(&bytes[0x7c..=0x7e], &[1, 0, 2]);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn selector15_16_first_nonzero_store_into_unset_byte_adds_one() {
    // USA CharaParaCode_015/016: an authored kick counter's first +1 lands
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
fn native_person_map_getter_keeps_matching_land_script_prologue_alive() -> io::Result<()> {
    for (person_map, current_map, admitted) in [(328, 328, true), (327, 328, false)] {
        let (mut world, mut interpreter) = setup();
        world.persons.get_mut(1).unwrap().map = person_map;
        interpreter.values.set(73, current_map, None);
        // Actual map328/script100 getter + comparison bytes. Header bit0 runs
        // the prologue synchronously; byte3 bit7 substitutes global73 on RHS.
        let mut payload = evd(&[
            0x80000314, 0x00000210, 0x00000001, 0x19000001, 0x80820205, 0x80000001, 0x00000049,
            0x0000000f, 0x00000000,
        ])
        .to_vec();
        payload[4] = 3;
        let outcome = interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            },
            payload.into(),
            3,
            100,
            1,
            0,
            0.0,
        )?;
        assert_eq!(outcome.slot.is_some(), admitted);
        assert_eq!(outcome.completed_during_install, !admitted);
        if admitted {
            assert_eq!(interpreter.values.global[1], 328);
        }
    }
    let (mut world, _) = setup();
    world.persons.get_mut(1).unwrap().map = 328;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        };
        assert_eq!(host.character_parameter(1, 99, 25, None), Some(328));
        assert_eq!(host.character_parameter(1, 0, 25, Some(4)), Some(0));
        assert_eq!(host.character_parameter(305, 0, 25, None), Some(0));
    }
    assert_eq!(world.persons.get(1).unwrap().map, 328);
    world.persons.initialized = false;
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets
        }
        .character_parameter(1, 0, 25, None),
        Some(0)
    );
    Ok(())
}

#[test]
fn field_initializer_gate_preserves_authored_clear_and_native_completion() -> io::Result<()> {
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

#[test]
fn native_change_map_refusal_clears_initializer_flags_but_preserves_transition_flag()
-> io::Result<()> {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    let (mut world, mut interpreter) = setup();
    for flag in map_change::MAP_INIT_SCRIPT_FLAGS {
        interpreter.flags.set(flag, true);
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .set_config_event_flag(flag, true);
    }
    assert_eq!(
        map_change::change_map(&mut world, 1, 0x7f),
        map_change::ChangeMapResult::NoStagedMap
    );
    assert_eq!(
        world.field_transition_flags,
        map_change::MAP_INIT_SCRIPT_FLAGS.map(|flag| (flag, false))
    );
    assert!(world.map.transition.is_none());
    assert!(!interpreter.flags.get(99));
    assert!(!world.session_seed.as_ref().unwrap().state.flags.get(99));
    WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    }
    .flush_script_side_effects(&mut interpreter)?;
    for flag in map_change::MAP_INIT_SCRIPT_FLAGS {
        assert!(!interpreter.flags.get(flag));
        assert!(!world.session_seed.as_ref().unwrap().state.flags.get(flag));
    }
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 1 { 222 } else { 0 },
        status: 0,
        flags: 0,
        resource: (index == 1).then_some(MapResource {
            serial: 1,
            map: 222,
            disk: None,
        }),
    }));
    // Command44 followed immediately by a flag predicate and a marker store.
    // A delayed publication would end at the predicate before marker1234.
    let mut payload = evd(&[
        header(0x44, 0, 0x7f, true),
        0x80810205,
        99,
        1,
        header(0x10, 1, 1, true),
        0x0001_0000 | 1234,
        0,
    ])
    .to_vec();
    payload[4] = 3;
    interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        payload.into(),
        1,
        19,
        0,
        0,
        0.0,
    )?;
    assert!(
        interpreter.flags.get(1234),
        "the very next authored instruction must see ChangeMap's flag99"
    );
    assert!(world.field_transition_flags.is_empty());
    assert!(interpreter.flags.get(99));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(99));
    for flag in map_change::MAP_INIT_SCRIPT_FLAGS {
        interpreter.flags.set(flag, true);
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .set_config_event_flag(flag, true);
    }
    let in_flight = world.map.transition;
    assert_eq!(
        map_change::change_map(&mut world, 1, 0x7f),
        map_change::ChangeMapResult::AlreadyInFlight
    );
    assert_eq!(world.map.transition, in_flight);
    assert_eq!(
        world.field_transition_flags,
        map_change::MAP_INIT_SCRIPT_FLAGS.map(|flag| (flag, false))
    );
    assert!(interpreter.flags.get(99));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(99));
    WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    }
    .flush_script_side_effects(&mut interpreter)?;
    for flag in map_change::MAP_INIT_SCRIPT_FLAGS {
        assert!(!interpreter.flags.get(flag));
        assert!(!world.session_seed.as_ref().unwrap().state.flags.get(flag));
    }
    world.map.transition.as_mut().unwrap().state = 10;
    map_change::process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert!(!interpreter.flags.get(99));
    assert!(world.map.transition.is_none());
    Ok(())
}
