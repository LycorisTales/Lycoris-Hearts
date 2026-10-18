//! CheckCondition_07 through the shared parameter getters (playtest item 24).
use super::*;
use crate::{
    actors::CreateOutcome,
    world::{EventAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn ask(world: &mut World, word0: u32, word1: u32) -> Option<BaseResult> {
    ask_with(world, &mut NoAssets, word0, word1)
}

fn ask_with(
    world: &mut World,
    assets: &mut dyn EventAssets,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    WorldHost { world, assets }.condition_base(0x07, word0, word1, &ConditionSlots::new(&[], 0))
}

/// Map 596's RLF2 with three groups whose header byte 2 is 10 + index.
struct Landscape;
impl EventAssets for Landscape {
    fn landscape_group_id(&mut self, map: u32, group: u8) -> io::Result<Option<u8>> {
        Ok((map == 596 && group < 3).then_some(10 + group))
    }
}

fn slot0(status: u16) -> crate::background::BackgroundSlots<crate::world::MapResource> {
    let empty = || crate::background::BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    };
    crate::background::BackgroundSlots::from_slots([
        crate::background::BackgroundSlot {
            map: 596,
            status,
            flags: 0,
            resource: Some(crate::world::MapResource {
                map: 596,
                serial: 1,
                disk: None,
            }),
        },
        empty(),
        empty(),
        empty(),
    ])
}

#[test]
fn getter14_reads_the_ground_groups_landscape_header_id() -> io::Result<()> {
    // Maps 596/785: 0x000E0000 compares the caller's RLF2 group id.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1, 0);
    let equal = |left| Some(BaseResult::compared(pack_control(0, 0), left, 12));
    assert_eq!(
        ask_with(&mut world, &mut Landscape, 0x000e_0000, 12),
        equal(0)
    );
    let CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("actor not created"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.collision_present = true;
    actor.floor.land_normal = 0x0200_0000;
    // Background+18 is null until slot 0 is attached; 0x2000 reads none.
    assert_eq!(
        ask_with(&mut world, &mut Landscape, 0x000e_0000, 12),
        equal(0)
    );
    world.map.slots = slot0(0x2000);
    assert_eq!(
        ask_with(&mut world, &mut Landscape, 0x000e_0000, 12),
        equal(0)
    );
    world.map.slots = slot0(0x40);
    assert_eq!(
        ask_with(&mut world, &mut Landscape, 0x000e_0000, 12),
        equal(12)
    );
    // A group past the RLF2 count reads zero; a provider without RLF2 refuses.
    world.actors.get_mut(id).unwrap().floor.land_normal = 0x0500_0000;
    assert_eq!(
        ask_with(&mut world, &mut Landscape, 0x000e_0000, 12),
        equal(0)
    );
    assert_eq!(ask(&mut world, 0x000e_0000, 12), None);
    Ok(())
}

#[test]
fn getter56_reads_and_stores_personal_data_bit0() -> io::Result<()> {
    // Action data of entities 49/103: 0x00380000 tests the caller's bit.
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use std::sync::Arc;
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "condition56-test".to_owned(),
        Arc::<[u8]>::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    seed.ready_mut()
        .ok_or_else(|| io::Error::other("blank seed not ready"))?
        .state
        .people
        .get_mut(30)
        .ok_or_else(|| io::Error::other("personal record missing"))?
        .prefix_mut()[0x10] = 0x10;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.session_seed = seed.ready().cloned();
    world.slot_defaults = (30, 7);
    let equal = |left| Some(BaseResult::compared(pack_control(0, 0), left, 1));
    // Code 13's bit 4 is set; 56 reads bit 0 only and ignores the variant.
    assert_eq!(ask(&mut world, 0x000d_0000, 1), equal(1));
    assert_eq!(ask(&mut world, 0x0038_0000, 1), equal(0));
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    };
    assert_eq!(host.character_parameter(30, 7, 56, Some(3)), Some(0));
    assert_eq!(ask(&mut world, 0x0038_0000, 1), equal(1));
    assert_eq!(ask(&mut world, 0x000d_0000, 1), equal(1));
    // A literal number past the person table reads zero.
    assert_eq!(ask(&mut world, 0x0038_0131, 1), equal(0));
    Ok(())
}

#[test]
fn getter40_reads_the_callers_land_event_byte1() -> io::Result<()> {
    // Map 408 script 203: 0x00280000 against 0xC9 / 0xCA.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1, 0);
    let equal = |left| Some(BaseResult::compared(pack_control(0, 0), left, 0xc9));
    assert_eq!(ask(&mut world, 0x0028_0000, 0xc9), equal(0));
    let CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("actor not created"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.floor.land_normal = 0x00c9_c9c9;
    actor.floor.land_event = 0x00ca_c9cb;
    assert_eq!(ask(&mut world, 0x0028_0000, 0xc9), equal(0));
    world.actors.get_mut(id).unwrap().collision_present = true;
    assert_eq!(ask(&mut world, 0x0028_0000, 0xc9), equal(0xc9));
    // Neighbouring codes 39 and 41 read the other land-event bytes.
    assert_eq!(ask(&mut world, 0x0027_0000, 0xc9), equal(0xcb));
    assert_eq!(ask(&mut world, 0x0029_0000, 0xc9), equal(0xca));
    Ok(())
}

#[test]
fn getter33_reads_the_callers_schedule_percent_in_the_field() {
    // Map 401 scripts 1..6: 0x40210000 (>=) against 99.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (20, 0);
    let at_least = |left| Some(BaseResult::compared(pack_control(0, 0x40), left, 99));
    let person = world.persons.get_mut(20).unwrap();
    person.start_time = 0;
    person.end_time = 1000;
    person.current_time = 995;
    assert_eq!(ask(&mut world, 0x4021_0000, 99), at_least(0));
    world.field_active = true;
    // 10000 - 5 * 10000 / 1000 = 9950 -> 99.5 -> 99.
    assert_eq!(ask(&mut world, 0x4021_0000, 99), at_least(99));
    world.persons.get_mut(20).unwrap().current_time = 985;
    assert_eq!(ask(&mut world, 0x4021_0000, 99), at_least(98));
    world.slot_defaults = (20, 1);
    assert_eq!(ask(&mut world, 0x4021_0000, 99), at_least(0));
}
