use super::*;
use crate::{
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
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

#[test]
fn empty_manager_does_not_enter_make_all_until_requested() -> std::io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    for _ in 0..8 {
        assert!(!run_selection(&mut world, &mut Assets, &mut interpreter)?);
        assert_eq!(world.persons.rebuild_stage, 0);
        assert!(world.persons.selection.is_empty());
        assert!(interpreter.slots().iter().all(|slot| !slot.live()));
    }
    assert!(world.persons.initialized);
    world.persons.requested_refresh = true;
    assert!(run_selection(&mut world, &mut Assets, &mut interpreter)?);
    assert_eq!(world.persons.rebuild_stage, 2);
    Ok(())
}

#[test]
fn field_start_restores_existing_person_lists_without_daily_reselection() -> std::io::Result<()> {
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "person-startup-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let person = seed.ready_mut().unwrap().state.people.get_mut(6).unwrap();
    let bytes = person.prefix_mut();
    bytes[0x68..0x6e].fill(0x55);
    bytes[0x70..0x72].copy_from_slice(&2u16.to_le_bytes());
    bytes[0x72..0x74].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x74..0x76].copy_from_slice(&6u16.to_le_bytes());
    bytes[0x76] = 5;
    bytes[0x77] = 3;
    bytes[0x78..0x7a].copy_from_slice(&121u16.to_le_bytes());
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    assert!(!run_selection(&mut world, &mut Assets, &mut interpreter)?);
    let person = world.persons.get(6).unwrap();
    assert_eq!(
        (
            person.list,
            person.previous_list,
            person.list_owner,
            person.priority,
            person.model,
            person.map
        ),
        (2, 1, 6, 5, 3, 121)
    );
    assert_eq!(person.flags[2] & 1, 1);
    assert_eq!(person.attributes & 64, 64);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(6)
            .unwrap()
            .prefix()[0x68..0x6e],
        [0; 6]
    );
    assert!(world.persons.selection.is_empty());
    assert_eq!(world.persons.rebuild_stage, 0);
    // Entry is one-time state restoration. A subsequent script decision
    // cannot be overwritten by reading the initial seed a second time.
    world.persons.get_mut(6).unwrap().list = 3;
    assert!(!run_selection(&mut world, &mut Assets, &mut interpreter)?);
    assert_eq!(world.persons.get(6).unwrap().list, 3);
    Ok(())
}
