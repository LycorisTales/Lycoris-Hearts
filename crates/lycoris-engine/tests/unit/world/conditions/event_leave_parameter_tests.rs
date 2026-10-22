use super::*;
use crate::world::PlaybackPolicy;
use lycoris_core::GameBuild;

#[test]
fn live_person_conditions_use_runtime_fields_without_an_actor() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.persons.initialized = true;
    let person = world.persons.get_mut(20).unwrap();
    person.list = 7;
    person.previous_list = 3;
    person.map = 105;
    person.flags[2] = 64;
    person.attributes = 64;
    assert_eq!(
        schedule_list(&world, 20, 7),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        schedule_list(&world, 20, 0x8000_0003),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        map_number(&mut world, 20, 105),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        map_number(&mut world, 305, 0),
        Some(BaseResult::returned(false))
    );
    for code in [35u32, 74] {
        assert_eq!(
            character_parameter(&world, 20 | (code << 16), 1),
            Some(BaseResult::compared(pack_control(0, 0), 1, 1))
        );
    }
}

#[test]
fn native_condition0d_reads_owned_schedule_halfwords() -> std::io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use std::sync::Arc;

    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "condition0d-test".to_owned(),
        Arc::<[u8]>::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| std::io::Error::other("seed not ready"))?;
    let person = ready
        .state
        .people
        .get_mut(20)
        .ok_or_else(|| std::io::Error::other("person missing"))?;
    person.prefix_mut()[0x70..0x74].copy_from_slice(&[0x34, 0x12, 0xcd, 0xab]);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(schedule_list(&world, 20, 2), None);
    world.session_seed = seed.ready().cloned();
    world.slot_defaults = (20, 100);
    // No actor is created. These are person records, not actor presence.
    assert_eq!(
        schedule_list(&world, 20, 0x1234),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        schedule_list(&world, 20, 0x0034),
        Some(BaseResult::returned(false))
    );
    assert_eq!(
        schedule_list(&world, 0, 0x8000_abcd),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        schedule_list(&world, 20, 0x8000_1234),
        Some(BaseResult::returned(false))
    );
    assert_eq!(
        schedule_list(&world, 305, 0),
        Some(BaseResult::returned(false))
    );
    Ok(())
}
