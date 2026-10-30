use super::*;
use crate::{flags::EventFlags, interpreter::ScriptSlot, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
struct Assets;
impl EventAssets for Assets {}
fn fixture(now: u32, current: u32) -> (World, Interpreter) {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.world_clock.counters[0] = now as i32;
    let p = world.persons.get_mut(2).unwrap();
    p.list = 1;
    p.last_clock = now - 60;
    p.current_time = current;
    p.start_time = 0;
    p.end_time = 1_000_000;
    p.schedule = Some(ScriptSlot::empty(48));
    (
        world,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )
}
#[test]
fn checkpoint_restores_private_script_waits_and_pending_work() {
    let (mut world, mut interpreter) = fixture(100_000, 99_000);
    let p = world.persons.get_mut(2).unwrap();
    p.actor_ready_tick = 123;
    let slot = p.schedule.as_mut().unwrap();
    slot.payload = Some(std::sync::Arc::from(
        &b"EVD\x01private checkpoint bytes"[..],
    ));
    slot.cursor = crate::script::Cursor(Some(12));
    slot.values.mode = 2;
    slot.triggers[3] = Some(crate::wait::TriggerRecord {
        loading: Default::default(),
        kind: 1,
        argument: 0,
        flags: 0,
        payload: 37,
    });
    world.persons.selection.push(crate::person::Selection {
        person: 3,
        slot: Some(24),
    });
    let saved = crate::checkpoint::WorldState::capture(&world);
    let expected = world.persons.clone();
    run_person(&mut world, &mut Assets, &mut interpreter, 2).unwrap();
    let after = world.persons.clone();
    world.persons.get_mut(2).unwrap().schedule = None;
    world.persons.selection.clear();
    saved.restore(&mut world).unwrap();
    assert_eq!(world.persons, expected);
    run_person(&mut world, &mut Assets, &mut interpreter, 2).unwrap();
    assert_eq!(world.persons, after);
}

#[test]
fn native_priority_equal_only_replaces_outside_time_transition() {
    let (mut world, _) = fixture(100_000, 99_000);
    let mut assets = crate::person::ScheduleAssets::default();
    for list in [1, 2] {
        assets
            .lists
            .insert((2, list), std::sync::Arc::from(&b"EVD\x01"[..]));
    }
    world.persons.assets = Some(std::sync::Arc::new(assets));
    world.slot_defaults = (3, 0);
    world.persons.get_mut(2).unwrap().priority = 4;
    let command = |list: u32, priority: u32| crate::commands::DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0xc0,
        argument: 1,
        operand_count: 2,
        keep_going: false,
        operands: vec![2, list | (priority << 16)],
    };
    world
        .person_command(
            &mut Assets,
            crate::commands::request::RequestOrigin {
                tick: 0,
                slot: 24,
                mode: 11,
                script: 1,
            },
            &command(2, 3),
            None,
        )
        .unwrap();
    assert_eq!(world.persons.get(2).unwrap().list, 1);
    world
        .person_command(
            &mut Assets,
            crate::commands::request::RequestOrigin {
                tick: 0,
                slot: 24,
                mode: 11,
                script: 1,
            },
            &command(2, 4),
            None,
        )
        .unwrap();
    assert_eq!(world.persons.get(2).unwrap().list, 2);
    world.map.time_transition = Some(crate::world::clock::TimeTransition {
        mode: 1,
        target_hour: 0,
        target_minute: 0,
        step: 4,
        sub_state: 6,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    world.persons.get_mut(2).unwrap().attributes |= 64;
    world
        .person_command(
            &mut Assets,
            crate::commands::request::RequestOrigin {
                tick: 0,
                slot: 24,
                mode: 11,
                script: 1,
            },
            &command(1, 4),
            None,
        )
        .unwrap();
    assert_eq!(world.persons.get(2).unwrap().list, 2);
    // USA2DB0A8..2DB10C: a priority rejection still clears +8 bit 6.
    assert_eq!(world.persons.get(2).unwrap().attributes & 64, 0);
    world
        .person_command(
            &mut Assets,
            crate::commands::request::RequestOrigin {
                tick: 0,
                slot: 24,
                mode: 11,
                script: 1,
            },
            &command(1, 5),
            None,
        )
        .unwrap();
    assert_eq!(world.persons.get(2).unwrap().list, 1);
    assert_eq!(world.persons.selection.last().unwrap().person, 3);
}

#[test]
fn follow_uses_target_schedule_clock_and_replay_is_identical() {
    let (mut world, mut interpreter) = fixture(100_000, 90_000);
    world.persons.get_mut(2).unwrap().follow = 3;
    world.persons.get_mut(3).unwrap().current_time = 99_980;
    let before = world.persons.clone();
    run_person(&mut world, &mut Assets, &mut interpreter, 2).unwrap();
    let after = world.persons.clone();
    assert_eq!(after.get(2).unwrap().current_time, 99_980);
    world.persons = before;
    run_person(&mut world, &mut Assets, &mut interpreter, 2).unwrap();
    assert_eq!(world.persons, after);
}
