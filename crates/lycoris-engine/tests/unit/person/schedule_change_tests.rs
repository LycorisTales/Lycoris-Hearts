use super::*;
use crate::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World},
};

/// Schedule assets with no list loaded yet.
struct Unloaded;
impl EventAssets for Unloaded {
    fn person_schedule_assets(&mut self) -> std::io::Result<Option<Arc<ScheduleAssets>>> {
        Ok(Some(Arc::new(ScheduleAssets::default())))
    }
}

/// USA CCharacterPerson::CheckScheduleListChange 38B220: with +0x332 bit 0
/// set, `sh zero, 2(s0)` (38B254, the delay slot of the load-status branch)
/// zeroes the phase on every call; while LoadStatusScdListData has no bit 2
/// it returns there, leaving bit 0, +0x258, +0x340 and +0x33C alone, and
/// ActRun (38B328..) goes on with phase 0.
#[test]
fn a_pending_schedule_list_zeroes_the_phase_before_it_has_loaded() -> std::io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    world.map.displayed = Some(506);
    world.map.world_clock.counters[0] = 600;
    world.persons.cohort = 3;
    let p = world.persons.get_mut(32).unwrap();
    p.map = 504;
    p.list = 1;
    p.list_owner = 32;
    p.phase = 20;
    p.flags[2] |= 1;
    p.last_clock = 540;
    p.end_time = 777;

    run(&mut world, &mut Unloaded, &mut interpreter)?;

    let p = world.persons.get(32).unwrap();
    assert_eq!(p.phase, 0);
    assert_eq!(p.flags[2] & 1, 1, "bit 0 waits for the load");
    assert!(p.schedule.is_none());
    assert_eq!((p.last_clock, p.end_time), (540, 777));
    Ok(())
}

/// DataCenter+0x50: RunScdListScr zeroes a finished entry in place
/// (383604..383610) and SetScheduleListNumber (389160..389184) and
/// MakeAllCharaSchedule stage 3 (3839E8..383A0C) write a person into the
/// first entry whose person word is 0; with all 0x200 entries in use the
/// person is dropped.
#[test]
fn a_selection_entry_takes_the_first_hole_of_the_list() {
    let mut persons = PersonManager::default();
    for person in [5, 6, 7] {
        persons.push_selection(person);
    }
    persons.selection[1] = Selection {
        person: 0,
        slot: None,
    };
    persons.push_selection(9);
    let order: Vec<u16> = persons.selection.iter().map(|entry| entry.person).collect();
    assert_eq!(order, [5, 9, 7]);

    let mut full = PersonManager::default();
    for index in 0..SELECTION_CAPACITY {
        full.push_selection(1 + (index % 300) as u16);
    }
    full.push_selection(301);
    assert_eq!(full.selection.len(), 0x200);
    assert!(full.selection.iter().all(|entry| entry.person != 301));
}
