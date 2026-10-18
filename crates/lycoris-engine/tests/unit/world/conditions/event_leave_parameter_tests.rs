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
fn live_person_hidden_flag_only_gates_default_variant() -> std::io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.persons.initialized = true;
    for variant in [0, 1] {
        let crate::actors::CreateOutcome::Created(id) =
            world.actors.create(20, variant, None, 0)?
        else {
            return Err(std::io::Error::other("actor not created"));
        };
        world.actors.get_mut(id).unwrap().data_attached = true;
    }
    world.persons.get_mut(20).unwrap().flags[1] |= 64;
    assert_eq!(
        character_present(&mut world, 20),
        Some(BaseResult::returned(false))
    );
    assert_eq!(
        character_present(&mut world, 20 | (1 << 16)),
        Some(BaseResult::returned(true))
    );
    world.persons.get_mut(20).unwrap().flags[1] &= !64;
    assert_eq!(
        character_present(&mut world, 20),
        Some(BaseResult::returned(true))
    );
    Ok(())
}

#[test]
fn field_getter69_reads_truncated_owned_clip_frame_counter() -> std::io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1, 0);
    assert!(character_parameter(&world, 0x40450000, 40).is_none());
    world.field_active = true;
    assert_eq!(
        character_parameter(&world, 0x40450000, 40),
        Some(BaseResult::compared(0x82, 0, 40))
    );
    let crate::actors::CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("hero creation refused"));
    };
    let actor = world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?;
    actor.anim.set_data_attached();
    actor.anim.advance(39.75);
    assert_eq!(
        character_parameter(&world, 0x40450000, 40),
        Some(BaseResult::compared(0x82, 39, 40))
    );
    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?
        .anim
        .advance(0.5);
    assert_eq!(
        character_parameter(&world, 0x40450000, 40),
        Some(BaseResult::compared(0x82, 40, 40))
    );
    Ok(())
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

#[test]
fn field_getter17_reads_owned_personal_interaction_byte() -> std::io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use std::sync::Arc;

    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "condition17-test".to_owned(),
        Arc::<[u8]>::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| std::io::Error::other("blank seed not ready"))?;
    ready
        .state
        .people
        .get_mut(264)
        .ok_or_else(|| std::io::Error::other("Blackjack personal record missing"))?
        .prefix_mut()[0x7e] = 1;

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.slot_defaults = (264, 100);
    world.session_seed = seed.ready().cloned();
    assert_eq!(
        character_parameter(&world, 0x0011_0000, 1),
        Some(BaseResult::compared(0x80, 1, 1))
    );
    Ok(())
}

#[test]
fn field_getter65_resolves_script_defaults_and_preserves_other_gaps() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1000, 1);
    assert!(character_parameter(&world, 0x00410000, 0).is_none());
    world.field_active = true;
    assert!(character_parameter(&world, 0x00400000, 0).is_none());
    world.event_leave.add(1000, 1);
    assert_eq!(
        character_parameter(&world, 0x00410000, 0),
        Some(BaseResult::compared(0x80, 0, 0))
    );
    world.event_leave.release(1000, 1);
    world.event_leave.add(1001, 0);
    assert_eq!(
        character_parameter(&world, 0x00410000, 0),
        Some(BaseResult::compared(0x80, 1, 0))
    );
}

#[test]
fn a_scene_save_hide_keeps_characters_present() -> std::io::Result<()> {
    // white_save_flag: Command11's hide must not end the land-event script
    // (CheckCondition_14 reads the character flag, not the handler flag).
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("actor not created"));
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut saved = [true; crate::actors::ACTOR_SLOTS];
    saved[usize::from(id.index)] = false;
    world.script_environment.character_hidden = Some(saved);
    world.actors.get_mut(id).unwrap().render.no_render = true;
    assert_eq!(
        character_present(&mut world, 1),
        Some(BaseResult::returned(true))
    );
    world.script_environment.character_hidden = None;
    assert_eq!(
        character_present(&mut world, 1),
        Some(BaseResult::returned(false))
    );
    Ok(())
}
