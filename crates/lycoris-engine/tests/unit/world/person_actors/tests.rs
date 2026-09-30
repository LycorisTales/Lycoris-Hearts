use super::*;
use crate::{flags::EventFlags, interpreter::ScriptSlot, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
struct Assets;
impl EventAssets for Assets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        _: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        Ok(Some(crate::character_files::SourceSpan {
            disk: 1213,
            offset: 0,
            length: 8,
        }))
    }
    fn prepare_character_file(
        &mut self,
        _: crate::character_files::SourceSpan,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(Some(std::sync::Arc::from(&b"Kods\0\0\0\0"[..])))
    }
}
fn setup() -> (World, Interpreter, Assets) {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(101);
    let p = world.persons.get_mut(7).unwrap();
    p.map = 101;
    p.list = 4;
    p.model = 1;
    p.schedule = Some(ScriptSlot::empty(48));
    (
        world,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
        Assets,
    )
}
#[test]
fn membership_preserves_identity_and_private_schedule_across_travel() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let first = world.actors.find(7, 0).unwrap();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert_eq!(world.actors.find(7, 0), Some(first));
    assert_eq!(world.actors.iter().filter(|a| a.number == 7).count(), 1);
    world.map.displayed = Some(102);
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_none());
    assert!(world.persons.get(7).unwrap().schedule.is_some());
    world.map.displayed = Some(101);
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_some());
    assert_eq!(world.actors.iter().filter(|a| a.number == 7).count(), 1);
    Ok(())
}
#[test]
fn traversal_and_entry_flags_control_actor_creation() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.persons.get_mut(7).unwrap().flags[3] |= 1;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_none());
    world.persons.get_mut(7).unwrap().flags[3] &= !1;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 2)?;
    assert!(world.actors.find(7, 0).is_none());
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 1)?;
    assert!(world.actors.find(7, 0).is_some());
    Ok(())
}
#[test]
fn actor_entry_waits_for_actual_action_loadcheck_then_authored_attachment() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.policy.loading_wait_runs = 2;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 1);
    world.set_tick(2);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(
        world.persons.get(7).unwrap().phase,
        1,
        "elapsed policy wait cannot finish a pending action file"
    );
    world.prepare_pending_script_resources(&mut assets)?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(
        world.persons.get(7).unwrap().phase,
        1,
        "CharacterRun owns the actor pending bit"
    );
    world.action_load_check_stage()?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 3);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 3);
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 16);
    Ok(())
}
#[test]
fn includes_allocate_distinct_variants_and_reuse_resolved_handles() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.persons.get_mut(7).unwrap().includes = [(1 << 24) | 3001, (1 << 24) | 3001];
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let includes = world.persons.get(7).unwrap().includes;
    assert_eq!((includes[0] >> 16) & 255, 10);
    assert_eq!((includes[1] >> 16) & 255, 11);
    world.persons.get_mut(7).unwrap().phase = 0;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert_eq!(world.persons.get(7).unwrap().includes, includes);
    assert_eq!(world.actors.iter().filter(|a| a.number == 3001).count(), 2);
    Ok(())
}
#[test]
fn stalled_schedule_temporarily_passes_collision_and_restores_native_mask() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let id = world.actors.find(7, 0).unwrap();
    let input = world.move_tick_input(id);
    let actor = world.actors.get_mut(id).unwrap();
    actor.floor.attribute = 0x45;
    actor.movement.alloc_buffer(2, 0)?;
    actor
        .movement
        .set_point_data(0, Some([0.0, 0.0, 0.0]), 0, 1, 1.0, 0)?;
    actor
        .movement
        .set_point_data(1, Some([0.0, 0.0, 100.0]), 0, 1, 1.0, 0)?;
    actor.movement.move_start(0x100, 0.0, &input);
    actor.movement.run(&input);
    assert!(actor.movement.running());
    world.check_person_through(7);
    for _ in 0..29 {
        world.check_person_through(7);
    }
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x45);
    world.check_person_through(7);
    assert_eq!(world.persons.get(7).unwrap().through_state, 128);
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x40);
    for _ in 0..29 {
        world.check_person_through(7);
    }
    assert_eq!(world.persons.get(7).unwrap().through_state, 0);

    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x41);
    Ok(())
}
