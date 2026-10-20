use super::*;
use crate::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World},
};

struct Assets;
impl EventAssets for Assets {
    fn person_schedule_assets(&mut self) -> std::io::Result<Option<Arc<ScheduleAssets>>> {
        Ok(Some(Arc::new(ScheduleAssets::default())))
    }
}

// The Theater Vancoor toilet (map 506): Thanos's schedule keeps him on 504,
// and map script 102 creates him itself (opcode 0x20) for the talk.
#[test]
fn a_script_created_person_off_its_schedule_map_survives_the_person_run() -> std::io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    world.map.displayed = Some(506);
    world.map.world_clock.counters[0] = 600;
    // The Run steps the cohort to 0, whose off-map window is persons 1..=77.
    world.persons.cohort = 3;
    let p = world.persons.get_mut(32).unwrap();
    p.map = 504;
    p.list = 1;
    p.list_owner = 32;
    p.schedule = Some(ScriptSlot::empty(48));
    p.last_clock = 540;
    p.end_time = u32::MAX;
    world.actors.create(32, 0, None, 0)?;

    run(&mut world, &mut Assets, &mut interpreter)?;

    let p = world.persons.get(32).unwrap();
    assert_eq!(p.last_clock, 600, "ActRun ran ScheduleRun for person 32");
    assert_eq!((p.map, p.phase), (504, 0));
    assert!(
        world.actors.find(32, 0).is_some(),
        "ActRun never runs CheckMapInOut, so the leave path cannot delete him"
    );
    Ok(())
}
