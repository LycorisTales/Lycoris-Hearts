use super::*;
use crate::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World},
};
struct NoAssets;
impl EventAssets for NoAssets {}
// These Step4 state1 fixtures own a resident event800 resource. Other
// transitions keep NoAssets so absent source ownership remains explicit.
struct ResidentClockFile;
impl EventAssets for ResidentClockFile {
    fn script_file_ready(&mut self, file: i32) -> io::Result<Option<bool>> {
        Ok((file == 800).then_some(true))
    }
}
fn setup() -> (World, Interpreter) {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    (
        world,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )
}
fn state(sub_state: u8) -> TimeTransition {
    TimeTransition {
        mode: 3,
        target_hour: 0,
        target_minute: 1,
        step: 4,
        sub_state,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    }
}

fn staged_clock_map(
    accuracy: crate::accuracy::AccuracyPolicy,
    status: u16,
    displayed: Option<u32>,
) -> (World, Interpreter) {
    let (mut world, interpreter) = setup();
    world.policy.accuracy = accuracy;
    world.policy.current_character = 6;
    world.map.displayed = displayed;
    world.map.next_load_serial = 13;
    world.map.slots =
        crate::background::BackgroundSlots::from_slots(std::array::from_fn(|index| {
            let (map, status, serial) = match index {
                0 => (42, status, Some(11)),
                1 => (73, 4, Some(12)),
                _ => (0, 0, None),
            };
            crate::background::BackgroundSlot {
                map,
                status,
                flags: 0,
                resource: serial.map(|serial| crate::world::MapResource {
                    map: u32::from(map),
                    serial,
                    disk: None,
                }),
            }
        }));
    world.entry_context.set_map(19);
    world.entry_context.set_stand(5);
    world
        .entry_context
        .set_saved(Some([91.0, 92.0, 93.0, 1.0]), Some([0.7, 0.8, 0.9, 0.0]));
    world.map.time_transition = Some(state(4));
    (world, interpreter)
}

#[test]
fn same_or_zero_person_map_reuses_raw_resource_and_saves_or_clears_pose() -> io::Result<()> {
    use crate::accuracy::AccuracyPolicy;
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        for (status, displayed) in [(4, None), (0x40, Some(42)), (4, Some(81))] {
            for person_map in [0, 42] {
                for actor_present in [false, true] {
                    let (mut world, mut interpreter) =
                        staged_clock_map(accuracy, status, displayed);
                    world.persons.get_mut(6).unwrap().map = person_map;
                    if actor_present {
                        let crate::actors::CreateOutcome::Created(id) =
                            world.actors.create(6, 0, None, 0)?
                        else {
                            panic!("synthetic hero was not created");
                        };
                        let actor = world.actors.get_mut(id).unwrap();
                        actor.placement.position = crate::placement::Vector3::new(12.0, 23.0, 34.0);
                        actor.placement.posture = crate::placement::Posture {
                            pitch: 0.1,
                            yaw: 0.2,
                            roll: 0.3,
                        };
                    }
                    let resource = world.map.slots.slots()[0].resource;
                    world.take_events();

                    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;

                    assert_eq!(world.map.time_transition.unwrap().sub_state, 5);
                    assert_eq!(world.map.displayed, None);
                    assert_eq!(world.map.slots.slots()[0].map, 0);
                    assert_eq!(world.map.slots.slots()[0].status, 0);
                    assert_eq!(world.map.slots.slots()[0].resource, None);
                    assert_eq!(world.map.slots.slots()[1].map, 42);
                    assert_eq!(
                        world.map.slots.slots()[1].status,
                        if status == 0x40 { 0x2000 } else { 4 }
                    );
                    assert_eq!(world.map.slots.slots()[1].resource, resource);
                    assert_eq!(world.map.next_load_serial, 13);
                    assert_eq!(world.entry_context.map(), 42);
                    assert_eq!(world.entry_context.stand(), 0);
                    assert_eq!(
                        world.entry_context.position,
                        if actor_present {
                            [12.0, 23.0, 34.0, 1.0]
                        } else {
                            [0.0; 4]
                        }
                    );
                    assert_eq!(
                        world.entry_context.rotation,
                        if actor_present {
                            [0.1, 0.2, 0.3, 0.0]
                        } else {
                            [0.0; 4]
                        }
                    );
                    assert!(world.persons.requested_refresh);
                    assert!(!world.take_events().iter().any(|event| matches!(
                        event,
                        crate::world::SessionEvent::MapLoadRequested { .. }
                    )));

                    world.map.time_transition.as_mut().unwrap().sub_state = 7;
                    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
                    assert_eq!(world.map.time_transition.unwrap().sub_state, 8);
                    let transition = world.map.transition.unwrap();
                    assert_eq!(transition.to_slot, 1);
                    assert_eq!(transition.map, 42);
                    assert_eq!(transition.flags, STEP4_CHANGE_MAP_FLAGS);
                    assert_eq!(world.map.slots.slots()[1].resource, resource);
                    assert_eq!(world.map.displayed, None);
                    assert!(world.accuracy_fault.is_none());
                }
            }
        }
    }
    Ok(())
}

#[test]
fn different_person_map_loads_destination_and_preserves_outgoing_entry_pose() -> io::Result<()> {
    use crate::accuracy::AccuracyPolicy;
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        for (status, displayed) in [(4, None), (0x40, Some(42)), (4, Some(81))] {
            let (mut world, mut interpreter) = staged_clock_map(accuracy, status, displayed);
            world.persons.get_mut(6).unwrap().map = 81;
            let outgoing = world.map.slots.slots()[0].resource;
            let entry = world.entry_context;
            world.take_events();

            world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;

            assert_eq!(world.map.time_transition.unwrap().sub_state, 5);
            assert_eq!(world.map.slots.slots()[0].map, 42);
            assert_eq!(world.map.slots.slots()[0].status, status);
            assert_eq!(world.map.slots.slots()[0].resource, outgoing);
            assert_eq!(world.map.displayed, displayed);
            assert_eq!(world.map.slots.slots()[1].map, 81);
            assert_eq!(world.map.slots.slots()[1].status, 2);
            let destination = world.map.slots.slots()[1].resource.unwrap();
            assert_eq!(destination.map, 81);
            assert_eq!(destination.serial, 13);
            assert_eq!(world.map.next_load_serial, 14);
            assert_eq!(world.entry_context.map(), 42);
            assert_eq!(world.entry_context.stand(), entry.stand());
            assert_eq!(world.entry_context.position, entry.position);
            assert_eq!(world.entry_context.rotation, entry.rotation);
            assert_eq!(
                world
                    .take_events()
                    .iter()
                    .filter(|event| matches!(
                        event,
                        crate::world::SessionEvent::MapLoadRequested {
                            slot: 1,
                            map: 81,
                            ..
                        }
                    ))
                    .count(),
                1
            );
            assert!(world.accuracy_fault.is_none());
        }
    }
    Ok(())
}

#[test]
fn live_field_reaction_halts_both_counters_until_ownership_ends() {
    let (mut world, interpreter) = setup();
    world.map.world_clock.set_running(0, true);
    world.map.world_clock.set_running(1, true);
    world.map.world_clock.counters = [120, 240];
    world.talk_action_running = true;
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(world.map.world_clock.counters, [120, 240]);
    assert!(world.accuracy_fault.is_none());

    world.talk_action_running = false;
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(world.map.world_clock.counters, [180, 300]);
}

#[test]
fn viewer_without_field_task_keeps_its_clock_gate_open() {
    let (mut world, interpreter) = setup();
    world.field_active = false;
    world.talk_action_running = true;
    world.map.world_clock.set_running(0, true);
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(world.map.world_clock.counter(0), 60);
}
#[test]
fn viewer_refresh_completes_without_spawning_field_people() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.field_active = false;
    world.persons.assets = Some(std::sync::Arc::new(crate::person::ScheduleAssets::default()));
    world.persons.requested_refresh = true;
    world.map.time_transition = Some(state(6));
    for _ in 0..8 {
        crate::person::run_selection(&mut world, &mut NoAssets, &mut interpreter)?;
    }
    assert!(!world.persons.requested_refresh);
    assert_eq!(world.persons.rebuild_stage, 0);
    assert_eq!(world.actors.iter().count(), 0);
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 7);
    Ok(())
}
#[test]
fn model_fast_step4_lifetime() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.map.time_transition = Some(state(1));
    world.run_time_transition_scripts(&mut interpreter, &mut ResidentClockFile)?;
    assert!(world.model_resources.fast());
    world.map.time_transition = Some(state(12));
    world.run_time_transition_scripts(&mut interpreter, &mut ResidentClockFile)?;
    assert!(!world.model_resources.fast());
    assert!(world.map.time_transition.is_none());
    Ok(())
}

#[test]
fn transition_exit_releases_both_voice_owners() -> io::Result<()> {
    for attached in [false, true] {
        let (mut world, mut interpreter) = setup();
        world.audio.voice.alias = Some(7);
        world.audio.voice.ticks = 120;
        world.audio.voice_secondary.alias = Some(8);
        world.map.time_transition = Some(state(1));
        if attached {
            world.run_time_transition_scripts(&mut interpreter, &mut ResidentClockFile)?;
        } else {
            world.run_time_transition()?;
        }
        assert_eq!(world.audio.voice.alias, None);
        assert_eq!(world.audio.voice_secondary.alias, None);
        assert_eq!(world.audio.voices_cut, 1);
    }
    Ok(())
}
#[test]
fn field_observes_2359_only_on_clock_zero_and_clamps_while_event_busy() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.map.world_clock.counters = [0, DAY_TICKS - 1];
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert!(world.map.time_transition.is_none());
    interpreter.flags.set(0, true);
    world.application.flags_174 = 0x92;
    world.map.world_clock.counters[0] = DAY_TICKS - 60;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.world_clock.counters[0], DAY_TICKS - MINUTE_TICKS);
    assert!(world.map.time_transition.is_none());
    assert_eq!(world.application.flags_174, 0x92);
    interpreter.flags.set(0, false);
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    let armed = world.map.time_transition.unwrap();
    assert_eq!(world.application.flags_174, 0x9e);
    assert_eq!(
        (
            armed.mode,
            armed.target_hour,
            armed.target_minute,
            armed.step,
            armed.sub_state
        ),
        (3, 0, 1, 4, 1)
    );
    assert!(world.time_transition_camera_halted());
    Ok(())
}
#[test]
fn clock_writes_outside_field_do_not_start_authored_transition() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.field_active = false;
    world.map.world_clock.counters[0] = DAY_TICKS - 1;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert!(world.map.time_transition.is_none());
    assert_eq!(world.map.world_clock.counters[0], DAY_TICKS - 1);
    Ok(())
}
#[test]
fn field_environment_does_not_consume_script_command11_save() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.map.world_clock.push_environment(2);
    let script_clock = world.map.world_clock.saved;
    world.map.animation_halt_saved = Some(0x10);
    world.map.animation.set_halt(0x40, 0xff);
    world.map.world_clock.counters[0] = DAY_TICKS - MINUTE_TICKS;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    world.map.time_transition.as_mut().unwrap().sub_state = 4;
    world.run_time_transition()?;
    assert_eq!(world.map.world_clock.counter(0), DAY_TICKS - MINUTE_TICKS);
    assert_eq!(world.map.world_clock.saved, script_clock);
    assert_eq!(world.map.animation.halt_byte(), 0x40);
    assert_eq!(world.map.animation_halt_saved, Some(0x10));
    Ok(())
}
#[test]
fn schedule_refresh_waits_and_checkpoint_restores_applied_clock_and_halts() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.map.time_transition = Some(state(5));
    world.map.world_clock.counters[0] = DAY_TICKS - MINUTE_TICKS;
    world.clock_environment.camera_halted = true;
    world.clock_environment.actors.insert(
        crate::actors::ActorId {
            index: 2,
            generation: 9,
        },
        0,
    );
    world.persons.requested_refresh = true;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.world_clock.counters[0], DAY_TICKS + MINUTE_TICKS);
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 6);
    world.persons.requested_refresh = false;
    world.persons.rebuild_stage = 4;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 6);
    world.persons.rebuild_stage = 0;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 7);
    saved.restore(&mut world)?;
    assert!(world.persons.requested_refresh);
    assert_eq!(world.map.time_transition.unwrap().sub_state, 6);
    assert_eq!(world.map.world_clock.counters[0], DAY_TICKS + MINUTE_TICKS);
    assert!(world.time_transition_actor_halted(crate::actors::ActorId {
        index: 2,
        generation: 9
    }));
    assert!(!world.time_transition_actor_halted(crate::actors::ActorId {
        index: 2,
        generation: 10
    }));
    assert!(world.time_transition_camera_halted());
    Ok(())
}
#[test]
fn authored_common_event_start_and_end_waits_use_live_slots() -> io::Result<()> {
    let (mut world, mut interpreter) = setup();
    world.map.time_transition = Some(state(3));
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 3);
    let mut slots = interpreter.slots_snapshot();
    slots[4].defaults.status = 0x41;
    slots[4].script_number = 1;
    interpreter.restore_slots(slots)?;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 4);
    world.map.time_transition = Some(state(10));
    interpreter.flags.set(324, false);
    interpreter.flags.set(325, true);
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert!(
        interpreter.flags.get(324),
        "ready map releases authored 800/1 poll"
    );
    assert_eq!(world.map.time_transition.unwrap().sub_state, 11);
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 11);
    let mut slots = interpreter.slots_snapshot();
    slots[4].clear();
    interpreter.restore_slots(slots)?;
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 12);
    assert!(!interpreter.flags.get(324));
    assert!(interpreter.flags.get(325));
    world.run_time_transition_scripts(&mut interpreter, &mut NoAssets)?;
    assert!(world.map.time_transition.is_none());
    Ok(())
}
