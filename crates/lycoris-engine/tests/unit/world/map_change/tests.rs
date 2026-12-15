#[test]
fn state_five_refuses_only_a_live_scheduled_departure() -> std::io::Result<()> {
    use super::*;
    struct NoAssets;
    impl crate::world::EventAssets for NoAssets {}

    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.map.displayed = Some(1);
    world.persons.initialized = true;
    world.map.transition = Some(crate::world::MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 2,
        started_tick: 0,
        fade_frames: 0,
        state: 5,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let person = world.persons.get_mut(6).unwrap();
    person.map = 2;
    person.schedule_executing = true;
    // A scheduled person without an actor has no departure effect.
    // The first state-5 pass may continue into later states, so restore it
    // before testing the activated branch.
    let _ = process(&mut world, &mut NoAssets);
    assert!(world.accuracy_fault.is_none());
    world.map.transition.as_mut().unwrap().state = 5;
    world.actors.create(6, 0, None, 0)?;
    let error = process(&mut world, &mut NoAssets).unwrap_err();
    assert!(error.to_string().contains("FL04"), "{error}");
    assert_eq!(world.map.transition.unwrap().state, 5);
    Ok(())
}

use super::*;
use crate::{
    actors::ActorId,
    background::{BackgroundSlot, BackgroundSlots},
    placement::{AttachedTransform, Attachment},
    world::{MapTransition, PlaybackPolicy},
};
use lycoris_core::GameBuild;

struct NoAssets;
impl crate::world::EventAssets for NoAssets {
    // These lifecycle fixtures contain no raw/header or SAF map source.
    crate::world::background_global::empty_controller_fixture!();
}

#[test]
fn setting_map_restores_an_event_faded_background_colour_rate() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 11 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 11,
            disk: None,
        }),
    }));
    world
        .map
        .auto_rate
        .play_colour_rate(0x0e, 0, 0.0, None, [0.0; 3]);
    setting_map(&mut world, &mut NoAssets, 0)?;
    assert_eq!(world.map.auto_rate.colour_rate(0), [1.0; 3]);
    Ok(())
}

#[test]
fn placed_map_remains_the_person_destination_for_time_resync() -> io::Result<()> {
    struct Assets;
    impl crate::world::EventAssets for Assets {
        crate::world::background_global::empty_controller_fixture!();
        fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
            Ok(Some(0))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.persons.initialized = true;
    world.policy.current_character = 7;
    world.persons.get_mut(7).unwrap().map = 11;
    world.persons.get_mut(7).unwrap().flags[2] |= 16;
    world.actors.create(7, 0, None, 0)?;
    world.map.displayed = Some(11);
    world.entry_context.set_map(11);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
        let map = match index {
            0 => 11,
            1 => 23,
            _ => 0,
        };
        BackgroundSlot {
            map,
            status: if index == 0 {
                0x40
            } else if index == 1 {
                4
            } else {
                0
            },
            flags: 0,
            resource: (index < 2).then_some(crate::world::MapResource {
                serial: index as u64 + 1,
                map: u32::from(map),
                disk: None,
            }),
        }
    }));
    assert_eq!(change_map(&mut world, 1, 0x11), ChangeMapResult::Started);
    for _ in 0..16 {
        process(&mut world, &mut Assets)?;
    }
    assert!(world.map.transition.is_none());
    assert_eq!(world.map.displayed, Some(23));
    assert_eq!(world.persons.get(7).unwrap().map, 23);
    assert_eq!(world.persons.get(7).unwrap().flags[2] & 16, 0);
    assert_eq!(world.persons.map_requests, vec![(7, 3)]);
    let destination = world.map.slots.slots()[0].resource;

    world.map.time_transition = Some(crate::world::clock::TimeTransition {
        mode: 1,
        target_hour: 7,
        target_minute: 0,
        step: 4,
        sub_state: 4,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.run_time_transition_scripts(&mut interpreter, &mut Assets)?;
    assert_eq!(world.map.slots.slots()[1].resource, destination);
    assert_eq!(world.map.slots.slots()[1].map, 23);
    assert_eq!(world.map.slots.slots()[0].map, 0);
    Ok(())
}

#[test]
fn model_fast_map_save_restore_and_checkpoint() -> io::Result<()> {
    for previous in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.model_resources.set_fast(previous);
        world.map.transition = Some(MapTransition {
            from_slot: 0,
            to_slot: 0,
            map: 1,
            started_tick: 0,
            fade_frames: 0,
            state: 4,
            flags: 0,
            script_file_wait_remaining: 0,
            saved_model_fast: false,
        });
        process(&mut world, &mut NoAssets)?;
        assert!(world.model_resources.fast());
        assert_eq!(world.map.transition.unwrap().saved_model_fast, previous);
        let checkpoint = crate::checkpoint::WorldState::capture(&world);
        let digest = world.seeded_digest("fast-map".into());
        world.map.transition.as_mut().unwrap().saved_model_fast = !previous;
        assert_ne!(world.seeded_digest("fast-map".into()), digest);
        checkpoint.restore(&mut world)?;
        assert_eq!(world.seeded_digest("fast-map".into()), digest);
        world.map.transition.as_mut().unwrap().state = 8;
        world.map_script_running = true;
        process(&mut world, &mut NoAssets)?;
        assert!(world.model_resources.fast());
        assert_eq!(world.map.transition.unwrap().state, 8);
        world.map_script_running = false;
        process(&mut world, &mut NoAssets)?;
        assert_eq!(world.model_resources.fast(), previous);
        assert_eq!(world.map.transition.unwrap().state, 9);
    }
    Ok(())
}

fn actor(world: &mut World, number: u32, packed: u32) -> ActorId {
    match world.actors.create(number, packed, None, 0) {
        Ok(crate::actors::CreateOutcome::Created(id)) => id,
        other => panic!("creation failed: {other:?}"),
    }
}

#[test]
fn state_three_purges_four_per_run_and_preserves_exact_exemptions() {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let jack = actor(&mut world, 1, 0);
    let low_variant = actor(&mut world, 9, 1);
    let low_plain = actor(&mut world, 8, 0);
    let mut victims = Vec::new();
    for number in 2000..2005 {
        victims.push(actor(&mut world, number, 0));
    }
    let sack = actor(&mut world, 2074, 0);
    let sword = actor(&mut world, 3186, 0);
    if let Some(entry) = world.actors.get_mut(sack) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent: jack,
            bone: [0; 16],
            transform: AttachedTransform::default(),
        });
    }
    if let Some(entry) = world.actors.get_mut(sword) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent: sack,
            bone: [0; 16],
            transform: AttachedTransform::default(),
        });
    }
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 3,
        flags: 2,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert!(world.actors.get(low_plain).is_some());
    assert!(world.actors.get(low_variant).is_none());
    assert!(world.actors.get(sack).is_some());
    assert!(world.actors.get(sword).is_some());
    assert_eq!(
        victims
            .iter()
            .filter(|id| world.actors.get(**id).is_none())
            .count(),
        3
    );
    assert_eq!(world.map.transition.map(|value| value.state), Some(3));
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert!(victims.iter().all(|id| world.actors.get(*id).is_none()));
    assert_ne!(world.map.transition.map(|value| value.state), Some(3));
}

/// A run that deletes exactly its budget of four cannot tell that none are
/// left, so the state holds for one more run.
#[test]
fn state_three_holds_one_run_after_spending_its_whole_budget() {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let victims: Vec<_> = (2000..2004)
        .map(|number| actor(&mut world, number, 0))
        .collect();
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 3,
        flags: 2,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert!(victims.iter().all(|id| world.actors.get(*id).is_none()));
    assert_eq!(world.map.transition.map(|value| value.state), Some(3));
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert_eq!(world.map.transition.map(|value| value.state), Some(4));
}

fn map_initializer_world() -> io::Result<World> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "native map initializer flags".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    for flag in [
        266, 267, 268, 269, 270, 275, 921, 4696, 99, 220, 271, 276, 922, 4697,
    ] {
        seed.ready_mut()
            .unwrap()
            .state
            .set_config_event_flag(flag, true);
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 241 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 241,
            disk: None,
        }),
    }));
    Ok(world)
}

fn completed_map_initializer() -> MapTransition {
    MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 241,
        started_tick: 0,
        fade_frames: 0,
        state: 8,
        flags: 0x7f,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    }
}

#[test]
fn state_four_holds_the_persons_with_flag_562_once_the_slot_has_loaded() -> io::Result<()> {
    use crate::{interpreter::Interpreter, rng::EngineRandom};
    let mut world = map_initializer_world()?;
    world.map.transition = Some(MapTransition {
        state: 4,
        ..completed_map_initializer()
    });
    let mut interpreter = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(19),
    );
    assert!(!interpreter.flags.get(562));
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(
        world.map.transition.map(|transition| transition.state),
        Some(5)
    );
    assert!(interpreter.flags.get(562));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(562));
    Ok(())
}

#[test]
fn scripted_primary_load_retires_old_scripts_before_reusing_their_numbers() -> io::Result<()> {
    use crate::{interpreter::Interpreter, rng::EngineRandom, world::WorldHost};
    use std::sync::Arc;

    fn program(words: &[u32]) -> Arc<[u8]> {
        std::iter::once(0x0144_5645u32)
            .chain(words.iter().copied())
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into()
    }

    let mut world = map_initializer_world()?;
    world.field_active = true;
    let mut scripts = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(19),
    );
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    };
    // Duplicate class one: a live script of the same mode and number blocks
    // the incoming map's initializer. The cleanup marker clears flag 22.
    let old = program(&[2, 9, 0x0102, 0x00ff_fffe, 0xf000_00f0, 0x0110, 22, 0, 1, 5]);
    scripts.flags.set(22, true);
    for number in [17, 18] {
        let started = scripts.set_prepared_script_number(
            &mut host,
            old.clone(),
            MAP_SCRIPT_MODE,
            number,
            0,
            0,
            0.0,
        )?;
        assert!(started.slot.is_some());
    }

    // Dispatch actual load instructions. Reusing the primary, preloading a
    // secondary and refusing an invalid map must all leave the scripts live.
    let current = u32::from(host.world.map.slots.slots()[0].map);
    let event = program(&[
        0,
        0,
        0x0140,
        current,
        0x0001_0140,
        12,
        0x0140,
        9999,
        0x0140,
        13,
        0,
    ]);
    let caller = scripts
        .set_prepared_script_number(&mut host, event, 1, 7, 0, 0, 0.0)?
        .slot
        .unwrap();
    for _ in 0..3 {
        scripts.step_process(&mut host, caller)?;
        assert!(scripts.flags.get(22));
        assert!(scripts.script_running(MAP_SCRIPT_MODE, 17));
        assert!(scripts.script_running(MAP_SCRIPT_MODE, 18));
    }
    scripts.step_process(&mut host, caller)?;
    assert_eq!(host.world.map.slots.slots()[0].map, 13);
    assert!(!scripts.flags.get(22));
    assert!(!scripts.script_running(MAP_SCRIPT_MODE, 17));
    assert!(!scripts.script_running(MAP_SCRIPT_MODE, 18));
    assert!(scripts.script_running(1, 7));
    let incoming = scripts.set_prepared_script_number(
        &mut host,
        program(&[2, 0, 0]),
        MAP_SCRIPT_MODE,
        17,
        0,
        0,
        0.0,
    )?;
    assert!(incoming.slot.is_some() && !incoming.duplicate_refused);
    Ok(())
}

#[test]
fn state_one_stops_a_running_mode_three_script_298() -> io::Result<()> {
    use crate::{interpreter::Interpreter, rng::EngineRandom};
    let mut world = map_initializer_world()?;
    world.map.transition = Some(MapTransition {
        state: 1,
        ..completed_map_initializer()
    });
    let mut interpreter = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(19),
    );
    let started = interpreter.set_prepared_script_number(
        &mut crate::world::WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        [0x0144_5645u32, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        MAP_SCRIPT_MODE,
        298,
        0,
        0,
        0.0,
    )?;
    assert!(started.slot.is_some());
    assert!(interpreter.script_running(MAP_SCRIPT_MODE, 298));
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert!(!interpreter.script_running(MAP_SCRIPT_MODE, 298));
    Ok(())
}

#[test]
fn state_eight_clears_map_init_flags_after_script_completion_and_replays_checkpoint()
-> io::Result<()> {
    use crate::{checkpoint::SessionCheckpoint, interpreter::Interpreter, rng::EngineRandom};
    let mut world = map_initializer_world()?;
    world.map.transition = Some(completed_map_initializer());
    world.model_resources.set_fast(true);
    let mut interpreter = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(19),
    );
    // A live mode3/script0 survives the checkpoint. Its End is consumed by
    // the next real script Run before Background derives the running latch.
    let started = interpreter.set_prepared_script_number(
        &mut crate::world::WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        [0x0144_5645u32, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        MAP_SCRIPT_MODE,
        MAP_SCRIPT_NUMBER,
        0,
        0,
        0.0,
    )?;
    assert!(!started.failed);
    assert!(started.slot.is_some());
    world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
    assert!(world.map_script_running);
    let random = interpreter.random.state();
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.map.transition.unwrap().state, 8);
    assert!(world.model_resources.fast());
    assert!(world.field_transition_flags.is_empty());
    for flag in MAP_INIT_SCRIPT_FLAGS {
        assert!(interpreter.flags.get(flag));
        assert!(world.session_seed.as_ref().unwrap().state.flags.get(flag));
    }
    let checkpoint = SessionCheckpoint::capture(
        lycoris_core::SessionGeneration(1),
        &interpreter,
        &world,
        "map initializer completion",
    );
    let complete = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<_> {
        let report = interpreter.run(&mut crate::world::WorldHost {
            world,
            assets: &mut NoAssets,
        })?;
        assert_eq!(report.commands, 1);
        world.set_tick(interpreter.tick());
        world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
        assert!(!world.map_script_running);
        process_with_scripts(world, &mut NoAssets, Some(&mut *interpreter))?;
        assert_eq!(world.map.transition.unwrap().state, 9);
        assert!(!world.model_resources.fast());
        assert!(world.field_transition_flags.is_empty());
        for flag in MAP_INIT_SCRIPT_FLAGS {
            assert!(!interpreter.flags.get(flag), "live flag {flag}");
            let seed = world.session_seed.as_ref().unwrap();
            assert!(!seed.state.flags.get(flag), "persistent flag {flag}");
            assert!(!seed.state.config.flags().get(flag));
        }
        for flag in [99, 220, 271, 276, 922, 4697] {
            assert!(interpreter.flags.get(flag), "unrelated flag {flag}");
        }
        Ok((
            world.seeded_digest("map initializer completion".into()),
            interpreter.flags.clone(),
            interpreter.random.state(),
        ))
    };
    let future = complete(&mut world, &mut interpreter)?;
    assert_eq!(
        future.2, random,
        "native flag writes consume no random draws"
    );
    checkpoint.restore(&mut interpreter, &mut world)?;
    assert!(
        !world.map_script_running,
        "restore clears the per-Run latch"
    );
    world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
    assert!(world.map_script_running);
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.map.transition.unwrap().state, 8);
    assert!(world.model_resources.fast());
    for flag in MAP_INIT_SCRIPT_FLAGS {
        assert!(interpreter.flags.get(flag));
    }
    assert_eq!(complete(&mut world, &mut interpreter)?, future);
    Ok(())
}

#[test]
fn completed_battle_map_allows_authored_field_fade_in_and_checkpoint_replay() -> io::Result<()> {
    use crate::{checkpoint::SessionCheckpoint, interpreter::Interpreter, rng::EngineRandom};
    use std::sync::Arc;
    struct FieldInitializer;
    impl crate::world::EventAssets for FieldInitializer {
        fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!((map, script), (163, 0));
            // Map 163's script 0, bytes 0x294..0x2AC: when flag 270 is 1,
            // skip command 0x67, otherwise fade in from the current fade's
            // RGB to transparent over ten Runs. The excerpt keeps the disc's
            // condition and displacement words.
            Ok(Some(
                [
                    0x0144_5645u32,
                    0,
                    0,
                    0x8000_0302,
                    0x0100_0002,
                    270,
                    1,
                    0x8000_0167,
                    0xf010_000a,
                    0,
                ]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
            ))
        }
    }
    for complete_battle_map in [false, true] {
        let mut world = map_initializer_world()?;
        world.map.transition = Some(completed_map_initializer());
        world.model_resources.set_fast(true);
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .set_config_event_flag(220, false);
        world
            .fade
            .replace(0, ColorFade::new(0, 0x8000_0000, 1.0, 1, 0)?)?;
        world.run_fade(1.0)?;
        world.run_fade(1.0)?;
        assert_eq!(world.fade.get(0).unwrap().working(), 3);
        let mut interpreter = Interpreter::new(
            world.session_seed.as_ref().unwrap().state.flags.clone(),
            EngineRandom::from_seed(23),
        );
        interpreter.context.build = GameBuild::Usa;
        let checkpoint = SessionCheckpoint::capture(
            lycoris_core::SessionGeneration(1),
            &interpreter,
            &world,
            "battle to visible field",
        );
        let advance = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<_> {
            if complete_battle_map {
                process_with_scripts(world, &mut NoAssets, Some(&mut *interpreter))?;
            }
            // Admit the returning field's attached source for the actual
            // mode3 address lookup. This fixture isolates the prior map's
            // completion edge and the original field initializer's fade law.
            world.map.slots =
                BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                    map: if index == 0 { 163 } else { 0 },
                    status: if index == 0 { 0x40 } else { 0 },
                    flags: 0,
                    resource: (index == 0).then_some(crate::world::MapResource {
                        serial: 2,
                        map: 163,
                        disk: None,
                    }),
                }));
            world.map.displayed = Some(163);
            let previous_fades = interpreter.opcode_counts()[0x67];
            let mut assets = FieldInitializer;
            let mut host = crate::world::WorldHost {
                world,
                assets: &mut assets,
            };
            let started = interpreter.set_script_number(&mut host, 3, 0, 0, 0, 0.0)?;
            assert!(!started.failed);
            let report = interpreter.run(&mut host)?;
            let world = host.world;
            world.set_tick(interpreter.tick());
            assert!(world.accuracy_fault.is_none());
            assert_eq!(
                interpreter.opcode_counts()[0x67] - previous_fades,
                u64::from(complete_battle_map)
            );
            for _ in 0..11 {
                world.run_fade(1.0)?;
            }
            assert_eq!(
                world.fade.get(0).unwrap().working(),
                if complete_battle_map { 0 } else { 3 }
            );
            assert_eq!(world.fade_colors[0].is_none(), complete_battle_map);
            Ok((
                report.commands,
                world.fade_colors,
                world.seeded_digest("battle to visible field".into()),
                interpreter.flags.clone(),
                interpreter.random.state(),
            ))
        };
        let future = advance(&mut world, &mut interpreter)?;
        checkpoint.restore(&mut interpreter, &mut world)?;
        assert_eq!(advance(&mut world, &mut interpreter)?, future);
    }
    Ok(())
}

#[test]
fn only_attached_primary_teardown_retires_scene_owners() -> std::io::Result<()> {
    use crate::{
        background::{BackgroundSlot, BackgroundSlots},
        placement::{AttachedTransform, Attachment},
        world::MapResource,
    };
    let mut world = World::new(lycoris_core::GameBuild::Debug, Default::default());
    let mut slots = world.map.slots.slots().clone();
    for (index, slot) in slots.iter_mut().take(2).enumerate() {
        let map = index as u32 + 1;
        *slot = BackgroundSlot {
            map: map as u16,
            status: 0x40,
            flags: 0,
            resource: Some(MapResource {
                map,
                serial: map.into(),
                disk: None,
            }),
        };
    }
    world.map.slots = BackgroundSlots::from_slots(slots);
    world.map.displayed = Some(1);
    world.map.environment.lights.push(2, 2);
    world.map.environment_colour = Some(0x123456);
    world.map.animation.setting_map();
    world
        .talk_resources
        .attach_ready(3, 0, vec![1, 2, 3].into())
        .unwrap();
    world.actors.create(7, 0, None, 0)?;
    let id = world.actors.find(7, 0).unwrap();
    let mut transform = AttachedTransform::default();
    transform.local.position.x = 3.;
    transform.world.position.x = 90.;
    let actor = world.actors.get_mut(id).unwrap();
    actor.placement = transform.world;
    actor.attachment = Some(Attachment::BackgroundRoot {
        name: [1; 16],
        transform,
    });
    world.delete_background_data(1)?;
    assert!(world.map.environment.lights.enabled());
    assert!(world.talk_resources.slot(3).is_some());
    assert!(world.actors.get(id).unwrap().attachment.is_some());
    world.delete_background_data(0)?;
    assert!(!world.map.environment.lights.enabled());
    assert_eq!(world.map.displayed, Some(1));
    assert_eq!(world.map.data_map(), None);
    assert_eq!(world.map.environment_colour, Some(0));
    assert!(!world.map.animation.settled);
    assert!(world.talk_resources.slot(3).is_none());
    let actor = world.actors.get(id).unwrap();
    assert!(actor.attachment.is_none());
    assert_eq!(actor.placement.position.x, 3.);
    Ok(())
}

#[test]
fn purge_observes_children_detached_ahead_of_the_cursor_only() -> io::Result<()> {
    for parent_first in [true, false] {
        let mut world = World::new(GameBuild::Debug, Default::default());
        let mut scripts = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        );
        let base = actor(&mut world, 9, 0x10000000);
        let a = actor(&mut world, 1001, 0);
        let b = actor(&mut world, 1002, 0);
        let (parent, child) = if parent_first { (a, b) } else { (b, a) };
        world.actors.set_attachment_native(
            child,
            Some(Attachment::CharacterBone {
                parent,
                bone: [0; 16],
                transform: Default::default(),
            }),
        )?;
        world.map.transition = Some(MapTransition {
            from_slot: 0,
            to_slot: 0,
            map: 1,
            started_tick: 0,
            fade_frames: 0,
            state: 3,
            flags: 2,
            script_file_wait_remaining: 0,
            saved_model_fast: false,
        });
        process_with_scripts(&mut world, &mut NoAssets, Some(&mut scripts))?;
        assert_eq!(world.map.transition.unwrap().state, 4);
        assert!(world.actors.get(base).is_some());
        assert!(world.actors.get(parent).is_none());
        assert_eq!(world.actors.get(child).is_none(), parent_first);
    }
    Ok(())
}
